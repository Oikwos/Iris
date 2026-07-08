//! Feature flag rollout evaluation. Consistent hashing on (flag_key, distinct_id)
//! so the same user always gets the same bucket without storing per-user state.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureFlag {
    pub key: String,
    pub project_id: String,
    pub active: bool,
    pub rollout_percentage: f64,
}

/// Hash (key, distinct_id) into [0, 100) deterministically.
pub fn bucket(flag_key: &str, distinct_id: &str) -> f64 {
    let input = format!("{flag_key}:{distinct_id}");
    let hash = simple_hash(input.as_bytes());
    (hash % 10_000) as f64 / 100.0
}

fn simple_hash(bytes: &[u8]) -> u64 {
    // FNV-1a — deterministic, no external dep needed for this.
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn is_enabled(flag: &FeatureFlag, distinct_id: &str) -> bool {
    if !flag.active {
        return false;
    }
    bucket(&flag.key, distinct_id) < flag.rollout_percentage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_bucket() {
        assert_eq!(bucket("f1", "u1"), bucket("f1", "u1"));
    }

    #[test]
    fn zero_rollout_disables_everyone() {
        let flag = FeatureFlag { key: "f".into(), project_id: "p".into(), active: true, rollout_percentage: 0.0 };
        assert!(!is_enabled(&flag, "anyone"));
    }

    #[test]
    fn full_rollout_enables_everyone() {
        let flag = FeatureFlag { key: "f".into(), project_id: "p".into(), active: true, rollout_percentage: 100.0 };
        assert!(is_enabled(&flag, "anyone"));
    }

    #[test]
    fn inactive_flag_always_disabled() {
        let flag = FeatureFlag { key: "f".into(), project_id: "p".into(), active: false, rollout_percentage: 100.0 };
        assert!(!is_enabled(&flag, "anyone"));
    }
}
