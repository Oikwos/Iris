//! IP -> location enrichment via local MaxMind-format City databases, so visitor
//! geolocation stays self-hosted instead of shipping IPs to a third-party API. No
//! database is mandatory: without one configured (or if none can be read), lookups
//! just return an empty `GeoInfo` instead of failing server startup.

use std::net::IpAddr;

use maxminddb::geoip2;

use crate::models::GeoInfo;

pub struct GeoLookup {
    readers: Vec<maxminddb::Reader<Vec<u8>>>,
}

impl GeoLookup {
    /// Opens every readable mmdb in `paths` (skipping ones that don't exist or fail to
    /// parse). Supports both a single combined IPv4+IPv6 database (one path) and a
    /// per-address-family split (one path per family, e.g. sapics/ip-location-db's
    /// `geolite2-city-ipv4.mmdb` + `geolite2-city-ipv6.mmdb`) — `lookup` just tries each
    /// reader in order and returns the first match.
    pub fn open(paths: &[String]) -> Self {
        let readers = paths
            .iter()
            .filter(|p| !p.is_empty())
            .filter_map(|p| maxminddb::Reader::open_readfile(p).ok())
            .collect();
        Self { readers }
    }

    pub fn is_loaded(&self) -> bool {
        !self.readers.is_empty()
    }

    pub fn lookup(&self, ip: &str) -> GeoInfo {
        let Ok(addr) = ip.parse::<IpAddr>() else { return GeoInfo::default() };
        for reader in &self.readers {
            let Ok(result) = reader.lookup(addr) else { continue };
            let Ok(Some(city)) = result.decode::<geoip2::City>() else { continue };
            return GeoInfo {
                country_code: city.country.iso_code.map(String::from),
                country_name: city.country.names.english.map(String::from),
                city: city.city.names.english.map(String::from),
                region: city.subdivisions.first().and_then(|s| s.names.english).map(String::from),
                latitude: city.location.latitude,
                longitude: city.location.longitude,
            };
        }
        GeoInfo::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_database_returns_empty_geo() {
        let geo = GeoLookup::open(&[]);
        assert!(!geo.is_loaded());
        assert_eq!(geo.lookup("8.8.8.8"), GeoInfo::default());
    }

    #[test]
    fn missing_files_return_empty_geo() {
        let geo = GeoLookup::open(&["/nonexistent/GeoLite2-City.mmdb".to_string(), String::new()]);
        assert!(!geo.is_loaded());
        assert_eq!(geo.lookup("8.8.8.8"), GeoInfo::default());
    }

    #[test]
    fn invalid_ip_returns_empty_geo() {
        let geo = GeoLookup::open(&[]);
        assert_eq!(geo.lookup("not-an-ip"), GeoInfo::default());
    }
}
