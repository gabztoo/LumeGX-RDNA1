//! `launcher.ini`: the launcher's choices, as `launcher.ps1` kept them (the same keys, defaults,
//! order and format, so that an update keeps every choice). A line `key = value`; unknown keys
//! are dropped, a key missing takes its default.

use std::path::Path;

/// Every key with its default, in the order they are written.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("ui_language", ""),
    ("game_dir", ""),
    ("console", "series-s"),
    ("language", "auto"),
    ("skip_intro", "off"),
    ("window_mode", "windowed"),
    ("resolution", "default"),
    ("screen_size", "on"),
    ("frame_rate", "40"),
    ("hdr", "off"),
    ("exposure", "0"),
    ("upscaler", "fsr balanced"),
    ("fsr_version", "newest"),
    ("dlss_model", "e"),
    ("sharpening", "1"),
    ("frame_generation", "off"),
    ("texture_detail", "full"),
    ("stream_budget", "2500"),
    ("fps_profile", "custom"),
    ("input", "auto"),
    ("keyboard", "classic"),
    ("darner_mouse", "off"),
    ("mouse_sens", "1.0"),
    ("invert_y", "off"),
    ("prompts", "auto"),
    ("ds_triggers", "off"),
    ("first_person", "off"),
    ("perf_panel", "off"),
    ("audio_lock", "auto"),
    ("metrics", "off"),
    ("pipelines_all", "off"),
    ("pipeline_wait", "off"),
    ("mesh_batch", "32"),
    ("extra", ""),
    ("close_on_play", "on"),
    ("last_tab", "game"),
    ("nv_heap", "ask"),
    ("nv_heap_crash", "0"),
    ("update_check", "on"),
    ("saves_import", "ask"),
    ("crash_seen", "0"),
];

/// The keys a Reset puts back to their defaults: every choice of the pages (the game folder is
/// kept by the caller); the language of the launcher and the hidden keys are not touched.
pub const RESET_KEEPS: &[&str] = &["ui_language", "game_dir", "last_tab", "nv_heap", "nv_heap_crash", "update_check", "saves_import", "crash_seen"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    values: Vec<(&'static str, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { values: DEFAULTS.iter().map(|&(k, v)| (k, v.to_owned())).collect() }
    }
}

impl Settings {
    pub fn get(&self, key: &str) -> &str {
        self.values.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        if let Some(slot) = self.values.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value.into();
        }
    }

    pub fn on(&self, key: &str) -> bool {
        self.get(key) == "on"
    }

    /// The defaults with every line of `text` that names a known key (`key = value`).
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut keyboard = false;
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}');
            let Some((key, value)) = line.split_once('=') else { continue };
            let key = key.trim();
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                continue;
            }
            keyboard |= key == "keyboard";
            s.set(key, value.trim());
        }
        // A file from before the keyboard's scheme was chosen: Darner's where its switch was on.
        if !keyboard && !text.trim().is_empty() {
            s.set("keyboard", if s.on("darner_mouse") { "darner" } else { "classic" });
        }
        s
    }

    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path).map(|t| Settings::parse(&t)).unwrap_or_default()
    }

    pub fn text(&self) -> String {
        let mut out = String::from("; LumeGX launcher settings (written by the LumeGX launcher)\r\n");
        for (k, v) in &self.values {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.text())
    }

    /// The choices back to their defaults, but the game folder (`game_dir`) and what
    /// [`RESET_KEEPS`] names.
    pub fn reset(&mut self, game_dir: &str) {
        for (k, v) in DEFAULTS {
            if !RESET_KEEPS.contains(k) {
                self.set(k, *v);
            }
        }
        self.set("game_dir", game_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_keys_are_read_unknown_ones_dropped_and_missing_ones_defaulted() {
        let s = Settings::parse("; comment\r\ngame_dir = D:\\Games\\x \r\nupscaler=dlss quality\nbogus = 1\nKEY = 2\n");
        assert_eq!(s.get("game_dir"), "D:\\Games\\x");
        assert_eq!(s.get("upscaler"), "dlss quality");
        assert_eq!(s.get("console"), "series-s");
        assert_eq!(s.get("bogus"), "");
        let back = Settings::parse(&s.text());
        assert_eq!(back, s);
    }

    #[test]
    fn reset_keeps_the_folder_and_the_hidden_keys() {
        let mut s = Settings::default();
        s.set("upscaler", "game taa");
        s.set("crash_seen", "42");
        s.set("ui_language", "pt");
        s.reset("C:\\g");
        assert_eq!(s.get("upscaler"), "fsr balanced");
        assert_eq!(s.get("crash_seen"), "42");
        assert_eq!(s.get("ui_language"), "pt");
        assert_eq!(s.get("game_dir"), "C:\\g");
    }
}
