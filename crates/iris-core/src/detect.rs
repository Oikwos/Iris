//! Automatic enrichment: parse user-agent into browser/OS/device without any
//! client-side work, so the SDK stays tiny and detection logic lives server-side.

use crate::models::DeviceInfo;

pub fn parse_user_agent(ua: &str) -> DeviceInfo {
    let parser = woothee::parser::Parser::new();
    match parser.parse(ua) {
        Some(r) => DeviceInfo {
            browser: Some(r.name.to_string()),
            browser_version: Some(r.version.to_string()),
            os: Some(r.os.to_string()),
            os_version: Some(r.os_version.to_string()),
            device_type: Some(match r.category {
                "smartphone" => "mobile",
                "mobile" => "mobile",
                "tablet" => "tablet",
                "pc" => "desktop",
                _ => "unknown",
            }.to_string()),
        },
        None => DeviceInfo::default(),
    }
}

/// Classify a UTM/referrer into a channel, mirroring PostHog's default source grouping.
pub fn classify_channel(referrer: Option<&str>, utm_source: Option<&str>) -> String {
    if let Some(src) = utm_source {
        return src.to_lowercase();
    }
    match referrer {
        None | Some("") => "direct".to_string(),
        Some(r) => {
            let r = r.to_lowercase();
            if r.contains("google") || r.contains("bing") || r.contains("duckduckgo") {
                "organic_search".to_string()
            } else if r.contains("facebook") || r.contains("twitter") || r.contains("x.com")
                || r.contains("linkedin") || r.contains("instagram")
            {
                "social".to_string()
            } else {
                "referral".to_string()
            }
        }
    }
}
