//! # Timezone catalogue and solar arithmetic.
//!
//! The city catalogue is generated data: `data/cities.tsv` derives
//! from GeoNames through the `gen_cities` binary (the `gen-cities`
//! recipe) and is embedded at compile time. One row is one city with
//! its state, country, coordinates, population, and IANA timezone. The
//! file is sorted by population, so the catalogue's index order is
//! already a relevance order.
//!
//! `data/zone_names.tsv` carries the curated phrases a zone is known
//! by ("Eastern Time", "AKST", "Hawaii"), which no dump provides.
//!
//! Every string field borrows from the embedded files (`include_str!`
//! data is `'static`), so the only startup allocation is the entry
//! vector itself.

use std::collections::HashMap;
use std::sync::OnceLock;

use chrono::offset::Offset;
use chrono::{DateTime, Datelike, Timelike};
use chrono_tz::Tz;

use crate::zone::Zone;

const CITIES_TSV: &str = include_str!("../data/cities.tsv");
const ZONE_NAMES_TSV: &str = include_str!("../data/zone_names.tsv");

/// One city row of the generated catalogue.
#[derive(Debug)]
pub struct TimezoneEntry {
    /// Display name shown in the City column (e.g. "Boston").
    pub city: &'static str,
    /// ASCII transliteration when it differs from `city` (e.g.
    /// "Sao Paulo"), empty otherwise. Search-only.
    pub ascii: &'static str,
    /// State, province, or prefecture. Empty when GeoNames has no
    /// first-level division for the row.
    pub admin1: &'static str,
    /// Country or territory (e.g. "United States").
    pub country: &'static str,
    /// ISO 3166 two-letter country code.
    pub cc: &'static str,
    pub tz: Zone,
    /// Where the city is. Drives the day/night colouring via
    /// [`is_daytime_at_coordinates`]: for high-latitude cities the
    /// daylight window varies dramatically by season. `None` for a
    /// fixed offset, which is not a place and so has no sunrise.
    pub coordinates: Option<Coordinates>,
    /// GeoNames population: the ranking signal for search and for
    /// the one-representative-per-zone lookups.
    pub population: u64,
}

impl TimezoneEntry {
    /// True for a UTC offset with no place behind it. Such a row has no
    /// sunrise, and it never observes daylight saving.
    pub fn is_fixed_offset(&self) -> bool {
        self.coordinates.is_none()
    }
}

/// A position in degrees: latitude positive north, longitude positive
/// east.
#[derive(Debug, Clone, Copy)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

/// The full city catalogue, parsed from the embedded TSV once.
///
/// A row that fails to parse is skipped. The
/// `every_data_row_parses_into_the_catalogue` test turns any skip
/// into a loud failure, which the `panic` lint forbids expressing
/// here directly.
pub fn all_timezones() -> &'static [TimezoneEntry] {
    static CATALOGUE: OnceLock<Vec<TimezoneEntry>> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        data_rows(CITIES_TSV)
            .filter_map(parse_city_row)
            .chain(fixed_offset_entries())
            .collect()
    })
}

/// Data lines of an embedded TSV: comment and blank lines skipped.
fn data_rows(tsv: &'static str) -> impl Iterator<Item = &'static str> {
    tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty())
}

/// Parses one `name  ascii  admin1  country  cc  lat  lon  pop  tz` row.
fn parse_city_row(line: &'static str) -> Option<TimezoneEntry> {
    let mut cols = line.split('\t');
    let city = cols.next()?;
    let ascii = cols.next()?;
    let admin1 = cols.next()?;
    let country = cols.next()?;
    let cc = cols.next()?;
    let latitude: f64 = cols.next()?.parse().ok()?;
    let longitude: f64 = cols.next()?.parse().ok()?;
    let coordinates = Some(Coordinates {
        latitude,
        longitude,
    });
    let population: u64 = cols.next()?.parse().ok()?;
    let tz = Zone::get(cols.next()?)?;
    Some(TimezoneEntry {
        city,
        ascii,
        admin1,
        country,
        cc,
        tz,
        coordinates,
        population,
    })
}

/// A curated search phrase for a zone ("Eastern Time", "HST").
///
/// `display_in_results` marks area names ("Hawaii") that the table
/// may show in place of the city when the phrase is what matched.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SupplementalSearchTerm {
    pub raw: &'static str,
    pub display_in_results: bool,
}

/// Curated phrases for `tz` from the embedded `zone_names.tsv`.
/// Empty for a zone with no curated names.
pub(crate) fn zone_search_terms(tz: Zone) -> &'static [SupplementalSearchTerm] {
    static TERMS: OnceLock<HashMap<Zone, Vec<SupplementalSearchTerm>>> = OnceLock::new();
    let by_zone = TERMS.get_or_init(|| {
        let mut map: HashMap<Zone, Vec<SupplementalSearchTerm>> = HashMap::new();
        for line in data_rows(ZONE_NAMES_TSV) {
            let mut cols = line.split('\t');
            let (Some(zone), Some(raw), Some(display)) = (cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let Some(zone) = Zone::get(zone) else {
                continue;
            };
            map.entry(zone).or_default().push(SupplementalSearchTerm {
                raw,
                display_in_results: display == "1",
            });
        }
        map
    });
    by_zone.get(&tz).map(Vec::as_slice).unwrap_or(&[])
}

const CITY_ALIASES_TSV: &str = include_str!("../data/city_aliases.tsv");

/// Curated aliases for one city: nicknames ("SF"), exonyms
/// ("Cologne"), renames ("Bangalore"), and nearby landmarks below the
/// catalogue's population threshold ("Petra"). Search-only. The state
/// is part of the key, because a name and a country can name several
/// cities, as Washington does in the US.
pub(crate) fn city_search_aliases(entry: &TimezoneEntry) -> &'static [&'static str] {
    type CityKey = (&'static str, &'static str, &'static str);
    static ALIASES: OnceLock<HashMap<CityKey, Vec<&'static str>>> = OnceLock::new();
    let by_city = ALIASES.get_or_init(|| {
        let mut map: HashMap<CityKey, Vec<&'static str>> = HashMap::new();
        for line in data_rows(CITY_ALIASES_TSV) {
            let mut cols = line.split('\t');
            let (Some(alias), Some(name), Some(admin1), Some(cc)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            map.entry((name, admin1, cc)).or_default().push(alias);
        }
        map
    });
    by_city
        .get(&(entry.city, entry.admin1, entry.cc))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Search aliases for a country: abbreviations and endonyms that the
/// GeoNames canonical names do not carry. Search-only, the table
/// shows the canonical name.
pub(crate) fn country_search_aliases(country: &str) -> &'static [&'static str] {
    match country {
        "United States" => &["US", "USA", "United States of America", "America"],
        "United Kingdom" => &["UK", "GB", "Britain", "Great Britain"],
        "United Arab Emirates" => &["UAE", "Emirates"],
        "New Zealand" => &["NZ", "Aotearoa"],
        "South Africa" => &["SA", "RSA"],
        "China" => &["PRC", "People's Republic of China"],
        "South Korea" => &["ROK", "Korea", "Republic of Korea"],
        "North Korea" => &["DPRK", "Democratic People's Republic of Korea"],
        "Brazil" => &["Brasil"],
        "Spain" => &["Espana", "Espa\u{f1}a"],
        "Germany" => &["Deutschland"],
        "Japan" => &["Nippon", "Nihon"],
        "Russia" => &["Rossiya", "Russian Federation"],
        _ => &[],
    }
}

/// The fixed UTC offsets, as display name and the zone that serves it.
///
/// The IANA names invert the sign, so `UTC-5` is served by `Etc/GMT+5`.
/// The name here is the one the user sees and the one the config file
/// stores, so the inverted form never leaves this table.
/// `a_fixed_offset_row_reports_the_offset_its_name_claims` checks every
/// pair against the real offset.
const FIXED_OFFSETS: &[(&str, &str)] = &[
    ("UTC+14", "Etc/GMT-14"),
    ("UTC+13", "Etc/GMT-13"),
    ("UTC+12", "Etc/GMT-12"),
    ("UTC+11", "Etc/GMT-11"),
    ("UTC+10", "Etc/GMT-10"),
    ("UTC+9", "Etc/GMT-9"),
    ("UTC+8", "Etc/GMT-8"),
    ("UTC+7", "Etc/GMT-7"),
    ("UTC+6", "Etc/GMT-6"),
    ("UTC+5", "Etc/GMT-5"),
    ("UTC+4", "Etc/GMT-4"),
    ("UTC+3", "Etc/GMT-3"),
    ("UTC+2", "Etc/GMT-2"),
    ("UTC+1", "Etc/GMT-1"),
    ("UTC", "UTC"),
    ("UTC-1", "Etc/GMT+1"),
    ("UTC-2", "Etc/GMT+2"),
    ("UTC-3", "Etc/GMT+3"),
    ("UTC-4", "Etc/GMT+4"),
    ("UTC-5", "Etc/GMT+5"),
    ("UTC-6", "Etc/GMT+6"),
    ("UTC-7", "Etc/GMT+7"),
    ("UTC-8", "Etc/GMT+8"),
    ("UTC-9", "Etc/GMT+9"),
    ("UTC-10", "Etc/GMT+10"),
    ("UTC-11", "Etc/GMT+11"),
    ("UTC-12", "Etc/GMT+12"),
];

fn fixed_offset_entries() -> impl Iterator<Item = TimezoneEntry> {
    FIXED_OFFSETS.iter().filter_map(|&(city, zone)| {
        Some(TimezoneEntry {
            city,
            ascii: "",
            admin1: "",
            country: "",
            cc: "",
            tz: Zone::get(zone)?,
            coordinates: None,
            population: 0,
        })
    })
}

/// Catalogue index of the most populous city of each zone, in
/// catalogue (population) order. This is the unsearched browse list.
///
/// A fixed offset is left out: browsing lists places, and 27 offsets
/// among the zones would bury them.
pub fn zone_representatives() -> &'static [usize] {
    static REPS: OnceLock<Vec<usize>> = OnceLock::new();
    REPS.get_or_init(|| {
        let mut seen = std::collections::HashSet::new();
        all_timezones()
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_fixed_offset())
            .filter(|(_, e)| seen.insert(e.tz))
            .map(|(i, _)| i)
            .collect()
    })
}

/// Continent-level region derived from the IANA identifier, e.g.
/// "America" for `America/New_York`. Search-only.
pub(crate) fn region_of(tz: Zone) -> &'static str {
    tz.name().split('/').next().unwrap_or("")
}

/// Returns `(sunrise, sunset)` as fractional hours of solar time, a
/// window centred on solar noon at 12:00, using a simplified
/// solar-position model. [`sun_times`] moves it onto a local clock.
///
/// Inputs:
/// - `latitude_deg`: positive = north, negative = south
/// - `day_of_year`: 1..=366 (e.g. from `chrono::Datelike::ordinal`)
///
/// Polar regions:
/// - Polar day → returns `(0.0, 24.0)` (sun never sets)
/// - Polar night → returns `(12.0, 12.0)` (the sun never rises, an empty window)
pub(crate) fn sun_window(latitude_deg: f64, day_of_year: u32) -> (f64, f64) {
    use std::f64::consts::PI;

    let lat = latitude_deg.to_radians();
    // Cooper's formula for solar declination, accurate to within ~0.5°.
    // The 365.0 denominator ignores leap years, introducing a ~1-day phase
    // error that's negligible for a binary day/night decision.
    let declination =
        (-23.44_f64).to_radians() * (2.0 * PI / 365.0 * (day_of_year as f64 + 10.0)).cos();

    // Hour angle of sunrise/sunset, with the sun's centre 0.833° below
    // the horizon: refraction lifts its image by about 0.567°, and its
    // upper edge sits 0.266° above its centre. Clamped for polar
    // day/night. The `.clamp(-1.0, 1.0)` is load-bearing, not
    // defensive: above the Arctic / below the Antarctic circle the
    // argument to `acos` exceeds [-1, 1] and clamping is what produces
    // the polar day (-> 0) or polar night (-> π) hour angle.
    let horizon = (-0.833_f64).to_radians();
    let cos_omega = ((horizon.sin() - lat.sin() * declination.sin())
        / (lat.cos() * declination.cos()))
    .clamp(-1.0, 1.0);
    let omega = cos_omega.acos();
    let half_day_hours = omega * 12.0 / PI;

    (12.0 - half_day_hours, 12.0 + half_day_hours)
}

/// Solar noon on `local`'s clock, in hours after midnight: 12, plus 4
/// minutes for each degree west, less the equation of time, plus the
/// zone's UTC offset on that date. It can fall past 24, as on
/// Kiritimati at 36.5.
fn solar_noon(longitude: f64, local: &DateTime<Tz>) -> f64 {
    let offset_hours = f64::from(local.offset().fix().local_minus_utc()) / 3600.0;
    12.0 - longitude / 15.0 - equation_of_time_minutes(local.ordinal()) / 60.0 + offset_hours
}

/// How far the sun runs ahead of a uniform clock, in minutes, from
/// about −14 in February to about +16 in November. The usual
/// three-term approximation, good to within a minute.
fn equation_of_time_minutes(day_of_year: u32) -> f64 {
    let b = (360.0 / 365.0 * (f64::from(day_of_year) - 81.0)).to_radians();
    9.87 * (2.0 * b).sin() - 7.53 * b.cos() - 1.5 * b.sin()
}

/// Returns `(sunrise, sunset)` at `place` on `local`'s date, in hours
/// of `local`'s clock. Either can fall below 0 or past 24 when the
/// place's solar noon sits far from 12:00 on its clock.
pub(crate) fn sun_times(place: Coordinates, local: &DateTime<Tz>) -> (f64, f64) {
    let (sunrise, sunset) = sun_window(place.latitude, local.ordinal());
    let shift = solar_noon(place.longitude, local) - 12.0;
    (sunrise + shift, sunset + shift)
}

/// Returns true when `local` falls inside the daytime window at
/// `place`. A fixed offset has no place, so it takes 6:00 to 18:00.
pub fn is_daytime_at(place: Option<Coordinates>, local: &DateTime<Tz>) -> bool {
    match place {
        Some(place) => is_daytime_at_coordinates(place, local),
        None => (6..18).contains(&local.hour()),
    }
}

/// Half the length of the day at `latitude` on day `ordinal` of the
/// year, in hours.
fn half_day(latitude: f64, ordinal: u32) -> f64 {
    let (sunrise, sunset) = sun_window(latitude, ordinal);
    (sunset - sunrise) / 2.0
}

/// How far `hour` on a clock lies from `solar_noon` on the same clock,
/// in hours. The distance is measured around the 24-hour clock, so a
/// solar noon that wraps past midnight still holds midday inside the
/// window.
fn from_noon(hour: f64, solar_noon: f64) -> f64 {
    (hour - solar_noon + 12.0).rem_euclid(24.0) - 12.0
}

/// `local` as hours after midnight on its own clock.
fn clock_hours(local: &DateTime<Tz>) -> f64 {
    f64::from(local.num_seconds_from_midnight()) / 3600.0
}

/// The hours to the nearer edge of a day of `half_day` hours either side
/// of noon, from `from_noon` hours after it. A polar day has no edge and
/// gives positive infinity, and a polar night gives negative infinity.
fn margin(half_day: f64, from_noon: f64) -> f64 {
    if half_day >= 12.0 {
        f64::INFINITY
    } else if half_day <= 0.0 {
        f64::NEG_INFINITY
    } else {
        half_day - from_noon.abs()
    }
}

pub fn is_daytime_at_coordinates(place: Coordinates, local: &DateTime<Tz>) -> bool {
    let half_day = half_day(place.latitude, local.ordinal());
    let from_noon = from_noon(clock_hours(local), solar_noon(place.longitude, local));
    -half_day <= from_noon && from_noon < half_day
}

/// The hours from `local` to the nearer sunrise or sunset at `place`:
/// above 0 inside the day and below 0 inside the night. A polar day gives
/// positive infinity, and a polar night negative infinity.
pub(crate) fn daylight_margin(place: Coordinates, local: &DateTime<Tz>) -> f64 {
    margin(
        half_day(place.latitude, local.ordinal()),
        from_noon(clock_hours(local), solar_noon(place.longitude, local)),
    )
}

/// The [`daylight_margin`] of every place on a grid of `latitudes` by
/// `longitudes` at `local`, row by row. The day length depends only on
/// the latitude and solar noon only on the longitude, so the grid takes
/// one of each per row and per column, and a map of many pixels costs
/// few trigonometric calls.
pub(crate) fn daylight_margins(
    latitudes: &[f64],
    longitudes: &[f64],
    local: &DateTime<Tz>,
) -> Vec<f64> {
    let hour = clock_hours(local);
    let from_noons: Vec<f64> = longitudes
        .iter()
        .map(|&longitude| from_noon(hour, solar_noon(longitude, local)))
        .collect();
    latitudes
        .iter()
        .flat_map(|&latitude| {
            let half_day = half_day(latitude, local.ordinal());
            from_noons
                .iter()
                .map(move |&from_noon| margin(half_day, from_noon))
        })
        .collect()
}

/// Formats a UTC offset in seconds to a human-readable string like
/// `UTC+5` or `UTC+5:30`.
///
/// Used by both the table column ([`crate::ui`]) and the search scoring
/// haystack ([`crate::search`]). It lives in [`timezone`] because UTC
/// offsets are a timezone concern, not a search concern.
pub fn format_utc_offset(total_secs: i32) -> String {
    let sign = if total_secs >= 0 { '+' } else { '-' };
    let abs = total_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC{}{}", sign, hours)
    } else {
        format!("UTC{}{}:{:02}", sign, hours, mins)
    }
}

#[cfg(test)]
mod tests {
    // Tests panic on failure by design. See src/app.rs for the
    // rationale on why production lints are relaxed inside test modules.
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::zone::testing::zone;
    use chrono::offset::Offset;

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    #[test]
    fn boston_massachusetts_is_a_real_row_not_an_alias() {
        let boston = all_timezones()
            .iter()
            .find(|e| e.city == "Boston" && e.country == "United States");

        assert!(boston.is_some());
    }

    #[test]
    fn every_coordinate_is_in_range() {
        assert!(
            all_timezones()
                .iter()
                .filter_map(|e| e.coordinates)
                .all(|c| (-90.0..=90.0).contains(&c.latitude)
                    && (-180.0..=180.0).contains(&c.longitude))
        );
    }

    /// Sun times match the almanac within minutes.
    ///
    /// Given: London, Madrid and Tokyo at midsummer 2026, and London in
    /// October and at midwinter, with their almanac sunrise and sunset
    /// on the local clock.
    /// When: the sun times are computed from each city's coordinates.
    /// Then: each falls within 6 minutes of the almanac.
    ///
    /// Why it matters: daylight saving moves the clock an hour from the
    /// sun, and Madrid sits far west of its zone's meridian. A window
    /// centred on 12:00 put London's sunrise at 03:47 against a real
    /// 04:43, a whole cell out of place in the day strip. In October
    /// solar noon also runs about 14 minutes early.
    #[test]
    fn sun_times_match_the_almanac_within_minutes() {
        // Given:
        let cases = [
            (
                zone("Europe/London"),
                51.51,
                -0.13,
                (6, 21),
                (4, 43),
                (21, 21),
            ),
            (
                zone("Europe/London"),
                51.51,
                -0.13,
                (10, 12),
                (7, 22),
                (18, 12),
            ),
            (
                zone("Europe/London"),
                51.51,
                -0.13,
                (12, 21),
                (8, 4),
                (15, 54),
            ),
            (
                zone("Europe/Madrid"),
                40.42,
                -3.70,
                (6, 21),
                (6, 44),
                (21, 48),
            ),
            (zone("Asia/Tokyo"), 35.69, 139.69, (6, 21), (4, 25), (19, 0)),
        ];
        for (tz, latitude, longitude, (month, day), rise, set) in cases {
            let date = tz.date_time(2026, month, day, 12, 0, 0);
            let place = Coordinates {
                latitude,
                longitude,
            };

            // When:
            let (sunrise, sunset) = sun_times(place, &date);

            // Then:
            let hours = |(h, m): (u32, u32)| f64::from(h) + f64::from(m) / 60.0;
            assert!(
                approx(sunrise, hours(rise), 0.1) && approx(sunset, hours(set), 0.1),
                "{tz:?} {month}-{day}: got rise {sunrise:.2}, set {sunset:.2}, almanac {rise:?} {set:?}"
            );
        }
    }

    /// A place whose solar noon wraps past midnight is still day at
    /// midday.
    ///
    /// Given: Tabwakea Village on Kiritimati, at 157°W but on UTC+14.
    /// When: its daylight is checked at local noon and local midnight.
    /// Then: noon is day and midnight is night.
    ///
    /// Why it matters: 12 + 157.49 / 15 + 14 puts solar noon at 36.5 on
    /// the local clock, so a window that does not wrap at 24 never
    /// contains the island's midday.
    #[test]
    fn a_solar_noon_past_midnight_still_makes_midday_day() {
        // Given:
        let place = Coordinates {
            latitude: 2.02,
            longitude: -157.49,
        };
        let tz = zone("Pacific/Kiritimati");
        let at = |hour| tz.date_time(2026, 6, 21, hour, 0, 0);

        // When:
        let (noon, midnight) = (
            is_daytime_at_coordinates(place, &at(12)),
            is_daytime_at_coordinates(place, &at(0)),
        );

        // Then:
        assert!(noon, "local noon reads as night");
        assert!(!midnight, "local midnight reads as day");
    }

    /// The daylight margin counts the hours from the nearer sunrise or
    /// sunset, inside the day above 0 and inside the night below.
    ///
    /// Given: London on 21 June 2026, with its almanac sunrise at 04:43.
    /// When: the margin is read every quarter hour, and 30 minutes after
    /// sunrise.
    /// Then: its sign agrees with the daytime test at every quarter hour,
    /// it is about 0.5 at 30 minutes after sunrise, and it is larger at
    /// 13:00 than at 09:00.
    ///
    /// Why it matters: the day strip blends through twilight by the
    /// margin. A margin that disagreed with the daytime test would shade a
    /// night hour as day.
    #[test]
    fn the_daylight_margin_counts_hours_from_sunrise_and_sunset() {
        // Given:
        let london = Coordinates {
            latitude: 51.51,
            longitude: -0.13,
        };
        let at = |hour, minute| zone("Europe/London").date_time(2026, 6, 21, hour, minute, 0);

        // When, then:
        for quarter in 0..96 {
            let local = at(quarter / 4, quarter % 4 * 15);
            let margin = daylight_margin(london, &local);
            assert_eq!(
                margin > 0.0,
                is_daytime_at_coordinates(london, &local),
                "{local}: margin {margin:.2}"
            );
        }
        let after_sunrise = daylight_margin(london, &at(5, 13));
        assert!(approx(after_sunrise, 0.5, 0.1), "{after_sunrise:.2}");
        assert!(daylight_margin(london, &at(13, 0)) > daylight_margin(london, &at(9, 0)));
    }

    /// A grid of margins is the margin of each of its places.
    ///
    /// Given: latitudes from the Arctic to the far south and longitudes
    /// round the world, at noon UTC on 21 June 2026.
    /// When: the margins of the grid are read at once.
    /// Then: each equals the margin of its place on its own.
    ///
    /// Why it matters: the map reads the whole grid each frame. A grid
    /// that drifted from the single place would shade a city's land apart
    /// from its panel.
    #[test]
    fn a_grid_of_margins_is_the_margin_of_each_place() {
        // Given:
        let latitudes = [80.0, 51.5, 0.0, -33.9, -58.0];
        let longitudes = [-180.0, -100.0, -0.13, 77.2, 139.7, 179.0];
        let utc = zone("UTC").date_time(2026, 6, 21, 12, 0, 0);

        // When:
        let grid = daylight_margins(&latitudes, &longitudes, &utc);

        // Then:
        for (row, &latitude) in latitudes.iter().enumerate() {
            for (column, &longitude) in longitudes.iter().enumerate() {
                let place = Coordinates {
                    latitude,
                    longitude,
                };
                assert_eq!(
                    grid[row * longitudes.len() + column],
                    daylight_margin(place, &utc),
                    "{latitude}, {longitude}"
                );
            }
        }
    }

    /// A polar day and a polar night have no edge to count from.
    ///
    /// Given: Longyearbyen at 78°N at midsummer and at midwinter.
    /// When: the margin is read at local midnight.
    /// Then: midsummer gives positive infinity and midwinter negative
    /// infinity.
    ///
    /// Why it matters: a finite margin at a polar midnight would shade
    /// the hours round it as twilight when the sun never sets.
    #[test]
    fn a_polar_day_and_night_have_no_edge() {
        // Given:
        let place = Coordinates {
            latitude: 78.22,
            longitude: 15.65,
        };
        let tz = zone("Arctic/Longyearbyen");

        // When:
        let summer = daylight_margin(place, &tz.date_time(2026, 6, 21, 0, 0, 0));
        let winter = daylight_margin(place, &tz.date_time(2026, 12, 21, 0, 0, 0));

        // Then:
        assert_eq!(summer, f64::INFINITY);
        assert_eq!(winter, f64::NEG_INFINITY);
    }

    #[test]
    fn equator_equinox_is_twelve_hour_day() {
        // Day 80 ≈ March 21 (vernal equinox)
        let (sunrise, sunset) = sun_window(0.0, 80);
        assert!(approx(sunrise, 6.0, 0.5));
        assert!(approx(sunset, 18.0, 0.5));
    }

    #[test]
    fn high_latitude_summer_is_long_day() {
        // Reykjavík (64°N) in late June: the sun barely sets
        let (sunrise, sunset) = sun_window(64.13, 172);
        assert!(sunset - sunrise > 20.0);
    }

    #[test]
    fn high_latitude_winter_is_short_day() {
        // Reykjavík in late December: only ~4 hours of daylight
        let (sunrise, sunset) = sun_window(64.13, 355);
        assert!(sunset - sunrise < 6.0);
    }

    #[test]
    fn polar_summer_is_polar_day() {
        // 80°N in mid-summer: the sun never sets
        let (sunrise, sunset) = sun_window(80.0, 172);
        assert_eq!(sunrise, 0.0);
        assert_eq!(sunset, 24.0);
    }

    #[test]
    fn polar_winter_is_polar_night() {
        // 80°N in mid-winter: the sun never rises
        let (sunrise, sunset) = sun_window(80.0, 355);
        assert_eq!(sunrise, 12.0);
        assert_eq!(sunset, 12.0);
    }

    /// Spot-checks for well-known city coordinates. These are deliberately
    /// tight (±0.05°) so they catch any misalignment between catalogue
    /// entries and their coordinates, and the cases cover every sign of
    /// both axes. Casey comes from zone.tab rather than GeoNames.
    #[test]
    fn known_city_coordinates_within_tolerance() {
        let cases: &[(Zone, f64, f64, &str)] = &[
            (zone("Europe/London"), 51.51, -0.13, "London"),
            (zone("Asia/Tokyo"), 35.69, 139.69, "Tokyo"),
            (zone("America/New_York"), 40.71, -74.01, "New York"),
            (zone("Australia/Sydney"), -33.87, 151.21, "Sydney"),
            (zone("Atlantic/Reykjavik"), 64.13, -21.90, "Reykjavík"),
            (
                zone("America/Argentina/Buenos_Aires"),
                -34.60,
                -58.38,
                "Buenos Aires",
            ),
            (zone("Asia/Singapore"), 1.29, 103.85, "Singapore"),
            (zone("Africa/Cairo"), 30.04, 31.25, "Cairo"),
            (zone("Pacific/Auckland"), -36.85, 174.76, "Auckland"),
            (zone("America/Los_Angeles"), 34.05, -118.24, "Los Angeles"),
            (zone("America/Resolute"), 74.70, -94.83, "Resolute"),
            (zone("Antarctica/Casey"), -66.28, 110.52, "Casey"),
        ];
        for &(tz, latitude, longitude, name) in cases {
            let actual = all_timezones()
                .iter()
                .find(|e| e.tz == tz)
                .and_then(|e| e.coordinates)
                .unwrap_or_else(|| panic!("no coordinates for {name} ({tz:?})"));
            assert!(
                (actual.latitude - latitude).abs() < 0.05
                    && (actual.longitude - longitude).abs() < 0.05,
                "{name}: expected ~({latitude}, {longitude}), got {actual:?}"
            );
        }
    }

    #[test]
    fn every_data_row_parses_into_the_catalogue() {
        // The loader skips a malformed row silently (the panic lint
        // forbids anything louder there), so this count comparison is
        // where a skip becomes a failure. The fixed offsets are built in
        // code rather than read from the file, so they are not counted.
        assert_eq!(
            all_timezones()
                .iter()
                .filter(|e| !e.is_fixed_offset())
                .count(),
            data_rows(CITIES_TSV).count()
        );
    }

    /// The catalogue offers every whole-hour fixed offset.
    /// Given the offsets from UTC-12 to UTC+14,
    /// when the fixed-offset rows are read from the catalogue,
    /// then there is one row for each, and the zero offset is named UTC.
    /// Why it matters: an offset with no row cannot be found or saved.
    #[test]
    fn the_catalogue_offers_utc_and_a_row_for_each_fixed_offset() {
        // Given:
        let mut expected: Vec<String> = (-12..=14)
            .map(|hours: i32| match hours {
                0 => "UTC".to_string(),
                _ => format!("UTC{hours:+}"),
            })
            .collect();
        expected.sort();

        // When:
        let mut names: Vec<&str> = all_timezones()
            .iter()
            .filter(|e| e.is_fixed_offset())
            .map(|e| e.city)
            .collect();
        names.sort_unstable();

        // Then:
        assert_eq!(names, expected);
    }

    /// Each fixed offset is a catalogue row with the offset its name claims.
    /// Given every fixed offset in the table,
    /// when its catalogue row resolves its offset now,
    /// then the row exists and the offset equals the hours in its name.
    /// Why it matters: the IANA names invert the sign, since `Etc/GMT+5`
    /// is UTC-5, so a row copied from the name puts the offset on the
    /// wrong side of UTC. A zone the database lacks drops its row.
    #[test]
    fn a_fixed_offset_row_reports_the_offset_its_name_claims() {
        // Given:
        let now = chrono::Utc::now();
        for &(name, _) in FIXED_OFFSETS {
            let entry = all_timezones()
                .iter()
                .find(|e| e.is_fixed_offset() && e.city == name)
                .unwrap_or_else(|| panic!("{name} has no catalogue row"));
            let claimed: i32 = match entry.city.strip_prefix("UTC") {
                Some("") => 0,
                Some(rest) => rest.parse().expect("a signed hour count"),
                None => panic!("a fixed offset must be named UTC, got {}", entry.city),
            };

            // When:
            let actual = entry.tz.at(&now).offset().fix().local_minus_utc();

            // Then:
            assert_eq!(
                actual,
                claimed * 3600,
                "{} resolves to {actual}s",
                entry.city
            );
        }
    }

    /// The loader skips a row it cannot read, so a short row or a bad
    /// display flag would drop a phrase from search with no error.
    #[test]
    fn every_zone_name_row_reads_and_targets_a_catalogue_zone() {
        for line in data_rows(ZONE_NAMES_TSV) {
            let mut cols = line.split('\t');
            let (Some(zone), Some(_), Some("0" | "1"), None) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                panic!("zone_names.tsv needs three columns and a 0 or 1 flag: {line:?}");
            };
            let tz =
                Zone::get(zone).unwrap_or_else(|| panic!("zone_names.tsv has a bad zone {zone:?}"));
            assert!(
                all_timezones().iter().any(|e| e.tz == tz),
                "zone_names.tsv names {zone}, which has no catalogue row"
            );
        }
    }

    #[test]
    fn every_city_alias_targets_exactly_one_catalogue_row() {
        for line in data_rows(CITY_ALIASES_TSV) {
            let mut cols = line.split('\t');
            let (Some(alias), Some(city), Some(admin1), Some(cc), None) = (
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
                cols.next(),
            ) else {
                panic!("city_aliases.tsv needs four columns: {line:?}");
            };
            let targets = all_timezones()
                .iter()
                .filter(|e| e.city == city && e.admin1 == admin1 && e.cc == cc)
                .count();
            assert_eq!(
                targets, 1,
                "alias {alias:?} targets {city:?} {admin1:?} {cc:?}"
            );
        }
    }

    /// Helper for the findability tests below: assert that some
    /// catalogue row in `tz` carries `term` as its name, its ASCII
    /// form, a curated city alias, or a curated zone phrase.
    /// Case-insensitive, because short codes are stored upper-case
    /// but typed in any case.
    fn assert_findable(tz: Zone, term: &str) {
        let found = all_timezones().iter().filter(|e| e.tz == tz).any(|e| {
            e.city.eq_ignore_ascii_case(term)
                || e.ascii.eq_ignore_ascii_case(term)
                || city_search_aliases(e)
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(term))
                || zone_search_terms(e.tz)
                    .iter()
                    .any(|s| s.raw.eq_ignore_ascii_case(term))
        });
        assert!(found, "{tz:?} should be findable as {term:?}");
    }

    /// Section A: two- and three-letter city shortcuts. These were the
    /// biggest losses in the findability review because `score_field`'s
    /// 3-char minimum on contains-mode meant they never matched.
    #[test]
    fn nyc_la_sf_kl_resolve_to_their_cities() {
        assert_findable(zone("America/New_York"), "NYC");
        assert_findable(zone("America/New_York"), "NY");
        assert_findable(zone("America/Los_Angeles"), "LA");
        assert_findable(zone("America/Los_Angeles"), "SF");
        assert_findable(zone("Asia/Kuala_Lumpur"), "KL");
        assert_findable(zone("Asia/Hong_Kong"), "HK");
        assert_findable(zone("Asia/Singapore"), "SG");
    }

    /// Section B: IATA airport codes route to the city whose timezone the
    /// airport actually sits in. The Houston/Dallas case is the most
    /// surprising one (Central Time → America/Chicago), so it's pinned here.
    #[test]
    fn airport_codes_lhr_jfk_hnd_route_to_expected_tz() {
        assert_findable(zone("Europe/London"), "LHR");
        assert_findable(zone("America/New_York"), "JFK");
        assert_findable(zone("America/New_York"), "ATL"); // Atlanta is Eastern.
        assert_findable(zone("America/Chicago"), "DFW"); // Dallas is Central.
        assert_findable(zone("America/Los_Angeles"), "SFO"); // SF is Pacific.
        assert_findable(zone("Asia/Tokyo"), "HND");
        assert_findable(zone("Asia/Tokyo"), "NRT");
        assert_findable(zone("Asia/Singapore"), "SIN");
        assert_findable(zone("Pacific/Auckland"), "AKL");
    }

    /// Section C: historical / colloquial city and country names route to
    /// the modern catalogue entry without overriding its display label.
    #[test]
    fn historical_names_bombay_kiev_route_correctly() {
        assert_findable(zone("Asia/Kolkata"), "Bombay");
        assert_findable(zone("Asia/Kolkata"), "Calcutta");
        assert_findable(zone("Asia/Kolkata"), "Madras");
        assert_findable(zone("Europe/Kyiv"), "Kiev");
        assert_findable(zone("Asia/Yangon"), "Burma");
        assert_findable(zone("Asia/Colombo"), "Ceylon");
        assert_findable(zone("Asia/Tehran"), "Persia");
        assert_findable(zone("Asia/Bangkok"), "Siam");
        assert_findable(zone("Europe/Amsterdam"), "Holland");
        // Saigon was already aliased before this change. Check that it is still
        // resolvable so a future cleanup doesn't accidentally drop it.
        assert_findable(zone("Asia/Ho_Chi_Minh"), "Saigon");
    }

    /// Section D: country abbreviations and endonyms resolve via
    /// `country_search_aliases`. Spot-checks the most common cases plus a
    /// pre-existing one to lock the contract in.
    #[test]
    fn country_aliases_cover_major_economies() {
        let cases: &[(&str, &str)] = &[
            ("United States", "America"), // pre-existing
            ("New Zealand", "NZ"),
            ("South Africa", "SA"),
            ("China", "PRC"),
            ("South Korea", "ROK"),
            ("Brazil", "Brasil"),
            ("Germany", "Deutschland"),
            ("Japan", "Nippon"),
            ("Russia", "Rossiya"),
            ("Spain", "Espana"),
        ];
        for (country, alias) in cases {
            let aliases = country_search_aliases(country);
            assert!(
                aliases.iter().any(|a| a.eq_ignore_ascii_case(alias)),
                "country {country:?} should expose alias {alias:?}, got {aliases:?}",
            );
        }
    }

    /// Each zone the main city dump misses shows one real place.
    /// Given zones that `cities15000` holds no city for,
    /// when the catalogue rows for each zone are read,
    /// then each zone holds exactly the one place named here.
    /// Why it matters: a zone with no row cannot be found or saved, and a
    /// row picked by population alone names an Auckland suburb for the
    /// Chatham Islands.
    #[test]
    fn each_zone_the_main_dump_misses_shows_one_real_place() {
        // Given:
        let expected = [
            // GeoNames tags two larger Auckland suburbs with this zone, and
            // the first-order seat must win over them.
            ("Pacific/Chatham", "Waitangi"),
            // No seat here, so the largest settlement wins.
            ("Pacific/Kiritimati", "Tabwakea Village"),
            ("Pacific/Chuuk", "Weno"),
            ("Pacific/Easter", "Hanga Roa"),
            ("America/Iqaluit", "Iqaluit"),
            ("America/Indiana/Vevay", "Vevay"),
            // No GeoNames city at all, so the zone table places these.
            ("Antarctica/Casey", "Casey"),
            ("Australia/Lord_Howe", "Lord Howe"),
            ("Asia/Ust-Nera", "Ust-Nera"),
            ("Pacific/Kanton", "Kanton"),
            // An alias of Pacific/Pago_Pago, and still a place people search for.
            ("Pacific/Midway", "Midway"),
            // The zone name squashes this spelling, and the zone table has it.
            ("Antarctica/DumontDUrville", "Dumont-d'Urville"),
        ];

        for (zone, place) in expected {
            // When:
            let tz = Zone::get(zone).expect("the test names a real zone");
            let places: Vec<&str> = all_timezones()
                .iter()
                .filter(|e| e.tz == tz)
                .map(|e| e.city)
                .collect();

            // Then:
            assert_eq!(places, [place], "{zone}");
        }
    }
}
