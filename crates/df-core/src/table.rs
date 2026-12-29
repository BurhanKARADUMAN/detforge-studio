use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CurvePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabulatedCurve {
    pub x_unit: String,
    pub y_unit: String,
    pub points: Vec<CurvePoint>,
}

impl TabulatedCurve {
    pub fn from_csv(text: &str) -> Result<Self, String> {
        let mut x_unit = "nm".to_string();
        let mut y_unit = "1".to_string();
        let mut points = Vec::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
            if parts.len() < 2 {
                continue;
            }
            if let (Ok(x), Ok(y)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
                if !x.is_finite() || !y.is_finite() {
                    return Err("Curve CSV contains non-finite numbers".to_string());
                }
                points.push(CurvePoint { x, y });
            } else if points.is_empty() {
                x_unit = parts[0].to_string();
                y_unit = parts[1].to_string();
            }
        }

        if points.len() < 2 {
            return Err("Curve CSV must contain at least 2 numeric rows".to_string());
        }
        points.sort_by(|a, b| a.x.total_cmp(&b.x));
        Ok(Self {
            x_unit,
            y_unit,
            points,
        })
    }

    /// Piecewise-linear interpolation with zero-clamping outside tabulated domain.
    pub fn eval_clamped_zero(&self, x: f64) -> f64 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        let Some(last) = self.points.last() else {
            return 0.0;
        };
        if x < first.x || x > last.x {
            return 0.0;
        }
        for w in self.points.windows(2) {
            if x >= w[0].x && x <= w[1].x {
                let dx = w[1].x - w[0].x;
                if dx <= 0.0 {
                    return w[0].y;
                }
                let t = (x - w[0].x) / dx;
                return w[0].y + t * (w[1].y - w[0].y);
            }
        }
        last.y
    }

    /// Log-log interpolation, clamped to the end values outside the domain.
    /// Respects absorption-edge discontinuities represented as consecutive duplicate `x` rows:
    /// values strictly below an edge stay on the lower branch, while values at or above the
    /// edge stay on the upper branch (never interpolating across the jump).
    /// Falls back to linear interpolation if a bracketing value is non-positive.
    pub fn eval_loglog_clamped(&self, x: f64) -> f64 {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return 0.0;
        };
        if x <= first.x {
            return first.y;
        }
        if x >= last.x {
            return last.y;
        }
        let i = self
            .points
            .partition_point(|p| p.x <= x)
            .clamp(1, self.points.len() - 1);
        let (a, b) = (self.points[i - 1], self.points[i]);
        if (b.x - a.x).abs() <= 1e-15 {
            return b.y;
        }
        if a.x <= 0.0 || a.y <= 0.0 || b.y <= 0.0 || b.x <= a.x {
            let t = (x - a.x) / (b.x - a.x).max(f64::MIN_POSITIVE);
            return a.y + t * (b.y - a.y);
        }
        let t = (x.ln() - a.x.ln()) / (b.x.ln() - a.x.ln());
        (a.y.ln() + t * (b.y.ln() - a.y.ln())).exp()
    }

    /// Edge-aware Fritsch-Carlson monotone cubic (PCHIP) interpolation in `(ln x, ln y)`.
    ///
    /// Absorption edges encoded as consecutive duplicate `x` values split the table into
    /// edge-free monotone segments so cubic tangents never cross a discontinuity. This
    /// accurately captures the photoelectric-to-Compton crossover curvature in NIST XCOM tables.
    pub fn eval_pchip_loglog_clamped(&self, x: f64) -> f64 {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return 0.0;
        };
        if x <= first.x {
            return first.y;
        }
        if x >= last.x {
            return last.y;
        }
        let i = self
            .points
            .partition_point(|p| p.x <= x)
            .clamp(1, self.points.len() - 1);
        let seg = i - 1;
        let (a, b) = (self.points[seg], self.points[seg + 1]);
        if (b.x - a.x).abs() <= 1e-15 {
            return b.y;
        }
        // Maximal strictly increasing x run containing [seg, seg + 1] with positive y
        let mut lo = seg;
        while lo > 0 && self.points[lo - 1].x < self.points[lo].x && self.points[lo - 1].y > 0.0 {
            lo -= 1;
        }
        let mut hi = seg + 1;
        while hi + 1 < self.points.len()
            && self.points[hi + 1].x > self.points[hi].x
            && self.points[hi + 1].y > 0.0
        {
            hi += 1;
        }
        let run = &self.points[lo..=hi];
        if run.len() < 2 || run.iter().any(|p| p.x <= 0.0 || p.y <= 0.0) {
            return self.eval_loglog_clamped(x);
        }
        let n = run.len();
        let xs: Vec<f64> = run.iter().map(|p| p.x.ln()).collect();
        let ys: Vec<f64> = run.iter().map(|p| p.y.ln()).collect();
        let h: Vec<f64> = (0..n - 1).map(|k| xs[k + 1] - xs[k]).collect();
        let d: Vec<f64> = (0..n - 1).map(|k| (ys[k + 1] - ys[k]) / h[k]).collect();
        let mut m = vec![0.0; n];
        if n == 2 {
            m[0] = d[0];
            m[1] = d[0];
        } else {
            for k in 1..n - 1 {
                if d[k - 1] * d[k] > 0.0 {
                    let w1 = 2.0 * h[k] + h[k - 1];
                    let w2 = h[k] + 2.0 * h[k - 1];
                    m[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
                }
            }
            let end_slope = |h0: f64, h1: f64, d0: f64, d1: f64| -> f64 {
                let s = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
                if s * d0 <= 0.0 {
                    0.0
                } else if d0 * d1 <= 0.0 && s.abs() > 3.0 * d0.abs() {
                    3.0 * d0
                } else {
                    s
                }
            };
            m[0] = end_slope(h[0], h[1], d[0], d[1]);
            m[n - 1] = end_slope(h[n - 2], h[n - 3], d[n - 2], d[n - 3]);
        }
        let local = seg - lo;
        let lx = x.ln();
        let t = ((lx - xs[local]) / h[local]).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let ly = (2.0 * t3 - 3.0 * t2 + 1.0) * ys[local]
            + (t3 - 2.0 * t2 + t) * h[local] * m[local]
            + (-2.0 * t3 + 3.0 * t2) * ys[local + 1]
            + (t3 - t2) * h[local] * m[local + 1];
        ly.exp()
    }

    /// Computes spectrum-weighted average `<response> = int(emission * response dx) / int(emission dx)`.
    pub fn spectral_weighted_average(emission: &TabulatedCurve, response: &TabulatedCurve) -> f64 {
        let Some(first) = emission.points.first() else {
            return 0.0;
        };
        let Some(last) = emission.points.last() else {
            return 0.0;
        };
        let steps = 400usize;
        let dx = (last.x - first.x) / (steps as f64);
        if dx <= 0.0 {
            return 0.0;
        }
        let mut num = 0.0;
        let mut den = 0.0;
        for i in 0..steps {
            let x = first.x + (i as f64 + 0.5) * dx;
            let em = emission.eval_clamped_zero(x).max(0.0);
            let resp = response.eval_clamped_zero(x).max(0.0);
            num += em * resp * dx;
            den += em * dx;
        }
        if den > 0.0 {
            num / den
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectral_weighted_average_matches_constant_response() {
        let em = TabulatedCurve::from_csv(
            "wavelength_nm,rel
380,0.0
420,1.0
480,0.0
",
        )
        .unwrap();
        let resp = TabulatedCurve::from_csv(
            "wavelength_nm,pde
300,0.4
600,0.4
",
        )
        .unwrap();
        let avg = TabulatedCurve::spectral_weighted_average(&em, &resp);
        assert!((avg - 0.4).abs() < 1e-6);
    }

    #[test]
    fn loglog_clamped_never_interpolates_across_k_edge_jump() {
        // Cd K-edge at 26.71 keV (CZT XCOM table values in cm^2/g)
        let curve = TabulatedCurve::from_csv(
            "energy_kev,mu_cm2_g\n\
             20.0,22.10\n\
             26.71,10.12\n\
             26.71,27.76\n\
             30.0,20.57\n",
        )
        .unwrap();
        let below = curve.eval_loglog_clamped(26.70);
        let at_edge = curve.eval_loglog_clamped(26.71);
        let above = curve.eval_loglog_clamped(26.72);
        assert!(
            (below - 10.12).abs() < 0.05,
            "just below K-edge must stay on lower branch: got {below}"
        );
        assert!(
            (at_edge - 27.76).abs() < 1e-9,
            "at K-edge must land on upper branch: got {at_edge}"
        );
        assert!(
            (above - 27.76).abs() < 0.08,
            "just above K-edge must stay on upper branch: got {above}"
        );
    }
}
