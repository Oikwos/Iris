//! Funnel & retention math over already-fetched event rows.
//! Storage layer fetches raw (distinct_id, event, timestamp) rows;
//! this module is pure computation so it's independently testable.

use chrono::{DateTime, Utc};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct EventRow {
    pub distinct_id: String,
    pub event: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FunnelStep {
    pub event: String,
    pub count: u64,
    pub conversion_rate: f64,
}

/// Ordered funnel: for each user, must hit steps in order (not necessarily contiguous).
pub fn compute_funnel(rows: &[EventRow], steps: &[String]) -> Vec<FunnelStep> {
    let mut per_user: HashMap<&str, Vec<&EventRow>> = HashMap::new();
    for r in rows {
        per_user.entry(r.distinct_id.as_str()).or_default().push(r);
    }
    for v in per_user.values_mut() {
        v.sort_by_key(|r| r.timestamp);
    }

    let mut reached = vec![0u64; steps.len()];
    for events in per_user.values() {
        let mut step_idx = 0;
        for e in events.iter() {
            if step_idx >= steps.len() {
                break;
            }
            if e.event == steps[step_idx] {
                reached[step_idx] += 1;
                step_idx += 1;
            }
        }
    }

    let base = reached.first().copied().unwrap_or(0).max(1);
    steps
        .iter()
        .zip(reached.iter())
        .map(|(name, &count)| FunnelStep {
            event: name.clone(),
            count,
            conversion_rate: count as f64 / base as f64,
        })
        .collect()
}

/// N-day retention: of users active on day 0, what fraction returned on day `offset`.
pub fn compute_retention(rows: &[EventRow], max_days: i64) -> Vec<(i64, f64)> {
    let mut first_seen: HashMap<&str, DateTime<Utc>> = HashMap::new();
    for r in rows {
        first_seen
            .entry(r.distinct_id.as_str())
            .and_modify(|t| { if r.timestamp < *t { *t = r.timestamp; } })
            .or_insert(r.timestamp);
    }
    let cohort_size = first_seen.len().max(1);

    (0..=max_days)
        .map(|day| {
            let mut returned = 0usize;
            for (uid, start) in &first_seen {
                let target_start = *start + chrono::Duration::days(day);
                let target_end = target_start + chrono::Duration::days(1);
                if rows.iter().any(|r| {
                    r.distinct_id == *uid && r.timestamp >= target_start && r.timestamp < target_end
                }) {
                    returned += 1;
                }
            }
            (day, returned as f64 / cohort_size as f64)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn row(user: &str, event: &str, hour: i64) -> EventRow {
        EventRow {
            distinct_id: user.to_string(),
            event: event.to_string(),
            timestamp: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap() + chrono::Duration::hours(hour),
        }
    }

    #[test]
    fn funnel_drops_off() {
        let rows = vec![
            row("a", "viewed", 0), row("a", "signed_up", 1), row("a", "purchased", 2),
            row("b", "viewed", 0), row("b", "signed_up", 1),
            row("c", "viewed", 0),
        ];
        let steps = vec!["viewed".to_string(), "signed_up".to_string(), "purchased".to_string()];
        let out = compute_funnel(&rows, &steps);
        assert_eq!(out[0].count, 3);
        assert_eq!(out[1].count, 2);
        assert_eq!(out[2].count, 1);
    }
}
