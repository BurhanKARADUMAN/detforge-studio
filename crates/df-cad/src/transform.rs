//! 3D affine transformations (rigid translations/rotations, axis-angle, scaling, and planar
//! reflections) for [`TriMesh`] geometry in millimeters.

use crate::mesh::{dot3, norm3, TriMesh};
use serde::{Deserialize, Serialize};

fn check_finite3(name: &str, v: [f64; 3]) -> Result<[f64; 3], String> {
    if !v.iter().all(|c| c.is_finite()) {
        return Err(format!("{name} must have finite components (got {v:?})"));
    }
    Ok(v)
}

fn check_finite(name: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() {
        return Err(format!("{name} must be finite (got {v})"));
    }
    Ok(v)
}

fn mat3_mul(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn mat3_vec(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn mat3_det(m: [[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// Non-singular 3D affine transformation `p' = linear * p + translation` (lengths in millimeters).
///
/// Orientation-reversing transformations (`determinant() < 0`, such as planar reflections or
/// negative scaling along an odd number of axes) automatically reverse triangle winding when
/// applied to a [`TriMesh`], preserving outward normals and positive signed volume
/// (`V' = |det(linear)| * V`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform3D {
    pub linear: [[f64; 3]; 3],
    pub translation: [f64; 3],
}

impl Default for Transform3D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Transform3D {
    /// Identity transformation.
    pub fn identity() -> Self {
        Self {
            linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            translation: [0.0, 0.0, 0.0],
        }
    }

    /// Pure translation by `offset_mm`.
    pub fn translation(offset_mm: [f64; 3]) -> Result<Self, String> {
        let t = check_finite3("offset_mm", offset_mm)?;
        Ok(Self {
            linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            translation: t,
        })
    }

    /// Rotation around the `+x` axis by `angle_deg` degrees (right-hand rule).
    pub fn rotation_x_deg(angle_deg: f64) -> Result<Self, String> {
        let a = check_finite("angle_deg", angle_deg)?;
        let (s, c) = a.to_radians().sin_cos();
        Ok(Self {
            linear: [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
            translation: [0.0, 0.0, 0.0],
        })
    }

    /// Rotation around the `+y` axis by `angle_deg` degrees (right-hand rule).
    pub fn rotation_y_deg(angle_deg: f64) -> Result<Self, String> {
        let a = check_finite("angle_deg", angle_deg)?;
        let (s, c) = a.to_radians().sin_cos();
        Ok(Self {
            linear: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            translation: [0.0, 0.0, 0.0],
        })
    }

    /// Rotation around the `+z` axis by `angle_deg` degrees (right-hand rule).
    pub fn rotation_z_deg(angle_deg: f64) -> Result<Self, String> {
        let a = check_finite("angle_deg", angle_deg)?;
        let (s, c) = a.to_radians().sin_cos();
        Ok(Self {
            linear: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
            translation: [0.0, 0.0, 0.0],
        })
    }

    /// Extrinsic `Rx` then `Ry` then `Rz` rotation (`Rz * Ry * Rx`), matching
    /// [`TriMesh::rotate_euler_deg`] and `df_schema::GeometryNode::rotation_deg`.
    pub fn rotation_euler_deg(angles_deg: [f64; 3]) -> Result<Self, String> {
        let ang = check_finite3("angles_deg", angles_deg)?;
        let rx = Self::rotation_x_deg(ang[0])?;
        let ry = Self::rotation_y_deg(ang[1])?;
        let rz = Self::rotation_z_deg(ang[2])?;
        Ok(rx.then(&ry).then(&rz))
    }

    /// Rotation around an arbitrary non-zero `axis` by `angle_deg` degrees (Rodrigues' formula).
    pub fn rotation_axis_angle_deg(axis: [f64; 3], angle_deg: f64) -> Result<Self, String> {
        let ax = check_finite3("axis", axis)?;
        let deg = check_finite("angle_deg", angle_deg)?;
        let len = norm3(ax);
        if !len.is_finite() || len <= 1e-12 {
            return Err("rotation axis must be non-zero".to_string());
        }
        let kx = ax[0] / len;
        let ky = ax[1] / len;
        let kz = ax[2] / len;
        let (s, c) = deg.to_radians().sin_cos();
        let omc = 1.0 - c;
        Ok(Self {
            linear: [
                [
                    c + kx * kx * omc,
                    kx * ky * omc - kz * s,
                    kx * kz * omc + ky * s,
                ],
                [
                    ky * kx * omc + kz * s,
                    c + ky * ky * omc,
                    ky * kz * omc - kx * s,
                ],
                [
                    kz * kx * omc - ky * s,
                    kz * ky * omc + kx * s,
                    c + kz * kz * omc,
                ],
            ],
            translation: [0.0, 0.0, 0.0],
        })
    }

    /// Axis-aligned scaling by non-zero `[sx, sy, sz]`. Negative factors mirror along that axis.
    pub fn scale(factors: [f64; 3]) -> Result<Self, String> {
        let f = check_finite3("scale factors", factors)?;
        for (idx, &val) in f.iter().enumerate() {
            if val.abs() <= 1e-15 {
                return Err(format!("scale factor[{idx}] must be non-zero (got {val})"));
            }
        }
        Ok(Self {
            linear: [[f[0], 0.0, 0.0], [0.0, f[1], 0.0], [0.0, 0.0, f[2]]],
            translation: [0.0, 0.0, 0.0],
        })
    }

    /// Uniform scaling by non-zero `factor`.
    pub fn uniform_scale(factor: f64) -> Result<Self, String> {
        Self::scale([factor, factor, factor])
    }

    /// Planar mirror reflection across the plane passing through `plane_point_mm` with normal
    /// `plane_normal` (Householder reflection, `det = -1`).
    pub fn mirror(plane_point_mm: [f64; 3], plane_normal: [f64; 3]) -> Result<Self, String> {
        let pt = check_finite3("plane_point_mm", plane_point_mm)?;
        let raw_n = check_finite3("plane_normal", plane_normal)?;
        let len = norm3(raw_n);
        if !len.is_finite() || len <= 1e-12 {
            return Err("mirror plane_normal must be non-zero".to_string());
        }
        let n = [raw_n[0] / len, raw_n[1] / len, raw_n[2] / len];
        let d = dot3(pt, n);
        let linear = [
            [
                1.0 - 2.0 * n[0] * n[0],
                -2.0 * n[0] * n[1],
                -2.0 * n[0] * n[2],
            ],
            [
                -2.0 * n[1] * n[0],
                1.0 - 2.0 * n[1] * n[1],
                -2.0 * n[1] * n[2],
            ],
            [
                -2.0 * n[2] * n[0],
                -2.0 * n[2] * n[1],
                1.0 - 2.0 * n[2] * n[2],
            ],
        ];
        let translation = [2.0 * d * n[0], 2.0 * d * n[1], 2.0 * d * n[2]];
        Ok(Self {
            linear,
            translation,
        })
    }

    /// Constructs a validated non-singular affine transform from a row-major 4×4 homogeneous matrix.
    /// Rejects non-finite entries, projective last rows (`!= [0, 0, 0, 1]`), and singular matrices.
    pub fn from_matrix4(matrix: [[f64; 4]; 4]) -> Result<Self, String> {
        for (r, row) in matrix.iter().enumerate() {
            if !row.iter().all(|x| x.is_finite()) {
                return Err(format!(
                    "transform matrix row {r} contains non-finite value"
                ));
            }
        }
        let last = matrix[3];
        if last[0].abs() > 1e-12
            || last[1].abs() > 1e-12
            || last[2].abs() > 1e-12
            || (last[3] - 1.0).abs() > 1e-12
        {
            return Err(format!(
                "affine 4x4 matrix last row must be [0, 0, 0, 1] (got {last:?})"
            ));
        }
        let linear = [
            [matrix[0][0], matrix[0][1], matrix[0][2]],
            [matrix[1][0], matrix[1][1], matrix[1][2]],
            [matrix[2][0], matrix[2][1], matrix[2][2]],
        ];
        let det = mat3_det(linear);
        if !det.is_finite() || det.abs() <= 1e-15 {
            return Err(format!(
                "transform matrix is singular or degenerate (det = {det})"
            ));
        }
        Ok(Self {
            linear,
            translation: [matrix[0][3], matrix[1][3], matrix[2][3]],
        })
    }

    /// Exports this transformation as a row-major 4×4 homogeneous matrix.
    pub fn to_matrix4(&self) -> [[f64; 4]; 4] {
        [
            [
                self.linear[0][0],
                self.linear[0][1],
                self.linear[0][2],
                self.translation[0],
            ],
            [
                self.linear[1][0],
                self.linear[1][1],
                self.linear[1][2],
                self.translation[1],
            ],
            [
                self.linear[2][0],
                self.linear[2][1],
                self.linear[2][2],
                self.translation[2],
            ],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    /// Determinant of the 3×3 linear part. Volume scales by `|determinant()|`.
    pub fn determinant(&self) -> f64 {
        mat3_det(self.linear)
    }

    /// True if `determinant() < 0` (mirror / improper rotation), requiring triangle winding flip.
    pub fn is_orientation_reversing(&self) -> bool {
        self.determinant() < 0.0
    }

    /// True if the linear part is a proper orthogonal rotation matrix (`R^T R == I`, `det == +1`)
    /// within element-wise tolerance `tol`.
    pub fn is_rigid(&self, tol: f64) -> bool {
        if !tol.is_finite() || tol < 0.0 {
            return false;
        }
        let m = self.linear;
        if (mat3_det(m) - 1.0).abs() > tol {
            return false;
        }
        for i in 0..3 {
            for j in 0..3 {
                let prod = m[0][i] * m[0][j] + m[1][i] * m[1][j] + m[2][i] * m[2][j];
                let expected = if i == j { 1.0 } else { 0.0 };
                if (prod - expected).abs() > tol {
                    return false;
                }
            }
        }
        true
    }

    /// Composes `self` followed by `next`: `(self.then(next))(p) == next(self(p))`.
    pub fn then(&self, next: &Self) -> Self {
        let linear = mat3_mul(next.linear, self.linear);
        let shifted = mat3_vec(next.linear, self.translation);
        let translation = [
            shifted[0] + next.translation[0],
            shifted[1] + next.translation[1],
            shifted[2] + next.translation[2],
        ];
        Self {
            linear,
            translation,
        }
    }

    /// Computes the exact inverse affine transformation, or returns `Err` if singular.
    pub fn inverse(&self) -> Result<Self, String> {
        let m = self.linear;
        let det = mat3_det(m);
        if !det.is_finite() || det.abs() <= 1e-15 {
            return Err(format!("cannot invert singular transform (det = {det})"));
        }
        let inv_det = 1.0 / det;
        let inv_linear = [
            [
                (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
            ],
            [
                (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
            ],
        ];
        let inv_t_pos = mat3_vec(inv_linear, self.translation);
        let translation = [-inv_t_pos[0], -inv_t_pos[1], -inv_t_pos[2]];
        Ok(Self {
            linear: inv_linear,
            translation,
        })
    }

    /// Applies the affine transformation to a 3D point `p` `[mm]`.
    pub fn apply_point(&self, p: [f64; 3]) -> [f64; 3] {
        let lp = mat3_vec(self.linear, p);
        [
            lp[0] + self.translation[0],
            lp[1] + self.translation[1],
            lp[2] + self.translation[2],
        ]
    }

    /// Applies only the linear part to a 3D direction vector `v`.
    pub fn apply_vector(&self, v: [f64; 3]) -> [f64; 3] {
        mat3_vec(self.linear, v)
    }

    /// Validates that all entries are finite and the linear part is non-singular.
    pub fn validate(&self) -> Result<(), String> {
        for (r, row) in self.linear.iter().enumerate() {
            check_finite3(&format!("linear[{r}]"), *row)?;
        }
        check_finite3("translation", self.translation)?;
        let det = self.determinant();
        if !det.is_finite() || det.abs() <= 1e-15 {
            return Err(format!("transform is singular (det = {det})"));
        }
        Ok(())
    }

    /// Returns a transformed copy of `mesh`, flipping triangle winding if `determinant() < 0`.
    pub fn apply_to_mesh(&self, mesh: &TriMesh) -> Result<TriMesh, String> {
        let mut out = mesh.clone();
        out.transform(self)?;
        Ok(out)
    }
}

/// Serializable declarative 3D transformation operation (for CSG trees and `.dfcad.json` files).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TransformOp {
    Translate {
        offset_mm: [f64; 3],
    },
    RotateEulerDeg {
        angles_deg: [f64; 3],
    },
    RotateAxisAngleDeg {
        axis: [f64; 3],
        angle_deg: f64,
    },
    Scale {
        factors: [f64; 3],
    },
    UniformScale {
        factor: f64,
    },
    Mirror {
        plane_point_mm: [f64; 3],
        plane_normal: [f64; 3],
    },
    Matrix {
        matrix: [[f64; 4]; 4],
    },
}

impl TransformOp {
    /// Converts this declarative operation into a validated [`Transform3D`].
    pub fn to_transform(&self) -> Result<Transform3D, String> {
        match *self {
            TransformOp::Translate { offset_mm } => Transform3D::translation(offset_mm),
            TransformOp::RotateEulerDeg { angles_deg } => {
                Transform3D::rotation_euler_deg(angles_deg)
            }
            TransformOp::RotateAxisAngleDeg { axis, angle_deg } => {
                Transform3D::rotation_axis_angle_deg(axis, angle_deg)
            }
            TransformOp::Scale { factors } => Transform3D::scale(factors),
            TransformOp::UniformScale { factor } => Transform3D::uniform_scale(factor),
            TransformOp::Mirror {
                plane_point_mm,
                plane_normal,
            } => Transform3D::mirror(plane_point_mm, plane_normal),
            TransformOp::Matrix { matrix } => Transform3D::from_matrix4(matrix),
        }
    }
}

/// Composes a slice of [`TransformOp`]s in slice order (`ops[0]` applied first, then `ops[1]`, …).
pub fn compose_ops(ops: &[TransformOp]) -> Result<Transform3D, String> {
    let mut acc = Transform3D::identity();
    for (idx, op) in ops.iter().enumerate() {
        let tf = op
            .to_transform()
            .map_err(|e| format!("transform op[{idx}]: {e}"))?;
        acc = acc.then(&tf);
    }
    Ok(acc)
}
