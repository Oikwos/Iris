//! Auto-downloads a free GeoIP database on first boot (and refreshes it weekly) so
//! self-hosters get IP geolocation for free without ever creating a MaxMind account or
//! juggling a license key. Sourced from sapics/ip-location-db, a community mirror that
//! republishes GeoLite2-derived `.mmdb` files on a stable, unauthenticated URL. Set
//! `GEOIP_DB_PATH` to point at your own file instead (e.g. an official combined MaxMind
//! database) to skip this entirely.

use std::path::Path;
use std::time::{Duration, SystemTime};

const CACHE_DIR: &str = "data/geoip";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const RELEASE_BASE: &str = "https://github.com/sapics/ip-location-db/releases/download/latest";
const FILES: [&str; 2] = ["geolite2-city-ipv4.mmdb", "geolite2-city-ipv6.mmdb"];

/// Returns the mmdb paths `GeoLookup` should open. If `configured` is non-empty, it's
/// used as-is (auto-download is skipped entirely). Otherwise, refreshes the cached
/// databases as needed and returns whichever ones are present on disk afterward — a
/// failed download for one family doesn't prevent using the other.
pub async fn resolve_paths(configured: &str) -> Vec<String> {
    if !configured.is_empty() {
        return vec![configured.to_string()];
    }

    if let Err(e) = std::fs::create_dir_all(CACHE_DIR) {
        tracing::warn!("couldn't create {CACHE_DIR} for GeoIP auto-download: {e}");
        return Vec::new();
    }

    let mut paths = Vec::new();
    for file in FILES {
        let path = format!("{CACHE_DIR}/{file}");
        if needs_refresh(&path) {
            match download(file, &path).await {
                Ok(()) => tracing::info!("downloaded GeoIP database {file}"),
                Err(e) => tracing::warn!("couldn't auto-download GeoIP database {file}: {e}"),
            }
        }
        if Path::new(&path).exists() {
            paths.push(path);
        }
    }
    paths
}

fn needs_refresh(path: &str) -> bool {
    match std::fs::metadata(path).and_then(|m| m.modified()) {
        Ok(modified) => SystemTime::now().duration_since(modified).map(|age| age > MAX_AGE).unwrap_or(true),
        Err(_) => true,
    }
}

async fn download(file: &str, path: &str) -> anyhow::Result<()> {
    let url = format!("{RELEASE_BASE}/{file}");
    let bytes = reqwest::get(&url).await?.error_for_status()?.bytes().await?;
    // Write to a temp file and rename into place so a failed/partial download never
    // clobbers a previously-good cached database.
    let tmp_path = format!("{path}.tmp");
    std::fs::write(&tmp_path, &bytes)?;
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}
