//! OptiScaler beside LumeGX: which loaded DLL it is, and whether its own file says that it
//! generates frames. Then the layer's frame generation stays off, as two generators at once
//! show frames out of step, and on some PCs the card was lost with both.
//!
//! It is known by the version resource of a loaded DLL ([`named`]), whatever its name: beside a
//! game it goes as `dxgi.dll`, `winmm.dll` and others, names that any mod uses. Its
//! `OptiScaler.ini`, beside the DLL or beside `larp.exe`, says what it does
//! ([`route`]). A build of it that calls itself something else (HelixSR Scaler, say) is taken
//! for it where that file lies beside a foreign `dxgi.dll` or the like ([`by_its_file`]). `auto` there is off, OptiScaler's own default. With `FGInput=dlssg` or `nukems`
//! it does not generate beside a game's DLSS frame generation but in its place, from what the
//! game gives that; the layer's then stays as it is.
//!
//! The file tells of a wish: OptiScaler's menu can change it in play, which is not seen here.
//! Only `LARP_FG_WITH_OPTISCALER=1` goes before it; a value picked in the `F10` menu or the launcher does not.
//!
//! That a generator of OptiScaler's own holds the layer's off, and the rule by its
//! two entries are from Mandy (4fe1419e7, GPL-3.0-or-later); the tool known by its version resource and
//! the reading of its file are from larpcity/larp (`fgtools.rs`, GPL-3.0-or-later). The code is ours.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const INI: &str = "OptiScaler.ini";

/// Whether a version resource with these texts is OptiScaler's.
pub(crate) fn named(texts: &[Option<String>]) -> bool {
    texts.iter().flatten().any(|text| text.to_ascii_lowercase().contains("optiscaler"))
}

/// Whether the file at `path` is OptiScaler, by its version resource.
fn is_it(path: &Path) -> bool {
    named(&crate::nodevice::version_texts(path, ["ProductName", "OriginalFilename"]))
}

/// OptiScaler's DLL among the loaded `modules` (full paths) outside the folder of Windows.
fn among(modules: &[String], windows: &str, mut is_it: impl FnMut(&Path) -> bool) -> Option<PathBuf> {
    let windows = format!(r"{}\", windows.trim_end_matches('\\').to_lowercase());
    let others = modules.iter().filter(|m| !m.trim_start_matches(r"\\?\").to_lowercase().starts_with(&windows));
    others.map(Path::new).find(|m| is_it(m)).map(Path::to_owned)
}

/// OptiScaler's DLL, if one is loaded. Looked for once: mods are loaded before the first use.
pub(crate) fn dll() -> Option<&'static Path> {
    static DLL: OnceLock<Option<PathBuf>> = OnceLock::new();
    DLL.get_or_init(|| {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        let began = std::time::Instant::now();
        let modules = crate::uploadheaps::loaded_modules();
        let mut read = 0;
        let found = among(&modules, &windows, |m| {
            read += 1;
            is_it(m)
        });
        tracing::info!(
            "other programs: {} loaded modules looked through for OptiScaler in {:.1} ms, {read} of them read; {}",
            modules.len(),
            began.elapsed().as_secs_f64() * 1e3,
            if found.is_some() { "found" } else { "none by its own word" }
        );
        found
    })
    .as_deref()
}

/// What OptiScaler does with frame generation, as its file says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    /// Nothing: off, left at `auto`, or no input or output named.
    Off,
    /// It stands in for a game's DLSS frame generation (`FGInput`).
    ForDlss(String),
    /// It generates by itself (`FGInput`, `FGOutput`).
    Own(String, String),
}

/// What the text of `OptiScaler.ini` says. Sections and keys in any case, `;` and `#` begin a comment.
fn route(ini: &str) -> Route {
    let (mut section, mut on, mut input, mut output) = (String::new(), false, None, None);
    for line in ini.lines() {
        let line = line.trim_start_matches('\u{feff}').split([';', '#']).next().unwrap_or_default().trim();
        if let Some(name) = line.strip_prefix('[') {
            section = name.trim_end_matches(']').trim().to_ascii_lowercase();
        }
        let Some((key, value)) = line.split_once('=').filter(|_| section == "framegen") else { continue };
        let value = value.trim().to_ascii_lowercase();
        let of = |value: String| Some(value).filter(|v| !matches!(v.as_str(), "" | "auto" | "nofg"));
        match key.trim().to_ascii_lowercase().as_str() {
            "enabled" => on = matches!(value.as_str(), "true" | "1"),
            "fginput" => input = of(value),
            "fgoutput" => output = of(value),
            _ => {}
        }
    }
    match (on, input, output) {
        (true, Some(input), Some(_)) if matches!(input.as_str(), "dlssg" | "nukems") => Route::ForDlss(input),
        (true, Some(input), Some(output)) => Route::Own(input, output),
        _ => Route::Off,
    }
}

/// OptiScaler's file is some 60 KB; no more than this of one is read.
const MOST_INI: u64 = 1 << 20;

/// The text of OptiScaler's file in the first of `folders` that has one.
fn ini_in(folders: &[PathBuf]) -> Option<String> {
    use std::io::Read;
    folders.iter().find_map(|folder| {
        let mut bytes = Vec::new();
        std::fs::File::open(folder.join(INI)).ok()?.take(MOST_INI).read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    })
}

/// The text of the file beside OptiScaler's `dll`, else beside us.
fn ini_text(dll: &Path) -> Option<String> {
    let folders: Vec<PathBuf> = [dll.parent().map(Path::to_owned), crate::uploadheaps::own_folder()].into_iter().flatten().collect();
    ini_in(&folders)
}

/// Whether a foreign DLL beside us that calls its `product` so is taken for OptiScaler by the file beside it.
/// ReShade is not: there the file is left over.
fn by_its_file(product: Option<&str>, file: bool) -> bool {
    file && !product.is_some_and(|p| p.to_ascii_lowercase().contains("reshade"))
}

/// OptiScaler's DLL and how the log names it: by its own word, else by its file beside a foreign DLL.
fn known() -> Option<(PathBuf, String)> {
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(dll) = dll() {
        return Some((dll.to_owned(), format!("OptiScaler is loaded as {}", name(dll))));
    }
    let path = crate::uploadheaps::own_folder()?.join(crate::uploadheaps::proxy()?);
    let [product] = crate::nodevice::version_texts(&path, ["ProductName"]);
    let file = path.parent().is_some_and(|folder| folder.join(INI).is_file());
    by_its_file(product.as_deref(), file).then(|| {
        let said = product.unwrap_or_else(|| "it names no product".to_owned());
        let says = format!("{} ({said}) is taken for OptiScaler, as OptiScaler.ini lies beside it", name(&path));
        (path, says)
    })
}

/// Whether the layer's frame generation is to stay off, and what the log says of it.
fn judged(route: &Route, both: bool) -> (bool, Option<String>) {
    match route {
        Route::Off => (false, None),
        Route::ForDlss(input) => (
            false,
            Some(format!("OptiScaler.ini has it stand in for DLSS frame generation (FGInput={input}), not generate by itself: LumeGX's own stays as chosen")),
        ),
        Route::Own(input, output) if both => (
            false,
            Some(format!(
                "OptiScaler.ini says that OptiScaler generates frames (FGInput={input}, FGOutput={output}), and LARP_FG_WITH_OPTISCALER=1 keeps LumeGX's own too: both may generate"
            )),
        ),
        Route::Own(input, output) => (
            true,
            Some(format!(
                "LumeGX's own stays off in this run, as OptiScaler.ini says that OptiScaler generates frames (FGInput={input}, FGOutput={output}), and two at once do \
                 not go together; to use LumeGX's, set Enabled=false under [FrameGen] there, or set LARP_FG_WITH_OPTISCALER=1"
            )),
        ),
    }
}

/// OptiScaler's file holds the layer's frame generation off, as found once at the start. Said in the log.
pub(crate) fn at_start() -> bool {
    static HOLDS: OnceLock<bool> = OnceLock::new();
    *HOLDS.get_or_init(|| {
        let Some((dll, known)) = known() else { return false };
        let both = crate::fgcar::opt_in("LARP_FG_WITH_OPTISCALER", std::env::var_os("LARP_FG_WITH_OPTISCALER").as_deref());
        // (What answers our call is its choice, and nothing tells us.)
        tracing::info!(
            "upscaler: {known}; it may draw with an upscaler of its own choice, whatever upscaler LumeGX names here and in its menu (OptiScaler's menu and log say which)"
        );
        let route = ini_text(&dll).map_or(Route::Off, |text| route(&text));
        let (holds, says) = judged(&route, both);
        match says {
            Some(says) if route != Route::Off && !matches!(route, Route::ForDlss(_)) => tracing::warn!("frame generation: {known}: {says}"),
            Some(says) => tracing::info!("frame generation: {known}: {says}"),
            None => tracing::info!("frame generation: {known}; its own frame generation is off by its file"),
        }
        holds
    })
}

/// Whether the layer's frame generation stays off for OptiScaler's: to the end of the run, whatever
/// the menu or a saved choice asks for. (A pick in the menu lifted it once, and both then generated.)
pub(crate) fn holds() -> bool {
    #[cfg(test)]
    if HELD_IN_TEST.get() {
        return true;
    }
    at_start()
}

#[cfg(test)]
thread_local! {
    /// OptiScaler generates, for the test on this thread.
    pub(crate) static HELD_IN_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(input: &str, output: &str) -> Route {
        Route::Own(input.to_owned(), output.to_owned())
    }

    #[test]
    fn it_is_known_by_its_version_resource_whatever_its_name() {
        let texts = |a: &str, b: &str| [a, b].map(|t| (!t.is_empty()).then(|| t.to_owned()));
        assert!(named(&texts("OptiScaler", "")) && named(&texts("", "OptiScaler.dll")));
        assert!(!named(&texts("ReShade", "ReShade64.dll")) && !named(&texts("", "")));
        let modules = [r"C:\Windows\System32\dxgi.dll", r"D:\Game\bin\larp.exe", r"D:\Game\bin\mods\renamed.asi"].map(str::to_owned);
        let it = |m: &Path| m.extension().is_some_and(|e| e == "asi") || m.ends_with(r"System32\dxgi.dll");
        assert_eq!(among(&modules, r"C:\WINDOWS", it), Some(PathBuf::from(&modules[2])));
        assert_eq!(among(&modules[..2], r"C:\WINDOWS", it), None);
        // Windows' own files have texts, and none of it.
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\dxgi.dll");
        let said = crate::nodevice::version_texts(&system, ["ProductName", "OriginalFilename"]);
        assert!(said[0].as_deref().is_some_and(|t| t.contains("Windows")), "{said:?}");
        assert!(!is_it(&system) && !is_it(Path::new(r"C:\no such file.dll")));
        assert_eq!(dll(), None);
    }

    #[test]
    fn its_file_beside_a_dll_of_another_name_counts_and_a_huge_one_is_cut() {
        assert!(by_its_file(Some("HelixSR Scaler"), true) && by_its_file(None, true));
        assert!(!by_its_file(Some("ReShade"), true) && !by_its_file(Some("HelixSR Scaler"), false) && !by_its_file(None, false));
        let folder = std::env::temp_dir().join(format!("larp-optiscaler-ini-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let folders = [folder.join("none"), folder.clone()];
        assert_eq!(ini_in(&folders), None);
        let mut text = "[FrameGen]\nEnabled=true\nFGInput=upscaler\nFGOutput=xefg\n".to_owned();
        std::fs::write(folder.join(INI), &text).unwrap();
        assert_eq!(route(&ini_in(&folders).unwrap()), own("upscaler", "xefg"));
        // Cut in the middle: what is not there is not said.
        std::fs::write(folder.join(INI), &text[..30]).unwrap();
        assert_eq!(route(&ini_in(&folders).unwrap()), Route::Off);
        text.push_str(&"; and so on\n".repeat(400_000));
        std::fs::write(folder.join(INI), &text).unwrap();
        let read = ini_in(&folders).unwrap();
        assert_eq!((read.len() as u64, route(&read)), (MOST_INI, own("upscaler", "xefg")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_a_generator_named_and_turned_on_is_its_own() {
        for (ini, is) in [
            ("[FrameGen]\nEnabled=auto\nFGInput=auto\nFGOutput=auto\n", Route::Off),
            ("[FrameGen]\nEnabled=auto\nFGInput=upscaler\nFGOutput=fsrfg\n", Route::Off),
            ("[FrameGen]\nEnabled=false\nFGInput=upscaler\nFGOutput=fsrfg\n", Route::Off),
            ("[FrameGen]\nEnabled=true\nFGInput=nofg\nFGOutput=xefg\n", Route::Off),
            ("[FrameGen]\nEnabled=true\nFGInput=upscaler\n", Route::Off),
            ("[FSRFG]\nEnabled=true\nFGInput=upscaler\nFGOutput=fsrfg\n", Route::Off),
            ("; [FrameGen]\n;Enabled=true\n;FGInput=upscaler\n", Route::Off),
            ("", Route::Off),
            ("\u{feff}[framegen]\r\nenabled = TRUE ; on\r\nfginput = Upscaler\r\nFGOutput = XeFG\r\n[Log]\r\nEnabled=false\r\n", own("upscaler", "xefg")),
            ("[FrameGen]\nEnabled=1\nFGInput=fsrfg\nFGOutput=fsrfg\n", own("fsrfg", "fsrfg")),
            ("[FrameGen]\nEnabled=true\nFGInput=dlssg\nFGOutput=xefg\n", Route::ForDlss("dlssg".to_owned())),
            ("[FrameGen]\nEnabled=true\nFGInput=nukems\nFGOutput=nukems\n", Route::ForDlss("nukems".to_owned())),
        ] {
            assert_eq!(route(ini), is, "{ini:?}");
        }
    }

    #[test]
    fn its_own_holds_ours_unless_the_player_wants_both() {
        let (off, says) = judged(&own("upscaler", "xefg"), false);
        assert!(off && says.is_some_and(|s| s.contains("FGOutput=xefg") && !s.contains("F10") && s.contains("LARP_FG_WITH_OPTISCALER=1")));
        assert!(!judged(&own("upscaler", "xefg"), true).0);
        for both in [false, true] {
            assert_eq!(judged(&Route::Off, both), (false, None));
            assert!(!judged(&Route::ForDlss("dlssg".to_owned()), both).0);
        }
        // None is loaded in a test: nothing is held.
        assert!(!holds());
    }

    /// `LARP_TEST_OPTISCALER`: the path of a real one, with its file beside it as it comes.
    #[test]
    #[ignore = "needs OptiScaler's files"]
    fn the_real_one_is_known() {
        let path = PathBuf::from(std::env::var_os("LARP_TEST_OPTISCALER").expect("LARP_TEST_OPTISCALER"));
        assert!(is_it(&path));
        assert_eq!(route(&ini_text(&path).expect("its file")), Route::Off);
    }
}
