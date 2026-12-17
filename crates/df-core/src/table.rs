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
        if a.x <= 0.0 || a.y <= 0.0 || b.y <= 0.0 || b.x <= a.x {
            let t = (x - a.x) / (b.x - a.x).max(f64::MIN_POSITIVE);
            return a.y + t * (b.y - a.y);
        }
        let t = (x.ln() - a.x.ln()) / (b.x.ln() - a.x.ln());
        (a.y.ln() + t * (b.y.ln() - a.y.ln())).exp()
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
}
