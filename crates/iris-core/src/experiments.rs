//! A/B/n variant assignment: deterministic weighted bucketing on the same
//! FNV-1a hash used by feature flags, so assignment is stable per user.

use crate::flags::bucket;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variant {
    pub name: String,
    pub weight: f64,
}

/// Pick a variant for `distinct_id` given weights (need not sum to 100; normalized).
pub fn assign_variant(experiment_key: &str, distinct_id: &str, variants: &[Variant]) -> Option<String> {
    if variants.is_empty() {
        return None;
    }
    let total: f64 = variants.iter().map(|v| v.weight).sum();
    if total <= 0.0 {
        return Some(variants[0].name.clone());
    }
    let point = bucket(experiment_key, distinct_id) / 100.0 * total;
    let mut acc = 0.0;
    for v in variants {
        acc += v.weight;
        if point < acc {
            return Some(v.name.clone());
        }
    }
    Some(variants.last().unwrap().name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_assignment() {
        let variants = vec![Variant { name: "control".into(), weight: 50.0 }, Variant { name: "treatment".into(), weight: 50.0 }];
        let a = assign_variant("exp1", "user1", &variants);
        let b = assign_variant("exp1", "user1", &variants);
        assert_eq!(a, b);
    }

    #[test]
    fn distributes_across_variants() {
        let variants = vec![Variant { name: "control".into(), weight: 50.0 }, Variant { name: "treatment".into(), weight: 50.0 }];
        let mut counts = std::collections::HashMap::new();
        for i in 0..200 {
            let v = assign_variant("exp1", &format!("user{i}"), &variants).unwrap();
            *counts.entry(v).or_insert(0) += 1;
        }
        assert_eq!(counts.len(), 2);
    }
}
