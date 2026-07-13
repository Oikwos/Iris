//! IP -> location enrichment via a local MaxMind GeoLite2/GeoIP2 City database, so
//! visitor geolocation stays self-hosted instead of shipping IPs to a third-party API.
//! The database is optional: without one configured (or if it can't be read), lookups
//! just return an empty `GeoInfo` instead of failing server startup.

use std::net::IpAddr;

use maxminddb::geoip2;

use crate::models::GeoInfo;

pub struct GeoLookup {
    reader: Option<maxminddb::Reader<Vec<u8>>>,
}

impl GeoLookup {
    /// Loads an mmdb file from `path`. An empty path or an unreadable file both result
    /// in a lookup table that always returns empty `GeoInfo`.
    pub fn open(path: &str) -> Self {
        if path.is_empty() {
            return Self { reader: None };
        }
        Self { reader: maxminddb::Reader::open_readfile(path).ok() }
    }

    pub fn is_loaded(&self) -> bool {
        self.reader.is_some()
    }

    pub fn lookup(&self, ip: &str) -> GeoInfo {
        let Some(reader) = &self.reader else { return GeoInfo::default() };
        let Ok(addr) = ip.parse::<IpAddr>() else { return GeoInfo::default() };
        let Ok(result) = reader.lookup(addr) else { return GeoInfo::default() };
        let Ok(Some(city)) = result.decode::<geoip2::City>() else { return GeoInfo::default() };

        GeoInfo {
            country_code: city.country.iso_code.map(String::from),
            country_name: city.country.names.english.map(String::from),
            city: city.city.names.english.map(String::from),
            region: city.subdivisions.first().and_then(|s| s.names.english).map(String::from),
            latitude: city.location.latitude,
            longitude: city.location.longitude,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_database_returns_empty_geo() {
        let geo = GeoLookup::open("");
        assert!(!geo.is_loaded());
        assert_eq!(geo.lookup("8.8.8.8"), GeoInfo::default());
    }

    #[test]
    fn missing_file_returns_empty_geo() {
        let geo = GeoLookup::open("/nonexistent/GeoLite2-City.mmdb");
        assert!(!geo.is_loaded());
        assert_eq!(geo.lookup("8.8.8.8"), GeoInfo::default());
    }

    #[test]
    fn invalid_ip_returns_empty_geo() {
        let geo = GeoLookup::open("");
        assert_eq!(geo.lookup("not-an-ip"), GeoInfo::default());
    }
}
