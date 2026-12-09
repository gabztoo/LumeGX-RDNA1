//! Updates: the latest release by the release page's redirect (GitHub's API only when there is
//! none: it answers 60 requests an hour per address), and the update installed over this folder.

use std::path::{Path, PathBuf};

use crate::paths::{LAUNCHER_EXE, RELEASE_API, RELEASE_DOWNLOAD, RELEASE_LATEST, Root};
use crate::services::robocopy;

/// A release's version as numbers (`v1.5.6` or `1.5.6`).
pub fn version_of(text: &str) -> Option<(u32, u32, u32)> {
    let t = text.trim().trim_start_matches('v');
    let mut p = t.split('.');
    let a = p.next()?.parse().ok()?;
    let b = p.next()?.parse().ok()?;
    let c = p.next()?.parse().ok()?;
    p.next().is_none().then_some((a, b, c))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: (u32, u32, u32),
    pub tag: String,
}

impl Release {
    pub fn version_text(&self) -> String {
        format!("{}.{}.{}", self.version.0, self.version.1, self.version.2)
    }
    pub fn name(&self) -> String {
        format!("LumeGX-{}.zip", self.version_text())
    }
    pub fn zip_url(&self) -> String {
        format!("{RELEASE_DOWNLOAD}/{}/{}", self.tag, self.name())
    }
}

pub fn release_of_tag(tag: &str) -> Option<Release> {
    Some(Release { version: version_of(tag)?, tag: tag.trim().to_owned() })
}

/// The latest release (`Ok(None)`: none the launcher can read).
pub fn latest() -> anyhow::Result<Option<Release>> {
    match larp_net::location(RELEASE_LATEST) {
        Ok(to) => {
            let tag = to.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
            if let Some(r) = release_of_tag(&tag) {
                return Ok(Some(r));
            }
        }
        Err(e) => {
            // No redirect (GitHub changed the page?): the API, once.
            let json = larp_net::text(RELEASE_API).map_err(|_| e)?;
            return Ok(tag_in_json(&json).and_then(|t| release_of_tag(&t)));
        }
    }
    let json = larp_net::text(RELEASE_API)?;
    Ok(tag_in_json(&json).and_then(|t| release_of_tag(&t)))
}

/// The `tag_name` of a release's JSON.
fn tag_in_json(json: &str) -> Option<String> {
    let at = json.find("\"tag_name\"")? + "\"tag_name\"".len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_owned())
}

/// What the installation is doing, for the window.
pub type Progress = std::sync::Arc<std::sync::Mutex<String>>;

/// Downloads, checks and installs `release` over the launcher's folder; `Ok(())` when done. The
/// running launcher is renamed (`LumeGX Launcher.exe.old`, deleted at the next start) so that
/// the release's can take its place.
pub fn install(root: &Root, release: &Release, progress: &Progress) -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    if crate::paths::game_running() {
        bail!("{}", "close the game first");
    }
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    let work = std::env::temp_dir().join(format!("larp-update-{}", release.version_text()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let result = (|| -> anyhow::Result<()> {
        let zip = work.join(release.name());
        larp_net::download(&release.zip_url(), &zip, |done, total| {
            say(match total {
                Some(t) if t > 0 => format!("{} / {} MB", done >> 20, t >> 20),
                _ => format!("{} MB", done >> 20),
            });
        })?;
        let sum = larp_net::text(&format!("{}.sha256", release.zip_url()))?;
        let want = sum.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
        let got = larp_net::sha256_file(&zip)?;
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) || got != want {
            bail!("SHA-256 {got}, expected {want}");
        }
        say("unzip".into());
        let x = work.join("x");
        larp_net::unzip(&zip, &x, &[])?;
        let version = std::fs::read_to_string(x.join("VERSION")).ok().and_then(|t| t.lines().next().map(|l| l.trim().to_owned()));
        if !x.join("bin").join("larp.exe").is_file() || version.is_none() {
            bail!("the zip is not a LumeGX release folder");
        }
        if version.as_deref() != Some(release.version_text().as_str()) {
            bail!("the zip's VERSION is not the release's");
        }
        say("copy".into());
        // The replacement shaders as the release has them (a shader dropped there must go).
        let code = robocopy(&x.join("bin").join("shader-replace"), &root.dir.join("bin").join("shader-replace"), &["/MIR"]);
        if code >= 8 {
            bail!("robocopy {code} (shader-replace)");
        }
        // This launcher out of the way of the release's (a running executable can be renamed,
        // not written over).
        let me = std::env::current_exe().context("the launcher's own path")?;
        let target = root.dir.join(LAUNCHER_EXE);
        if x.join(LAUNCHER_EXE).is_file() && same_file(&me, &target) {
            let old = old_path(&target);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&target, &old).context("renaming the running launcher")?;
        }
        // The rest copied over, adding and replacing only: data, cache, logs, launcher.ini and the
        // downloaded DLLs are not in the zip and stay.
        let shaders = x.join("bin").join("shader-replace");
        let code = robocopy(&x, &root.dir, &["/E", "/XD", &shaders.display().to_string()]);
        if code >= 8 {
            bail!("robocopy {code}");
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

pub fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// At the start: what an update left (the previous launcher renamed) and what the PowerShell
/// launcher's folders kept after updates (they only add files), which antivirus programs flag.
pub fn tidy(root: &Root) {
    let me = root.dir.join(LAUNCHER_EXE);
    let _ = std::fs::remove_file(old_path(&me));
    if root.packaged && me.is_file() {
        for leftover in ["launcher.ps1", "install-deps.ps1", "install-deps.cmd"] {
            let _ = std::fs::remove_file(root.dir.join(leftover));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_tags() {
        assert_eq!(version_of("v1.5.6"), Some((1, 5, 6)));
        assert_eq!(version_of("1.10.0"), Some((1, 10, 0)));
        assert_eq!(version_of("v2026.12.06.1"), None);
        assert!(version_of("v1.5.6").unwrap() > version_of("1.5.5").unwrap());
        let r = release_of_tag("v1.5.6").unwrap();
        assert_eq!(r.zip_url(), "https://github.com/gabztoo/LumeGX-RDNA1/releases/download/v1.5.6/LumeGX-1.5.6.zip");
        assert_eq!(tag_in_json(r#"{"url":"x","tag_name": "v1.5.6","name":"y"}"#).as_deref(), Some("v1.5.6"));
    }
}
