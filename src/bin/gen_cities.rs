//! Generates `data/cities.tsv` from the GeoNames dumps.
//!
//! The input directory must hold `cities15000.txt`, `cities1000.txt`,
//! `admin1CodesASCII.txt`, `countryInfo.txt` and the tz database
//! `zone.tab`. The `gen-cities` recipe in the justfile downloads them
//! and runs this binary.
//!
//! `cities15000.txt` holds every place above 15,000 people and every
//! national capital, which leaves some timezones with no city at all.
//! `cities1000.txt` reaches most of them, and the generator takes one
//! row from it for each. The rest are research stations and small
//! islands with no GeoNames city, so `zone.tab` places each one. The
//! generator prints both counts.
//!
//! The output is the city catalogue that the app embeds at compile
//! time: one tab-separated row per city, sorted by population, so the
//! loader inherits a relevance order without storing scores.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::path::PathBuf;

use jiff::tz::TimeZone;

/// Whether the app can load the zone: its database holds the zone under
/// this exact name, the rule `Zone::get` applies.
fn is_known_zone(name: &str) -> bool {
    TimeZone::get(name).is_ok_and(|tz| tz.iana_name() == Some(name))
}

/// GeoNames feature code for the seat of a first-order administrative
/// division, such as a territory capital.
const FIRST_ORDER_SEAT: &str = "PPLA";

/// One output row. The field order matches the columns in the TSV.
#[derive(Debug)]
struct CityRow {
    name: String,
    /// ASCII transliteration, empty when it equals `name`.
    ascii: String,
    /// State, province, or prefecture name. Empty when GeoNames has
    /// no first-level division for the row.
    admin1: String,
    country: String,
    cc: String,
    latitude: f64,
    longitude: f64,
    population: u64,
    tz: String,
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input_dir), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: gen_cities <geonames-dir> <output-tsv>".into());
    };
    let dir = PathBuf::from(input_dir);
    let admin1 = parse_admin1(&std::fs::read_to_string(dir.join("admin1CodesASCII.txt"))?)?;
    let countries = parse_countries(&std::fs::read_to_string(dir.join("countryInfo.txt"))?);
    let cities_txt = std::fs::read_to_string(dir.join("cities15000.txt"))?;
    let unnamed_states = unnamed_admin1_rows(&cities_txt, &admin1);

    let mut rows = Vec::new();
    for (number, line) in cities_txt.lines().enumerate() {
        let row = parse_city_line(line, &admin1, &countries)
            .map_err(|e| format!("cities15000.txt line {}: {e}", number + 1))?;
        rows.push(row);
    }

    let fallback_txt = std::fs::read_to_string(dir.join("cities1000.txt"))?;
    let fallback_lines = {
        let covered: HashSet<&str> = rows.iter().map(|r| r.tz.as_str()).collect();
        pick_fallback_lines(&fallback_txt, &covered)
    };
    let fallback_count = fallback_lines.len();
    for line in fallback_lines {
        let row = parse_city_line(line, &admin1, &countries)
            .map_err(|e| format!("cities1000.txt: {e}"))?;
        rows.push(row);
    }

    let zone_tab = std::fs::read_to_string(dir.join("zone.tab"))?;
    let zone_table_rows = {
        let covered: HashSet<&str> = rows.iter().map(|r| r.tz.as_str()).collect();
        zone_table_rows(&zone_tab, &covered, &countries)?
    };
    let zone_table_count = zone_table_rows.len();
    rows.extend(zone_table_rows);

    sort_rows(&mut rows);
    std::fs::write(&output, render_tsv(&rows))?;
    eprintln!("wrote {} cities to {output}", rows.len());
    eprintln!("{fallback_count} of them cover a zone cities15000.txt misses");
    eprintln!("{zone_table_count} of them come from zone.tab alone");
    eprintln!("{unnamed_states} cities15000.txt rows name a state code with no name");
    Ok(())
}

/// `admin1CodesASCII.txt`: `US.MA<TAB>Massachusetts<TAB>...`. Returns
/// the `CC.CODE -> name` map.
///
/// A file with no rows is an error. The download step keeps a file it
/// once fetched, so a cut-off transfer would otherwise strip every
/// state name and still exit cleanly.
fn parse_admin1(text: &str) -> Result<HashMap<String, String>, String> {
    let names: HashMap<String, String> = text
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let key = cols.next()?;
            let name = cols.next()?;
            (!key.is_empty() && !name.is_empty()).then(|| (key.to_string(), name.to_string()))
        })
        .collect();
    if names.is_empty() {
        return Err("admin1CodesASCII.txt holds no state names".to_string());
    }
    Ok(names)
}

/// How many city rows carry a state code that `admin1` has no name
/// for. Such a row keeps an empty state, so the count is the only sign
/// of a stale or partial names file.
fn unnamed_admin1_rows(cities: &str, admin1: &HashMap<String, String>) -> usize {
    cities
        .lines()
        .filter(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let (Some(cc), Some(code)) = (cols.get(8), cols.get(10)) else {
                return false;
            };
            let code = code.trim();
            !code.is_empty()
                && code != "00"
                && !admin1.contains_key(&format!("{}.{code}", cc.trim()))
        })
        .count()
}

/// `countryInfo.txt`: `#`-prefixed comments, then one country per
/// line with the ISO code in column 0 and the name in column 4.
fn parse_countries(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let cc = *cols.first()?;
            let name = *cols.get(4)?;
            (!cc.is_empty() && !name.is_empty()).then(|| (cc.to_string(), name.to_string()))
        })
        .collect()
}

/// Parses one `cities15000.txt` row. Columns used: 1 name, 2 ascii
/// name, 4 latitude, 5 longitude, 8 country code, 10 admin1 code, 14 population,
/// 17 IANA timezone.
///
/// An unknown timezone or country is an error, not a fallback: both
/// mean the dump and this parser disagree, and a silent skip would
/// ship a catalogue with holes nobody notices.
fn parse_city_line(
    line: &str,
    admin1: &HashMap<String, String>,
    countries: &HashMap<String, String>,
) -> Result<CityRow, String> {
    let cols: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
    if cols.len() < 19 {
        return Err(format!("expected 19 columns, got {}", cols.len()));
    }
    let name = cols[1].trim();
    if name.is_empty() {
        return Err("empty city name".to_string());
    }
    let ascii = cols[2].trim();
    let latitude: f64 = cols[4]
        .parse()
        .map_err(|e| format!("bad latitude {:?}: {e}", cols[4]))?;
    if !(-90.0..=90.0).contains(&latitude) {
        return Err(format!("latitude {latitude} out of range"));
    }
    let longitude: f64 = cols[5]
        .parse()
        .map_err(|e| format!("bad longitude {:?}: {e}", cols[5]))?;
    if !(-180.0..=180.0).contains(&longitude) {
        return Err(format!("longitude {longitude} out of range"));
    }
    let cc = cols[8].trim();
    let country = countries
        .get(cc)
        .ok_or_else(|| format!("unknown country code {cc:?}"))?;
    let admin1_code = cols[10].trim();
    // "00" is the GeoNames placeholder for "no first-level division".
    let admin1_name = if admin1_code.is_empty() || admin1_code == "00" {
        ""
    } else {
        admin1
            .get(&format!("{cc}.{admin1_code}"))
            .map(String::as_str)
            .unwrap_or("")
    };
    let population: u64 = cols[14]
        .parse()
        .map_err(|e| format!("bad population {:?}: {e}", cols[14]))?;
    let tz = cols[17].trim();
    if !is_known_zone(tz) {
        return Err(format!("unknown IANA timezone {tz:?}"));
    }
    Ok(CityRow {
        name: name.to_string(),
        ascii: if ascii == name || ascii.is_empty() {
            String::new()
        } else {
            ascii.to_string()
        },
        admin1: admin1_name.to_string(),
        country: country.clone(),
        cc: cc.to_string(),
        latitude,
        longitude,
        population,
        tz: tz.to_string(),
    })
}

/// Picks one line of the fallback dump for each zone `covered` does not
/// hold. Columns read: 7 feature code, 14 population, 17 IANA timezone.
///
/// GeoNames tags some rows with a zone they do not belong to.
/// `Pacific/Chatham` carries two Auckland suburbs of 4,000 people each,
/// against the 140 of the one real island settlement, so a pick by
/// population alone names a place outside the zone. A first-order
/// administrative seat therefore beats any larger row, and population
/// decides only where the zone has no seat.
///
/// The scan is deliberately cheap and reads three columns, because
/// [`parse_city_line`] rejects an unknown country or timezone outright.
/// Running it over the whole fallback dump would abort the generation
/// over a row this function discards.
fn pick_fallback_lines<'a>(text: &'a str, covered: &HashSet<&str>) -> Vec<&'a str> {
    type Rank<'r> = (u8, u64, std::cmp::Reverse<&'r str>);
    let mut best: BTreeMap<&'a str, (Rank<'a>, &'a str)> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let (Some(name), Some(feature), Some(population), Some(tz)) =
            (cols.get(1), cols.get(7), cols.get(14), cols.get(17))
        else {
            continue;
        };
        if covered.contains(tz) {
            continue;
        }
        let rank: Rank<'a> = (
            u8::from(*feature == FIRST_ORDER_SEAT),
            population.parse().unwrap_or(0),
            std::cmp::Reverse(*name),
        );
        best.entry(tz)
            .and_modify(|slot| {
                if rank > slot.0 {
                    *slot = (rank, line);
                }
            })
            .or_insert((rank, line));
    }
    best.into_values().map(|(_, line)| line).collect()
}

/// One row for each `zone.tab` zone that `covered` does not hold.
/// Columns: 0 country code, 1 ISO 6709 coordinates, 2 zone, 3 comment.
///
/// The place name is the last part of the zone name. The comment
/// replaces it only when the two have the same letters, which restores
/// the spelling the zone name squashes ("Dumont-d'Urville") and never
/// swaps in a description such as "Phoenix Islands" for Kanton.
fn zone_table_rows(
    text: &str,
    covered: &HashSet<&str>,
    countries: &HashMap<String, String>,
) -> Result<Vec<CityRow>, String> {
    let mut rows = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let (Some(cc), Some(coords), Some(tz)) = (cols.first(), cols.get(1), cols.get(2)) else {
            return Err(format!("zone.tab: short row {line:?}"));
        };
        if covered.contains(tz) {
            continue;
        }
        if !is_known_zone(tz) {
            return Err(format!("zone.tab: unknown IANA timezone {tz:?}"));
        }
        let country = countries
            .get(*cc)
            .ok_or_else(|| format!("zone.tab: unknown country code {cc:?}"))?;
        let segment = tz.rsplit('/').next().unwrap_or(tz).replace('_', " ");
        let name = match cols.get(3) {
            Some(comment) if same_letters(comment, &segment) => comment.to_string(),
            _ => segment,
        };
        let (latitude, longitude) = iso6709(coords).map_err(|e| format!("zone.tab {tz}: {e}"))?;
        rows.push(CityRow {
            name,
            ascii: String::new(),
            admin1: String::new(),
            country: country.clone(),
            cc: cc.to_string(),
            latitude,
            longitude,
            population: 0,
            tz: tz.to_string(),
        });
    }
    Ok(rows)
}

fn same_letters(a: &str, b: &str) -> bool {
    let letters = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .collect()
    };
    letters(a) == letters(b)
}

/// An ISO 6709 pair such as `-7750+16636`: latitude as `±DDMM` or
/// `±DDMMSS`, then longitude as `±DDDMM` or `±DDDMMSS`.
fn iso6709(coords: &str) -> Result<(f64, f64), String> {
    let bad = || format!("bad coordinates {coords:?}");
    let split = coords
        .get(1..)
        .and_then(|rest| rest.find(['+', '-']))
        .ok_or_else(bad)?
        + 1;
    let (latitude, longitude) = coords.split_at(split);
    Ok((
        iso6709_angle(latitude, 2).ok_or_else(bad)?,
        iso6709_angle(longitude, 3).ok_or_else(bad)?,
    ))
}

/// One signed ISO 6709 angle with `degree_digits` digits of degrees,
/// then minutes, then optional seconds.
fn iso6709_angle(angle: &str, degree_digits: usize) -> Option<f64> {
    let (sign, digits) = angle.split_at_checked(1)?;
    let sign = match sign {
        "+" => 1.0,
        "-" => -1.0,
        _ => return None,
    };
    let part = |range: std::ops::Range<usize>| digits.get(range)?.parse::<f64>().ok();
    let d = degree_digits;
    let seconds = match digits.len().checked_sub(d)? {
        2 => 0.0,
        4 => part(d + 2..d + 4)?,
        _ => return None,
    };
    Some(sign * (part(0..d)? + part(d..d + 2)? / 60.0 + seconds / 3600.0))
}

/// Population descending, then name, zone, country code and state, so
/// the output is deterministic and the loader reads a relevance order.
fn sort_rows(rows: &mut [CityRow]) {
    rows.sort_by(|a, b| {
        b.population
            .cmp(&a.population)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.tz.cmp(&b.tz))
            .then_with(|| a.cc.cmp(&b.cc))
            .then_with(|| a.admin1.cmp(&b.admin1))
    });
}

fn render_tsv(rows: &[CityRow]) -> String {
    let mut out = String::from(
        "# City catalogue derived from GeoNames (https://www.geonames.org/), CC BY 4.0.\n\
         # Regenerate with: just gen-cities\n\
         # name\tascii\tadmin1\tcountry\tcc\tlatitude\tlongitude\tpopulation\ttz\n",
    );
    for row in rows {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{:.2}\t{:.2}\t{}\t{}\n",
            row.name,
            row.ascii,
            row.admin1,
            row.country,
            row.cc,
            row.latitude,
            row.longitude,
            row.population,
            row.tz
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    // Tests panic on failure by design. See src/app.rs for the
    // rationale on why the panic lints are relaxed in test modules.
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn boston_line() -> String {
        let mut cols = vec![""; 19];
        cols[0] = "4930956";
        cols[1] = "Boston";
        cols[2] = "Boston";
        cols[4] = "42.35843";
        cols[5] = "-71.05977";
        cols[8] = "US";
        cols[10] = "MA";
        cols[14] = "667137";
        cols[17] = "America/New_York";
        cols.join("\t")
    }

    fn lookups() -> (HashMap<String, String>, HashMap<String, String>) {
        let admin1 = parse_admin1("US.MA\tMassachusetts\tMassachusetts\t6254926").unwrap();
        let countries = parse_countries(
            "# comment line\nUS\tUSA\t840\tUS\tUnited States\tWashington\t9629091\t310232863\tNA",
        );
        (admin1, countries)
    }

    #[test]
    fn a_city_row_resolves_state_and_country_names() {
        let (admin1, countries) = lookups();

        let row = parse_city_line(&boston_line(), &admin1, &countries).unwrap();

        assert_eq!(row.name, "Boston");
        assert_eq!(row.admin1, "Massachusetts");
        assert_eq!(row.country, "United States");
        assert_eq!(row.cc, "US");
        assert_eq!(row.population, 667_137);
        assert_eq!(row.tz, "America/New_York");
    }

    #[test]
    fn the_ascii_column_is_empty_when_it_repeats_the_name() {
        let (admin1, countries) = lookups();

        let row = parse_city_line(&boston_line(), &admin1, &countries).unwrap();

        assert_eq!(row.ascii, "");
    }

    #[test]
    fn a_transliterated_name_is_kept() {
        let (admin1, countries) = lookups();
        let line = boston_line().replace("Boston\tBoston", "S\u{e3}o Paulo\tSao Paulo");

        let row = parse_city_line(&line, &admin1, &countries).unwrap();

        assert_eq!(row.name, "S\u{e3}o Paulo");
        assert_eq!(row.ascii, "Sao Paulo");
    }

    #[test]
    fn an_unknown_timezone_is_an_error_not_a_skip() {
        let (admin1, countries) = lookups();
        let line = boston_line().replace("America/New_York", "America/Nowhere");

        let err = parse_city_line(&line, &admin1, &countries).unwrap_err();

        assert!(err.contains("America/Nowhere"), "got: {err}");
    }

    #[test]
    fn an_unknown_country_code_is_an_error() {
        let (admin1, _) = lookups();

        let err = parse_city_line(&boston_line(), &admin1, &HashMap::new()).unwrap_err();

        assert!(err.contains("US"), "got: {err}");
    }

    #[test]
    fn a_missing_admin1_mapping_degrades_to_empty() {
        let (_, countries) = lookups();

        let row = parse_city_line(&boston_line(), &HashMap::new(), &countries).unwrap();

        assert_eq!(row.admin1, "");
    }

    #[test]
    fn rows_sort_by_population_descending() {
        let (admin1, countries) = lookups();
        let small = parse_city_line(&boston_line(), &admin1, &countries).unwrap();
        let big_line = boston_line()
            .replace("667137", "8000000")
            .replace("Boston\tBoston", "New York\tNew York");
        let big = parse_city_line(&big_line, &admin1, &countries).unwrap();
        let mut rows = vec![small, big];

        sort_rows(&mut rows);

        assert_eq!(rows[0].name, "New York");
    }

    /// A zone.tab coordinate pair reads as latitude and longitude.
    ///
    /// Given: Casey in degrees and minutes, and New York with seconds.
    /// When: each pair is parsed.
    /// Then: both axes come out signed, with three degree digits read
    /// for longitude.
    ///
    /// Why it matters: zone.tab is the only source for the zones no
    /// city dump covers, and a longitude read with two degree digits
    /// would put Casey at 11° east, not 110°.
    #[test]
    fn a_zone_tab_pair_reads_as_latitude_and_longitude() {
        // Given:
        let cases = [
            ("-6617+11031", -66.28, 110.52),
            ("+404251-0740023", 40.71, -74.01),
        ];
        for (coords, latitude, longitude) in cases {
            // When:
            let (lat, lon) = iso6709(coords).unwrap();

            // Then:
            assert!(
                (lat - latitude).abs() < 0.01 && (lon - longitude).abs() < 0.01,
                "{coords}: got ({lat}, {lon})"
            );
        }
    }

    #[test]
    fn the_tsv_has_commented_header_lines_and_one_row_per_city() {
        let (admin1, countries) = lookups();
        let rows = vec![parse_city_line(&boston_line(), &admin1, &countries).unwrap()];

        let tsv = render_tsv(&rows);

        let (headers, data): (Vec<&str>, Vec<&str>) = tsv.lines().partition(|l| l.starts_with('#'));
        assert_eq!(data.len(), 1);
        assert!(headers.iter().any(|h| h.contains("CC BY 4.0")));
        assert_eq!(
            data[0],
            "Boston\t\tMassachusetts\tUnited States\tUS\t42.36\t-71.06\t667137\tAmerica/New_York"
        );
    }

    /// A `cities1000.txt` row with the columns the fallback pick reads.
    fn fallback_line(name: &str, feature: &str, population: &str, tz: &str) -> String {
        let mut cols = vec![""; 19];
        cols[1] = name;
        cols[7] = feature;
        cols[14] = population;
        cols[17] = tz;
        cols.join("\t")
    }

    /// The fallback takes a zone's administrative seat over a larger
    /// town, and skips a zone the main dump already covers.
    ///
    /// Given: in `Pacific/Chatham`, a seat of 140 people and a town of
    /// 4,000 that GeoNames tags with the zone, and a row for a zone that
    /// is already covered.
    /// When: the fallback lines are picked.
    /// Then: only the seat is picked.
    ///
    /// Why it matters: the larger town is an Auckland suburb, so a pick
    /// by population puts the Chatham clock in the wrong place.
    #[test]
    fn the_fallback_picks_a_zones_seat_over_a_larger_town() {
        // Given:
        let seat = fallback_line("Waitangi", FIRST_ORDER_SEAT, "140", "Pacific/Chatham");
        let town = fallback_line("Suburb", "PPL", "4000", "Pacific/Chatham");
        let covered_zone = fallback_line("Elsewhere", "PPL", "9000", "America/New_York");
        let text = [town, seat.clone(), covered_zone].join("\n");
        let covered = HashSet::from(["America/New_York"]);

        // When:
        let picked = pick_fallback_lines(&text, &covered);

        // Then:
        assert_eq!(picked, vec![seat.as_str()]);
    }

    /// A `zone.tab` row takes its name from the zone, and from the
    /// comment only when the comment spells the same letters.
    ///
    /// Given: Dumont-d'Urville, whose comment restores the hyphens, and
    /// Kanton, whose comment is a description, Port_Moresby, and a
    /// covered zone.
    /// When: the rows are built.
    /// Then: the names are `Dumont-d'Urville`, `Kanton` and `Port
    /// Moresby`, and the covered zone has no row.
    ///
    /// Why it matters: "Phoenix Islands" is a region, not a place, and
    /// it would replace the station's name in the picker.
    #[test]
    fn a_zone_tab_row_takes_the_comment_only_when_it_spells_the_zone() {
        // Given:
        let text = "# comment\n\
            AQ\t-6640+14001\tAntarctica/DumontDUrville\tDumont-d'Urville\n\
            KI\t-0247-17143\tPacific/Kanton\tPhoenix Islands\n\
            PG\t-0930+14710\tPacific/Port_Moresby\tPapua New Guinea (most areas)\n\
            US\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n";
        let covered = HashSet::from(["America/New_York"]);
        let countries = HashMap::from([
            ("AQ".to_string(), "Antarctica".to_string()),
            ("KI".to_string(), "Kiribati".to_string()),
            ("PG".to_string(), "Papua New Guinea".to_string()),
            ("US".to_string(), "United States".to_string()),
        ]);

        // When:
        let rows = zone_table_rows(text, &covered, &countries).unwrap();

        // Then:
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Dumont-d'Urville", "Kanton", "Port Moresby"]);
    }

    #[test]
    fn a_short_zone_tab_row_is_an_error() {
        let err =
            zone_table_rows("AQ\t-6640+14001\n", &HashSet::new(), &HashMap::new()).unwrap_err();

        assert!(err.contains("short row"), "got: {err}");
    }

    /// An empty state names file stops the generator.
    ///
    /// Given: an `admin1CodesASCII.txt` with no rows.
    /// When: it is parsed.
    /// Then: the result is an error.
    ///
    /// Why it matters: a cut-off download leaves an empty or partial
    /// file, and every city would lose its state with no error.
    #[test]
    fn an_empty_state_names_file_is_an_error() {
        assert!(parse_admin1("").is_err());
    }

    /// Rows whose state code has no name are counted.
    ///
    /// Given: Boston (US.MA, named), a row with code `ZZ` (not named),
    /// and a row with the `00` placeholder.
    /// When: the unnamed rows are counted.
    /// Then: the count is one.
    ///
    /// Why it matters: such a row keeps an empty state, so the count in
    /// the summary is the only sign that the names file is stale.
    #[test]
    fn rows_with_an_unnamed_state_code_are_counted() {
        // Given:
        let (admin1, _) = lookups();
        let unnamed = boston_line().replace("\tMA\t", "\tZZ\t");
        let placeholder = boston_line().replace("\tMA\t", "\t00\t");
        let text = [boston_line(), unnamed, placeholder].join("\n");

        // When:
        let count = unnamed_admin1_rows(&text, &admin1);

        // Then:
        assert_eq!(count, 1);
    }
}
