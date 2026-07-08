//! Session ID / boundary helpers. Session boundary = 30 min of inactivity, PostHog default.

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

pub const SESSION_TIMEOUT_MINUTES: i64 = 30;

pub fn new_session_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn is_session_expired(last_activity: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now - last_activity > Duration::minutes(SESSION_TIMEOUT_MINUTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_after_timeout() {
        let now = Utc::now();
        assert!(!is_session_expired(now, now));
        assert!(is_session_expired(now - Duration::minutes(31), now));
        assert!(!is_session_expired(now - Duration::minutes(29), now));
    }
}
