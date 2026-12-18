//! A time zone, known by its IANA name.
//!
//! Two zones are equal when their names are equal, so a link such as
//! `Asia/Saigon` stays apart from the zone it points to,
//! `Asia/Ho_Chi_Minh`. A config file saved under either name opens on
//! that name.

use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock, PoisonError};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// A zone and the rules behind it. Each name is loaded once and kept for
/// the life of the process, which the database bounds to a few hundred.
#[derive(Clone, Copy)]
pub struct Zone(&'static Rules);

struct Rules {
    name: &'static str,
    tz: TimeZone,
}

static UTC: Rules = Rules {
    name: "UTC",
    tz: TimeZone::UTC,
};

impl Zone {
    /// The zone with this exact IANA name, or none for a name the time
    /// zone database does not hold. The case must match.
    pub fn get(name: &str) -> Option<Self> {
        static LOADED: OnceLock<Mutex<HashMap<&'static str, Zone>>> = OnceLock::new();
        let mut loaded = LOADED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(&zone) = loaded.get(name) {
            return Some(zone);
        }
        let tz = TimeZone::get(name).ok()?;
        // The database finds a name in any case and reports its own.
        if tz.iana_name() != Some(name) {
            return None;
        }
        let name: &'static str = Box::leak(name.into());
        let zone = Self(Box::leak(Box::new(Rules { name, tz })));
        loaded.insert(name, zone);
        Some(zone)
    }

    pub fn utc() -> Self {
        Self(&UTC)
    }

    pub fn name(self) -> &'static str {
        self.0.name
    }

    pub fn at(self, instant: &Timestamp) -> ZonedDateTime {
        instant.to_zoned_datetime(self.0.tz.clone())
    }
}

impl PartialEq for Zone {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Zone {}

impl Hash for Zone {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name().hash(state);
    }
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Seconds the wall clock shows since midnight, which on a day with a
/// daylight saving change differ from the seconds that have passed.
pub fn seconds_since_midnight(local: &ZonedDateTime) -> i32 {
    i32::from(local.hour()) * 3600 + i32::from(local.minute()) * 60 + i32::from(local.second())
}

/// Zones and times for tests that name them.
#[cfg(test)]
pub(crate) mod testing {
    // Cargo.toml [lints.clippy] says why tests relax the panic lints.
    #![allow(clippy::panic)]

    use jiff::{Timestamp, ZonedDateTime, civil};

    use super::Zone;

    pub fn zone(name: &str) -> Zone {
        Zone::get(name).unwrap_or_else(|| panic!("no zone named {name}"))
    }

    /// The instant a UTC clock reads this time.
    pub fn instant(year: i16, month: i8, day: i8, hour: i8, minute: i8, second: i8) -> Timestamp {
        Zone::utc()
            .date_time(year, month, day, hour, minute, second)
            .timestamp()
    }

    impl Zone {
        /// The local time in this zone at a wall clock reading that
        /// occurs exactly once.
        pub fn date_time(
            self,
            year: i16,
            month: i8,
            day: i8,
            hour: i8,
            minute: i8,
            second: i8,
        ) -> ZonedDateTime {
            let wall = civil::date(year, month, day).at(hour, minute, second, 0);
            self.0
                .tz
                .to_ambiguous_zoned_datetime(wall)
                .unambiguous()
                .unwrap_or_else(|_| {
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

    /// A zone follows the rules in force, not the rules of an older
    /// database.
    ///
    /// Given: Vancouver, where British Columbia kept summer time from
    /// November 2026, so the winter offset stays UTC-7.
    /// When: the local time in Vancouver is read in December 2026.
    /// Then: the offset is seven hours behind UTC.
    ///
    /// Why it matters: a database from before the change shows every
    /// clock in the province one hour behind.
    #[test]
    fn a_zone_follows_the_rules_in_force() {
        // Given:
        let vancouver = testing::zone("America/Vancouver");

        // When:
        let local = vancouver.at(&testing::instant(2026, 12, 17, 12, 0, 0));

        // Then:
        assert_eq!(local.offset().seconds(), -7 * 3600);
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
