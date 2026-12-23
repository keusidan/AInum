//! `/effort`: the thinking depth as four steps over the speed ⇔ accuracy setting (`thinking`, `effort`).
//!
//! The steps follow where requests change: below 0.25 thinking is off, below 0.35 a model is asked for `low`,
//! below 0.5 for `medium`, below 0.85 for `high`, and above that for `max` (see `ThinkingConfig::effort_for`
//! and `is_on`).

use crate::settings::Settings;

/// The steps, in the order a key goes through them.
pub const LEVELS: [&str; 5] = ["off", "low", "medium", "high", "max"];

/// The step [thinking] and [effort] are at.
pub fn level(thinking: bool, effort: f64) -> &'static str {
    if !thinking || effort < 0.25 {
        "off"
    } else if effort < 0.35 {
        "low"
    } else if effort < 0.5 {
        "medium"
    } else if effort < 0.85 {
        "high"
    } else {
        "max"
    }
}

/// Moves [s] to step [name] (any case); false for a word that is no step.
pub fn set(s: &mut Settings, name: &str) -> bool {
    let effort = match name.trim().to_ascii_lowercase().as_str() {
        "off" => {
            s.thinking = false;
            return true;
        }
        "low" => 0.3,
        "medium" | "mid" => 0.42,
        "high" => 0.7,
        "max" => 0.95,
        _ => return false,
    };
    s.thinking = true;
    s.effort = effort;
    true
}

/// The step after [current], back to `off` after `max`.
pub fn next(current: &str) -> &'static str {
    let i = LEVELS.iter().position(|l| *l == current).unwrap_or(0);
    LEVELS[(i + 1) % LEVELS.len()]
}

/// What `/effort [step]` does and says.
pub fn command(s: &mut Settings, rest: &str) -> Result<String, String> {
    if !rest.trim().is_empty() && !set(s, rest) {
        return Err(format!("No step \"{}\" (off / low / medium / high / max)", rest.trim()));
    }
    let now = level(s.thinking, s.effort);
    Ok(if rest.trim().is_empty() {
        format!("Effort {now}  (off / low / medium / high / max: /effort <step>)")
    } else {
        format!("Effort → {now}  (for this run only)")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_follow_the_speed_accuracy_setting_and_go_round() {
        let mut s = Settings::default();
        for l in LEVELS {
            assert!(set(&mut s, l));
            assert_eq!(level(s.thinking, s.effort), l);
        }
        assert!(set(&mut s, "HIGH"));
        assert_eq!(level(s.thinking, s.effort), "high");
        assert!(!set(&mut s, "fast"));
        assert_eq!(next("low"), "medium");
        assert_eq!((next("off"), next("max")), ("low", "off"));
        assert_eq!(level(true, 0.6), "high", "the default is high");
        assert!(command(&mut s, "fast").is_err());
        assert!(command(&mut s, "max").unwrap().contains("Effort → max"));
        assert!(command(&mut s, "").unwrap().starts_with("Effort max"));
    }
}
