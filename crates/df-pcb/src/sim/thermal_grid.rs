//! Layered finite-volume thermal grid and nonlinear Newton-Raphson / multigrid-PCG solver behind
//! [`super::thermal`].
//!
//! Each copper layer in the stackup is a 2D thermal sheet owning its local copper (thickness times
//! local area fraction from tracks, pads, vias, and filled zones) plus its share of adjacent FR-4
//! dielectric. Adjacent layers couple through the dielectric thickness and through plated via /
//! thru-hole copper barrels. Top and bottom outer surfaces lose heat by convection and nonlinear
//! Stefan-Boltzmann radiation; optional fixed-temperature regions or clamped board edges act as
//! Dirichlet sinks or sources.
//!
//! `crates/df-fem` was inspected before writing this module (per `.agent/pcb_sim/PLAN.md`):
//! `df-fem` is a 3D P1 tetrahedral solver with piecewise-constant per-region conductivity and linear
//! boundaries, which is ill-suited to >1000:1 aspect-ratio copper foils with spatially varying
//! coverage and nonlinear radiation within a 500 MB budget. Reusing [`super::dc_grid::Matrix`]'s
//! aggregation-multigrid PCG solver on a layered finite-volume grid keeps dependencies zero and
//! peak memory well below 500 MB.

use super::dc_grid::{Matrix, SolveError};
use crate::zone::{polygon_bbox, WorldPad};
use df_schema::pcb::point_to_segment_dist;
use std::f64::consts::PI;

/// Upper limit of thermal grid nodes summed over all copper layers (`nx * ny * n_layers`).
pub const MAX_THERMAL_NODES: usize = 1_200_000;
/// Conservative peak working-memory estimate per thermal grid node `[byte]`.
/// `MAX_THERMAL_NODES * THERMAL_BYTES_PER_NODE = 384 MB <= 500 MB`.
pub const THERMAL_BYTES_PER_NODE: usize = 320;
/// CODATA 2018 exact SI Stefan-Boltzmann constant `[W/(m^2 K^4)]`.
pub const STEFAN_BOLTZMANN_W_M2K4: f64 = 5.670_374_419e-8;

const KELVIN_OFFSET: f64 = 273.15;
const SUB_SAMPLES: usize = 4;
const NONE_U32: u32 = u32::MAX;
const NEWTON_MAX_ITER: usize = 40;
const NEWTON_TEMP_TOL_C: f64 = 1.0e-7;
const NEWTON_REL_RES_TOL: f64 = 1.0e-9;

#[derive(Debug, Clone)]
pub(crate) enum ThermalCutout {
    Hole {
        center: [f64; 2],
        radius: f64,
    },
    Slot {
        origin: [f64; 2],
        width: f64,
        height: f64,
    },
    Poly(Vec<[f64; 2]>),
}

#[derive(Debug, Clone)]
pub(crate) enum CuShape {
    Capsule { a: [f64; 2], b: [f64; 2], r: f64 },
    Disc { c: [f64; 2], r: f64 },
    Pad(Box<WorldPad>),
    Poly(Vec<[f64; 2]>),
}

#[derive(Debug, Clone)]
pub(crate) struct ThermalVia {
    pub center: [f64; 2],
    pub drill_mm: f64,
    /// Consecutive copper layer indices bridged top-to-bottom.
    pub layers: Vec<usize>,
    /// Center-to-center barrel length `[mm]` for each adjacent pair in `layers`.
    pub lengths_mm: Vec<f64>,
}

#[derive(Debug, Clone)]
pub(crate) struct LayerSpec {
    pub cu_thickness_mm: f64,
    pub diel_owned_mm: f64,
    pub gap_below_diel_mm: Option<f64>,
    pub shapes: Vec<CuShape>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridEdge {
    Left,
    Right,
    Bottom,
    Top,
}

#[derive(Debug, Clone)]
pub(crate) enum FixedShape {
    Rect { x0: f64, y0: f64, x1: f64, y1: f64 },
    Disc { center: [f64; 2], radius: f64 },
    Edge(GridEdge),
}

#[derive(Debug, Clone)]
pub(crate) struct FixedSpec {
    pub shape: FixedShape,
    pub layers: Vec<usize>,
    pub temp_c: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ThermalMaterials {
    pub copper_k_w_mk: f64,
    pub diel_k_xy_w_mk: f64,
    pub diel_k_z_w_mk: f64,
    pub via_plating_mm: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ThermalSurfaceBc {
    pub ambient_c: f64,
    pub h_top_w_m2k: f64,
    pub h_bottom_w_m2k: f64,
    pub eps_top: f64,
    pub eps_bottom: f64,
}

struct GridViaSegment {
    cell_2d: usize,
    layer_lo: usize,
    drill_mm: f64,
    length_mm: f64,
}

/// Bit-packed 2D mask over the `SUB_SAMPLES x SUB_SAMPLES` sub-grid.
struct BitMask {
    nx: usize,
    ny: usize,
    bits: Vec<u8>,
}

impl BitMask {
    fn new(nx: usize, ny: usize) -> Self {
        Self {
            nx,
            ny,
            bits: vec![0u8; (nx * ny).div_ceil(8)],
        }
    }

    fn clear(&mut self) {
        self.bits.fill(0);
    }

    #[inline]
    fn set(&mut self, i: usize, j: usize) {
        let idx = j * self.nx + i;
        self.bits[idx >> 3] |= 1u8 << (idx & 7);
    }

    #[inline]
    fn clear_bit(&mut self, i: usize, j: usize) {
        let idx = j * self.nx + i;
        self.bits[idx >> 3] &= !(1u8 << (idx & 7));
    }

    #[inline]
    fn get(&self, i: usize, j: usize) -> bool {
        let idx = j * self.nx + i;
        ((self.bits[idx >> 3] >> (idx & 7)) & 1) != 0
    }
}

fn sub_range(lo: f64, step: f64, n: usize, a: f64, b: f64) -> Option<(usize, usize)> {
    let i0 = ((a - lo) / step).ceil().max(0.0);
    let i1 = ((b - lo) / step).floor().min(n as f64 - 1.0);
    (i0 <= i1).then_some((i0 as usize, i1 as usize))
}

/// Scanline-fills a polygon (including keyhole-bridged holes via the even-odd rule) into `mask`.
fn rasterize_poly(
    poly: &[[f64; 2]],
    x0: f64,
    y0: f64,
    sx: f64,
    sy: f64,
    mask: &mut BitMask,
    value: bool,
) {
    if poly.len() < 3 {
        return;
    }
    let Some(bb) = polygon_bbox(poly) else {
        return;
    };
    let Some((j0, j1)) = sub_range(y0, sy, mask.ny, bb[1], bb[3]) else {
        return;
    };
    let n = poly.len();
    let mut xs: Vec<f64> = Vec::with_capacity(16);
    for j in j0..=j1 {
        let y = y0 + j as f64 * sy;
        xs.clear();
        for k in 0..n {
            let a = poly[k];
            let b = poly[(k + 1) % n];
            if (a[1] > y) != (b[1] > y) {
                xs.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
            }
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(f64::total_cmp);
        let mut idx = 0;
        while idx + 1 < xs.len() {
            if let Some((i0, i1)) = sub_range(x0, sx, mask.nx, xs[idx], xs[idx + 1]) {
                for i in i0..=i1 {
                    if value {
                        mask.set(i, j);
                    } else {
                        mask.clear_bit(i, j);
                    }
                }
            }
            idx += 2;
        }
    }
}

/// Total thermal nodes `(nx, ny, total)` for board bounding box `bbox` at target pitch `h`.
pub(crate) fn grid_dims(bbox: [f64; 4], n_layers: usize, h: f64) -> (usize, usize, usize) {
    let w = (bbox[2] - bbox[0]).max(0.0);
    let ht = (bbox[3] - bbox[1]).max(0.0);
    let nx = (w / h).ceil().max(1.0) as usize;
    let ny = (ht / h).ceil().max(1.0) as usize;
    (nx, ny, nx.saturating_mul(ny).saturating_mul(n_layers))
}

pub(crate) fn node_count(bbox: [f64; 4], n_layers: usize, h: f64) -> usize {
    grid_dims(bbox, n_layers, h).2
}

/// Layered finite-volume thermal grid over the board outline.
pub(crate) struct ThermalGrid {
    pub x0: f64,
    pub y0: f64,
    pub dx: f64,
    pub dy: f64,
    pub nx: usize,
    pub ny: usize,
    pub n_layers: usize,
    pub cu_thickness_mm: Vec<f64>,
    pub diel_owned_mm: Vec<f64>,
    pub gap_below_diel_mm: Vec<f64>,
    /// Active board area fraction `[0, 1]` per 2D cell (`nx * ny`).
    pub area_frac: Vec<f32>,
    /// Compact 2D active cell index (`NONE_U32` if inactive).
    active_2d: Vec<u32>,
    pub n_active_2d: usize,
    pub board_area_mm2: f64,
    /// Local copper area fraction `[0, 1]` per 3D cell (`n_layers * nx * ny`).
    pub cu_frac: Vec<f32>,
    /// Board-wide area-weighted copper coverage fraction per layer.
    pub layer_cu_coverage: Vec<f64>,
    vias: Vec<GridViaSegment>,
}

/// Precomputed inter-cell conductances and Dirichlet boundaries for one material set.
pub(crate) struct ThermalConductances {
    /// Conductance from `(l, i, j)` to `(l, i+1, j)` `[W/K]`.
    gx: Vec<f64>,
    /// Conductance from `(l, i, j)` to `(l, i, j+1)` `[W/K]`.
    gy: Vec<f64>,
    /// Conductance from `(l, i, j)` to `(l+1, i, j)` `[W/K]` (len `(n_layers - 1) * nx * ny`).
    gz: Vec<f64>,
    /// Hard Dirichlet temperature per 3D cell (for `Rect`/`Disc` fixed regions).
    dirichlet: Vec<Option<f64>>,
    /// Edge-face Dirichlet links: `(node_3d, G_edge [W/K], T_fixed [degC])`.
    edge_links: Vec<(usize, f64, f64)>,
}

#[derive(Debug, Clone)]
pub(crate) struct EnergyBreakdown {
    pub conv_top_w: f64,
    pub conv_bottom_w: f64,
    pub rad_top_w: f64,
    pub rad_bottom_w: f64,
    pub boundary_out_w: f64,
    pub balance_rel: f64,
}

pub(crate) struct ThermalSolveOut {
    pub temp_c: Vec<f64>,
    pub energy: EnergyBreakdown,
    pub newton_iterations: usize,
    pub linear_iterations: usize,
}

pub(crate) struct ThermalBlockMap {
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub cell_x_mm: f64,
    pub cell_y_mm: f64,
    pub nx: usize,
    pub ny: usize,
    pub temp_c: Vec<Option<f64>>,
    pub heat_w: Vec<Option<f32>>,
    pub copper_frac: Vec<Option<f32>>,
}

impl ThermalGrid {
    pub(crate) fn build(
        outline: &[[f64; 2]],
        cutouts: &[ThermalCutout],
        layers: &[LayerSpec],
        vias: &[ThermalVia],
        h: f64,
    ) -> Result<Self, String> {
        if !(h.is_finite() && h > 0.0) {
            return Err(format!("grid pitch must be finite and > 0 mm (got {h})"));
        }
        if layers.is_empty() {
            return Err("stackup has no copper layers".into());
        }
        let bbox = polygon_bbox(outline).ok_or("board outline is empty")?;
        if !bbox.iter().all(|v| v.is_finite()) || bbox[2] <= bbox[0] || bbox[3] <= bbox[1] {
            return Err(format!("board outline has invalid bounding box {bbox:?}"));
        }
        let n_layers = layers.len();
        let (nx, ny, total) = grid_dims(bbox, n_layers, h);
        if total > MAX_THERMAL_NODES {
            return Err(format!(
                "thermal grid needs {total} nodes at {h} mm pitch, the limit is {MAX_THERMAL_NODES}"
            ));
        }
        let x0 = bbox[0];
        let y0 = bbox[1];
        let dx = (bbox[2] - bbox[0]) / nx as f64;
        let dy = (bbox[3] - bbox[1]) / ny as f64;

        // Sub-grid coordinates: center of each sub-cell inside cell (i, j)
        let snx = nx * SUB_SAMPLES;
        let sny = ny * SUB_SAMPLES;
        let sx = dx / SUB_SAMPLES as f64;
        let sy = dy / SUB_SAMPLES as f64;
        let sx0 = x0 + 0.5 * sx;
        let sy0 = y0 + 0.5 * sy;

        let mut board_mask = BitMask::new(snx, sny);
        rasterize_poly(outline, sx0, sy0, sx, sy, &mut board_mask, true);
        for c in cutouts {
            match c {
                ThermalCutout::Hole { center, radius } => {
                    let r2 = radius * radius;
                    if let (Some((i0, i1)), Some((j0, j1))) = (
                        sub_range(sx0, sx, snx, center[0] - radius, center[0] + radius),
                        sub_range(sy0, sy, sny, center[1] - radius, center[1] + radius),
                    ) {
                        for j in j0..=j1 {
                            let dyc = sy0 + j as f64 * sy - center[1];
                            let dy2 = dyc * dyc;
                            for i in i0..=i1 {
                                let dxc = sx0 + i as f64 * sx - center[0];
                                if dxc * dxc + dy2 <= r2 {
                                    board_mask.clear_bit(i, j);
                                }
                            }
                        }
                    }
                }
                ThermalCutout::Slot {
                    origin,
                    width,
                    height,
                } => {
                    if let (Some((i0, i1)), Some((j0, j1))) = (
                        sub_range(sx0, sx, snx, origin[0], origin[0] + width),
                        sub_range(sy0, sy, sny, origin[1], origin[1] + height),
                    ) {
                        for j in j0..=j1 {
                            for i in i0..=i1 {
                                board_mask.clear_bit(i, j);
                            }
                        }
                    }
                }
                ThermalCutout::Poly(poly) => {
                    rasterize_poly(poly, sx0, sy0, sx, sy, &mut board_mask, false);
                }
            }
        }

        let n2d = nx * ny;
        let sub_total = (SUB_SAMPLES * SUB_SAMPLES) as f32;
        let mut area_frac = vec![0.0f32; n2d];
        let mut active_2d = vec![NONE_U32; n2d];
        let mut n_active_2d = 0usize;
        let mut board_area_mm2 = 0.0;
        let cell_area_mm2 = dx * dy;
        for j in 0..ny {
            for i in 0..nx {
                let mut count = 0u32;
                let sj0 = j * SUB_SAMPLES;
                let si0 = i * SUB_SAMPLES;
                for sj in sj0..sj0 + SUB_SAMPLES {
                    for si in si0..si0 + SUB_SAMPLES {
                        if board_mask.get(si, sj) {
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    let frac = count as f32 / sub_total;
                    let ij = j * nx + i;
                    area_frac[ij] = frac;
                    active_2d[ij] = n_active_2d as u32;
                    n_active_2d += 1;
                    board_area_mm2 += f64::from(frac) * cell_area_mm2;
                }
            }
        }
        if n_active_2d == 0 {
            return Err("board outline has no active area at this grid pitch".into());
        }

        // Rasterize copper fill fraction for each layer
        let mut cu_frac = vec![0.0f32; n_layers * n2d];
        let mut layer_cu_coverage = vec![0.0f64; n_layers];
        let mut cu_mask = BitMask::new(snx, sny);
        for (l, spec) in layers.iter().enumerate() {
            cu_mask.clear();
            for shape in &spec.shapes {
                match shape {
                    CuShape::Poly(poly) => {
                        rasterize_poly(poly, sx0, sy0, sx, sy, &mut cu_mask, true);
                    }
                    CuShape::Disc { c, r } => {
                        let r2 = r * r;
                        if let (Some((i0, i1)), Some((j0, j1))) = (
                            sub_range(sx0, sx, snx, c[0] - r, c[0] + r),
                            sub_range(sy0, sy, sny, c[1] - r, c[1] + r),
                        ) {
                            for j in j0..=j1 {
                                let dyc = sy0 + j as f64 * sy - c[1];
                                let dy2 = dyc * dyc;
                                for i in i0..=i1 {
                                    let dxc = sx0 + i as f64 * sx - c[0];
                                    if dxc * dxc + dy2 <= r2 {
                                        cu_mask.set(i, j);
                                    }
                                }
                            }
                        }
                    }
                    CuShape::Capsule { a, b, r } => {
                        let x_lo = a[0].min(b[0]) - r;
                        let x_hi = a[0].max(b[0]) + r;
                        let y_lo = a[1].min(b[1]) - r;
                        let y_hi = a[1].max(b[1]) + r;
                        if let (Some((i0, i1)), Some((j0, j1))) = (
                            sub_range(sx0, sx, snx, x_lo, x_hi),
                            sub_range(sy0, sy, sny, y_lo, y_hi),
                        ) {
                            for j in j0..=j1 {
                                let y = sy0 + j as f64 * sy;
                                for i in i0..=i1 {
                                    let x = sx0 + i as f64 * sx;
                                    if point_to_segment_dist([x, y], *a, *b) <= *r {
                                        cu_mask.set(i, j);
                                    }
                                }
                            }
                        }
                    }
                    CuShape::Pad(pad) => {
                        let bb = pad.bbox;
                        if let (Some((i0, i1)), Some((j0, j1))) = (
                            sub_range(sx0, sx, snx, bb[0], bb[2]),
                            sub_range(sy0, sy, sny, bb[1], bb[3]),
                        ) {
                            for j in j0..=j1 {
                                let y = sy0 + j as f64 * sy;
                                for i in i0..=i1 {
                                    let x = sx0 + i as f64 * sx;
                                    if pad.signed_dist(x, y) <= 0.0 {
                                        cu_mask.set(i, j);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let base = l * n2d;
            let mut cu_area_mm2 = 0.0;
            for j in 0..ny {
                for i in 0..nx {
                    let ij = j * nx + i;
                    if active_2d[ij] == NONE_U32 {
                        continue;
                    }
                    let mut board_cnt = 0u32;
                    let mut cu_cnt = 0u32;
                    let sj0 = j * SUB_SAMPLES;
                    let si0 = i * SUB_SAMPLES;
                    for sj in sj0..sj0 + SUB_SAMPLES {
                        for si in si0..si0 + SUB_SAMPLES {
                            if board_mask.get(si, sj) {
                                board_cnt += 1;
                                if cu_mask.get(si, sj) {
                                    cu_cnt += 1;
                                }
                            }
                        }
                    }
                    if board_cnt > 0 && cu_cnt > 0 {
                        let f = cu_cnt as f32 / board_cnt as f32;
                        cu_frac[base + ij] = f;
                        cu_area_mm2 += f64::from(area_frac[ij]) * f64::from(f) * cell_area_mm2;
                    }
                }
            }
            layer_cu_coverage[l] = if board_area_mm2 > 0.0 {
                cu_area_mm2 / board_area_mm2
            } else {
                0.0
            };
        }
        drop((board_mask, cu_mask));

        let mut grid_vias = Vec::new();
        for v in vias {
            let ci = ((v.center[0] - x0) / dx).floor() as isize;
            let cj = ((v.center[1] - y0) / dy).floor() as isize;
            if ci < 0 || cj < 0 || ci >= nx as isize || cj >= ny as isize {
                continue;
            }
            let ij = cj as usize * nx + ci as usize;
            if active_2d[ij] == NONE_U32 {
                continue;
            }
            for (k, w) in v.layers.windows(2).enumerate() {
                if w[0] + 1 == w[1] && w[1] < n_layers {
                    grid_vias.push(GridViaSegment {
                        cell_2d: ij,
                        layer_lo: w[0],
                        drill_mm: v.drill_mm,
                        length_mm: v.lengths_mm[k],
                    });
                }
            }
        }

        let cu_thickness_mm = layers.iter().map(|l| l.cu_thickness_mm).collect();
        let diel_owned_mm = layers.iter().map(|l| l.diel_owned_mm).collect();
        let gap_below_diel_mm = layers
            .iter()
            .take(n_layers.saturating_sub(1))
            .map(|l| l.gap_below_diel_mm.unwrap_or(0.0))
            .collect();

        Ok(Self {
            x0,
            y0,
            dx,
            dy,
            nx,
            ny,
            n_layers,
            cu_thickness_mm,
            diel_owned_mm,
            gap_below_diel_mm,
            area_frac,
            active_2d,
            n_active_2d,
            board_area_mm2,
            cu_frac,
            layer_cu_coverage,
            vias: grid_vias,
        })
    }

    #[inline]
    pub(crate) fn n2d(&self) -> usize {
        self.nx * self.ny
    }

    #[inline]
    pub(crate) fn total_nodes(&self) -> usize {
        self.n_layers * self.nx * self.ny
    }

    #[inline]
    pub(crate) fn active_nodes(&self) -> usize {
        self.n_layers * self.n_active_2d
    }

    #[inline]
    pub(crate) fn cell_center(&self, i: usize, j: usize) -> [f64; 2] {
        [
            self.x0 + (i as f64 + 0.5) * self.dx,
            self.y0 + (j as f64 + 0.5) * self.dy,
        ]
    }

    #[inline]
    pub(crate) fn is_active_2d(&self, ij: usize) -> bool {
        self.active_2d[ij] != NONE_U32
    }

    /// Finds the active 2D cell containing `xy`, or the nearest active cell if `xy` is on an edge.
    fn nearest_active_2d(&self, xy: [f64; 2]) -> Option<usize> {
        let ci = ((xy[0] - self.x0) / self.dx)
            .floor()
            .clamp(0.0, (self.nx - 1) as f64) as usize;
        let cj = ((xy[1] - self.y0) / self.dy)
            .floor()
            .clamp(0.0, (self.ny - 1) as f64) as usize;
        let ij = cj * self.nx + ci;
        if self.is_active_2d(ij) {
            return Some(ij);
        }
        let max_r = self.nx.max(self.ny).min(8) as isize;
        let mut best: Option<(usize, f64)> = None;
        for r in 1..=max_r {
            for dj in -r..=r {
                for di in -r..=r {
                    if di.abs().max(dj.abs()) != r {
                        continue;
                    }
                    let ni = ci as isize + di;
                    let nj = cj as isize + dj;
                    if ni < 0 || nj < 0 || ni >= self.nx as isize || nj >= self.ny as isize {
                        continue;
                    }
                    let cand = nj as usize * self.nx + ni as usize;
                    if self.is_active_2d(cand) {
                        let c = self.cell_center(ni as usize, nj as usize);
                        let d2 = (c[0] - xy[0]).powi(2) + (c[1] - xy[1]).powi(2);
                        if best.is_none_or(|(_, b)| d2 < b) {
                            best = Some((cand, d2));
                        }
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        best.map(|(ij, _)| ij)
    }

    /// Deposits `power_w` `[W]` at board point `xy` on copper `layer`, conserving total wattage.
    pub(crate) fn deposit_point(
        &self,
        layer: usize,
        xy: [f64; 2],
        power_w: f64,
        heat_w: &mut [f64],
    ) {
        if power_w == 0.0 || layer >= self.n_layers {
            return;
        }
        if let Some(ij) = self.nearest_active_2d(xy) {
            heat_w[layer * self.n2d() + ij] += power_w;
        }
    }

    /// Projects a component package rectangle (local `[min_x, min_y, max_x, max_y]`) onto active
    /// cells of `layer`. Returns `(normalized (node_3d, weight) pairs, package_area_mm2)`.
    pub(crate) fn project_part_weights(
        &self,
        layer: usize,
        center: [f64; 2],
        rot_deg: f64,
        is_bottom: bool,
        local_box: [f64; 4],
    ) -> Option<(Vec<(usize, f64)>, f64)> {
        let [lx0, ly0, lx1, ly1] = local_box;
        let pkg_area = (lx1 - lx0).max(0.0) * (ly1 - ly0).max(0.0);
        let (ps, pc) = rot_deg.to_radians().sin_cos();
        let corners = [[lx0, ly0], [lx1, ly0], [lx1, ly1], [lx0, ly1]];
        let mut wx_min = f64::INFINITY;
        let mut wy_min = f64::INFINITY;
        let mut wx_max = f64::NEG_INFINITY;
        let mut wy_max = f64::NEG_INFINITY;
        for [lx, ly] in corners {
            let mx = if is_bottom { -lx } else { lx };
            let wx = center[0] + mx * pc - ly * ps;
            let wy = center[1] + mx * ps + ly * pc;
            wx_min = wx_min.min(wx);
            wx_max = wx_max.max(wx);
            wy_min = wy_min.min(wy);
            wy_max = wy_max.max(wy);
        }
        let i0 = ((wx_min - self.x0) / self.dx).floor().max(0.0) as isize;
        let i1 = ((wx_max - self.x0) / self.dx)
            .ceil()
            .min(self.nx as f64 - 1.0) as isize;
        let j0 = ((wy_min - self.y0) / self.dy).floor().max(0.0) as isize;
        let j1 = ((wy_max - self.y0) / self.dy)
            .ceil()
            .min(self.ny as f64 - 1.0) as isize;

        let base = layer * self.n2d();
        let mut weights: Vec<(usize, f64)> = Vec::new();
        let mut sum_w = 0.0;
        let sx = self.dx / SUB_SAMPLES as f64;
        let sy = self.dy / SUB_SAMPLES as f64;
        if i0 <= i1 && j0 <= j1 {
            for j in j0 as usize..=j1 as usize {
                for i in i0 as usize..=i1 as usize {
                    let ij = j * self.nx + i;
                    if !self.is_active_2d(ij) {
                        continue;
                    }
                    let mut hits = 0u32;
                    for sj in 0..SUB_SAMPLES {
                        let py = self.y0 + j as f64 * self.dy + (sj as f64 + 0.5) * sy;
                        let dy = py - center[1];
                        for si in 0..SUB_SAMPLES {
                            let px = self.x0 + i as f64 * self.dx + (si as f64 + 0.5) * sx;
                            let dx = px - center[0];
                            let rx = dx * pc + dy * ps;
                            let ry = -dx * ps + dy * pc;
                            let lx = if is_bottom { -rx } else { rx };
                            let ly = ry;
                            if lx >= lx0 && lx <= lx1 && ly >= ly0 && ly <= ly1 {
                                hits += 1;
                            }
                        }
                    }
                    if hits > 0 {
                        let w = f64::from(hits) * f64::from(self.area_frac[ij]);
                        weights.push((base + ij, w));
                        sum_w += w;
                    }
                }
            }
        }
        if sum_w > 0.0 {
            for (_, w) in &mut weights {
                *w /= sum_w;
            }
            return Some((weights, pkg_area));
        }
        // Package smaller than one grid cell: snap to containing active cell if inside board bounds
        let ci = ((center[0] - self.x0) / self.dx).floor() as isize;
        let cj = ((center[1] - self.y0) / self.dy).floor() as isize;
        if ci >= 0 && cj >= 0 && ci < self.nx as isize && cj < self.ny as isize {
            let ij = cj as usize * self.nx + ci as usize;
            if self.is_active_2d(ij) {
                return Some((vec![(base + ij, 1.0)], pkg_area));
            }
        }
        None
    }

    /// Projects a `Rect` or `Disc` heat patch onto `layers`, normalized so weights sum to 1.
    pub(crate) fn project_region_weights(
        &self,
        layers: &[usize],
        shape: &FixedShape,
    ) -> Option<Vec<(usize, f64)>> {
        if layers.is_empty() {
            return None;
        }
        let (wx_min, wy_min, wx_max, wy_max, fallback_pt) = match *shape {
            FixedShape::Rect { x0, y0, x1, y1 } => {
                (x0, y0, x1, y1, [0.5 * (x0 + x1), 0.5 * (y0 + y1)])
            }
            FixedShape::Disc { center, radius } => (
                center[0] - radius,
                center[1] - radius,
                center[0] + radius,
                center[1] + radius,
                center,
            ),
            FixedShape::Edge(_) => return None,
        };
        let i0 = ((wx_min - self.x0) / self.dx).floor().max(0.0) as isize;
        let i1 = ((wx_max - self.x0) / self.dx)
            .ceil()
            .min(self.nx as f64 - 1.0) as isize;
        let j0 = ((wy_min - self.y0) / self.dy).floor().max(0.0) as isize;
        let j1 = ((wy_max - self.y0) / self.dy)
            .ceil()
            .min(self.ny as f64 - 1.0) as isize;

        let mut cells_2d: Vec<(usize, f64)> = Vec::new();
        let mut sum_w = 0.0;
        let sx = self.dx / SUB_SAMPLES as f64;
        let sy = self.dy / SUB_SAMPLES as f64;
        if i0 <= i1 && j0 <= j1 {
            for j in j0 as usize..=j1 as usize {
                for i in i0 as usize..=i1 as usize {
                    let ij = j * self.nx + i;
                    if !self.is_active_2d(ij) {
                        continue;
                    }
                    let mut hits = 0u32;
                    for sj in 0..SUB_SAMPLES {
                        let py = self.y0 + j as f64 * self.dy + (sj as f64 + 0.5) * sy;
                        for si in 0..SUB_SAMPLES {
                            let px = self.x0 + i as f64 * self.dx + (si as f64 + 0.5) * sx;
                            let inside = match *shape {
                                FixedShape::Rect { x0, y0, x1, y1 } => {
                                    px >= x0 && px <= x1 && py >= y0 && py <= y1
                                }
                                FixedShape::Disc { center, radius } => {
                                    (px - center[0]).powi(2) + (py - center[1]).powi(2)
                                        <= radius * radius
                                }
                                FixedShape::Edge(_) => false,
                            };
                            if inside {
                                hits += 1;
                            }
                        }
                    }
                    if hits > 0 {
                        let w = f64::from(hits) * f64::from(self.area_frac[ij]);
                        cells_2d.push((ij, w));
                        sum_w += w;
                    }
                }
            }
        }
        if sum_w == 0.0 {
            let ci = ((fallback_pt[0] - self.x0) / self.dx).floor() as isize;
            let cj = ((fallback_pt[1] - self.y0) / self.dy).floor() as isize;
            if ci >= 0 && cj >= 0 && ci < self.nx as isize && cj < self.ny as isize {
                let ij = cj as usize * self.nx + ci as usize;
                if self.is_active_2d(ij) {
                    cells_2d.push((ij, 1.0));
                    sum_w = 1.0;
                }
            }
        }
        if sum_w == 0.0 {
            return None;
        }
        let inv = 1.0 / (sum_w * layers.len() as f64);
        let n2d = self.n2d();
        let mut out = Vec::with_capacity(cells_2d.len() * layers.len());
        for &l in layers {
            for &(ij, w) in &cells_2d {
                out.push((l * n2d + ij, w * inv));
            }
        }
        Some(out)
    }

    /// Bilinearly interpolates `temp_c` at board point `xy` on copper `layer`.
    pub(crate) fn sample_temp(&self, temp_c: &[f64], layer: usize, xy: [f64; 2]) -> f64 {
        let layer = layer.min(self.n_layers - 1);
        let base = layer * self.n2d();
        let fx = (xy[0] - self.x0) / self.dx - 0.5;
        let fy = (xy[1] - self.y0) / self.dy - 0.5;
        let i0 = fx.floor().clamp(0.0, (self.nx - 1) as f64) as usize;
        let j0 = fy.floor().clamp(0.0, (self.ny - 1) as f64) as usize;
        let i1 = (i0 + 1).min(self.nx - 1);
        let j1 = (j0 + 1).min(self.ny - 1);
        let tx = (fx - i0 as f64).clamp(0.0, 1.0);
        let ty = (fy - j0 as f64).clamp(0.0, 1.0);
        let corners = [
            (j0 * self.nx + i0, (1.0 - tx) * (1.0 - ty)),
            (j0 * self.nx + i1, tx * (1.0 - ty)),
            (j1 * self.nx + i0, (1.0 - tx) * ty),
            (j1 * self.nx + i1, tx * ty),
        ];
        let mut num = 0.0;
        let mut den = 0.0;
        for (ij, w) in corners {
            if self.is_active_2d(ij) && w > 0.0 {
                let t = temp_c[base + ij];
                if t.is_finite() {
                    num += w * t;
                    den += w;
                }
            }
        }
        if den > 0.0 {
            num / den
        } else if let Some(ij) = self.nearest_active_2d(xy) {
            temp_c[base + ij]
        } else {
            f64::NAN
        }
    }

    /// Assembles in-plane, through-plane, thermal-via, and Dirichlet boundary conductances `[W/K]`.
    pub(crate) fn build_conductances(
        &self,
        mat: &ThermalMaterials,
        fixed: &[FixedSpec],
    ) -> Result<ThermalConductances, String> {
        let n2d = self.n2d();
        let total = self.total_nodes();
        let mut k_sheet = vec![0.0; total];
        for l in 0..self.n_layers {
            let t_cu_m = self.cu_thickness_mm[l] * 1e-3;
            let t_diel_m = self.diel_owned_mm[l] * 1e-3;
            let k_diel_sheet = mat.diel_k_xy_w_mk * t_diel_m;
            let k_cu_sheet = mat.copper_k_w_mk * t_cu_m;
            let base = l * n2d;
            for ij in 0..n2d {
                if self.is_active_2d(ij) {
                    k_sheet[base + ij] =
                        f64::from(self.cu_frac[base + ij]) * k_cu_sheet + k_diel_sheet;
                }
            }
        }

        let mut gx = vec![0.0; total];
        let mut gy = vec![0.0; total];
        let ratio_x = self.dy / self.dx;
        let ratio_y = self.dx / self.dy;
        for l in 0..self.n_layers {
            let base = l * n2d;
            for j in 0..self.ny {
                for i in 0..self.nx {
                    let ij = j * self.nx + i;
                    if !self.is_active_2d(ij) {
                        continue;
                    }
                    let u = base + ij;
                    let ku = k_sheet[u];
                    let fa = f64::from(self.area_frac[ij]);
                    if i + 1 < self.nx && self.is_active_2d(ij + 1) {
                        let kv = k_sheet[u + 1];
                        let fb = f64::from(self.area_frac[ij + 1]);
                        if ku + kv > 0.0 {
                            gx[u] = ratio_x * fa.min(fb) * (2.0 * ku * kv / (ku + kv));
                        }
                    }
                    if j + 1 < self.ny && self.is_active_2d(ij + self.nx) {
                        let kv = k_sheet[u + self.nx];
                        let fb = f64::from(self.area_frac[ij + self.nx]);
                        if ku + kv > 0.0 {
                            gy[u] = ratio_y * fa.min(fb) * (2.0 * ku * kv / (ku + kv));
                        }
                    }
                }
            }
        }

        let gz_len = self.n_layers.saturating_sub(1) * n2d;
        let mut gz = vec![0.0; gz_len];
        let mut hole_area_m2 = vec![0.0; gz_len];
        let mut via_g = vec![0.0; gz_len];
        for v in &self.vias {
            let idx = v.layer_lo * n2d + v.cell_2d;
            hole_area_m2[idx] += 0.25 * PI * v.drill_mm * v.drill_mm * 1e-6;
            if let Some(plating) = mat.via_plating_mm {
                let t = plating.min(0.5 * v.drill_mm);
                let area_mm2 = PI * t * (v.drill_mm - t);
                if v.length_mm > 0.0 && area_mm2 > 0.0 {
                    via_g[idx] += 1e-3 * mat.copper_k_w_mk * area_mm2 / v.length_mm;
                }
            }
        }
        let cell_area_m2 = self.dx * self.dy * 1e-6;
        for l in 0..self.n_layers.saturating_sub(1) {
            let d_diel_m = self.gap_below_diel_mm[l] * 1e-3;
            let t_cu_half_m = 0.5 * (self.cu_thickness_mm[l] + self.cu_thickness_mm[l + 1]) * 1e-3;
            let r_z_area = d_diel_m / mat.diel_k_z_w_mk + t_cu_half_m / mat.copper_k_w_mk;
            let base = l * n2d;
            for ij in 0..n2d {
                if !self.is_active_2d(ij) {
                    continue;
                }
                let idx = base + ij;
                let a_diel =
                    (f64::from(self.area_frac[ij]) * cell_area_m2 - hole_area_m2[idx]).max(0.0);
                gz[idx] = if r_z_area > 0.0 {
                    a_diel / r_z_area
                } else {
                    0.0
                } + via_g[idx];
            }
        }

        let mut dirichlet = vec![None; total];
        let mut edge_links = Vec::new();
        for spec in fixed {
            match spec.shape {
                FixedShape::Rect { x0, y0, x1, y1 } => {
                    let mut hit = false;
                    for &l in &spec.layers {
                        let base = l * n2d;
                        for j in 0..self.ny {
                            for i in 0..self.nx {
                                let ij = j * self.nx + i;
                                if !self.is_active_2d(ij) {
                                    continue;
                                }
                                let c = self.cell_center(i, j);
                                if c[0] >= x0 && c[0] <= x1 && c[1] >= y0 && c[1] <= y1 {
                                    dirichlet[base + ij] = Some(spec.temp_c);
                                    hit = true;
                                }
                            }
                        }
                    }
                    if !hit {
                        return Err(
                            "fixed-temperature rect covers no active board cells at this pitch"
                                .into(),
                        );
                    }
                }
                FixedShape::Disc { center, radius } => {
                    let r2 = radius * radius;
                    let mut hit = false;
                    for &l in &spec.layers {
                        let base = l * n2d;
                        let mut layer_hit = false;
                        for j in 0..self.ny {
                            for i in 0..self.nx {
                                let ij = j * self.nx + i;
                                if !self.is_active_2d(ij) {
                                    continue;
                                }
                                let c = self.cell_center(i, j);
                                if (c[0] - center[0]).powi(2) + (c[1] - center[1]).powi(2) <= r2 {
                                    dirichlet[base + ij] = Some(spec.temp_c);
                                    layer_hit = true;
                                }
                            }
                        }
                        if !layer_hit {
                            if let Some(ij) = self.nearest_active_2d(center) {
                                let c = self.cell_center(ij % self.nx, ij / self.nx);
                                if (c[0] - center[0]).hypot(c[1] - center[1])
                                    <= radius + 0.5 * self.dx.hypot(self.dy)
                                {
                                    dirichlet[base + ij] = Some(spec.temp_c);
                                    layer_hit = true;
                                }
                            }
                        }
                        hit |= layer_hit;
                    }
                    if !hit {
                        return Err(
                            "fixed-temperature disc covers no active board cells at this pitch"
                                .into(),
                        );
                    }
                }
                FixedShape::Edge(edge) => {
                    let mut hit = false;
                    for &l in &spec.layers {
                        let base = l * n2d;
                        match edge {
                            GridEdge::Left => {
                                for j in 0..self.ny {
                                    let ij = j * self.nx;
                                    if self.is_active_2d(ij) {
                                        let u = base + ij;
                                        let g = 2.0
                                            * ratio_x
                                            * f64::from(self.area_frac[ij])
                                            * k_sheet[u];
                                        edge_links.push((u, g, spec.temp_c));
                                        hit = true;
                                    }
                                }
                            }
                            GridEdge::Right => {
                                for j in 0..self.ny {
                                    let ij = j * self.nx + (self.nx - 1);
                                    if self.is_active_2d(ij) {
                                        let u = base + ij;
                                        let g = 2.0
                                            * ratio_x
                                            * f64::from(self.area_frac[ij])
                                            * k_sheet[u];
                                        edge_links.push((u, g, spec.temp_c));
                                        hit = true;
                                    }
                                }
                            }
                            GridEdge::Bottom => {
                                for i in 0..self.nx {
                                    let ij = i;
                                    if self.is_active_2d(ij) {
                                        let u = base + ij;
                                        let g = 2.0
                                            * ratio_y
                                            * f64::from(self.area_frac[ij])
                                            * k_sheet[u];
                                        edge_links.push((u, g, spec.temp_c));
                                        hit = true;
                                    }
                                }
                            }
                            GridEdge::Top => {
                                for i in 0..self.nx {
                                    let ij = (self.ny - 1) * self.nx + i;
                                    if self.is_active_2d(ij) {
                                        let u = base + ij;
                                        let g = 2.0
                                            * ratio_y
                                            * f64::from(self.area_frac[ij])
                                            * k_sheet[u];
                                        edge_links.push((u, g, spec.temp_c));
                                        hit = true;
                                    }
                                }
                            }
                        }
                    }
                    if !hit {
                        return Err("fixed-temperature edge touches no active board cells".into());
                    }
                }
            }
        }

        Ok(ThermalConductances {
            gx,
            gy,
            gz,
            dirichlet,
            edge_links,
        })
    }

    /// Calls `f(u, v, g)` for every internal thermal link between active nodes `u` and `v`.
    fn for_internal_links(&self, cond: &ThermalConductances, mut f: impl FnMut(usize, usize, f64)) {
        let n2d = self.n2d();
        for l in 0..self.n_layers {
            let base = l * n2d;
            for j in 0..self.ny {
                for i in 0..self.nx {
                    let ij = j * self.nx + i;
                    let u = base + ij;
                    if cond.gx[u] > 0.0 {
                        f(u, u + 1, cond.gx[u]);
                    }
                    if cond.gy[u] > 0.0 {
                        f(u, u + self.nx, cond.gy[u]);
                    }
                }
            }
        }
        for l in 0..self.n_layers.saturating_sub(1) {
            let base = l * n2d;
            for ij in 0..n2d {
                let g = cond.gz[base + ij];
                if g > 0.0 {
                    f(base + ij, base + n2d + ij, g);
                }
            }
        }
    }

    /// Solves steady-state conduction + convection + nonlinear Stefan-Boltzmann radiation.
    pub(crate) fn solve_steady(
        &self,
        cond: &ThermalConductances,
        bc: &ThermalSurfaceBc,
        heat_w: &[f64],
        init_temp_c: Option<&[f64]>,
    ) -> Result<ThermalSolveOut, String> {
        let total = self.total_nodes();
        let n2d = self.n2d();
        let cell_area_m2 = self.dx * self.dy * 1e-6;
        let t_amb = bc.ambient_c;
        let t_amb_k = t_amb + KELVIN_OFFSET;
        let t_amb_k4 = t_amb_k.powi(4);

        // Per-node convection conductance and radiation coefficient (top on l=0, bot on l=n_layers-1)
        let mut g_conv = vec![0.0; total];
        let mut c_rad = vec![0.0; total];
        let bot_layer = self.n_layers - 1;
        for ij in 0..n2d {
            if !self.is_active_2d(ij) {
                continue;
            }
            let a = f64::from(self.area_frac[ij]) * cell_area_m2;
            g_conv[ij] += bc.h_top_w_m2k * a;
            c_rad[ij] += bc.eps_top * STEFAN_BOLTZMANN_W_M2K4 * a;
            g_conv[bot_layer * n2d + ij] += bc.h_bottom_w_m2k * a;
            c_rad[bot_layer * n2d + ij] += bc.eps_bottom * STEFAN_BOLTZMANN_W_M2K4 * a;
        }

        // Number free unknowns
        let mut free_of = vec![NONE_U32; total];
        let mut node_of: Vec<usize> = Vec::with_capacity(self.active_nodes());
        for l in 0..self.n_layers {
            let base = l * n2d;
            for ij in 0..n2d {
                let u = base + ij;
                if self.is_active_2d(ij) && cond.dirichlet[u].is_none() {
                    free_of[u] = node_of.len() as u32;
                    node_of.push(u);
                }
            }
        }
        let n_free = node_of.len();

        // Check that every connected component of free nodes has a thermal sink
        if n_free > 0 {
            let mut parent: Vec<usize> = (0..n_free).collect();
            let find = |p: &mut [usize], mut x: usize| {
                while p[x] != x {
                    p[x] = p[p[x]];
                    x = p[x];
                }
                x
            };
            let mut has_sink = vec![false; n_free];
            for (fi, &u) in node_of.iter().enumerate() {
                if g_conv[u] > 0.0 || c_rad[u] > 0.0 {
                    has_sink[fi] = true;
                }
            }
            for &(u, g, _) in &cond.edge_links {
                let fu = free_of[u];
                if fu != NONE_U32 && g > 0.0 {
                    has_sink[fu as usize] = true;
                }
            }
            self.for_internal_links(cond, |u, v, _| {
                let (fu, fv) = (free_of[u], free_of[v]);
                match (fu != NONE_U32, fv != NONE_U32) {
                    (true, true) => {
                        let (ra, rb) = (
                            find(&mut parent, fu as usize),
                            find(&mut parent, fv as usize),
                        );
                        parent[ra.max(rb)] = ra.min(rb);
                    }
                    (true, false) => has_sink[fu as usize] = true,
                    (false, true) => has_sink[fv as usize] = true,
                    (false, false) => {}
                }
            });
            let mut comp_sink = vec![false; n_free];
            for (fi, &sink) in has_sink.iter().enumerate() {
                if sink {
                    comp_sink[find(&mut parent, fi)] = true;
                }
            }
            for fi in 0..n_free {
                if !comp_sink[find(&mut parent, fi)] {
                    return Err(
                        "disconnected board region has no convection, radiation, or fixed-temperature sink"
                            .into(),
                    );
                }
            }
        }

        // Initialize temperature vector
        let mut temp_c = vec![f64::NAN; total];
        for l in 0..self.n_layers {
            let base = l * n2d;
            for ij in 0..n2d {
                let u = base + ij;
                if self.is_active_2d(ij) {
                    temp_c[u] = cond.dirichlet[u].unwrap_or_else(|| {
                        init_temp_c
                            .and_then(|v| v.get(u).copied())
                            .filter(|t| t.is_finite())
                            .unwrap_or(t_amb)
                    });
                }
            }
        }

        // Build constant CSR off-diagonal sparsity structure for free unknowns
        let mut m = Matrix {
            start: vec![0u32; n_free + 1],
            col: Vec::new(),
            val: Vec::new(),
            diag: vec![0.0; n_free],
        };
        let mut base_diag = vec![0.0; n_free];
        self.for_internal_links(cond, |u, v, g| {
            let (fu, fv) = (free_of[u], free_of[v]);
            if fu != NONE_U32 {
                base_diag[fu as usize] += g;
                if fv != NONE_U32 {
                    m.start[fu as usize + 1] += 1;
                }
            }
            if fv != NONE_U32 {
                base_diag[fv as usize] += g;
                if fu != NONE_U32 {
                    m.start[fv as usize + 1] += 1;
                }
            }
        });
        for (fi, &u) in node_of.iter().enumerate() {
            base_diag[fi] += g_conv[u];
        }
        for &(u, g, _) in &cond.edge_links {
            let fu = free_of[u];
            if fu != NONE_U32 {
                base_diag[fu as usize] += g;
            }
        }
        for i in 0..n_free {
            m.start[i + 1] += m.start[i];
        }
        m.col = vec![0u32; m.start[n_free] as usize];
        m.val = vec![0.0; m.start[n_free] as usize];
        let mut next = m.start.clone();
        self.for_internal_links(cond, |u, v, g| {
            let (fu, fv) = (free_of[u], free_of[v]);
            if fu != NONE_U32 && fv != NONE_U32 {
                let (a, b) = (fu as usize, fv as usize);
                let ea = next[a] as usize;
                m.col[ea] = b as u32;
                m.val[ea] = -g;
                next[a] += 1;
                let eb = next[b] as usize;
                m.col[eb] = a as u32;
                m.val[eb] = -g;
                next[b] += 1;
            }
        });
        drop(next);

        let has_radiation = bc.eps_top > 0.0 || bc.eps_bottom > 0.0;
        let mut newton_iterations = 0usize;
        let mut linear_iterations = 0usize;

        if n_free > 0 {
            let mut rhs = vec![0.0; n_free];
            let mut dt = vec![0.0; n_free];
            let mut q_scale = heat_w.iter().map(|q| q.abs()).fold(0.0f64, f64::max);
            for &(u, g, tf) in &cond.edge_links {
                if free_of[u] != NONE_U32 {
                    q_scale = q_scale.max((g * (tf - t_amb)).abs());
                }
            }
            self.for_internal_links(cond, |u, v, g| {
                if let (None, Some(tv)) = (cond.dirichlet[u], cond.dirichlet[v]) {
                    q_scale = q_scale.max((g * (tv - t_amb)).abs());
                } else if let (Some(tu), None) = (cond.dirichlet[u], cond.dirichlet[v]) {
                    q_scale = q_scale.max((g * (tu - t_amb)).abs());
                }
            });
            let res_scale = q_scale.max(1.0e-12);

            let max_newton = if has_radiation { NEWTON_MAX_ITER } else { 1 };
            let mut converged = false;
            for iter in 1..=max_newton {
                // Assemble negative residual `-F(T)` and tangent diagonal `J_ii(T)`
                for (fi, &u) in node_of.iter().enumerate() {
                    let t = temp_c[u];
                    let mut res = g_conv[u] * (t - t_amb) - heat_w[u];
                    let mut diag = base_diag[fi];
                    if c_rad[u] > 0.0 {
                        let tk = t + KELVIN_OFFSET;
                        res += c_rad[u] * (tk.powi(4) - t_amb_k4);
                        diag += 4.0 * c_rad[u] * tk.powi(3);
                    }
                    rhs[fi] = -res;
                    m.diag[fi] = diag;
                }
                for &(u, g, tf) in &cond.edge_links {
                    let fu = free_of[u];
                    if fu != NONE_U32 {
                        rhs[fu as usize] -= g * (temp_c[u] - tf);
                    }
                }
                self.for_internal_links(cond, |u, v, g| {
                    let flux = g * (temp_c[u] - temp_c[v]);
                    let (fu, fv) = (free_of[u], free_of[v]);
                    if fu != NONE_U32 {
                        rhs[fu as usize] -= flux;
                    }
                    if fv != NONE_U32 {
                        rhs[fv as usize] += flux;
                    }
                });

                let max_res = rhs.iter().map(|r| r.abs()).fold(0.0f64, f64::max);
                if iter > 1 && max_res <= NEWTON_REL_RES_TOL * res_scale {
                    converged = true;
                    break;
                }

                dt.fill(0.0);
                let lin_it = m.solve(&rhs, &mut dt).map_err(|e| match e {
                    SolveError::NotConverged(r) => {
                        format!(
                            "thermal linear solver did not converge (relative residual {r:.2e})"
                        )
                    }
                    other => format!("thermal linear solver failed ({other:?})"),
                })?;
                linear_iterations += lin_it;
                newton_iterations = iter;

                // Keep temperature safely above absolute zero during Newton steps
                let mut alpha = 1.0;
                for (fi, &u) in node_of.iter().enumerate() {
                    let step = dt[fi];
                    if !step.is_finite() {
                        return Err("thermal Newton step produced non-finite temperature".into());
                    }
                    if temp_c[u] + alpha * step < -250.0 {
                        let denom = -step;
                        if denom > 0.0 {
                            alpha = alpha.min(0.5 * (temp_c[u] + 250.0).max(0.0) / denom);
                        }
                    }
                }
                let mut max_dt = 0.0f64;
                for (fi, &u) in node_of.iter().enumerate() {
                    let delta = alpha * dt[fi];
                    temp_c[u] += delta;
                    max_dt = max_dt.max(delta.abs());
                }
                if !has_radiation || (max_dt <= NEWTON_TEMP_TOL_C && max_res <= 1e-6 * res_scale) {
                    converged = true;
                    break;
                }
            }
            if !converged {
                return Err(format!(
                    "thermal radiation Newton solver did not converge in {NEWTON_MAX_ITER} iterations"
                ));
            }
        }

        let energy = self.energy_balance(cond, bc, heat_w, &temp_c);
        Ok(ThermalSolveOut {
            temp_c,
            energy,
            newton_iterations,
            linear_iterations,
        })
    }

    fn energy_balance(
        &self,
        cond: &ThermalConductances,
        bc: &ThermalSurfaceBc,
        heat_w: &[f64],
        temp_c: &[f64],
    ) -> EnergyBreakdown {
        let n2d = self.n2d();
        let total = self.total_nodes();
        let cell_area_m2 = self.dx * self.dy * 1e-6;
        let t_amb = bc.ambient_c;
        let t_amb_k4 = (t_amb + KELVIN_OFFSET).powi(4);
        let bot_layer = self.n_layers - 1;

        let mut conv_top_w = 0.0;
        let mut conv_bottom_w = 0.0;
        let mut rad_top_w = 0.0;
        let mut rad_bottom_w = 0.0;
        let mut node_conv_rad = vec![0.0; total];

        for ij in 0..n2d {
            if !self.is_active_2d(ij) {
                continue;
            }
            let a = f64::from(self.area_frac[ij]) * cell_area_m2;
            let tt = temp_c[ij];
            let ct = bc.h_top_w_m2k * a * (tt - t_amb);
            let rt = bc.eps_top
                * STEFAN_BOLTZMANN_W_M2K4
                * a
                * ((tt + KELVIN_OFFSET).powi(4) - t_amb_k4);
            conv_top_w += ct;
            rad_top_w += rt;
            node_conv_rad[ij] += ct + rt;

            let tb = temp_c[bot_layer * n2d + ij];
            let cb = bc.h_bottom_w_m2k * a * (tb - t_amb);
            let rb = bc.eps_bottom
                * STEFAN_BOLTZMANN_W_M2K4
                * a
                * ((tb + KELVIN_OFFSET).powi(4) - t_amb_k4);
            conv_bottom_w += cb;
            rad_bottom_w += rb;
            node_conv_rad[bot_layer * n2d + ij] += cb + rb;
        }

        // Edge Dirichlet heat leaving board into fixed edges
        let mut boundary_out_w = 0.0;
        for &(u, g, tf) in &cond.edge_links {
            if cond.dirichlet[u].is_none() {
                boundary_out_w += g * (temp_c[u] - tf);
            }
        }
        // Hard-Dirichlet node heat leaving board into fixed temperature regions
        let mut dir_inflow = vec![0.0; total];
        self.for_internal_links(cond, |u, v, g| {
            if cond.dirichlet[u].is_some() && cond.dirichlet[v].is_none() {
                dir_inflow[u] += g * (temp_c[v] - temp_c[u]);
            } else if cond.dirichlet[v].is_some() && cond.dirichlet[u].is_none() {
                dir_inflow[v] += g * (temp_c[u] - temp_c[v]);
            }
        });
        for u in 0..total {
            if cond.dirichlet[u].is_some() {
                boundary_out_w += heat_w[u] + dir_inflow[u] - node_conv_rad[u];
            }
        }

        let q_gen: f64 = heat_w.iter().sum();
        let q_out = conv_top_w + conv_bottom_w + rad_top_w + rad_bottom_w + boundary_out_w;
        let scale = q_gen.abs().max(
            conv_top_w.abs()
                + conv_bottom_w.abs()
                + rad_top_w.abs()
                + rad_bottom_w.abs()
                + boundary_out_w.abs(),
        );
        let balance_rel = if scale > 0.0 {
            (q_gen - q_out).abs() / scale
        } else {
            (q_gen - q_out).abs()
        };

        EnergyBreakdown {
            conv_top_w,
            conv_bottom_w,
            rad_top_w,
            rad_bottom_w,
            boundary_out_w,
            balance_rel,
        }
    }

    /// Block-averages one layer to at most `max_cells` cells (preserving total layer heat).
    pub(crate) fn block_map(
        &self,
        layer: usize,
        temp_c: &[f64],
        heat_w: &[f64],
        max_cells: usize,
    ) -> ThermalBlockMap {
        let mut b = 1usize;
        while self.nx.div_ceil(b) * self.ny.div_ceil(b) > max_cells {
            b += 1;
        }
        let (mx, my) = (self.nx.div_ceil(b), self.ny.div_ceil(b));
        let mut out = ThermalBlockMap {
            x0_mm: self.x0,
            y0_mm: self.y0,
            cell_x_mm: b as f64 * self.dx,
            cell_y_mm: b as f64 * self.dy,
            nx: mx,
            ny: my,
            temp_c: vec![None; mx * my],
            heat_w: vec![None; mx * my],
            copper_frac: vec![None; mx * my],
        };
        let mut weight = vec![0.0f64; mx * my];
        let base = layer * self.n2d();
        for j in 0..self.ny {
            for i in 0..self.nx {
                let ij = j * self.nx + i;
                if !self.is_active_2d(ij) {
                    continue;
                }
                let u = base + ij;
                let t = temp_c[u];
                if !t.is_finite() {
                    continue;
                }
                let c = (j / b) * mx + i / b;
                let w = f64::from(self.area_frac[ij]);
                weight[c] += w;
                *out.temp_c[c].get_or_insert(0.0) += w * t;
                *out.heat_w[c].get_or_insert(0.0) += heat_w[u] as f32;
                *out.copper_frac[c].get_or_insert(0.0) += (w * f64::from(self.cu_frac[u])) as f32;
            }
        }
        for (c, &w) in weight.iter().enumerate() {
            if w > 0.0 {
                if let Some(t) = &mut out.temp_c[c] {
                    *t /= w;
                }
                if let Some(cf) = &mut out.copper_frac[c] {
                    *cf /= w as f32;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact modified Bessel function `K_0(x) = integral_0^inf exp(-x cosh t) dt` via the
    /// exponentially convergent trapezoidal rule on an analytic even integrand.
    fn bessel_k0(x: f64) -> f64 {
        let dt = 0.025;
        let mut sum = 0.5 * (-x).exp();
        let mut k = 1usize;
        loop {
            let arg = x * (k as f64 * dt).cosh();
            if arg > 45.0 {
                break;
            }
            sum += (-arg).exp();
            k += 1;
        }
        sum * dt
    }

    fn rect_outline(w: f64, h: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
    }

    fn bare_2layer_specs(d_fr4_mm: f64) -> Vec<LayerSpec> {
        vec![
            LayerSpec {
                cu_thickness_mm: 0.035,
                diel_owned_mm: 0.5 * d_fr4_mm,
                gap_below_diel_mm: Some(d_fr4_mm),
                shapes: Vec::new(),
            },
            LayerSpec {
                cu_thickness_mm: 0.035,
                diel_owned_mm: 0.5 * d_fr4_mm,
                gap_below_diel_mm: None,
                shapes: Vec::new(),
            },
        ]
    }

    #[test]
    fn bessel_k0_matches_abramowitz_stegun_reference_values() {
        // Standard tabulated values (A&S Table 9.8)
        for (x, exact) in [
            (0.2, 1.752_703_855_5),
            (0.5, 0.924_419_071_2),
            (1.0, 0.421_024_438_2),
            (2.0, 0.113_893_872_7),
            (4.0, 0.011_159_676_1),
        ] {
            let got = bessel_k0(x);
            assert!((got - exact).abs() < 1e-9, "K0({x}): {got} vs {exact}");
        }
    }

    #[test]
    fn fin_1d_cosh_converges_at_second_order() {
        let (l_mm, w_mm, d_fr4) = (60.0, 10.0, 1.5);
        let k_xy = 10.0;
        let h_conv = 15.0;
        let t_amb = 25.0;
        let t_base = 85.0;
        let k_total: f64 = k_xy * (d_fr4 * 1e-3);
        let m = ((2.0 * h_conv) / k_total).sqrt(); // 1/m
        let mat = ThermalMaterials {
            copper_k_w_mk: 385.0,
            diel_k_xy_w_mk: k_xy,
            diel_k_z_w_mk: 10.0,
            via_plating_mm: None,
        };
        let bc = ThermalSurfaceBc {
            ambient_c: t_amb,
            h_top_w_m2k: h_conv,
            h_bottom_w_m2k: h_conv,
            eps_top: 0.0,
            eps_bottom: 0.0,
        };
        let fixed = [FixedSpec {
            shape: FixedShape::Edge(GridEdge::Left),
            layers: vec![0, 1],
            temp_c: t_base,
        }];
        let err = |pitch: f64| {
            let grid = ThermalGrid::build(
                &rect_outline(l_mm, w_mm),
                &[],
                &bare_2layer_specs(d_fr4),
                &[],
                pitch,
            )
            .unwrap();
            let cond = grid.build_conductances(&mat, &fixed).unwrap();
            let out = grid
                .solve_steady(&cond, &bc, &vec![0.0; grid.total_nodes()], None)
                .unwrap();
            assert!(
                out.energy.balance_rel <= 1e-10,
                "{}",
                out.energy.balance_rel
            );
            let mut max_rel = 0.0f64;
            let mid_j = grid.ny / 2;
            let l_m = l_mm * 1e-3;
            for i in 0..grid.nx {
                let x_m = grid.cell_center(i, mid_j)[0] * 1e-3;
                let exact = t_amb + (t_base - t_amb) * (m * (l_m - x_m)).cosh() / (m * l_m).cosh();
                let got = out.temp_c[mid_j * grid.nx + i];
                max_rel = max_rel.max((got - exact).abs() / (t_base - t_amb));
            }
            max_rel
        };
        let e: Vec<f64> = [2.0, 1.0, 0.5].into_iter().map(err).collect();
        assert!(e[2] <= 0.002, "fin errors: {e:?}");
        assert!(
            e[0] / e[1] >= 3.5 && e[1] / e[2] >= 3.5,
            "fin convergence: {e:?}"
        );
    }

    #[test]
    fn point_source_bessel_k0_matches_and_converges() {
        let (size_mm, d_fr4) = (120.0, 1.5);
        let k_xy = 3.0;
        let h_conv = 10.0;
        let k_total: f64 = k_xy * (d_fr4 * 1e-3);
        let ld_m = (k_total / (2.0 * h_conv)).sqrt(); // 15.0 mm
        let power_w = 0.5;
        let t_amb = 25.0;
        let mat = ThermalMaterials {
            copper_k_w_mk: 385.0,
            diel_k_xy_w_mk: k_xy,
            diel_k_z_w_mk: 0.3,
            via_plating_mm: None,
        };
        let bc = ThermalSurfaceBc {
            ambient_c: t_amb,
            h_top_w_m2k: h_conv,
            h_bottom_w_m2k: h_conv,
            eps_top: 0.0,
            eps_bottom: 0.0,
        };
        let center = [0.5 * size_mm, 0.5 * size_mm];
        let src = FixedShape::Disc {
            center,
            radius: 0.5,
        };
        let err = |pitch: f64| {
            let grid = ThermalGrid::build(
                &rect_outline(size_mm, size_mm),
                &[],
                &bare_2layer_specs(d_fr4),
                &[],
                pitch,
            )
            .unwrap();
            let cond = grid.build_conductances(&mat, &[]).unwrap();
            let mut heat = vec![0.0; grid.total_nodes()];
            for (u, w) in grid.project_region_weights(&[0], &src).unwrap() {
                heat[u] += power_w * w;
            }
            let out = grid.solve_steady(&cond, &bc, &heat, None).unwrap();
            assert!(
                out.energy.balance_rel <= 1e-10,
                "{}",
                out.energy.balance_rel
            );
            let mut max_rel = 0.0f64;
            for r_mm in [4.0, 6.0, 9.0, 12.0, 15.0, 20.0] {
                let p = [center[0] + r_mm, center[1]];
                let t_mean = 0.5
                    * (grid.sample_temp(&out.temp_c, 0, p) + grid.sample_temp(&out.temp_c, 1, p));
                let exact = power_w / (2.0 * PI * k_total) * bessel_k0((r_mm * 1e-3) / ld_m);
                max_rel = max_rel.max(((t_mean - t_amb) / exact - 1.0).abs());
            }
            max_rel
        };
        let e: Vec<f64> = [2.0, 1.0, 0.5].into_iter().map(err).collect();
        assert!(e[2] <= 0.03, "K0 errors: {e:?}");
        assert!(e[2] <= e[0] / 2.0, "K0 convergence: {e:?}");
    }

    #[test]
    fn memory_limit_holds_at_the_node_cap() {
        let bytes = MAX_THERMAL_NODES * THERMAL_BYTES_PER_NODE;
        assert!(bytes <= 500_000_000, "{bytes}");
        let err = ThermalGrid::build(
            &rect_outline(200.0, 200.0),
            &[],
            &bare_2layer_specs(1.5),
            &[],
            0.2,
        )
        .err()
        .unwrap();
        assert!(err.contains("limit"), "{err}");
    }
}
