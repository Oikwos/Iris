//! Per-project Origin/Referer allowlisting for the public ingestion endpoints
//! (`/capture`, `/batch`, `/replay`, and the `capture` GraphQL mutation).
//!
//! Mirrors the "site verification" every hosted analytics tool (Plausible, PostHog) does:
//! a project registers the browser origins it's embedded on, and ingestion is rejected if the
//! request's Origin/Referer doesn't match one of them. This stops a page on site B from
//! silently posting events under site A's project_id in a visitor's browser.
//!
//! It is NOT a secret: Origin/Referer are just headers, so a non-browser client (curl, a
//! script) can set them to anything. This only raises the bar against browser-context abuse —
//! same limitation every pixel/JS-based analytics tool that does this kind of check has.

/// A project with no registered origins is left open (unconfigured = backwards compatible),
/// matching this codebase's existing pattern for optional features.
pub fn is_origin_allowed(allowed: &[String], origin_header: Option<&str>, referer_header: Option<&str>) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let candidate = origin_header
        .map(|s| s.to_string())
        .or_else(|| referer_header.and_then(origin_from_referer));
    match candidate {
        Some(origin) => allowed.iter().any(|a| a.eq_ignore_ascii_case(&origin)),
        None => false,
    }
}

fn origin_from_referer(referer: &str) -> Option<String> {
    let scheme_end = referer.find("://")?;
    let after_scheme = &referer[scheme_end + 3..];
    let authority_end = after_scheme.find(['/', '?', '#']).unwrap_or(after_scheme.len());
    Some(format!("{}{}", &referer[..scheme_end + 3], &after_scheme[..authority_end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfigured_project_is_open() {
        assert!(is_origin_allowed(&[], None, None));
        assert!(is_origin_allowed(&[], Some("https://anything.example"), None));
    }

    #[test]
    fn matching_origin_header_passes() {
        let allowed = vec!["https://example.com".to_string()];
        assert!(is_origin_allowed(&allowed, Some("https://example.com"), None));
    }

    #[test]
    fn mismatched_origin_header_is_rejected() {
        let allowed = vec!["https://example.com".to_string()];
        assert!(!is_origin_allowed(&allowed, Some("https://evil.com"), None));
    }

    #[test]
    fn falls_back_to_referer_when_origin_missing() {
        let allowed = vec!["https://example.com".to_string()];
        assert!(is_origin_allowed(&allowed, None, Some("https://example.com/page?x=1#frag")));
    }

    #[test]
    fn referer_with_port_is_preserved() {
        let allowed = vec!["http://localhost:5173".to_string()];
        assert!(is_origin_allowed(&allowed, None, Some("http://localhost:5173/app")));
    }

    #[test]
    fn missing_origin_and_referer_is_rejected_once_configured() {
        let allowed = vec!["https://example.com".to_string()];
        assert!(!is_origin_allowed(&allowed, None, None));
    }

    #[test]
    fn subdomain_is_not_implicitly_allowed() {
        let allowed = vec!["https://example.com".to_string()];
        assert!(!is_origin_allowed(&allowed, Some("https://evil.example.com"), None));
    }
}
