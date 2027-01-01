//! How a card, a processor and an amount of memory are rated: as the file `data/system-ratings.json` has
//! them, read once ([`crate::shared`] says which copy of it). [`Match::fits`] says how its rows are matched.
//! The file is for everyone to read: data alone, no reasons and no numbers behind it.
//!
//! What the file does not know is not rated (`None`, "Unidentified"), and neither is anything
//! should the file not be as this launcher knows it: no rating is made up in its place.

use serde::Deserialize;
use std::sync::OnceLock;

/// The copy built in.
#[cfg(test)]
const FILE: &str = include_str!("../data/system-ratings.json");
/// The shape of the file this launcher reads.
const FORMAT: u32 = 1;

/// How a part does for the game, the lowest first: of several the least counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rating {
    Underpowered,
    Degraded,
    Borderline,
    Okay,
    Good,
}

/// A rating's word in the file.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Word {
    Good,
    Okay,
    Borderline,
    Degraded,
    Underpowered,
    #[serde(alias = "unrated")]
    Unidentified,
}

impl Word {
    fn rating(self) -> Option<Rating> {
        match self {
            Word::Good => Some(Rating::Good),
            Word::Okay => Some(Rating::Okay),
            Word::Borderline => Some(Rating::Borderline),
            Word::Degraded => Some(Rating::Degraded),
            Word::Underpowered => Some(Rating::Underpowered),
            Word::Unidentified => None,
        }
    }
}

/// A preset's name in the file.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Optimized,
    Balanced,
    HighQuality,
}

/// A row of the cards or of the processors.
#[derive(Deserialize)]
struct Row {
    #[cfg(test)]
    id: String,
    #[serde(rename = "match")]
    by: Match,
    rating: Word,
}

/// What a card or a processor is known by.
#[derive(Deserialize)]
struct Match {
    /// An empty list fits every name; a row without one goes by its series or generation alone.
    names: Option<Vec<String>>,
    #[serde(default)]
    and_names: Vec<String>,
    min_vram_gb: Option<f64>,
    max_vram_gb: Option<f64>,
    #[serde(default)]
    ryzen_series: Vec<u32>,
    #[serde(default)]
    intel_generation: Vec<u32>,
}

impl Match {
    /// `name` in upper case, `gb` the card's memory where it is known.
    fn fits(&self, name: &str, gb: Option<f64>) -> bool {
        let any = |names: &[String]| names.iter().any(|n| name.contains(n.as_str()));
        let named = self.names.as_ref().is_some_and(|n| n.is_empty() || any(n));
        let series = ryzen_series(name).is_some_and(|s| self.ryzen_series.contains(&s));
        let generation = intel_generation(name).is_some_and(|g| self.intel_generation.contains(&g));
        // (Windows counts a little less than a card is sold with: 11.98 is 12.)
        let gb = gb.map(f64::round);
        (named || series || generation)
            && (self.and_names.is_empty() || any(&self.and_names))
            && self.min_vram_gb.is_none_or(|least| gb.is_some_and(|gb| gb >= least))
            && self.max_vram_gb.is_none_or(|most| gb.is_some_and(|gb| gb <= most))
    }
}

#[derive(Deserialize)]
struct RamRow {
    #[serde(rename = "match")]
    by: RamMatch,
    rating: Word,
}

#[derive(Deserialize)]
struct RamMatch {
    min_gb: f64,
}

/// How much memory should be free before the game starts, by how much there is.
#[derive(Deserialize)]
struct FreeRow {
    ram_gb: f64,
    want_free_gb: f64,
}

#[derive(Deserialize)]
struct MemoryInUse {
    /// The least memory first.
    rows: Vec<FreeRow>,
    restart_after_hours: f64,
}

impl MemoryInUse {
    fn sound(&self) -> bool {
        self.restart_after_hours > 0.
            && !self.rows.is_empty()
            && self.rows.iter().all(|r| r.want_free_gb > 0. && r.want_free_gb < r.ram_gb)
            && self.rows.windows(2).all(|w| w[0].ram_gb < w[1].ram_gb)
    }
    /// In proportion between two rows, and past either end by the share of the last.
    fn want_free(&self, ram_gb: f64) -> Option<f64> {
        let (first, last) = (self.rows.first()?, self.rows.last()?);
        let between = self.rows.windows(2).find(|w| (w[0].ram_gb..=w[1].ram_gb).contains(&ram_gb));
        Some(match between {
            Some(w) => w[0].want_free_gb + (w[1].want_free_gb - w[0].want_free_gb) * (ram_gb - w[0].ram_gb) / (w[1].ram_gb - w[0].ram_gb),
            None => {
                let end = if ram_gb < first.ram_gb { first } else { last };
                ram_gb * end.want_free_gb / end.ram_gb
            }
        })
    }
}

/// The preset for each rating of the whole PC.
#[derive(Deserialize)]
struct Recommend {
    good: Preset,
    okay: Preset,
    borderline: Preset,
    degraded: Preset,
    underpowered: Preset,
    unidentified: Preset,
}

#[derive(Deserialize)]
struct Table {
    format: u32,
    revision: u32,
    /// The names of cards that lack something the game asks for.
    gpu_unsupported: Vec<String>,
    gpu: Vec<Row>,
    cpu: Vec<Row>,
    ram: Vec<RamRow>,
    memory_in_use: MemoryInUse,
    recommend: Recommend,
}

/// The whole file, or nothing of it.
fn parse(text: &str) -> Option<Table> {
    serde_json::from_str::<Table>(&crate::shared::data_of(text)).ok().filter(|t| t.format == FORMAT && t.memory_in_use.sound())
}

fn table() -> Option<&'static Table> {
    static TABLE: OnceLock<Option<Table>> = OnceLock::new();
    TABLE.get_or_init(|| parse(&crate::shared::RATINGS.text())).as_ref()
}

/// The thousands of the four-digit number in a Ryzen's name: 5000 for "Ryzen 5 5600X".
fn ryzen_series(name: &str) -> Option<u32> {
    let after = name.split_once("RYZEN")?.1;
    let number = after.split(|c: char| !c.is_ascii_digit()).find(|n| n.len() == 4)?;
    Some(number.parse::<u32>().ok()? / 1000 * 1000)
}

/// What stands before the last three digits of a Core's model number: 11 for "i5-11400F".
fn intel_generation(name: &str) -> Option<u32> {
    let at = ["I3-", "I5-", "I7-", "I9-"].iter().find_map(|core| name.split_once(core))?.1;
    let end = at.find(|c: char| !c.is_ascii_digit()).unwrap_or(at.len());
    at[..end.checked_sub(3)?].parse().ok()
}

fn rate(rows: &[Row], name: &str, gb: Option<f64>) -> Option<Rating> {
    let name = name.to_uppercase();
    rows.iter().find(|r| r.by.fits(&name, gb))?.rating.rating()
}

/// The card, by its name as Windows has it; its memory in GB (0: not known) only tells apart those of
/// one name.
pub fn card(name: &str, vram_gb: f64) -> Option<Rating> {
    rate(&table()?.gpu, name, Some(vram_gb).filter(|gb| gb.is_finite() && *gb > 0.0))
}

pub fn processor(name: &str) -> Option<Rating> {
    rate(&table()?.cpu, name, None)
}

/// The memory in GB as it is sold ([`crate::profiles::sold_gb`]).
pub fn memory(sold_gb: f64) -> Option<Rating> {
    table()?.ram.iter().find(|r| sold_gb >= r.by.min_gb)?.rating.rating()
}

/// How much of the memory should be free before the game starts, in GB, with `ram_gb` of it as Windows counts it.
pub fn want_free(ram_gb: f64) -> Option<f64> {
    table()?.memory_in_use.want_free(ram_gb.round())
}

/// For how many hours Windows may have run before a restart is worth a word, where the memory is short.
pub fn restart_after_hours() -> Option<f64> {
    table().map(|t| t.memory_in_use.restart_after_hours)
}

/// Whether the card is one of a kind the game does not start on. Only a hint,
/// for where `larp.exe`, which tries the card itself, has not said.
pub fn hardly_runs(card: &str) -> bool {
    let card = card.to_uppercase();
    // "RX 550" is no RX 5500.
    let is_it = |hint: &String| card.match_indices(hint.as_str()).any(|(at, _)| !card[at + hint.len()..].starts_with(|c: char| c.is_ascii_digit()));
    table().is_some_and(|t| t.gpu_unsupported.iter().any(is_it))
}

/// The preset for a PC of this rating; `None`: nothing of it is rated.
pub fn preset(rating: Option<Rating>) -> Preset {
    let Some(t) = table() else { return Preset::Balanced };
    match rating {
        Some(Rating::Good) => t.recommend.good,
        Some(Rating::Okay) => t.recommend.okay,
        Some(Rating::Borderline) => t.recommend.borderline,
        Some(Rating::Degraded) => t.recommend.degraded,
        Some(Rating::Underpowered) => t.recommend.underpowered,
        None => t.recommend.unidentified,
    }
}

/// The file's own number, which grows with every change of it; 0 where it could not be read.
pub fn revision() -> u32 {
    table().map_or(0, |t| t.revision)
}

/// The number of another copy, if this launcher can go by it.
pub fn revision_of(text: &str) -> Option<u32> {
    parse(text).map(|t| t.revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Rating::*;

    #[test]
    fn the_file_built_in_is_read_whole() {
        let t = parse(FILE).expect("the file is not as the launcher reads it");
        let said: serde_json::Value = serde_json::from_str(&crate::shared::data_of(FILE)).unwrap();
        assert_eq!(u64::from(revision()), said["revision"].as_u64().unwrap());
        assert!(revision() >= 11);
        // The last row of each takes what no other did, and rates nothing.
        for rows in [&t.gpu, &t.cpu] {
            assert!(rows.last().is_some_and(|r| r.by.names.as_ref().is_some_and(Vec::is_empty) && r.rating.rating().is_none()));
        }
        // Names are looked for in upper case.
        let names = [&t.gpu, &t.cpu].into_iter().flatten().flat_map(|r| r.by.names.iter().flatten().chain(&r.by.and_names));
        assert!(names.chain(&t.gpu_unsupported).all(|n| *n == n.to_uppercase()));
        assert!(t.ram.windows(2).all(|w| w[0].by.min_gb > w[1].by.min_gb));
        // Each row by a name of its own.
        let ids: Vec<_> = t.gpu.iter().chain(&t.cpu).map(|r| &r.id).collect();
        assert!(ids.iter().enumerate().all(|(i, id)| **id == "unknown" || !ids[..i].contains(id)));
    }

    /// Everyone can read it: it says what is rated how, not why, by whom or from how much.
    #[test]
    fn the_file_holds_data_alone() {
        let said: serde_json::Value = serde_json::from_str(&crate::shared::data_of(FILE)).unwrap();
        let keys = |v: &serde_json::Value| v.as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
        let of = |list: &[&str]| list.iter().map(|k| (*k).to_owned()).collect();
        assert_eq!(keys(&said), of(&["name", "format", "revision", "updated", "ratings", "gpu_unsupported", "gpu", "cpu", "ram", "memory_in_use", "recommend"]));
        for row in ["gpu", "cpu", "ram"].iter().flat_map(|k| said[k].as_array().unwrap()) {
            assert_eq!(keys(row), of(&["id", "match", "rating"]), "{row}");
        }
    }

    #[test]
    fn a_file_that_is_not_understood_is_not_used_at_all() {
        assert!(parse("").is_none() && parse("{}").is_none() && parse(&FILE[..FILE.len() / 2]).is_none());
        assert!(parse(&FILE.replacen("\"format\": 1", "\"format\": 2", 1)).is_none());
        assert!(parse(&FILE.replacen("\"rating\": \"okay\"", "\"rating\": \"splendid\"", 1)).is_none());
        // What this launcher has no name for is passed over.
        assert!(parse(&FILE.replacen("\"format\": 1", "\"format\": 1, \"new\": {\"a\": [1]}", 1)).is_some());
    }

    /// A processor lands in the row that is meant for it.
    #[test]
    fn every_example_is_of_its_row() {
        let t = table().unwrap();
        for (id, name) in [
            ("ryzen_5500_5600g", "AMD Ryzen 5 5500"),
            ("ryzen_5500_5600g", "AMD Ryzen 5 5600G with Radeon Graphics"),
            ("ryzen_4500_4600g", "AMD Ryzen 5 4500"),
            ("ryzen_4500_4600g", "AMD Ryzen 5 4600G with Radeon Graphics"),
            ("ryzen_8_core_apu", "AMD Ryzen 7 5700G with Radeon Graphics"),
            ("ryzen_3", "AMD Ryzen 3 4100"),
            ("ryzen_3", "AMD Ryzen 3 3100"),
            ("xeon_e5_v3_v4", "Intel Xeon E5-2680 v4"),
            ("xeon_e5_v3_v4", "Intel Xeon E5-2670 v3"),
            ("xeon_other", "Intel Xeon E5-2650 v2"),
            ("ryzen_7000_up", "AMD Ryzen 5 7600"),
            ("ryzen_7000_up", "AMD Ryzen 7 9800X3D"),
            ("ryzen_5000_3000", "AMD Ryzen 5 5600X"),
            ("ryzen_5000_3000", "AMD Ryzen 7 3700X"),
            ("ryzen_1000_2000", "AMD Ryzen 5 2600"),
            ("ryzen_1000_2000", "AMD Ryzen 7 1700"),
            ("intel_10_to_14", "Intel Core i5-11400F"),
            ("intel_10_to_14", "Intel Core i7-13700K"),
            ("intel_8_9", "Intel Core i5-9400F"),
            ("intel_8_9", "Intel Core i7-8700K"),
            ("intel_4_to_7", "Intel Core i7-4790K"),
            ("intel_4_to_7", "Intel Core i5-7400"),
            ("ryzen_8000", "AMD Ryzen 5 8500G"),
            ("ryzen_8000", "AMD Ryzen 5 8400F"),
            ("ryzen_4000", "AMD Ryzen 7 4800H"),
            ("ryzen_4000", "AMD Ryzen 5 4600H"),
        ] {
            assert_eq!(t.cpu.iter().find(|r| r.by.fits(&name.to_uppercase(), None)).map(|r| r.id.as_str()), Some(id), "{name}");
        }
    }

    #[test]
    fn model_numbers_are_read_as_the_file_says() {
        for (name, series) in [
            ("AMD RYZEN 5 5600X 6-CORE PROCESSOR", Some(5000)), ("AMD RYZEN 5 PRO 4650G WITH RADEON GRAPHICS", Some(4000)), ("AMD RYZEN THREADRIPPER 2920X 12-CORE PROCESSOR", Some(2000)),
            ("AMD RYZEN 7 260 W/ RADEON 780M GRAPHICS", None), ("AMD RYZEN AI MAX+ 395", None), ("AMD FX-8350", None), ("INTEL(R) XEON(R) CPU E5-2680 V4 @ 2.40GHZ", None),
        ] {
            assert_eq!(ryzen_series(name), series, "{name}");
        }
        for (name, generation) in [
            ("11TH GEN INTEL(R) CORE(TM) I5-11400F @ 2.60GHZ", Some(11)), ("INTEL(R) CORE(TM) I7-4790K CPU @ 4.00GHZ", Some(4)), ("INTEL(R) CORE(TM) I9-9980HK CPU @ 2.40GHZ", Some(9)),
            ("INTEL(R) CORE(TM) I7 CPU 920 @ 2.67GHZ", None), ("INTEL(R) CORE(TM) I7-920", None), ("I5-", None), ("INTEL(R) CORE(TM) ULTRA 7 265K", None), ("AMD RYZEN 5 5600", None),
        ] {
            assert_eq!(intel_generation(name), generation, "{name}");
        }
    }

    /// RDNA 1 under each name it is sold and listed by.
    #[test]
    fn the_rx_5000_are_known_by_all_their_names() {
        for (name, gb, want) in [
            ("AMD Radeon RX 5700 XT", 7.98, Good), ("AMD Radeon RX 5700 XT 50th Anniversary", 7.98, Good), ("AMD Radeon RX 5700 / 5700 XT", 7.98, Okay),
            ("AMD Radeon RX 5700", 7.98, Okay), ("Radeon (TM) Pro W5700", 7.98, Okay), ("AMD Radeon RX 5600 XT", 5.98, Borderline),
            ("AMD Radeon RX 5600 OEM", 5.98, Borderline), ("AMD Radeon RX 5600M Series", 5.98, Borderline), ("AMD Radeon Pro 5600M", 7.98, Borderline),
            ("AMD Radeon RX 5500 XT", 7.98, Degraded), ("Radeon (TM) Pro W5500", 7.98, Degraded), ("AMD Radeon Pro 5500M", 3.98, Degraded),
            ("AMD Radeon RX 5500 XT", 3.98, Underpowered), ("AMD Radeon RX 5500M", 3.98, Underpowered), ("AMD Radeon RX 5500 XT", 0.0, Degraded),
        ] {
            assert_eq!(card(name, gb), Some(want), "{name} {gb}");
        }
        // More memory does not lift the smaller chip over the bigger one.
        assert!(card("AMD Radeon RX 5500 XT", 7.98) < card("AMD Radeon RX 5600 XT", 5.98));
    }

    #[test]
    fn the_memory_wanted_free_is_the_files() {
        for (ram, free) in [(7.9, 7.), (15.9, 12.), (23.9, 19.), (31.9, 26.), (47.9, 37.), (63.9, 48.), (127.9, 96.), (4., 3.5)] {
            assert_eq!(want_free(ram), Some(free), "{ram} GB");
        }
        assert_eq!(restart_after_hours(), Some(8.));
        // Rows that make no sense, and none at all, reject the whole file.
        let with = |key: &str, value: serde_json::Value| {
            let mut file: serde_json::Value = serde_json::from_str(&crate::shared::data_of(FILE)).unwrap();
            file["memory_in_use"][key] = value;
            parse(&file.to_string()).is_some()
        };
        let row = |ram: f64, free: f64| serde_json::json!({ "ram_gb": ram, "want_free_gb": free });
        assert!(with("rows", serde_json::json!([row(16., 10.)])));
        for rows in [vec![], vec![row(16., 17.)], vec![row(16., 0.)], vec![row(32., 26.), row(16., 12.)]] {
            assert!(!with("rows", rows.into()));
        }
        assert!(!with("restart_after_hours", 0.into()));
    }

    #[test]
    fn a_card_is_rated_by_its_name_and_never_by_its_memory_alone() {
        for (name, gb, want) in [
            ("AMD Radeon RX 9070 XT", 15.92, Some(Good)), ("AMD Radeon RX 7700 XT", 11.98, Some(Good)), ("AMD Radeon RX 7600", 7.98, None),
            ("AMD Radeon RX 6700 XT", 11.98, Some(Good)), ("AMD Radeon RX 6700", 9.98, Some(Good)), ("AMD Radeon RX 6700 XT", 0.0, None),
            ("AMD Radeon RX 6600", 7.98, Some(Borderline)), ("AMD Radeon RX 6500 XT", 3.98, None), ("NVIDIA GeForce GTX 1080 Ti", 11.0, Some(Degraded)),
            ("NVIDIA GeForce GTX 1070", 8.0, Some(Underpowered)), ("NVIDIA GeForce RTX 4090", 8.0, None), ("AMD Radeon(TM) Graphics", 16.0, None),
            ("Intel(R) Arc(TM) B580 Graphics", 12.0, None), ("AMD Radeon RX 6600", f64::NAN, Some(Borderline)), ("?", 0.0, None), ("", 16.0, None), ("\u{fffd}\u{1}", 8.0, None),
        ] {
            assert_eq!(card(name, gb), want, "{name} {gb}");
        }
    }

    /// Refused by the layer: not a rating, whatever else is known of them.
    #[test]
    fn a_card_that_cannot_run_the_game_has_no_rating() {
        for name in [
            "AMD Radeon RX 580 2048SP", "Radeon RX 580 Series", "Radeon RX 570 Series", "Radeon RX 560/570 Series", "Radeon RX 550/550 Series", "AMD Radeon RX 590 GME",
            "Radeon (TM) RX 480 Graphics", "AMD Radeon RX 460", "Radeon RX Vega", "Radeon RX Vega 64", "AMD Radeon VII",
        ] {
            assert!(card(name, 8.0).is_none() && card(name, 16.0).is_none() && hardly_runs(name), "{name}");
        }
        for name in ["AMD Radeon RX 5500 XT", "AMD Radeon RX 5600 XT", "AMD Radeon RX 5700 XT", "AMD Radeon RX 6600", "NVIDIA GeForce GTX 1070", "AMD Radeon(TM) Graphics", "", "?"] {
            assert!(!hardly_runs(name), "{name}");
        }
    }

    #[test]
    fn a_processor_is_rated_by_its_name_and_not_by_its_cores() {
        for (name, want) in [
            // Eight cores, and not good.
            ("AMD Ryzen 7 1700 Eight-Core Processor", Some(Degraded)), ("AMD Ryzen 7 2700X Eight-Core Processor", Some(Degraded)), ("AMD Ryzen 7 PRO 1700X Eight-Core Processor", Some(Degraded)),
            ("AMD Ryzen 5 5600X 6-Core Processor", Some(Okay)), ("AMD Ryzen 5 5500", Some(Borderline)), ("AMD Ryzen 5 5600G with Radeon Graphics", Some(Borderline)),
            ("AMD Ryzen 5 4500 6-Core Processor", Some(Degraded)), ("AMD Ryzen 7 5700G with Radeon Graphics", None), ("AMD Ryzen 7 5700X 8-Core Processor", Some(Okay)),
            ("AMD Ryzen 7 9800X3D 8-Core Processor", Some(Good)), ("AMD Ryzen 5 8400F 6-Core Processor", None), ("AMD Ryzen 3 4100 4-Core Processor", Some(Degraded)),
            ("Intel(R) Xeon(R) CPU E5-2680 v4 @ 2.40GHz", Some(Okay)), ("Intel(R) Xeon(R) CPU E5-2650 v2 @ 2.60GHz", None), ("Intel(R) Xeon(R) CPU E5-2670 0 @ 2.60GHz", None),
            ("12th Gen Intel(R) Core(TM) i5-12400F", Some(Okay)), ("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz", Some(Degraded)), ("Intel(R) Core(TM) i7-4790 CPU @ 3.60GHz", Some(Degraded)),
            ("Intel(R) Core(TM) Ultra 7 265K", None), ("Intel(R) Core(TM) i5-3470 CPU @ 3.20GHz", None), ("Genuine Intel(R) CPU 0000 @ 2.40GHz", None), ("", None),
        ] {
            assert_eq!(processor(name), want, "{name}");
        }
    }

    #[test]
    fn memory_is_good_from_32_gb() {
        for (gb, want) in [(64.0, Some(Good)), (32.0, Some(Good)), (24.0, Some(Okay)), (16.0, Some(Okay)), (12.0, None), (8.0, None), (0.0, None)] {
            assert_eq!(memory(gb), want, "{gb}");
        }
    }

    #[test]
    fn each_rating_has_its_preset() {
        for (rating, want) in [
            (Some(Good), Preset::HighQuality), (Some(Okay), Preset::Balanced), (Some(Borderline), Preset::Optimized), (Some(Degraded), Preset::Optimized),
            (Some(Underpowered), Preset::Optimized), (None, Preset::Balanced),
        ] {
            assert_eq!(preset(rating), want, "{rating:?}");
        }
    }

    /// Every card and processor of a long list of names is looked up. Printed with
    /// `--nocapture`: how many of the names have no rating.
    #[test]
    fn every_name_of_the_list_resolves() {
        let list: Vec<&str> = include_str!("../tests/hardware-names.txt").lines().skip(1).collect();
        let (cards, processors) = list.split_at(list.iter().position(|l| l.is_empty()).unwrap());
        let cards: Vec<(&str, f64)> = cards.iter().map(|l| l.split_once('\t').map(|(n, gb)| (n, gb.parse().unwrap())).unwrap()).collect();
        let processors = &processors[1..];
        assert_eq!((cards.len(), processors.len()), (111, 250));
        let unrated: Vec<_> = cards.iter().filter(|(n, gb)| card(n, *gb).is_none()).collect();
        let refused = cards.iter().filter(|(n, _)| hardly_runs(n)).count();
        let unknown: Vec<_> = processors.iter().filter(|n| processor(n).is_none()).collect();
        println!("cards without a rating: {} ({refused} of them refused) {unrated:?}\nprocessors: {} {unknown:?}", unrated.len(), unknown.len());
        assert!(cards.iter().filter(|(n, _)| hardly_runs(n)).all(|(n, gb)| card(n, *gb).is_none()));
        // Of the RX 5000 none is left out.
        assert!(!unrated.iter().any(|(n, _)| n.contains("RX 5") && !hardly_runs(n)), "{unrated:?}");
    }
}
