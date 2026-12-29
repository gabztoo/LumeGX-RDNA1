//! The last road for a settings file that can be written but not replaced: a folder that takes no new
//! files, or a program that holds the file without letting it be renamed over. It is written in place,
//! which can leave half a file; so a copy of the good one is kept elsewhere first, on the disk before
//! the first byte is touched, and put back if anything goes wrong. If the launcher or the PC ends in
//! the middle, the next start puts it back ([`mend`]).

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};

/// A copy's file: this, the lengths of the path and of the good file, both, what was to be written
/// after them, and a sum of all before it.
const TAG: &[u8; 8] = b"LGXKEPT1";

/// Writes a file where it lies; [`synced`] but for the tests.
type Put<'a> = &'a dyn Fn(&Path, &[u8]) -> Result<()>;

/// Where copies are kept, the first that works: the player's own folder of the PC, then Windows' for
/// passing files. Not beside the file: that folder is the one that may take none.
pub fn places() -> Vec<PathBuf> {
    #[cfg(test)]
    return vec![std::env::temp_dir().join(format!("larp-kept-{}", std::process::id()))];
    #[cfg(not(test))]
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).into_iter().chain([std::env::temp_dir()]).map(|dir| dir.join("LumeGX Vista").join("kept")).collect()
}

/// The file's bytes, on the disk when this returns: only then may its copy go.
pub fn synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn sum(bytes: &[u8]) -> u64 {
    // FNV-1a, 64 bits.
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

struct Kept {
    path: PathBuf,
    good: Vec<u8>,
    new: Vec<u8>,
}

impl Kept {
    /// None for a path that does not go into the copy as it is.
    fn bytes(&self) -> Option<Vec<u8>> {
        let path = self.path.to_str()?;
        let mut out = TAG.to_vec();
        for len in [path.len(), self.good.len()] {
            out.extend((len as u64).to_le_bytes());
        }
        [path.as_bytes(), &self.good, &self.new].iter().for_each(|part| out.extend(*part));
        out.extend(sum(&out).to_le_bytes());
        Some(out)
    }

    fn of(bytes: &[u8]) -> Option<Kept> {
        let (body, end) = bytes.split_at_checked(bytes.len().checked_sub(8)?)?;
        let word = |at: usize| Some(u64::from_le_bytes(body.get(at..at + 8)?.try_into().ok()?));
        if !body.starts_with(TAG) || sum(body).to_le_bytes() != end {
            return None;
        }
        let (path, rest) = body.get(24..)?.split_at_checked(usize::try_from(word(8)?).ok()?)?;
        let (good, new) = rest.split_at_checked(usize::try_from(word(16)?).ok()?)?;
        Some(Kept { path: PathBuf::from(std::str::from_utf8(path).ok()?), good: good.to_vec(), new: new.to_vec() })
    }

    /// The copy on the disk, in the first of `places` that takes it; the open file holds it from [`mend`].
    fn keep(&self, places: &[PathBuf]) -> Result<(std::fs::File, PathBuf)> {
        let bytes = self.bytes().ok_or(ErrorKind::InvalidFilename)?;
        let name = format!("{}{}.kept", named(&self.path), std::process::id());
        let mut last = Error::from(ErrorKind::NotFound);
        for dir in places {
            let file = dir.join(&name);
            let made = std::fs::create_dir_all(dir).and_then(|()| {
                let mut f = std::fs::File::create(&file)?;
                f.try_lock()?;
                f.write_all(&bytes)?;
                f.sync_all()?;
                Ok(f)
            });
            match made {
                Ok(f) => return Ok((f, file)),
                Err(e) => {
                    let _ = std::fs::remove_file(&file);
                    last = e;
                }
            }
        }
        Err(last)
    }
}

/// How the names of the copies of `path` begin.
pub fn named(path: &Path) -> String {
    format!("{:016x}-", sum(path.to_string_lossy().to_lowercase().as_bytes()))
}

/// Whether a copy of `path` in `places` still counts: its writing is not put right yet, or another
/// window is at it just now (its copy is locked then, and only its name can be read). One that can be
/// read and shows the file whole does not, though it could not be deleted.
pub fn waits(path: &Path, places: &[PathBuf]) -> bool {
    let name = named(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    let of_it = |dir: &PathBuf| std::fs::read_dir(dir).is_ok_and(|all| all.flatten().any(|e| e.file_name().to_string_lossy().starts_with(&name) && !at_rest(&e.path())));
    places.iter().any(of_it)
}

/// `path` written by `write`, and what is there then looked at.
fn written(path: &Path, bytes: &[u8], write: Put) -> Result<()> {
    write(path, bytes)?;
    if std::fs::read(path)? == bytes { Ok(()) } else { Err(Error::new(ErrorKind::InvalidData, "not on the disk as it was written")) }
}

/// Writes `bytes` over the file at `path` where it lies. Not begun where no copy of it can be kept in
/// `places`; on an error the good file is there again, or its copy waits for [`mend`].
pub fn write_in_place(path: &Path, bytes: &[u8], places: &[PathBuf], write: Put) -> Result<()> {
    let path = &std::path::absolute(path)?;
    // One of an earlier try that could not be put back: what lies there now is not the good file.
    mend(places);
    if waits(path, places) {
        return Err(Error::other("an earlier write of it is not put right yet"));
    }
    let good = match std::fs::read(path) {
        Ok(good) => good,
        // Nothing to lose.
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return written(path, bytes, write).inspect_err(|_| {
                let _ = std::fs::remove_file(path);
            });
        }
        Err(e) => return Err(e),
    };
    if good == bytes {
        return Ok(());
    }
    let kept = Kept { path: path.clone(), good, new: bytes.to_vec() };
    let (held, copy) = kept.keep(places)?;
    let done = written(path, bytes, write);
    let whole = done.is_ok() || std::fs::read(path).is_ok_and(|now| now == kept.good) || written(path, &kept.good, write).is_ok();
    if whole {
        let _ = std::fs::remove_file(&copy);
    }
    drop(held);
    done
}

/// Whether `now` is what a write of `whole` leaves that was cut short: its beginning, or zeros where
/// the PC went down before the bytes were on the disk.
fn cut(now: &[u8], whole: &[u8]) -> bool {
    now != whole && now.len() <= whole.len() && now.iter().zip(whole).all(|(a, b)| a == b || *a == 0)
}

/// Where the last good one of `path` lies in `place` after somebody wrote the file anew: the player may
/// have started with a file cut short. One for each file, the newest.
pub fn aside(path: &Path, place: &Path) -> PathBuf {
    place.join(named(path).replace('-', ".good"))
}

/// What one read of a file says of it, beside its copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The old or the new one to the byte.
    Same,
    /// Somebody else's by now, or gone (and not only its drive).
    Other,
    /// Cut short: the only one that is written over.
    Cut,
    /// It could not be read: it may be whole.
    Unknown,
}

fn state(kept: &Kept, read: Result<Vec<u8>>) -> State {
    match read {
        // (First: a new file that is shorter may be the beginning of the good one.)
        Ok(now) if now == kept.new || now == kept.good => State::Same,
        Ok(now) if cut(&now, &kept.new) || cut(&now, &kept.good) => State::Cut,
        Ok(_) => State::Other,
        Err(e) if e.kind() == ErrorKind::NotFound && kept.path.parent().is_some_and(Path::is_dir) => State::Other,
        Err(_) => State::Unknown,
    }
}

/// (A copy that is not whole itself: the writing was not begun.)
fn at_rest(copy: &Path) -> bool {
    std::fs::read(copy).is_ok_and(|bytes| Kept::of(&bytes).is_none_or(|kept| matches!(state(&kept, std::fs::read(&kept.path)), State::Same | State::Other)))
}

/// Puts back every good file whose writing in place was cut short, before anything reads it. One that
/// is whole, the old or the new, or was changed by somebody since, stays as it is. A copy goes only
/// where the file is the old or the new one to the byte; where it is another by now, the copy is put
/// aside ([`aside`]). The files that could not be put right are returned; their copies wait.
pub fn mend(places: &[PathBuf]) -> Vec<PathBuf> {
    mend_by(places, &|path| std::fs::read(path))
}

/// [`mend`] with the look at the settings file given: one for each copy, which decides alone.
fn mend_by(places: &[PathBuf], read: &dyn Fn(&Path) -> Result<Vec<u8>>) -> Vec<PathBuf> {
    let mut broken = Vec::new();
    for copy in places.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten().map(|e| e.path()) {
        if copy.extension().is_none_or(|x| x != "kept") {
            continue;
        }
        // (Locked, or nobody can say: another window may be writing just now.)
        let Ok(mut f) = std::fs::File::open(&copy) else { continue };
        if f.try_lock().is_err() {
            continue;
        }
        let mut bytes = Vec::new();
        if f.read_to_end(&mut bytes).is_err() {
            continue;
        }
        let Some(kept) = Kept::of(&bytes) else {
            let _ = std::fs::remove_file(&copy);
            continue;
        };
        let mut found = state(&kept, read(&kept.path));
        if found == State::Cut && written(&kept.path, &kept.good, &synced).is_ok() {
            found = State::Same;
        }
        match found {
            State::Same => {
                let _ = std::fs::remove_file(&copy);
            }
            // (Where that fails it stays, and does not count.)
            State::Other => {
                let _ = std::fs::rename(&copy, aside(&kept.path, copy.parent().unwrap_or(Path::new(""))));
            }
            State::Cut | State::Unknown => broken.push(kept.path),
        }
    }
    broken
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("larp-inplace-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("game")).unwrap();
            std::fs::write(dir.join("game").join("settings.ini"), "good = 1\r\n").unwrap();
            Dir(dir)
        }
        fn ini(&self) -> PathBuf {
            self.0.join("game").join("settings.ini")
        }
        fn places(&self) -> Vec<PathBuf> {
            vec![self.0.join("kept")]
        }
        fn copies(&self) -> usize {
            std::fs::read_dir(self.0.join("kept")).map_or(0, Iterator::count)
        }
        fn now(&self) -> String {
            std::fs::read_to_string(self.ini()).unwrap()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const NEW: &[u8] = b"good = 2\r\nmore = 3\r\n";

    fn plain(p: &Path, b: &[u8]) -> Result<()> {
        std::fs::write(p, b)
    }
    /// The disk is full, or the power goes, after some bytes.
    fn half(p: &Path, b: &[u8]) -> Result<()> {
        std::fs::write(p, &b[..b.len() / 2])?;
        Err(Error::from_raw_os_error(112))
    }

    #[test]
    fn it_is_written_and_its_copy_goes() {
        let d = Dir::new("plain");
        let seen = Cell::new(0);
        write_in_place(&d.ini(), NEW, &d.places(), &|p, b| {
            seen.set(d.copies());
            plain(p, b)
        })
        .unwrap();
        assert_eq!((seen.get(), d.copies(), d.now().as_bytes()), (1, 0, NEW), "the copy was there before the write");
        // One that is not there yet has nothing to keep, and leaves nothing behind where it fails.
        let fresh = d.0.join("game").join("menu_style.ini");
        assert!(write_in_place(&fresh, NEW, &d.places(), &half).is_err() && !fresh.exists());
        write_in_place(&fresh, NEW, &[], &plain).unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), NEW);
    }

    #[test]
    fn one_cut_short_has_the_good_file_put_back() {
        let d = Dir::new("cut");
        // Only the first write fails: put back at once.
        let first = Cell::new(true);
        let once = |p: &Path, b: &[u8]| if first.replace(false) { half(p, b) } else { plain(p, b) };
        assert!(write_in_place(&d.ini(), NEW, &d.places(), &once).is_err());
        assert_eq!((d.now().as_str(), d.copies()), ("good = 1\r\n", 0));
        // Neither goes through: the copy stays, and the next start puts it back.
        assert!(write_in_place(&d.ini(), NEW, &d.places(), &half).is_err());
        assert_ne!(d.now(), "good = 1\r\n");
        assert_eq!(d.copies(), 1);
        // (The next try in this window puts it right first, and goes through.)
        write_in_place(&d.ini(), NEW, &d.places(), &plain).unwrap();
        assert_eq!((d.now().as_bytes(), d.copies()), (NEW, 0));
        std::fs::write(d.ini(), "good = 1\r\n").unwrap();
        assert!(write_in_place(&d.ini(), NEW, &d.places(), &half).is_err() && d.copies() == 1);
        mend(&d.places());
        assert_eq!((d.now().as_str(), d.copies()), ("good = 1\r\n", 0));
        // The launcher ends in the middle of the write; the file is left empty, begun, or full of zeros.
        for left in [&b""[..], &NEW[..7], &[0; 20]] {
            let ends = |p: &Path, _: &[u8]| -> Result<()> {
                std::fs::write(p, left)?;
                std::panic::resume_unwind(Box::new("the end"))
            };
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write_in_place(&d.ini(), NEW, &d.places(), &ends)));
            assert!(ended.is_err() && d.copies() == 1);
            mend(&d.places());
            assert_eq!((d.now().as_str(), d.copies()), ("good = 1\r\n", 0), "{left:?}");
        }
    }

    #[test]
    fn a_whole_or_changed_file_is_left_alone() {
        let d = Dir::new("alone");
        let kept = || Kept { path: d.ini(), good: b"good = 1\r\n".to_vec(), new: NEW.to_vec() };
        let aside = aside(&d.ini(), &d.places()[0]);
        for (now, left) in [(NEW, 0), (&b"good = 1\r\n"[..], 0), (&b"another = 5\r\n"[..], 1), (&b"good = 2\r\nmore = 3\r\nand = 4\r\n"[..], 1)] {
            drop(kept().keep(&d.places()).unwrap());
            std::fs::write(d.ini(), now).unwrap();
            mend(&d.places());
            assert_eq!((std::fs::read(d.ini()).unwrap(), d.copies()), (now.to_vec(), left));
            assert!(!waits(&d.ini(), &d.places()) && aside.exists() == (left == 1));
        }
        // The good one is still to be had.
        assert_eq!(Kept::of(&std::fs::read(&aside).unwrap()).unwrap().good, b"good = 1\r\n");
        std::fs::remove_file(&aside).unwrap();
        // The new file is whole, and the beginning of the good one: not taken for a cut one.
        let shorter = Kept { path: d.ini(), good: b"a=1\nb=2\n".to_vec(), new: b"a=1\n".to_vec() };
        for (now, then) in [("a=1\n", "a=1\n"), ("a=", "a=1\nb=2\n"), ("a=1\nb=", "a=1\nb=2\n")] {
            drop(shorter.keep(&d.places()).unwrap());
            std::fs::write(d.ini(), now).unwrap();
            assert!(mend(&d.places()).is_empty());
            assert_eq!((d.now().as_str(), d.copies()), (then, 0), "{now:?}");
        }
        // Another window writes just now: left to it.
        let (held, _) = kept().keep(&d.places()).unwrap();
        std::fs::write(d.ini(), "").unwrap();
        mend(&d.places());
        assert_eq!((d.now().as_str(), d.copies()), ("", 1));
        drop(held);
        mend(&d.places());
        assert_eq!((d.now().as_str(), d.copies()), ("good = 1\r\n", 0));
        // A copy that cannot be deleted counts only while the file is cut.
        {
            use std::os::windows::fs::OpenOptionsExt;
            let (held, copy) = kept().keep(&d.places()).unwrap();
            drop(held);
            let _stuck = std::fs::OpenOptions::new().read(true).share_mode(1).open(&copy).unwrap();
            assert!(!waits(&d.ini(), &d.places()));
            std::fs::write(d.ini(), "good").unwrap();
            assert!(waits(&d.ini(), &d.places()));
            assert!(mend(&d.places()).is_empty());
            assert_eq!((d.now().as_str(), d.copies()), ("good = 1\r\n", 1));
            assert!(!waits(&d.ini(), &d.places()));
        }
        mend(&d.places());
        assert_eq!(d.copies(), 0);
        // A copy that is cut itself says nothing.
        let whole = kept().bytes().unwrap();
        std::fs::write(d.0.join("kept").join("x.kept"), &whole[..whole.len() - 3]).unwrap();
        std::fs::write(d.ini(), "").unwrap();
        mend(&d.places());
        assert_eq!((d.now().as_str(), d.copies()), ("", 0));
    }

    /// Held at the only look, free again right after: it may be whole, so it is left for the next time.
    #[test]
    fn a_file_that_could_not_be_read_is_not_written_over() {
        let d = Dir::new("unread");
        let kept = Kept { path: d.ini(), good: b"good = 1\r\n".to_vec(), new: NEW.to_vec() };
        drop(kept.keep(&d.places()).unwrap());
        let other = "somebody = 7\r\nelse = 8\r\n";
        std::fs::write(d.ini(), other).unwrap();
        let looks = Cell::new(0);
        let held_once = |path: &Path| {
            looks.set(looks.get() + 1);
            // (A sharing violation.)
            if looks.get() == 1 { Err(Error::from_raw_os_error(32)) } else { std::fs::read(path) }
        };
        assert_eq!(mend_by(&d.places(), &held_once), [d.ini()]);
        assert_eq!((looks.get(), d.now().as_str(), d.copies()), (1, other, 1));
        assert!(!aside(&d.ini(), &d.places()[0]).exists());
        // The next time it is read, and is somebody else's: still not written over.
        assert!(mend_by(&d.places(), &held_once).is_empty());
        assert_eq!((looks.get(), d.now().as_str()), (2, other));
        assert!(aside(&d.ini(), &d.places()[0]).exists());
    }

    #[test]
    fn without_a_place_for_the_copy_nothing_is_touched() {
        let d = Dir::new("noplace");
        // (A file where the folder would be.)
        let none = vec![d.ini().join("kept")];
        let touched = |_: &Path, _: &[u8]| -> Result<()> { panic!("not begun") };
        assert!(write_in_place(&d.ini(), NEW, &none, &touched).is_err());
        assert_eq!(d.now(), "good = 1\r\n");
        // The second place is taken where the first takes none.
        write_in_place(&d.ini(), NEW, &[none[0].clone(), d.0.join("kept")], &plain).unwrap();
        assert_eq!(d.now().as_bytes(), NEW);
    }

    /// The whole road, in a folder of the drive that takes no new files.
    #[test]
    fn a_folder_that_takes_no_new_files_still_has_its_file_written() {
        let d = Dir::new("locked");
        let game = d.0.join("game");
        let rights = |what: [&str; 2]| std::process::Command::new("icacls").arg(&game).args(what).output().is_ok_and(|o| o.status.success());
        // (Everyone, by number: the name differs by Windows' language.)
        assert!(rights(["/deny", "*S-1-1-0:(WD)"]), "icacls");
        let takes = std::fs::write(game.join("probe"), "").is_ok();
        let done = crate::paths::write_whole(&d.ini(), NEW);
        assert!(rights(["/remove:d", "*S-1-1-0"]), "icacls");
        assert!(!takes, "the folder is to take no new file");
        done.unwrap();
        assert_eq!(d.now().as_bytes(), NEW);
        assert_eq!(std::fs::read_dir(&game).unwrap().count(), 1);
    }
}
