//! Only canonical numeric releases from the project or the publisher pinned at build time.
use crate::paths::LAUNCHER_EXE;
use crate::paths::{RELEASE_API, RELEASE_DOWNLOAD, RELEASE_LATEST, Root};
use anyhow::{Context, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const VISTA: &str = env!("LUMEGX_LAUNCHER_VERSION");
/// The launcher's own update channel: where its releases are. By default the engine's repository,
/// where a release tagged 3.x and up is the launcher's ([`own_channel`]) and carries
/// `LumeGX-Vista-<version>.exe` with its `.sha256`; a build may name another repository
/// (`VISTA_RELEASE_REPO`). So a fix of the launcher's does not wait for the next release of the
/// game. An update of the game still brings the launcher it was built with, which then finds
/// any newer one of its own here.
pub const PUBLISHER: Option<&str> = Some(match option_env!("VISTA_RELEASE_REPO") {
    Some(repo) => repo,
    None => ENGINE,
});
pub type Progress = std::sync::Arc<std::sync::Mutex<String>>;
type Base = (u32, u32, u32);
/// Its numbers, what kind it is ([`PLAIN`], or one before it), and which of that kind.
type Rank = ([u32; 4], u8, u32);
const PLAIN: u8 = 3;

/// "1.0.18", or "1.0.18.1" for a fix of it. No zero before a number: a date is not a version.
fn numbers(text: &str) -> Option<[u32; 4]> {
    let mut all = [0; 4];
    let mut count = 0;
    for part in text.split('.') {
        let n: u32 = part.parse().ok()?;
        if n.to_string() != part {
            return None;
        }
        *all.get_mut(count)? = n;
        count += 1;
    }
    (count >= 3).then_some(all)
}
/// A release's place among the others, from its tag as people write them: "v1.0.18", "1.0.18.1", "1.0.18-hotfix",
/// "1.0.18_fix2", "1.0.18-beta.3". A fix comes after its version and before the next one. A word not known here is
/// not guessed at: it may be a build for one tester ([`UNREAD`]).
fn parse(s: &str) -> Option<Rank> {
    let s = s.trim().to_ascii_lowercase();
    let s = s.strip_prefix('v').unwrap_or(&s);
    if s.len() > 40 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) {
        return None;
    }
    let (base, rest) = s.split_at(s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()));
    if rest.is_empty() {
        return Some((numbers(base)?, PLAIN, 0));
    }
    let mut v = numbers(base.trim_end_matches('.'))?;
    let rest = rest.trim_start_matches(['.', '-', '_']);
    let (word, rest) = rest.split_at(rest.find(|c: char| !c.is_ascii_lowercase()).unwrap_or(rest.len()));
    let rest = rest.trim_start_matches(['.', '-', '_']);
    let n: u32 = if rest.is_empty() { 0 } else { rest.parse().ok()? };
    match word {
        "alpha" => Some((v, 0, n)),
        "beta" | "b" | "pre" | "preview" | "prerelease" | "test" | "dev" | "nightly" => Some((v, 1, n)),
        "rc" => Some((v, 2, n)),
        "hotfix" | "hf" | "fix" | "bugfix" | "patch" | "p" | "rev" | "r" | "update" => {
            v[3] = v[3].checked_add(n.max(1))?;
            Some((v, PLAIN, 0))
        }
        // "1.0.18-2"
        "" if n > 0 => {
            v[3] = v[3].checked_add(n)?;
            Some((v, PLAIN, 0))
        }
        _ => None,
    }
}
/// The tags of the last list that no version was read from: they are offered to nobody, and `play.log` names them.
static UNREAD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn unread_note() -> Option<String> {
    let tags = UNREAD.lock().ok()?;
    (!tags.is_empty()).then(|| format!("launcher       releases whose tag is no version it knows, not offered: {}", tags.join(", ")))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Base,
    pub tag: String,
    pub vista: bool,
    pub restore: Option<PathBuf>,
    pub date: String,
    pub body: String,
    pub bytes: u64,
    pub ready: bool,
    /// Marked as a pre-release on its page, whatever its tag says.
    pub pre: bool,
    /// The SHA-256 of its package, where the list names it.
    pub sum: String,
    /// The version installed, whose package is another one now.
    pub again: bool,
}
impl Release {
    pub fn version_text(&self) -> String {
        self.tag.trim_start_matches(['v', 'V']).to_owned()
    }
    pub fn name(&self) -> String {
        if self.vista {
            format!("LumeGX-Vista-{}.exe", self.version_text())
        } else {
            format!("LumeGX-{}.zip", self.version_text())
        }
    }
    pub fn zip_url(&self) -> String {
        let base = if self.vista {
            format!(
                "https://github.com/{}/releases/download",
                PUBLISHER.unwrap_or_default()
            )
        } else {
            RELEASE_DOWNLOAD.to_string()
        };
        format!("{base}/{}/{}", self.tag, self.name())
    }
    pub fn beta(&self) -> bool {
        self.pre || parse(&self.tag).is_some_and(|r| r.1 < PLAIN)
    }
    pub fn newer(&self, installed: &str) -> bool {
        parse(installed)
            .zip(parse(&self.tag))
            .is_some_and(|(a, b)| b > a)
    }
}
/// Whether two names are one release's: "v1.0.18-hotfix" and "1.0.18-hotfix".
pub fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.trim().trim_start_matches(['v', 'V']).to_ascii_lowercase();
    plain(a) == plain(b) || parse(a).zip(parse(b)).is_some_and(|(a, b)| a == b)
}
pub fn from_tag(tag: &str) -> Option<Release> {
    let ([a, b, c, _], ..) = parse(tag)?;
    Some(Release {
        version: (a, b, c),
        tag: tag.trim().into(),
        vista: false,
        restore: None,
        date: String::new(),
        body: String::new(),
        bytes: 0,
        ready: true,
        pre: false,
        sum: String::new(),
        again: false,
    })
}
pub fn release_of_tag(tag: &str) -> Option<Release> {
    from_tag(tag).filter(|r| !r.beta())
}
#[derive(Default)]
pub struct Catalog {
    pub history: Vec<Release>,
    pub fallback: bool,
}
impl Catalog {
    pub fn candidate(&self, beta: bool) -> Option<&Release> {
        self.history.iter().find(|r| beta || !r.beta())
    }
}
/// The engine's repository.
const ENGINE: &str = "gabztoo/LumeGX-RDNA1";

/// In the shared repository the launcher's tags are 3.x and up, the engine's below.
fn own_channel(r: &Release, vista: bool) -> bool {
    (r.version.0 >= 3) == vista
}

fn decode(json: &str, vista: bool) -> anyhow::Result<Catalog> {
    let data: Vec<Value> = serde_json::from_str(json)?;
    let mut history = Vec::new();
    let mut unread = Vec::new();
    for row in data {
        if row["draft"] == true {
            continue;
        }
        let tag = row["tag_name"].as_str().unwrap_or_default();
        let Some(mut item) = from_tag(tag) else {
            unread.push(tag.chars().filter(|c| !c.is_control()).take(60).collect::<String>());
            continue;
        };
        item.pre = row["prerelease"] == true;
        item.vista = vista;
        item.date = row["published_at"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(10)
            .collect();
        item.body = row["body"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(30000)
            .collect();
        let assets = row["assets"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let name = item.name();
        let package = assets.iter().find(|a| a["name"] == name);
        item.bytes = package.and_then(|a| a["size"].as_u64()).unwrap_or_default();
        item.sum = package.and_then(|a| a["digest"].as_str()?.strip_prefix("sha256:")).unwrap_or_default().to_ascii_lowercase();
        let checksum = format!("{name}.sha256");
        item.ready = item.bytes > 0 && assets.iter().any(|a| a["name"] == checksum);
        // One repository for both channels: a launcher release lacks the engine's zip and an
        // engine release lacks the launcher's exe; neither is listed in the other channel.
        let other_channel = assets.iter().any(|a| {
            a["name"].as_str().is_some_and(|n| n.starts_with("LumeGX-Vista-") && n.ends_with(".exe"))
        });
        if item.bytes == 0 && (vista || other_channel) {
            continue;
        }
        history.push(item);
    }
    if !vista && let Ok(mut all) = UNREAD.lock() {
        *all = unread;
    }
    // In the shared repository, whatever files a release has so far (see `own_channel`).
    if !vista || PUBLISHER.is_none_or(|p| p == ENGINE) {
        history.retain(|r| own_channel(r, vista));
    }
    history.sort_by_key(|r| std::cmp::Reverse(parse(&r.tag)));
    ensure!(!history.is_empty(), "GitHub · no compatible releases");
    Ok(Catalog {
        history,
        fallback: false,
    })
}
pub fn catalog(vista: bool, beta: bool) -> anyhow::Result<Catalog> {
    let repo = if vista {
        PUBLISHER.context("Launcher · offline")?
    } else {
        ENGINE
    };
    larp_net::text(&format!(
        "https://api.github.com/repos/{repo}/releases?per_page=30"
    ))
    .and_then(|s| decode(&s, vista))
    .or_else(|err| public_feed(repo, vista, beta).map_err(|_| err))
}
// Atom provides the release list without the API's request budget. Only
// include stable versions up to the independently confirmed latest redirect.
fn atom(xml: &str, stable: Option<Release>, vista: bool) -> Catalog {
    let mut history = Vec::new();
    for entry in xml.split("<entry>").skip(1) {
        let Some(id) = entry
            .split_once("<id>")
            .and_then(|(_, s)| s.split_once("</id>"))
            .map(|(s, _)| s)
        else {
            continue;
        };
        let Some(mut item) = id.rsplit('/').next().and_then(from_tag) else {
            continue;
        };
        if !item.beta() && !stable.as_ref().is_some_and(|s| parse(&item.tag) <= parse(&s.tag)) {
            continue;
        }
        item.vista = vista;
        item.ready = false;
        item.date = entry
            .split_once("<updated>")
            .map(|(_, s)| s.chars().take(10).collect())
            .unwrap_or_default();
        history.push(item);
    }
    if let Some(mut r) = stable
        && !history.iter().any(|v| v.tag == r.tag)
    {
        r.vista = vista;
        r.ready = false;
        history.push(r)
    }
    history.sort_by_key(|r| std::cmp::Reverse(parse(&r.tag)));
    Catalog {
        history,
        fallback: true,
    }
}
/// The newest release of a channel that its own page does not call a pre-release, for when GitHub's "latest" is the
/// other channel's. The list itself does not say it; `page` is a tag's page. Only a few are looked at.
fn newest_stable(xml: &str, vista: bool, page: impl Fn(&str) -> Option<String>) -> Option<Release> {
    let mut plain = atom(xml, from_tag(&format!("v{0}.{0}.{0}", u32::MAX)), vista).history;
    plain.retain(|r| own_channel(r, vista) && !r.beta() && r.version.0 != u32::MAX);
    plain.truncate(3);
    plain.into_iter().find(|r| page(&r.tag).is_some_and(|p| p.contains(&format!("/releases/tag/{}\"", r.tag)) && !p.contains(">Pre-release<")))
}
fn public_feed(repo: &str, vista: bool, beta: bool) -> anyhow::Result<Catalog> {
    let base = format!("https://github.com/{repo}/releases");
    let stable = larp_net::location(&format!("{base}/latest"))
        .ok()
        .and_then(|url| {
            url.trim_end_matches('/')
                .rsplit('/')
                .next()
                .and_then(release_of_tag)
        });
    let xml = larp_net::text(&format!("{base}.atom"));
    if beta {
        ensure!(xml.is_ok(), "GitHub · beta feed")
    }
    let xml = xml.unwrap_or_default();
    let stable = match stable {
        Some(r) if !own_channel(&r, vista) => newest_stable(&xml, vista, |tag| larp_net::text(&format!("{base}/tag/{tag}")).ok()),
        r => r,
    };
    let mut feed = atom(&xml, stable, vista);
    // The feed has no file lists.
    feed.history.retain(|r| own_channel(r, vista));
    let r = feed
        .history
        .iter_mut()
        .find(|r| beta || !r.beta())
        .context("GitHub · releases")?;
    let url = r.zip_url();
    r.ready = larp_net::text(&format!("{url}.sha256"))
        .ok()
        .and_then(|s| {
            s.trim_start_matches('\u{feff}')
                .split_whitespace()
                .next()
                .map(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or(false);
    Ok(feed)
}

pub fn latest() -> anyhow::Result<Option<Release>> {
    if let Ok(url) = larp_net::location(RELEASE_LATEST)
        && let Some(r) = url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(release_of_tag)
        && own_channel(&r, false)
    {
        return Ok(Some(r));
    }
    // GitHub's latest is a launcher's release, or there was no answer: the engine's own list.
    if let Ok(list) = catalog(false, false) {
        return Ok(list.candidate(false).cloned());
    }
    let data: Value = serde_json::from_str(&larp_net::text(RELEASE_API)?)?;
    Ok(data["tag_name"].as_str().and_then(release_of_tag).filter(|r| own_channel(r, false)))
}
pub fn install(root: &Root, release: &Release, progress: &Progress) -> anyhow::Result<bool> {
    crate::recovery::install(root, release, progress)
}

pub fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// At the start: what an update left, the previous launcher renamed. (No script goes, whatever its name: it may be the
/// player's.)
pub fn tidy(root: &Root) {
    let me = root.dir.join(LAUNCHER_EXE);
    let _ = std::fs::remove_file(old_path(&me));
    crate::recovery::tidy(root);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game's update goes by the game's version alone: the launcher's releases, however much
    /// higher their numbers, are neither offered for it nor in its way.
    #[test]
    fn the_games_update_is_not_held_by_the_launchers_version() {
        let json = serde_json::json!([
            {"tag_name":"v3.9.0","assets":[{"name":"LumeGX-Vista-3.9.0.exe","size":20},{"name":"LumeGX-Vista-3.9.0.exe.sha256"}]},
            {"tag_name":"v1.0.15","assets":[{"name":"LumeGX-1.0.15.zip","size":30},{"name":"LumeGX-1.0.15.zip.sha256"},{"name":"LumeGX-Vista-3.2.0.exe","size":20}]},
            {"tag_name":"v1.0.14","assets":[{"name":"LumeGX-1.0.14.zip","size":30},{"name":"LumeGX-1.0.14.zip.sha256"}]}
        ])
        .to_string();
        let game = decode(&json, false).unwrap();
        let r = game.candidate(false).unwrap();
        assert_eq!((r.tag.as_str(), r.vista, r.ready, game.history.len()), ("v1.0.15", false, true, 2));
        // Newer than the game installed, whatever the launcher's own version is.
        assert!(r.newer("1.0.14") && !r.newer("1.0.15") && !r.newer(VISTA));
        // And the launcher's own list has only its own.
        let own = decode(&json, true).unwrap();
        assert_eq!(own.history.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), ["v3.9.0"]);
    }

    #[test]
    fn the_launcher_looks_for_its_own_releases_in_the_engines_repository() {
        // Unless the build names another one.
        assert_eq!(PUBLISHER, Some(option_env!("VISTA_RELEASE_REPO").unwrap_or(ENGINE)));
        // There a release is the launcher's by its tag and its executable, and the game's are not.
        let json = serde_json::json!([
            {"tag_name":"v9.2.2","assets":[{"name":"LumeGX-Vista-9.2.2.exe","size":20},{"name":"LumeGX-Vista-9.2.2.exe.sha256"}]},
            {"tag_name":"v1.0.14","assets":[{"name":"LumeGX-1.0.14.zip","size":30},{"name":"LumeGX-1.0.14.zip.sha256"}]}
        ])
        .to_string();
        let found = decode(&json, true).unwrap();
        let r = found.candidate(false).unwrap();
        assert!(r.vista && r.ready && r.newer(VISTA) && found.history.len() == 1);
        assert_eq!(
            r.zip_url(),
            format!("https://github.com/{}/releases/download/v9.2.2/LumeGX-Vista-9.2.2.exe", PUBLISHER.unwrap())
        );
        // With none published yet, as now, there is nothing to offer and nothing is shown.
        let none = serde_json::json!([{"tag_name":"v1.0.14","assets":[{"name":"LumeGX-1.0.14.zip","size":30},{"name":"LumeGX-1.0.14.zip.sha256"}]}]).to_string();
        assert!(decode(&none, true).is_err());
    }

    #[test]
    fn a_vista_release_with_only_the_old_lab_zip_is_not_listed() {
        // The Lab is retired: its zip no longer makes a release worth listing, whatever the tag.
        let json=serde_json::json!([{"tag_name":"v3.1.0","assets":[{"name":"Vista-Lab-SonicRaT-2d0f590.zip","size":21244130}]}]).to_string();
        assert!(decode(&json,true).is_err());
    }

    #[test]
    fn shared_repository_keeps_each_channel_apart() {
        let json = serde_json::json!([
            {"tag_name":"v3.1.1","assets":[{"name":"LumeGX-Vista-3.1.1.exe","size":20},{"name":"LumeGX-Vista-3.1.1.exe.sha256"}]},
            {"tag_name":"v1.0.9","assets":[{"name":"LumeGX-1.0.9.zip","size":30},{"name":"LumeGX-1.0.9.zip.sha256"}]}
        ])
        .to_string();
        let vista = decode(&json, true).unwrap();
        assert_eq!(vista.history.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), ["v3.1.1"]);
        assert!(vista.history[0].ready);
        let engine = decode(&json, false).unwrap();
        assert_eq!(engine.history.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), ["v1.0.9"]);
    }

    #[test]
    fn stable_channel_respects_beta_versions() {
        assert!(!from_tag("v1.0.7").unwrap().newer("1.0.8-beta.1"));
        assert!(from_tag("v1.0.8").unwrap().newer("1.0.8-beta.1"));
        assert!(from_tag("v1.1.0").unwrap().newer("1.0.8-beta.1"));
        assert!(!from_tag("v1.0.8").unwrap().newer("1.0.8"));
        assert!(!from_tag("v1.1.0").unwrap().newer("bad"));
        assert!(release_of_tag("v1.0.8-beta.1").is_none());
    }


    #[test]
    fn versions_and_tags() {
        assert_eq!(from_tag("v1.5.6").map(|r| r.version), Some((1, 5, 6)));
        assert_eq!(from_tag("1.10.0").map(|r| r.version), Some((1, 10, 0)));
        assert!(from_tag("v2026.12.06.1").is_none());
        let r = release_of_tag("v1.5.6").unwrap();
        assert_eq!(
            r.zip_url(),
            "https://github.com/gabztoo/LumeGX-RDNA1/releases/download/v1.5.6/LumeGX-1.5.6.zip"
        );
    }
}

#[cfg(test)]
mod channel_tests {
    use super::*;

    #[test]
    fn stable_over_beta_and_numeric_beta_order() {
        assert!(from_tag("v1.0.8").unwrap().newer("1.0.8-beta.12"));
        assert!(from_tag("v1.0.8-beta.10").unwrap().newer("1.0.8-beta.2"));
        assert!(!from_tag("v1.0.8-beta.2").unwrap().newer("1.0.8"));
        assert!(!from_tag("v1.0.7").unwrap().newer("1.0.8-beta.1"));
        assert!(from_tag("v1.0.8-beta.2/other").is_none());
    }

    #[test]
    fn a_fix_is_read_however_its_tag_is_written() {
        // In their order; those of one line are the same step.
        let order: [&[&str]; 8] = [
            &["1.0.18-alpha"],
            &["1.0.18-beta.2", "1.0.18-beta2", "v1.0.18b2"],
            &["1.0.18-rc.1"],
            &["1.0.18", "V1.0.18"],
            &["1.0.18.1", "1.0.18-hotfix", "v1.0.18-Hotfix.1", "1.0.18_fix", "1.0.18-1", "1.0.18.patch1"],
            &["1.0.18.2", "1.0.18-hotfix2", "1.0.18.1-hotfix"],
            &["1.0.19-beta.1"],
            &["1.0.19"],
        ];
        for (i, tags) in order.iter().enumerate() {
            for tag in *tags {
                let r = from_tag(tag).unwrap_or_else(|| panic!("{tag}"));
                assert_eq!(r.beta(), i < 3 || i == 6, "{tag}");
                for (k, others) in order.iter().enumerate() {
                    others.iter().for_each(|other| assert_eq!(r.newer(other), i > k, "{tag} over {other}"));
                }
            }
        }
        for tag in ["1.0.18-debug", "1.0.18-for-someone", "1.0.18-hotfix/x", "1.0.18-hotfix-final", "1.0", "1.0.18.1.1", "1.0.18-", "1.0.18.", "latest", ""] {
            assert!(from_tag(tag).is_none(), "{tag}");
        }
        assert_eq!(from_tag("v1.0.18-hotfix").unwrap().name(), "LumeGX-1.0.18-hotfix.zip");
    }

    #[test]
    fn the_list_says_what_is_a_pre_release_and_names_a_package_by_its_sum() {
        let json = r#"[{"tag_name":"v1.0.19","prerelease":true},{"tag_name":"v1.0.18-hotfix","assets":[{"name":"LumeGX-1.0.18-hotfix.zip","size":20,"digest":"sha256:ABCD"},{"name":"LumeGX-1.0.18-hotfix.zip.sha256"}]},{"tag_name":"v1.0.18"},{"tag_name":"v1.0.18-debug"}]"#;
        let c = decode(json, false).unwrap();
        let fix = c.candidate(false).unwrap();
        assert!(fix.tag == "v1.0.18-hotfix" && fix.ready && fix.sum == "abcd" && fix.newer("1.0.18"));
        assert_eq!(c.candidate(true).unwrap().tag, "v1.0.19");
        assert_eq!(c.history.len(), 3, "the one not read is not offered");
    }

    #[test]
    fn channels_filter_drafts_and_require_matching_assets() {
        let data = r#"[{"tag_name":"v1.0.9","draft":true},{"tag_name":"v1.0.7"},{"tag_name":"v1.0.8-beta.1","prerelease":true,"assets":[{"name":"LumeGX-1.0.8-beta.1.zip","size":20},{"name":"LumeGX-1.0.8-beta.1.zip.sha256"}]}]"#;
        let c = decode(data, false).unwrap();
        assert_eq!(c.candidate(false).unwrap().tag, "v1.0.7");
        assert!(!c.candidate(false).unwrap().ready);
        let beta = c.candidate(true).unwrap();
        assert!(beta.ready);
        assert_eq!(beta.name(), "LumeGX-1.0.8-beta.1.zip");
        // A launcher's release, a beta too, is not the game's.
        let mixed = data.replacen('[', r#"[{"tag_name":"v3.2.0"},{"tag_name":"v3.2.1-beta.1","prerelease":true},"#, 1);
        let tags = |vista| decode(&mixed, vista).map(|c| c.history.into_iter().map(|r| r.tag).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(tags(false), ["v1.0.8-beta.1", "v1.0.7"]);
        assert!(tags(true).is_empty(), "no executable yet");
    }

    #[test]
    fn launcher_release_uses_a_separate_executable() {
        let c=decode(r#"[{"tag_name":"v3.0.1","assets":[{"name":"LumeGX-Vista-3.0.1.exe","size":20},{"name":"LumeGX-Vista-3.0.1.exe.sha256"}]}]"#,true).unwrap();
        let item = c.candidate(false).unwrap();
        assert!(item.ready && item.vista && item.newer("3.0.0"));
    }
}

#[cfg(test)]
mod atom_tests {
    use super::*;

    #[test]
    fn feed_rejects_unconfirmed_stable_and_unsafe_tags() {
        let xml = "<entry><id>repo/v2.0.0</id></entry><entry><id>repo/v1.0.9-beta.2</id><updated>2026-12-13T04:11:12Z</updated></entry><entry><id>repo/v1.0.9-beta.1?x</id></entry>";
        let cat = atom(xml, from_tag("v1.0.8"), false);
        assert_eq!(cat.history.len(), 2);
        assert_eq!(cat.candidate(false).unwrap().tag, "v1.0.8");
        assert_eq!(cat.candidate(true).unwrap().date, "2026-12-13");
    }

    /// GitHub's "latest" may be the launcher's: a version of LumeGX is stable then only if its own page says so.
    #[test]
    fn a_pre_release_with_a_plain_tag_is_not_taken_for_stable() {
        let xml = "<entry><id>repo/v4.0.0</id></entry><entry><id>repo/v1.0.19</id></entry><entry><id>repo/v1.0.18</id></entry><entry><id>repo/v1.0.18-beta.1</id></entry>";
        let page = |tag: &str| {
            let sign = if tag == "v1.0.19" { "<span>Pre-release</span>" } else { "" };
            Some(format!("<a href=\"/repo/releases/tag/{tag}\">{tag}</a>{sign}"))
        };
        assert_eq!(newest_stable(xml, false, page).unwrap().tag, "v1.0.18");
        assert_eq!(newest_stable(xml, true, page).unwrap().tag, "v4.0.0");
        let cat = atom(xml, newest_stable(xml, false, page), false);
        assert_eq!(cat.candidate(false).unwrap().tag, "v1.0.18");
        // No page, or one of something else: none is said to be stable.
        assert!(newest_stable(xml, false, |_| None).is_none() && newest_stable(xml, false, |_| Some("Sorry".into())).is_none());
    }

    #[test]
    #[ignore = "explicit public feed test"]
    fn github_pages_say_what_is_a_pre_release() {
        let xml = "<entry><id>repo/v1.0.17</id></entry>";
        let page = |tag: &str| larp_net::text(&format!("https://github.com/{ENGINE}/releases/tag/{tag}")).ok();
        assert_eq!(newest_stable(xml, false, page).unwrap().tag, "v1.0.17");
        assert!(newest_stable(xml, false, |_| page("v1.0.9-beta.1").map(|p| p.replace("v1.0.9-beta.1", "v1.0.17"))).is_none());
    }

    #[test]
    #[ignore = "explicit public feed test"]
    fn github_public_channels() -> anyhow::Result<()> {
        for beta in [true, false] {
            let result = public_feed("gabztoo/LumeGX-RDNA1", false, beta)?;
            let r = result.candidate(beta).unwrap();
            println!("{} · checksum available {}", r.tag, r.ready);
            ensure!(r.ready, "SHA-256 · {}", r.tag);
        }
        Ok(())
    }
}

