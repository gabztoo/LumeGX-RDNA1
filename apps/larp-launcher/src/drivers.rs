//! How old the graphics driver of the card the game runs on is, before anything fails: the table of
//! what is old by card family, and its reading. Only AMD's families are in it so far; another maker's
//! need rows here and their version's reading in [`release`].

use crate::system::{Driver, Maker, amd_runs, is_rdnative, number_after};

/// A day, `[year, month, day]`.
pub type Day = [u32; 3];

/// A family of cards with drivers of its own.
struct Family {
    maker: Maker,
    /// The first digit of the four in the cards' names (RX 7600, PRO W7900).
    series: u32,
    /// The newest driver known as this was built, which is recommended, "or newer".
    newest: Release,
    /// Older than this one is old, and the day it came out.
    old_before: Release,
    old_before_day: Day,
    /// Versions known to be bad on these cards though not old: as the maker writes them. None so far.
    bad: &'static [&'static str],
}

/// A release's year, month and number ("26.12.1").
type Release = [u32; 3];

/// AMD's families. Read on 24 December 2026:
/// - The newest: 26.12.1 of 16 December 2026 for all of them, in two builds: 26.20.31.05 (Windows' 32.0.32031.5009)
///   and 25.10.45.35 (32.0.21045.35002; our logs show an RX 5500 with it, a card of the older families' branch).
///   For Windows 10 and 11, 21H2 and later.
///   <https://www.amd.com/en/resources/support-articles/release-notes/RN-RAD-WIN-26-12-1.html>
/// - RX 5000 and 6000 on a branch of their own since 25.10.2, still with fixes and new games:
///   <https://www.amd.com/en/blogs/2025/continued-support-for-every-radeon-gamer.html>
/// - The limit is OURS: AMD names no oldest version it supports, only the newest. A year behind it is
///   25.12.1 of 10 December 2025, which has all four families and Windows 10 too.
///   <https://www.amd.com/en/resources/support-articles/release-notes/RN-RAD-WIN-25-12-1.html>
///
/// To be raised with a release, all of `newest`, `old_before` and its day.
const FAMILIES: [Family; 4] = [amd(5), amd(6), amd(7), amd(9)];

const fn amd(series: u32) -> Family {
    Family { maker: Maker::Amd, series, newest: [26, 12, 1], old_before: [25, 12, 1], old_before_day: [2025, 12, 10], bad: &[] }
}

/// A driver's own date is some days, seldom weeks, ahead of its release: this much is allowed for where nothing
/// but the date is known.
const DAYS_AHEAD: i64 = 45;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The layer refused the card with it ([`crate::system::old_driver`]), or it is older than any the game was seen
    /// running with.
    TooOld,
    /// A newer one is strongly recommended.
    Old,
    Recent,
    /// No word on it: nothing is said to the player.
    Unknown,
}

/// The graphics driver of the card the game runs on, and what is to be said of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub driver: Driver,
    pub level: Level,
    /// The layer cannot make its device with it.
    pub refused: bool,
}

impl Found {
    pub fn of(driver: Driver, refused: bool) -> Found {
        Found { level: if refused { Level::TooOld } else { level(&driver) }, driver, refused }
    }

    /// Whether the player is to be told.
    pub fn tells(&self) -> bool {
        matches!(self.level, Level::TooOld | Level::Old)
    }

    /// The version and its day: "26.11.2 (2026-11-18)".
    pub fn version(&self) -> String {
        let version = if self.driver.version.is_empty() { "?" } else { &self.driver.version };
        self.driver.date.map_or_else(|| version.to_owned(), |[y, m, d]| format!("{version} ({y}-{m:02}-{d:02})"))
    }

    /// The version recommended, where it is told in the same numbers as the one found.
    pub fn recommended(&self) -> Option<String> {
        release(&self.driver.version)?;
        family(&self.driver).map(|f| f.newest.map(|p| p.to_string()).join("."))
    }
}

/// A laptop's card, by its name (RX 6800M, RX 7600M XT, RX 6800S, PRO W6600M; not the PRO R9700S, a card for
/// workstations). AMD sends their owners to the PC's maker for drivers and gives its own "limited support" there (the
/// notes of 26.12.1), so they are not judged.
fn is_mobile(card: &str) -> bool {
    let ends = |after: &str, with: &[char]| {
        let behind = card.split_once(after).and_then(|(_, rest)| rest.trim_start_matches(|c: char| c.is_ascii_digit()).chars().next());
        behind.is_some_and(|c| with.contains(&c))
    };
    ends("RX ", &['M', 'S']) || ends("PRO W", &['M'])
}

fn family(d: &Driver) -> Option<&'static Family> {
    let card = d.card.to_ascii_uppercase();
    // ("RADEON" too: a Radeon only, "PRO R9700" with four digits only.)
    if is_mobile(&card) {
        return None;
    }
    let number = ["RX ", "PRO W", "PRO R"].iter().find_map(|s| number_after(&card, s)).filter(|_| card.contains("RADEON"))?;
    FAMILIES.iter().find(|f| f.maker == d.maker && f.series == number / 1000)
}

/// An Adrenalin version, three numbers: year, month, number. AMD's other numbers have three or four parts too
/// ("25.10.45.35", "23.19.22"), and tell nothing here.
fn release(version: &str) -> Option<Release> {
    let parts: Vec<u32> = version.trim().split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let r: Release = parts.try_into().ok()?;
    ((19..=60).contains(&r[0]) && (1..=12).contains(&r[1]) && (1..=9).contains(&r[2])).then_some(r)
}

/// A PRO edition's year and the last month of its quarter: "26.Q3", "26.Q3.1".
fn quarter(version: &str) -> Option<[u32; 2]> {
    let mut parts = version.trim().split('.');
    let year = parts.next()?.parse().ok().filter(|y| (19..=60).contains(y))?;
    let q: u32 = parts.next()?.strip_prefix(['Q', 'q'])?.parse().ok().filter(|q| (1..=4).contains(q))?;
    Some([year, q * 3])
}

/// The days from 1 January 1970 to `day`.
fn days([y, m, d]: Day) -> i64 {
    // (The civil calendar, years from March on.)
    let y = i64::from(y) - i64::from(m <= 2);
    let (m, d) = (i64::from(m), i64::from(d));
    365 * y + y / 4 - y / 100 + y / 400 + (153 * ((m + 9) % 12) + 2) / 5 + d - 1 - 719_468
}

/// A driver's date as the registry has it, month first whatever the language: "11-18-2026". Windows' own drivers
/// say 21 June 2006, which is no date of theirs.
pub fn day(said: &str) -> Option<Day> {
    let parts: Vec<u32> = said.trim().split(['-', '/']).map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let [m, d, y] = parts.try_into().ok()?;
    ((2015..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some([y, m, d])
}

/// Its version tells, and its date may speak against it: Windows Update can change the driver and leave the
/// version AMD's own installer wrote. Without a version we can read, the date alone. Windows' number (32.0.x) says
/// nothing: it does not grow with AMD's releases.
fn level(d: &Driver) -> Level {
    // (Nor does RDNative's own number, and the date beside it need not be the driver's.)
    let Some(f) = family(d).filter(|_| !is_rdnative(&d.version)) else { return Level::Unknown };
    let limit = days(f.old_before_day);
    let is_late = d.date.is_some_and(|day| days(day) >= limit);
    if f.bad.contains(&d.version.trim()) {
        return Level::Old;
    }
    let old = match (release(&d.version), quarter(&d.version)) {
        (Some(r), _) => r < f.old_before,
        (None, Some(q)) => q < [f.old_before[0], f.old_before[1]],
        (None, None) => match d.date {
            Some(day) => days(day) < limit - DAYS_AHEAD,
            None => return Level::Unknown,
        },
    };
    match old {
        true if is_late => Level::Unknown,
        true if release(&d.version).is_some() && !amd_runs(&d.version) => Level::TooOld,
        true => Level::Old,
        false => Level::Recent,
    }
}

/// Whether the driver is `least` or later, a release of AMD's whose driver is dated `day`. By the date where its version
/// is not one of those. `None` where [`level`] would not judge it either, another maker's among them.
pub fn reaches(d: &Driver, least: [u32; 3], day: Day) -> Option<bool> {
    if level(d) == Level::Unknown {
        return None;
    }
    let is_late = d.date.map(|its| days(its) >= days(day));
    match release(&d.version) {
        Some(r) if r >= least => Some(true),
        // Windows Update may have changed the driver under an old version's name.
        Some(_) => (is_late != Some(true)).then_some(false),
        None => d.date.map(|its| days(its) >= days(day) - DAYS_AHEAD),
    }
}

/// How long the message is not shown again after it was, in seconds.
const QUIET: i64 = 7 * 86400;

/// Whether to tell the player of the driver `version` at `now`, by what `told` holds of the last time
/// (`version|time`, or `version|never`).
pub fn is_due(told: &str, version: &str, now: i64) -> bool {
    match told.rsplit_once('|') {
        Some((of, when)) if of == version => when.parse::<i64>().is_ok_and(|t| now - t >= QUIET || now < t),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(card: &str, version: &str, date: &str) -> Driver {
        Driver { card: card.into(), version: version.into(), maker: Maker::Amd, date: day(date) }
    }

    const CARDS: [&str; 8] = [
        "AMD Radeon RX 5700 XT",
        "AMD Radeon RX 6600",
        "AMD Radeon RX 6800 XT",
        "AMD Radeon(TM) RX 7900 XTX",
        "AMD Radeon RX 9070 XT",
        "AMD Radeon AI PRO R9700",
        "AMD Radeon PRO W7900",
        "Radeon (TM) Pro W5500",
    ];

    #[test]
    fn a_driver_is_recent_old_or_too_old_by_amds_own_version() {
        for card in CARDS {
            for (version, date, want) in [
                ("26.12.1", "12-15-2026", Level::Recent),
                ("26.11.2", "11-18-2026", Level::Recent),
                ("25.12.1", "12-5-2025", Level::Recent),
                ("27.1.1", "1-20-2027", Level::Recent),
                ("25.11.1", "11-4-2025", Level::Old),
                ("24.3.1", "3-13-2024", Level::Old),
                ("23.11.1", "11-9-2023", Level::Old),
                ("23.10.2", "10-18-2023", Level::TooOld),
                ("21.5.2", "5-13-2021", Level::TooOld),
                ("21.5.2", "", Level::TooOld),
                // The PRO edition's.
                ("26.Q3.1", "11-20-2026", Level::Recent),
                ("25.Q4", "11-20-2025", Level::Recent),
                ("25.Q3", "8-20-2025", Level::Old),
            ] {
                assert_eq!(level(&driver(card, version, date)), want, "{card} {version}");
            }
        }
    }

    /// Windows' number does not grow with AMD's versions: the newest of RX 5000 has a lower one than drivers two years
    /// older. A PC maker's or Windows Update's driver may have nothing else but its date.
    #[test]
    fn windows_number_says_nothing_and_the_date_all() {
        let of = |version, date| level(&driver(CARDS[0], version, date));
        assert_eq!(of("32.0.21045.35002", "12-14-2026"), Level::Recent);
        assert_eq!(of("32.0.22029.1019", "3-13-2024"), Level::Old);
        assert_eq!(of("31.0.22023.1014", "11-9-2023"), Level::Old);
        assert_eq!(of("25.10.45.35", "12-14-2026"), Level::Recent);
        // Weeks ahead of the limit's release: the benefit of the doubt.
        assert_eq!(of("32.0.21025.1024", "11-10-2025"), Level::Recent);
        for (version, date) in [("32.0.21045.35002", ""), ("", ""), ("10.0.26100.1", "6-21-2006"), ("?", "18.11.2026")] {
            assert_eq!(of(version, date), Level::Unknown, "{version} {date}");
        }
    }

    #[test]
    fn a_driver_reaches_a_release_by_its_version_or_its_date() {
        let of = |version, date| reaches(&driver(CARDS[0], version, date), [26, 11, 2], [2026, 11, 18]);
        for (version, date, want) in [
            ("26.11.2", "11-18-2026", Some(true)),
            ("26.12.1", "", Some(true)),
            ("26.9.1", "9-10-2026", Some(false)),
            ("26.9.1", "", Some(false)),
            ("24.3.1", "3-13-2024", Some(false)),
            // Left behind by another driver.
            ("26.9.1", "12-15-2026", None),
            ("26.Q3.1", "11-20-2026", Some(true)),
            ("25.Q4", "11-20-2025", Some(false)),
            ("32.0.21045.35002", "12-14-2026", Some(true)),
            ("32.0.21045.35002", "3-1-2026", Some(false)),
            ("", "", None),
        ] {
            assert_eq!(of(version, date), want, "{version} {date}");
        }
        assert_eq!(reaches(&driver("AMD Radeon RX 580 Series", "21.5.2", ""), [26, 11, 2], [2026, 11, 18]), None);
    }

    /// RDNative's number is higher than any of AMD's: it is no new driver, whatever date is beside it.
    #[test]
    fn rdnatives_own_number_is_not_judged() {
        for date in ["", "12-15-2026", "3-13-2020"] {
            let d = driver(CARDS[0], "35.0.65535.65535", date);
            assert_eq!((level(&d), reaches(&d, [26, 11, 2], [2026, 11, 17])), (Level::Unknown, None), "{date}");
            assert!(!Found::of(d, false).tells());
        }
        assert!(!amd_runs("35.0.65535.65535") && amd_runs("32.0.22029.1019"));
    }

    #[test]
    fn a_version_left_behind_by_an_older_driver_is_no_ground() {
        assert_eq!(level(&driver(CARDS[0], "22.5.1", "11-18-2026")), Level::Unknown);
    }

    #[test]
    fn a_card_outside_the_table_is_not_judged() {
        for card in ["AMD Radeon RX 580 Series", "AMD Radeon RX Vega", "AMD Radeon VII", "AMD Radeon(TM) Graphics", "AMD Radeon 780M Graphics", "Radeon Pro WX 7100", "AMD Radeon R9 390"] {
            assert_eq!(level(&driver(card, "21.5.2", "5-13-2021")), Level::Unknown, "{card}");
        }
        let other = Driver { maker: Maker::Nvidia, ..driver("NVIDIA GeForce RTX 5070", "566.36", "12-1-2024") };
        assert_eq!(level(&other), Level::Unknown);
    }

    #[test]
    fn a_laptops_card_is_left_to_the_pcs_maker() {
        for card in ["AMD Radeon RX 5500M", "AMD Radeon RX 6800M", "AMD Radeon RX 6800S", "AMD Radeon(TM) RX 7600M XT", "AMD Radeon PRO W6600M"] {
            for version in ["24.3.1", "21.5.2", "26.12.1"] {
                assert_eq!(level(&driver(card, version, "")), Level::Unknown, "{card}");
            }
        }
        assert_eq!(level(&driver("AMD Radeon AI PRO R9700S", "24.3.1", "")), Level::Old);
    }

    #[test]
    fn a_refused_card_has_too_old_a_driver() {
        let d = driver(CARDS[0], "32.0.21045.35002", "");
        assert!(Found::of(d.clone(), true).tells() && !Found::of(d, false).tells());
    }

    #[test]
    fn the_version_is_recommended_in_its_own_numbers() {
        let of = |version, date| Found::of(driver(CARDS[0], version, date), false);
        assert_eq!(of("24.3.1", "3-13-2024").recommended().as_deref(), Some("26.12.1"));
        assert_eq!(of("24.3.1", "3-13-2024").version(), "24.3.1 (2024-03-13)");
        assert_eq!(of("25.Q3", "").recommended(), None);
        assert_eq!(of("", "").version(), "?");
    }

    /// Nobody is told to go to a version that is old or bad itself.
    #[test]
    fn the_table_holds_together() {
        for f in &FAMILIES {
            assert!(f.old_before < f.newest);
            // (The day is of that release's month.)
            assert_eq!(f.old_before[..2], [f.old_before_day[0] - 2000, f.old_before_day[1]]);
            for bad in f.bad {
                assert!(release(bad).is_some_and(|b| b < f.newest), "{bad}");
            }
        }
    }

    #[test]
    fn days_are_counted_as_the_calendar_does() {
        assert_eq!([days([1970, 1, 1]), days([2000, 3, 1]), days([2026, 12, 24])], [0, 11_017, 20_811]);
        assert_eq!(day("11-18-2026"), Some([2026, 11, 18]));
        assert_eq!(day("6-21-2006"), None);
        assert_eq!(day("18-11-2026"), None);
    }

    #[test]
    fn the_player_is_told_once_a_week_or_never_of_one_driver() {
        let now = 1_798_000_000;
        assert!(is_due("", "24.3.1", now));
        assert!(!is_due(&format!("24.3.1|{now}"), "24.3.1", now + 86400));
        assert!(is_due(&format!("24.3.1|{now}"), "24.3.1", now + QUIET));
        // A clock put back does not silence it for years.
        assert!(is_due(&format!("24.3.1|{now}"), "24.3.1", now - 86400));
        assert!(!is_due("24.3.1|never", "24.3.1", now + 100 * QUIET));
        assert!(is_due("24.3.1|never", "24.8.1", now));
    }
}
