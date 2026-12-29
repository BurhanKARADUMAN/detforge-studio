//! Finite-volume grid and linear solver behind [`super::dc`].
//!
//! Every copper layer is a thin sheet on a square grid. The conductance between two neighbouring
//! nodes is `sigma * t * (open fraction of the face between them)`; the open fraction comes from the
//! signed distance to the true copper outline, so track widths need not be multiples of the pitch.
//! Equipotential contacts (terminal pads, via barrels) are merged into one unknown, and the distance
//! from their true edge to the next node replaces the pitch there.

use crate::zone::WorldPad;
use df_schema::pcb::point_to_segment_dist;

/// Upper limit of grid nodes summed over all layers of one solve.
pub const MAX_GRID_NODES: usize = 1_800_000;
/// Peak working memory per grid node (`[byte]`): distance lattice and polygon scratch, contact
/// distance, union-find, conductances, matrix, preconditioner, and vectors, counted as if all were
/// alive at the same time.
pub const BYTES_PER_NODE: usize = 256;

const FAR: f32 = 1.0e6;
const NONE: u32 = u32::MAX;
/// Smallest contact-edge distance as a fraction of the pitch.
const MIN_THETA: f64 = 1.0e-3;
const CG_REL_TOL: f64 = 1.0e-11;
const CG_MAX_ITER: usize = 20_000;
/// Piecewise constant interpolation is too stiff; this factor on the coarse correction offsets it.
const OVERCORRECTION: f64 = 1.5;
const COARSEST_ROWS: usize = 16;
const COARSEST_SWEEPS: usize = 30;

#[derive(Debug, Clone)]
pub(crate) enum Shape {
    Capsule {
        a: [f64; 2],
        b: [f64; 2],
        r: f64,
    },
    Disc {
        c: [f64; 2],
        r: f64,
    },
    Pad(Box<WorldPad>),
    Poly(Vec<[f64; 2]>),
    /// Everything outside a circle (outer electrode of an annulus).
    #[cfg(test)]
    OutsideDisc {
        c: [f64; 2],
        r: f64,
    },
}

impl Shape {
    pub(crate) fn bbox(&self) -> [f64; 4] {
        match self {
            Self::Capsule { a, b, r } => [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ],
            Self::Disc { c, r } => [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
            Self::Pad(p) => p.bbox,
            Self::Poly(p) => crate::zone::polygon_bbox(p).unwrap_or([0.0; 4]),
            #[cfg(test)]
            Self::OutsideDisc { .. } => [-1e3, -1e3, 1e3, 1e3],
        }
    }

    /// Signed distance, negative inside. Polygons are rasterized separately.
    fn dist(&self, p: [f64; 2]) -> f64 {
        match self {
            Self::Capsule { a, b, r } => point_to_segment_dist(p, *a, *b) - r,
            Self::Disc { c, r } => (p[0] - c[0]).hypot(p[1] - c[1]) - r,
            Self::Pad(pad) => pad.signed_dist(p[0], p[1]),
            Self::Poly(_) => f64::INFINITY,
            #[cfg(test)]
            Self::OutsideDisc { c, r } => r - (p[0] - c[0]).hypot(p[1] - c[1]),
        }
    }

    fn center(&self) -> [f64; 2] {
        let b = self.bbox();
        [0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])]
    }
}

/// One copper layer.
#[derive(Debug, Clone)]
pub(crate) struct Sheet {
    /// Conductance per square `[S]` (`sigma * t`).
    pub sheet_s: f64,
    pub shapes: Vec<Shape>,
}

/// Copper that is at one potential.
#[derive(Debug, Clone)]
pub(crate) struct Contact {
    /// `(sheet index, shape)`.
    pub shapes: Vec<(usize, Shape)>,
}

#[derive(Debug, Clone, Copy)]
struct Axis {
    lo: f64,
    h: f64,
    n: usize,
}

impl Axis {
    /// Inclusive index range of the points inside `[a, b]`, for `n` points at `lo + k * step`.
    fn range(lo: f64, step: f64, n: usize, a: f64, b: f64) -> Option<(usize, usize)> {
        let i0 = ((a - lo) / step).ceil().max(0.0);
        let i1 = ((b - lo) / step).floor().min(n as f64 - 1.0);
        (i0 <= i1).then_some((i0 as usize, i1 as usize))
    }
}

/// Discretized copper of one net.
pub(crate) struct Grid {
    x: Axis,
    y: Axis,
    pub sheets: usize,
    pub sheet_s: Vec<f64>,
    /// Conductance to the `+x` / `+y` neighbour `[S]`.
    gx: Vec<f64>,
    gy: Vec<f64>,
    /// Signed distance to the nearest contact edge `[mm]`.
    contact_sd: Vec<f32>,
    /// Representative of the merged unknown, for nodes and then contacts.
    root: Vec<u32>,
}

fn find(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

fn unite(parent: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    parent[ra.max(rb) as usize] = ra.min(rb);
}

fn open_fraction(a: f32, b: f32) -> f64 {
    let (a, b) = (f64::from(a), f64::from(b));
    match (a <= 0.0, b <= 0.0) {
        (true, true) => 1.0,
        (false, false) => 0.0,
        (true, false) => -a / (b - a),
        (false, true) => -b / (a - b),
    }
}

/// Bounding box of all sheets, or `None` without copper.
pub(crate) fn sheets_bbox(sheets: &[Sheet]) -> Option<[f64; 4]> {
    sheets
        .iter()
        .flat_map(|s| s.shapes.iter().map(Shape::bbox))
        .reduce(|p, q| {
            [
                p[0].min(q[0]),
                p[1].min(q[1]),
                p[2].max(q[2]),
                p[3].max(q[3]),
            ]
        })
}

fn axes(bbox: [f64; 4], h: f64) -> (Axis, Axis) {
    let axis = |lo: f64, hi: f64| Axis {
        lo: lo - 1.5 * h,
        h,
        n: (((hi - lo) / h).ceil() as usize).saturating_add(4),
    };
    (axis(bbox[0], bbox[2]), axis(bbox[1], bbox[3]))
}

/// Grid nodes over all sheets at pitch `h`.
pub(crate) fn node_count(bbox: [f64; 4], n_sheets: usize, h: f64) -> usize {
    let (x, y) = axes(bbox, h);
    x.n.saturating_mul(y.n).saturating_mul(n_sheets)
}

/// Calls `put` with the signed distance of `poly` near its outline and with `-FAR` well inside.
/// Holes joined to the outer ring by zero-width slits are handled by the even-odd rule.
fn stamp_poly(poly: &[[f64; 2]], ax: Axis, ay: Axis, mut put: impl FnMut(usize, usize, f64)) {
    let (nx, s) = (ax.n, ax.h);
    let band = 3.0 * s;
    let bb = crate::zone::polygon_bbox(poly).unwrap_or([0.0; 4]);
    let (Some((i0, i1)), Some((j0, j1))) = (
        Axis::range(ax.lo, s, nx, bb[0] - band, bb[2] + band),
        Axis::range(ay.lo, s, ay.n, bb[1] - band, bb[3] + band),
    ) else {
        return;
    };
    let w = i1 - i0 + 1;
    let mut dist = vec![FAR; w * (j1 - j0 + 1)];
    let edges = || (0..poly.len()).map(|k| (poly[k], poly[(k + 1) % poly.len()]));
    for (a, b) in edges() {
        let edge = Shape::Capsule { a, b, r: 0.0 };
        for_capsule(a, b, band, ax, ay, |i, j, p| {
            if (i0..=i1).contains(&i) && (j0..=j1).contains(&j) {
                let d = &mut dist[(j - j0) * w + i - i0];
                *d = d.min(edge.dist(p) as f32);
            }
        });
    }
    let mut cross: Vec<f64> = Vec::new();
    for j in j0..=j1 {
        let y = ay.lo + j as f64 * s;
        cross.clear();
        cross.extend(
            edges()
                .filter(|(a, b)| (a[1] > y) != (b[1] > y))
                .map(|(a, b)| a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1])),
        );
        cross.sort_by(f64::total_cmp);
        let mut k = 0;
        for i in i0..=i1 {
            let x = ax.lo + i as f64 * s;
            while k < cross.len() && cross[k] <= x {
                k += 1;
            }
            let d = f64::from(dist[(j - j0) * w + i - i0]);
            put(i, j, if k % 2 == 1 { -d } else { d });
        }
    }
}

/// Visits the points within `reach` of segment `[a, b]` (row by row, slightly generous).
fn for_capsule(
    a: [f64; 2],
    b: [f64; 2],
    reach: f64,
    ax: Axis,
    ay: Axis,
    mut f: impl FnMut(usize, usize, [f64; 2]),
) {
    let (y0, y1) = (a[1].min(b[1]) - reach, a[1].max(b[1]) + reach);
    let Some((j0, j1)) = Axis::range(ay.lo, ay.h, ay.n, y0, y1) else {
        return;
    };
    let dy = b[1] - a[1];
    for j in j0..=j1 {
        let y = ay.lo + j as f64 * ay.h;
        let (mut t0, mut t1) = (0.0, 1.0);
        if dy.abs() > 1e-12 {
            let (p, q) = ((y - reach - a[1]) / dy, (y + reach - a[1]) / dy);
            t0 = p.min(q).clamp(0.0, 1.0);
            t1 = p.max(q).clamp(0.0, 1.0);
        }
        let (xa, xb) = (a[0] + t0 * (b[0] - a[0]), a[0] + t1 * (b[0] - a[0]));
        let Some((i0, i1)) = Axis::range(ax.lo, ax.h, ax.n, xa.min(xb) - reach, xa.max(xb) + reach)
        else {
            continue;
        };
        for i in i0..=i1 {
            f(i, j, [ax.lo + i as f64 * ax.h, y]);
        }
    }
}

/// Lowers `lat` to the signed distance of `shape` and calls `inside` for each point in it.
fn stamp(shape: &Shape, lat: &mut [f32], ax: Axis, ay: Axis, mut inside: impl FnMut(usize)) {
    let mut put = |i: usize, j: usize, d: f64| {
        let k = j * ax.n + i;
        lat[k] = lat[k].min(d as f32);
        if d <= 0.0 {
            inside(k);
        }
    };
    let band = 3.0 * ax.h;
    match shape {
        Shape::Poly(p) => stamp_poly(p, ax, ay, put),
        Shape::Capsule { a, b, r } => {
            for_capsule(*a, *b, r + band, ax, ay, |i, j, p| put(i, j, shape.dist(p)));
        }
        _ => {
            let bb = shape.bbox();
            let (Some((i0, i1)), Some((j0, j1))) = (
                Axis::range(ax.lo, ax.h, ax.n, bb[0] - band, bb[2] + band),
                Axis::range(ay.lo, ay.h, ay.n, bb[1] - band, bb[3] + band),
            ) else {
                return;
            };
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let p = [ax.lo + i as f64 * ax.h, ay.lo + j as f64 * ay.h];
                    put(i, j, shape.dist(p));
                }
            }
        }
    }
}

impl Grid {
    pub(crate) fn build(sheets: &[Sheet], contacts: &[Contact], h: f64) -> Result<Self, String> {
        if !(h.is_finite() && h > 0.0) {
            return Err(format!("grid pitch must be finite and > 0 mm (got {h})"));
        }
        let bbox = sheets_bbox(sheets).ok_or("no copper on this net")?;
        let total = node_count(bbox, sheets.len(), h);
        if total > MAX_GRID_NODES {
            return Err(format!(
                "grid needs {total} nodes at {h} mm pitch, the limit is {MAX_GRID_NODES}"
            ));
        }
        let (x, y) = axes(bbox, h);
        let per = x.n * y.n;
        let mut grid = Self {
            x,
            y,
            sheets: sheets.len(),
            sheet_s: sheets.iter().map(|s| s.sheet_s).collect(),
            gx: vec![0.0; total],
            gy: vec![0.0; total],
            contact_sd: vec![FAR; total],
            root: (0..(total + contacts.len()) as u32).collect(),
        };

        // Half-pitch lattice: node (i, j) is lattice point (2i + 1, 2j + 1), cell corners are even
        let half = |a: Axis| Axis {
            lo: a.lo - 0.5 * h,
            h: 0.5 * h,
            n: 2 * a.n + 1,
        };
        let (lx, ly) = (half(x), half(y));
        let mut lat = vec![FAR; lx.n * ly.n];
        for (s, sheet) in sheets.iter().enumerate() {
            lat.fill(FAR);
            for shape in &sheet.shapes {
                stamp(shape, &mut lat, lx, ly, |_| {});
            }
            let at = |i: usize, j: usize| lat[j * lx.n + i];
            for j in 0..y.n - 1 {
                for i in 0..x.n - 1 {
                    let k = s * per + j * x.n + i;
                    let (li, lj) = (2 * i + 1, 2 * j + 1);
                    let fx = open_fraction(at(li + 1, lj - 1), at(li + 1, lj))
                        + open_fraction(at(li + 1, lj), at(li + 1, lj + 1));
                    let fy = open_fraction(at(li - 1, lj + 1), at(li, lj + 1))
                        + open_fraction(at(li, lj + 1), at(li + 1, lj + 1));
                    grid.gx[k] = 0.5 * fx * sheet.sheet_s;
                    grid.gy[k] = 0.5 * fy * sheet.sheet_s;
                }
            }
        }
        drop(lat);

        for (c, contact) in contacts.iter().enumerate() {
            let cid = (total + c) as u32;
            for (s, shape) in &contact.shapes {
                let base = s * per;
                let mut hits: Vec<u32> = Vec::new();
                let layer = &mut grid.contact_sd[base..base + per];
                stamp(shape, layer, x, y, |k| hits.push((base + k) as u32));
                hits.retain(|&k| grid.is_copper(k as usize));
                if hits.is_empty() {
                    // Contact smaller than one cell: use the closest node
                    let c = shape.center();
                    let near = |a: Axis, v: f64| {
                        (((v - a.lo) / a.h).round().max(0.0) as usize).min(a.n - 1)
                    };
                    let k = base + near(y, c[1]) * x.n + near(x, c[0]);
                    if grid.is_copper(k) {
                        hits.push(k as u32);
                    }
                }
                for k in hits {
                    unite(&mut grid.root, cid, k);
                }
            }
        }
        for i in 0..grid.root.len() as u32 {
            let r = find(&mut grid.root, i);
            grid.root[i as usize] = r;
        }
        // Faces between a contact and free copper: distance from the true contact edge
        for k in 0..total {
            for (n, along_x) in [(k + 1, true), (k + x.n, false)] {
                let g = if along_x { grid.gx[k] } else { grid.gy[k] };
                if g > 0.0 {
                    let g = g / grid.theta(k, n);
                    if along_x {
                        grid.gx[k] = g;
                    } else {
                        grid.gy[k] = g;
                    }
                }
            }
        }
        Ok(grid)
    }

    fn is_copper(&self, k: usize) -> bool {
        self.gx[k] > 0.0
            || self.gy[k] > 0.0
            || (k >= 1 && self.gx[k - 1] > 0.0)
            || (k >= self.x.n && self.gy[k - self.x.n] > 0.0)
    }

    /// Resistive length between neighbours `a` and `b` as a fraction of the pitch.
    fn theta(&self, a: usize, b: usize) -> f64 {
        let (da, db) = (f64::from(self.contact_sd[a]), f64::from(self.contact_sd[b]));
        if self.root[a] == self.root[b] || (da <= 0.0) == (db <= 0.0) {
            return 1.0;
        }
        (da.max(db) / (da - db).abs()).max(MIN_THETA)
    }

    pub(crate) fn nodes(&self) -> usize {
        self.gx.len()
    }

    pub(crate) fn pitch(&self) -> f64 {
        self.x.h
    }

    fn per_sheet(&self) -> usize {
        self.x.n * self.y.n
    }

    pub(crate) fn node_xy(&self, k: usize) -> (usize, [f64; 2]) {
        let per = self.per_sheet();
        let s = k / per;
        let rem = k % per;
        let i = rem % self.x.n;
        let j = rem / self.x.n;
        (
            s,
            [
                self.x.lo + i as f64 * self.x.h,
                self.y.lo + j as f64 * self.y.h,
            ],
        )
    }

    pub(crate) fn face_midpoint(&self, a: usize, b: usize) -> (usize, [f64; 2]) {
        let (s, pa) = self.node_xy(a);
        let (_, pb) = self.node_xy(b);
        (s, [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])])
    }

    /// Calls `f(a, b, g)` for each conducting face with distinct potentials.
    pub(crate) fn for_faces(&self, mut f: impl FnMut(usize, usize, f64)) {
        for k in 0..self.nodes() {
            if self.gx[k] > 0.0 && self.root[k] != self.root[k + 1] {
                f(k, k + 1, self.gx[k]);
            }
            let n = k + self.x.n;
            if self.gy[k] > 0.0 && self.root[k] != self.root[n] {
                f(k, n, self.gy[k]);
            }
        }
    }

    /// Solves `div(sigma t grad u) = 0` with contact potentials `fixed` (`(contact, u [V])`),
    /// currents `drawn` leaving the net at contacts (`(contact, I [A])`), and lumped conductances
    /// `links` between contacts (`(contact, contact, G [S])`). `scale` multiplies the sheet
    /// conductances.
    pub(crate) fn solve(
        &self,
        fixed: &[(usize, f64)],
        drawn: &[(usize, f64)],
        links: &[(usize, usize, f64)],
        scale: f64,
    ) -> Result<Solution, SolveError> {
        self.solve_scaled(fixed, drawn, links, |_, _| scale)
    }

    /// Solves `div(sigma t grad u) = 0` with per-face conductance multiplier `face_scale(a, b)`.
    pub(crate) fn solve_scaled(
        &self,
        fixed: &[(usize, f64)],
        drawn: &[(usize, f64)],
        links: &[(usize, usize, f64)],
        face_scale: impl Fn(usize, usize) -> f64,
    ) -> Result<Solution, SolveError> {
        let total = self.nodes();
        let croot = |c: usize| self.root[total + c];

        // Copper connected to a source
        let mut conn: Vec<u32> = (0..self.root.len() as u32).collect();
        self.for_faces(|a, b, _| unite(&mut conn, self.root[a], self.root[b]));
        for &(a, b, _) in links {
            unite(&mut conn, croot(a), croot(b));
        }
        let mut live = vec![false; self.root.len()];
        for &(c, _) in fixed {
            live[find(&mut conn, croot(c)) as usize] = true;
        }
        for &(c, _) in drawn {
            if !live[find(&mut conn, croot(c)) as usize] {
                return Err(SolveError::Disconnected(c));
            }
        }

        // Unknown numbering: free ones first in scan order, fixed ones are `n_free + k`
        const FIXED: u32 = u32::MAX - 1;
        let mut idx = vec![NONE; self.root.len()];
        for &(c, _) in fixed {
            idx[croot(c) as usize] = FIXED;
        }
        let mut n = 0u32;
        for k in 0..self.root.len() {
            let r = self.root[k];
            let used = k >= total || self.is_copper(k);
            if used && idx[r as usize] == NONE && live[find(&mut conn, r) as usize] {
                idx[r as usize] = n;
                n += 1;
            }
        }
        drop((conn, live));
        let n = n as usize;
        let mut u = vec![0.0; n + fixed.len()];
        for (k, &(c, v)) in fixed.iter().enumerate() {
            let r = croot(c) as usize;
            if idx[r] != FIXED {
                return Err(SolveError::SourcesTouch(c));
            }
            idx[r] = (n + k) as u32;
            u[n + k] = v;
        }
        for k in 0..self.root.len() {
            idx[k] = idx[self.root[k] as usize];
        }

        let each = |f: &mut dyn FnMut(usize, usize, f64)| {
            self.for_faces(|a, b, g| {
                if idx[a] != NONE && idx[b] != NONE {
                    f(idx[a] as usize, idx[b] as usize, g * face_scale(a, b));
                }
            });
            for &(a, b, g) in links {
                let (a, b) = (idx[total + a], idx[total + b]);
                if a != b && a != NONE && b != NONE {
                    f(a as usize, b as usize, g);
                }
            }
        };

        let mut m = Matrix {
            start: vec![0u32; n + 1],
            col: Vec::new(),
            val: Vec::new(),
            diag: vec![0.0; n],
        };
        let mut rhs = vec![0.0; n];
        each(&mut |a, b, g| {
            for (p, q) in [(a, b), (b, a)] {
                if p < n {
                    m.diag[p] += g;
                    if q < n {
                        m.start[p + 1] += 1;
                    } else {
                        rhs[p] += g * u[q];
                    }
                }
            }
        });
        for i in 0..n {
            m.start[i + 1] += m.start[i];
        }
        m.col = vec![0; m.start[n] as usize];
        m.val = vec![0.0; m.start[n] as usize];
        let mut next = m.start.clone();
        each(&mut |a, b, g| {
            if a < n && b < n {
                for (p, q) in [(a, b), (b, a)] {
                    let e = next[p] as usize;
                    m.col[e] = q as u32;
                    m.val[e] = -g;
                    next[p] += 1;
                }
            }
        });
        drop(next);
        for &(c, i) in drawn {
            let k = idx[total + c] as usize;
            if k >= n {
                return Err(SolveError::LoadOnSource(c));
            }
            rhs[k] -= i;
        }

        let iterations = m.solve(&rhs, &mut u[..n])?;

        let mut source_a = vec![0.0; fixed.len()];
        each(&mut |a, b, g| {
            for (p, q) in [(a, b), (b, a)] {
                if p >= n {
                    source_a[p - n] += g * (u[p] - u[q]);
                }
            }
        });
        Ok(Solution {
            potential: idx
                .iter()
                .map(|&k| if k == NONE { f64::NAN } else { u[k as usize] })
                .collect(),
            total,
            unknowns: n,
            iterations,
            source_a,
        })
    }

    /// Per-node current density `[A/mm^2]` (larger face value per axis) and dissipated power `[W]`.
    /// `thickness_mm` is per sheet.
    pub(crate) fn fields(
        &self,
        sol: &Solution,
        scale: f64,
        thickness_mm: &[f64],
    ) -> (Vec<f32>, Vec<f32>, Vec<f64>) {
        self.fields_scaled(sol, |_, _| scale, thickness_mm)
    }

    /// Per-node current density `[A/mm^2]` and dissipated power `[W]` with per-face scale.
    pub(crate) fn fields_scaled(
        &self,
        sol: &Solution,
        face_scale: impl Fn(usize, usize) -> f64,
        thickness_mm: &[f64],
    ) -> (Vec<f32>, Vec<f32>, Vec<f64>) {
        let per = self.per_sheet();
        let mut jx = vec![0f32; self.nodes()];
        let mut jy = vec![0f32; self.nodes()];
        let mut heat = vec![0f32; self.nodes()];
        let mut sheet_w = vec![0.0; self.sheets];
        self.for_faces(|a, b, g| {
            let du = sol.potential[a] - sol.potential[b];
            if !du.is_finite() {
                return;
            }
            let s = a / per;
            let scale = face_scale(a, b);
            let k_a_mm = scale * self.sheet_s[s] * du.abs() / (self.x.h * self.theta(a, b));
            let j = (k_a_mm / thickness_mm[s]) as f32;
            let axis = if b == a + 1 { &mut jx } else { &mut jy };
            axis[a] = axis[a].max(j);
            axis[b] = axis[b].max(j);
            let p = g * scale * du * du;
            sheet_w[s] += p;
            heat[a] += (0.5 * p) as f32;
            heat[b] += (0.5 * p) as f32;
        });
        for (a, b) in jx.iter_mut().zip(&jy) {
            *a = a.hypot(*b);
        }
        (jx, heat, sheet_w)
    }

    /// Block-averages one sheet to at most `max_cells` cells.
    pub(crate) fn map(
        &self,
        sheet: usize,
        sol: &Solution,
        j: &[f32],
        heat: &[f32],
        max_cells: usize,
    ) -> BlockMap {
        let (nx, ny) = (self.x.n, self.y.n);
        let mut b = 1;
        while nx.div_ceil(b) * ny.div_ceil(b) > max_cells {
            b += 1;
        }
        let (mx, my) = (nx.div_ceil(b), ny.div_ceil(b));
        let mut out = BlockMap {
            x0_mm: self.x.lo - 0.5 * self.x.h,
            y0_mm: self.y.lo - 0.5 * self.y.h,
            cell_mm: b as f64 * self.x.h,
            nx: mx,
            ny: my,
            u: vec![None; mx * my],
            j: vec![None; mx * my],
            heat_w: vec![None; mx * my],
        };
        let mut count = vec![0u32; mx * my];
        let base = sheet * self.per_sheet();
        for jn in 0..ny {
            for i in 0..nx {
                let k = base + jn * nx + i;
                let v = sol.potential[k];
                if !self.is_copper(k) || !v.is_finite() {
                    continue;
                }
                let c = (jn / b) * mx + i / b;
                count[c] += 1;
                *out.u[c].get_or_insert(0.0) += v;
                let jm = out.j[c].get_or_insert(0.0);
                *jm = jm.max(j[k]);
                *out.heat_w[c].get_or_insert(0.0) += heat[k];
            }
        }
        for (v, n) in out.u.iter_mut().zip(count) {
            if let Some(v) = v {
                *v /= f64::from(n);
            }
        }
        out
    }
}

pub(crate) struct BlockMap {
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub cell_mm: f64,
    pub nx: usize,
    pub ny: usize,
    pub u: Vec<Option<f64>>,
    pub j: Vec<Option<f32>>,
    pub heat_w: Vec<Option<f32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SolveError {
    /// Contact is not joined to any source by copper.
    Disconnected(usize),
    /// Two source contacts are the same piece of copper.
    SourcesTouch(usize),
    LoadOnSource(usize),
    NotConverged(f64),
}

pub(crate) struct Solution {
    /// Potential of every node, then of every contact; NaN where not joined to a source.
    potential: Vec<f64>,
    total: usize,
    pub unknowns: usize,
    pub iterations: usize,
    /// Current entering the net at each `fixed` contact `[A]`.
    pub source_a: Vec<f64>,
}

impl Solution {
    pub(crate) fn contact(&self, c: usize) -> f64 {
        self.potential[self.total + c]
    }

    /// `(min, max)` over the copper joined to a source.
    pub(crate) fn range(&self) -> (f64, f64) {
        self.potential[..self.total]
            .iter()
            .filter(|v| v.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |m, &v| {
                (m.0.min(v), m.1.max(v))
            })
    }
}

/// Symmetric matrix: diagonal and all off-diagonal entries by row.
pub(crate) struct Matrix {
    pub(crate) start: Vec<u32>,
    pub(crate) col: Vec<u32>,
    pub(crate) val: Vec<f64>,
    pub(crate) diag: Vec<f64>,
}

impl Matrix {
    fn row(&self, i: usize) -> impl Iterator<Item = (usize, f64)> + '_ {
        let r = self.start[i] as usize..self.start[i + 1] as usize;
        self.col[r.clone()]
            .iter()
            .zip(&self.val[r])
            .map(|(&c, &v)| (c as usize, v))
    }

    /// Joins each row with its most strongly coupled free neighbour; returns the group of every row
    /// and the number of groups.
    fn pairs(&self) -> (Vec<u32>, usize) {
        let n = self.diag.len();
        let mut group = vec![NONE; n];
        let mut count = 0;
        for i in 0..n {
            if group[i] != NONE {
                continue;
            }
            let strongest = self.row(i).map(|e| e.1).fold(0.0, f64::min);
            let mate = self
                .row(i)
                .filter(|&(j, a)| group[j] == NONE && a <= 0.25 * strongest)
                .min_by(|p, q| p.1.total_cmp(&q.1));
            group[i] = count;
            if let Some((j, _)) = mate {
                group[j] = count;
            }
            count += 1;
        }
        (group, count as usize)
    }

    /// Galerkin matrix for piecewise constant interpolation from `n_groups` groups.
    fn coarsen(&self, group: &[u32], n_groups: usize) -> Self {
        let mut first = vec![0u32; n_groups + 1];
        for &g in group {
            first[g as usize + 1] += 1;
        }
        for g in 0..n_groups {
            first[g + 1] += first[g];
        }
        let mut next = first.clone();
        let mut members = vec![0u32; group.len()];
        for (i, &g) in group.iter().enumerate() {
            members[next[g as usize] as usize] = i as u32;
            next[g as usize] += 1;
        }
        let mut out = Self {
            start: vec![0; n_groups + 1],
            col: Vec::new(),
            val: Vec::new(),
            diag: vec![0.0; n_groups],
        };
        let mut slot = vec![NONE; n_groups];
        for g in 0..n_groups {
            let begin = out.col.len();
            for &i in &members[first[g] as usize..first[g + 1] as usize] {
                out.diag[g] += self.diag[i as usize];
                for (j, a) in self.row(i as usize) {
                    let c = group[j] as usize;
                    if c == g {
                        out.diag[g] += a;
                    } else if slot[c] != NONE && slot[c] as usize >= begin {
                        out.val[slot[c] as usize] += a;
                    } else {
                        slot[c] = out.col.len() as u32;
                        out.col.push(c as u32);
                        out.val.push(a);
                    }
                }
            }
            out.start[g + 1] = out.col.len() as u32;
        }
        out
    }

    /// One Gauss-Seidel sweep, forward or backward.
    fn sweep(&self, b: &[f64], x: &mut [f64], backward: bool) {
        let n = b.len();
        for k in 0..n {
            let i = if backward { n - 1 - k } else { k };
            let s: f64 = self.row(i).map(|(j, a)| a * x[j]).sum();
            x[i] = (b[i] - s) / self.diag[i];
        }
    }

    /// Preconditioned conjugate gradients; returns the iteration count.
    pub(crate) fn solve(&self, b: &[f64], x: &mut [f64]) -> Result<usize, SolveError> {
        let n = b.len();
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(p, q)| p * q).sum::<f64>();
        let norm_b = dot(b, b).sqrt();
        if norm_b == 0.0 {
            return Ok(0);
        }
        let levels = Hierarchy::new(self);
        let mut r = b.to_vec();
        let mut z = vec![0.0; n];
        levels.cycle(self, 0, &r, &mut z);
        let mut p = z.clone();
        let mut q = vec![0.0; n];
        let mut rz = dot(&r, &z);
        for it in 1..=CG_MAX_ITER {
            for i in 0..n {
                q[i] = self.diag[i] * p[i] + self.row(i).map(|(j, a)| a * p[j]).sum::<f64>();
            }
            let alpha = rz / dot(&p, &q);
            for i in 0..n {
                x[i] += alpha * p[i];
                r[i] -= alpha * q[i];
            }
            if dot(&r, &r).sqrt() <= CG_REL_TOL * norm_b {
                return Ok(it);
            }
            levels.cycle(self, 0, &r, &mut z);
            let next = dot(&r, &z);
            let beta = next / rz;
            rz = next;
            for i in 0..n {
                p[i] = z[i] + beta * p[i];
            }
        }
        Err(SolveError::NotConverged(dot(&r, &r).sqrt() / norm_b))
    }
}

/// Aggregation multigrid used as a symmetric preconditioner.
struct Hierarchy {
    /// Group of every row of the finer matrix, and the coarse matrix.
    levels: Vec<(Vec<u32>, Matrix)>,
}

impl Hierarchy {
    fn new(fine: &Matrix) -> Self {
        let mut levels: Vec<(Vec<u32>, Matrix)> = Vec::new();
        loop {
            let m = levels.last().map_or(fine, |l| &l.1);
            let n = m.diag.len();
            if n <= COARSEST_ROWS {
                break;
            }
            // Two pairing passes give groups of about four rows
            let (mut group, count) = m.pairs();
            let half = m.coarsen(&group, count);
            let (second, count) = half.pairs();
            if count * 10 > n * 9 {
                break;
            }
            for g in &mut group {
                *g = second[*g as usize];
            }
            let coarse = half.coarsen(&second, count);
            levels.push((group, coarse));
        }
        Self { levels }
    }

    /// Approximately solves `A x = b` on level `l` (W-cycle, starting from zero).
    fn cycle(&self, fine: &Matrix, l: usize, b: &[f64], x: &mut [f64]) {
        let m = if l == 0 { fine } else { &self.levels[l - 1].1 };
        x.fill(0.0);
        let Some((group, coarse)) = self.levels.get(l) else {
            for _ in 0..COARSEST_SWEEPS {
                m.sweep(b, x, false);
                m.sweep(b, x, true);
            }
            return;
        };
        m.sweep(b, x, false);
        let nc = coarse.diag.len();
        let mut e = vec![0.0; nc];
        let visits = if l == 0 { 1 } else { 2 };
        for _ in 0..visits {
            let mut rc = vec![0.0; nc];
            for i in 0..b.len() {
                let ax = m.diag[i] * x[i] + m.row(i).map(|(j, a)| a * x[j]).sum::<f64>();
                rc[group[i] as usize] += b[i] - ax;
            }
            self.cycle(fine, l + 1, &rc, &mut e);
            for (x, &g) in x.iter_mut().zip(group) {
                *x += OVERCORRECTION * e[g as usize];
            }
        }
        m.sweep(b, x, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const SHEET_S: f64 = 5.8e7 * 35e-6;

    /// Relative resistance error of an annulus against `ln(r2/r1) / (2 pi sigma t)`.
    fn annulus_error(h: f64) -> f64 {
        let (c, r1, r2) = ([0.013, -0.021], 1.0, 4.0);
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![Shape::Disc { c, r: r2 + 0.5 }],
        }];
        let contacts = [
            Contact {
                shapes: vec![(0, Shape::Disc { c, r: r1 })],
            },
            Contact {
                shapes: vec![(0, Shape::OutsideDisc { c, r: r2 })],
            },
        ];
        let grid = Grid::build(&sheets, &contacts, h).unwrap();
        let sol = grid.solve(&[(0, 0.0)], &[(1, 1.0)], &[], 1.0).unwrap();
        let exact = (r2 / r1).ln() / (2.0 * PI * SHEET_S);
        (-sol.contact(1) / exact - 1.0).abs()
    }

    #[test]
    fn annulus_matches_log_law_and_converges() {
        let e: Vec<f64> = [0.2, 0.1, 0.05].into_iter().map(annulus_error).collect();
        println!("annulus relative errors: {e:?}");
        assert!(e[2] <= 0.005, "{e:?}");
        assert!(e[2] <= e[0] / 4.0, "{e:?}");
    }

    /// Conformal-mapping result: a right-angle corner counts as `1 - 2 ln 2 / pi` squares.
    #[test]
    fn right_angle_corner_counts_as_0_559_squares() {
        let (w, l) = (1.0, 5.0);
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![Shape::Poly(vec![
                [0.0, 0.0],
                [w + l, 0.0],
                [w + l, w],
                [w, w],
                [w, w + l],
                [0.0, w + l],
            ])],
        }];
        // Electrodes: circles so large that their edge across the arm is straight to 1 um
        let r = 200.0;
        let contacts = [
            Contact {
                shapes: vec![(
                    0,
                    Shape::Disc {
                        c: [w + l + r - 1.0, 0.5 * w],
                        r,
                    },
                )],
            },
            Contact {
                shapes: vec![(
                    0,
                    Shape::Disc {
                        c: [0.5 * w, w + l + r - 1.0],
                        r,
                    },
                )],
            },
        ];
        let grid = Grid::build(&sheets, &contacts, 0.04).unwrap();
        let sol = grid.solve(&[(0, 0.0)], &[(1, 1.0)], &[], 1.0).unwrap();
        let squares = -sol.contact(1) * SHEET_S;
        let exact = 2.0 * (l - 1.0) / w + 1.0 - 2.0 * 2f64.ln() / PI;
        println!("corner squares {squares} exact {exact}");
        assert!((squares / exact - 1.0).abs() <= 0.01, "{squares} {exact}");
    }

    /// Uniform strip between polygon electrodes: `gap / w` squares.
    #[test]
    fn polygon_contacts_are_equipotential_over_their_whole_area() {
        let rect = |x0: f64, x1: f64| Shape::Poly(vec![[x0, 0.0], [x1, 0.0], [x1, 1.0], [x0, 1.0]]);
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![rect(0.0, 10.0)],
        }];
        let contacts = [rect(0.0, 3.0), rect(7.0, 10.0)].map(|s| Contact {
            shapes: vec![(0, s)],
        });
        let grid = Grid::build(&sheets, &contacts, 0.0503).unwrap();
        let sol = grid.solve(&[(0, 0.0)], &[(1, 1.0)], &[], 1.0).unwrap();
        let squares = -sol.contact(1) * SHEET_S;
        println!("polygon contact squares {squares}");
        assert!((squares / 4.0 - 1.0).abs() <= 0.005, "{squares}");
    }

    #[test]
    fn unusable_pitch_is_an_error() {
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![Shape::Disc {
                c: [0.0, 0.0],
                r: 1.0,
            }],
        }];
        for h in [0.0, -0.1, f64::NAN, f64::INFINITY] {
            let err = Grid::build(&sheets, &[], h).err().unwrap();
            assert!(err.contains("pitch"), "{err}");
        }
    }

    #[test]
    fn memory_limit_holds_at_the_node_cap() {
        let bytes = MAX_GRID_NODES * BYTES_PER_NODE;
        assert!(bytes <= 500_000_000, "{bytes}");
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![Shape::Disc {
                c: [0.0, 0.0],
                r: 100.0,
            }],
        }];
        let err = Grid::build(&sheets, &[], 0.05).err().unwrap();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn copper_without_a_source_is_reported() {
        let sheets = [Sheet {
            sheet_s: SHEET_S,
            shapes: vec![
                Shape::Disc {
                    c: [0.0, 0.0],
                    r: 1.0,
                },
                Shape::Disc {
                    c: [3.0, 0.0],
                    r: 1.0,
                },
            ],
        }];
        let contacts = [0.0, 3.0].map(|x| Contact {
            shapes: vec![(
                0,
                Shape::Disc {
                    c: [x, 0.0],
                    r: 0.3,
                },
            )],
        });
        let grid = Grid::build(&sheets, &contacts, 0.1).unwrap();
        let err = grid.solve(&[(0, 0.0)], &[(1, 1.0)], &[], 1.0).err();
        assert_eq!(err, Some(SolveError::Disconnected(1)));
    }
}
