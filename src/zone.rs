//! A time zone, known by its IANA name.
//!
//! Two zones are equal when their names are equal, so a link such as
//! `Asia/Saigon` stays apart from the zone it points to,
//! `Asia/Ho_Chi_Minh`. A config file saved under either name opens on
//! that name.

use std::fmt;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Zone(Tz);

impl Zone {
    /// The zone with this exact IANA name, or none for a name the time
    /// zone database does not hold. The case must match.
    pub fn get(name: &str) -> Option<Self> {
        name.parse().ok().map(Self)
    }

    pub fn utc() -> Self {
        Self(Tz::UTC)
    }

    pub fn name(self) -> &'static str {
        self.0.name()
    }

    pub fn at(self, instant: &DateTime<Utc>) -> DateTime<Tz> {
        instant.with_timezone(&self.0)
    }
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Zones and local times for tests that name them.
#[cfg(test)]
pub(crate) mod testing {
    // Cargo.toml [lints.clippy] says why tests relax the panic lints.
    #![allow(clippy::panic)]

    use chrono::{DateTime, TimeZone};
    use chrono_tz::Tz;

    use super::Zone;

    pub fn zone(name: &str) -> Zone {
        Zone::get(name).unwrap_or_else(|| panic!("no zone named {name}"))
    }

    impl Zone {
        /// The local time in this zone at a wall clock reading that
        /// occurs exactly once.
        pub fn date_time(
            self,
            year: i32,
            month: u32,
            day: u32,
            hour: u32,
            minute: u32,
            second: u32,
        ) -> DateTime<Tz> {
            self.0
                .with_ymd_and_hms(year, month, day, hour, minute, second)
                .single()
                .unwrap_or_else(|| {
                    panic!("{year}-{month}-{day} {hour}:{minute} is not one time in {self:?}")
                })
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// A zone named in the database comes back under the same name.
    ///
    /// Given: a zone name, a link name, a fixed offset name and UTC.
    /// When: each is looked up.
    /// Then: each zone reports the name it was looked up by.
    ///
    /// Why it matters: the config file stores the name, so a zone that
    /// reports another name saves a different city than the one shown.
    #[test]
    fn a_zone_keeps_the_name_it_was_found_by() {
        for name in ["Asia/Tokyo", "Asia/Saigon", "Etc/GMT+5", "UTC"] {
            // When:
            let zone = Zone::get(name).expect("the database holds the name");

            // Then:
            assert_eq!(zone.name(), name);
        }
    }

    /// A link and the zone it points to are two zones.
    ///
    /// Given: `Asia/Saigon`, a link to `Asia/Ho_Chi_Minh`.
    /// When: the two are compared.
    /// Then: they are not equal.
    ///
    /// Why it matters: the wall marks the main clock's own city with
    /// `---`, and a favourite saved under the link is another city.
    #[test]
    fn a_link_is_not_equal_to_the_zone_it_points_to() {
        // Given:
        let link = Zone::get("Asia/Saigon").unwrap();
        let target = Zone::get("Asia/Ho_Chi_Minh").unwrap();

        // When, then:
        assert_ne!(link, target);
        assert_eq!(link, Zone::get("Asia/Saigon").unwrap());
    }

    /// A name with the wrong case, or no zone behind it, finds nothing.
    ///
    /// Given: a lower-case zone name and a made-up name.
    /// When: each is looked up.
    /// Then: neither finds a zone.
    ///
    /// Why it matters: a config file with a misspelt zone reports the
    /// city as unknown instead of opening on a zone it did not name.
    #[test]
    fn a_name_with_the_wrong_case_or_no_zone_finds_nothing() {
        for name in ["asia/tokyo", "Mars/Olympus_Mons"] {
            // When, then:
            assert_eq!(Zone::get(name), None, "{name}");
        }
    }
}
