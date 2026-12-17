//! Pre-submit memory estimate for study jobs.
//!
//! The per-event cost is a conservative HEURISTIC, not a measurement (ÖLÇÜLMEDİ): it is meant
//! to turn "process dies with OOM" into a clear 422 before the job starts.
use serde_json::{json, Value};

/// Assumed peak bytes per primary event across transport, sensor and electronics artifacts.
pub const BYTES_PER_EVENT: f64 = 16.0 * 1024.0;
/// Share of installed RAM a single job may use before it is refused.
pub const LIMIT_FRACTION: f64 = 0.5;
/// Share of the limit above which the reply carries a warning.
pub const WARN_FRACTION: f64 = 0.5;

pub enum Verdict {
    Ok(Value),
    Refuse(String),
}

pub fn check(events: usize, ram_total_gb: f64) -> Verdict {
    let est = events as f64 * BYTES_PER_EVENT;
    let limit = ram_total_gb * LIMIT_FRACTION * 1024.0_f64.powi(3);
    let mut info = json!({
        "estimated_mb": (est / 1048576.0).ceil(),
        "limit_mb": (limit / 1048576.0).floor(),
        "heuristic": true,
    });
    if est > limit {
        return Verdict::Refuse(format!(
            "estimated memory {:.0} MB for {events} events exceeds the limit of {:.0} MB \
             ({:.0}% of {ram_total_gb} GB RAM); reduce source.events or split the run",
            est / 1048576.0,
            limit / 1048576.0,
            LIMIT_FRACTION * 100.0
        ));
    }
    if est > limit * WARN_FRACTION {
        info["warning"] = json!("estimated memory is above half of the per-job limit");
    }
    Verdict::Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_ok_mid_warns_huge_refused() {
        assert!(matches!(check(1_000, 16.0), Verdict::Ok(v) if v.get("warning").is_none()));
        assert!(matches!(check(400_000, 16.0), Verdict::Ok(v) if v.get("warning").is_some()));
        assert!(matches!(check(10_000_000, 16.0), Verdict::Refuse(m) if m.contains("reduce")));
    }

    #[test]
    fn extreme_inputs_never_panic() {
        // usize::MAX events, zero/NaN/negative RAM: refuse or ok, never panic
        assert!(matches!(check(usize::MAX, 16.0), Verdict::Refuse(_)));
        assert!(matches!(check(1, 0.0), Verdict::Refuse(_)));
        assert!(matches!(check(0, 16.0), Verdict::Ok(_)));
        let _ = check(1, f64::NAN);
        let _ = check(1, -4.0);
    }
}
