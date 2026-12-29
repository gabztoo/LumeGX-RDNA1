//! The launcher after its window was closed by hand on a running game (by default it only hides
//! while the game runs, and waits itself): the same program again with [`WAIT`], no window,
//! which does nothing but wait for the game's process and write into `logs\play.log` how it ended,
//! as an open window does. Without it a game that was killed left a log that just stops, and
//! nobody knew by whom.
//!
//! It is a process of its own so that the window's memory goes with the window: this one makes no
//! window, reads the settings only once the game has ended, and holds some 3 MB.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

use crate::{paths, play, rdnative, services};

/// With the process id of the game to wait for.
pub const WAIT: &str = "--wait-for";

/// The game this window started and waits for; 0: none.
static WATCHED: AtomicU32 = AtomicU32::new(0);

/// The window waits for the game's process `id` itself, as long as it is open.
pub fn watching(id: u32) {
    WATCHED.store(id, SeqCst);
}

/// That game has ended.
pub fn ended() {
    WATCHED.store(0, SeqCst);
}

/// The window has closed: a game it waited for is waited for by [`wait`].
pub fn leave() {
    let id = WATCHED.load(SeqCst);
    if id != 0 && let Ok(me) = std::env::current_exe() {
        let _ = Command::new(me)
            .args([WAIT, &id.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

/// [`WAIT`]: until the game's process `id` has ended, and the one that took its place where the
/// `F10` menu started it again. The log is one for both.
pub fn wait(root: &paths::Root, id: Option<u32>) -> i32 {
    let (Some(layer), Some(mut id)) = (root.layer.as_ref(), id) else { return 1 };
    let games = || paths::game_processes_of(&layer.exe);
    loop {
        let code = code_at_end(id, |id| games().contains(&id));
        if paths::game_running() {
            match games().into_iter().find(|&next| next != id) {
                Some(next) => id = next,
                None => return 0,
            }
            continue;
        }
        rdnative::after_run(layer, rdnative::data().as_deref());
        let Some(code) = code else { return 1 };
        let logs = layer.home.join("logs");
        larp_core::runlog::process_ended(&logs, id, code);
        let s = play::load_settings(&root.ini(), Some(layer));
        services::record_from_windows(&logs, paths::title_id(s.get("game_dir")).as_deref(), id, code);
        return 0;
    }
}

/// Waits for the process `id` to end: its code, if that can be read. None at once where there is
/// no such process, or the number is another program's by now (`ours`).
fn code_at_end(id: u32, ours: impl Fn(u32) -> bool) -> Option<Option<i32>> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: a process opened to wait for it and read its code, closed after.
    unsafe {
        let game = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if game.is_null() {
            return None;
        }
        // (Asked with the handle open: from here on the number stays this process's.)
        let code = ours(id).then(|| {
            let mut code = 0u32;
            let read = WaitForSingleObject(game, INFINITE) == WAIT_OBJECT_0 && GetExitCodeProcess(game, &mut code) != 0;
            read.then_some(code as i32)
        });
        CloseHandle(game);
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_processs_code_is_read_as_it_ends() {
        let start = |line: &str| crate::paths::quiet("cmd").args(["/d", "/c", line]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        // It ends once its input does.
        let mut child = start("set /p x= & exit 7");
        let id = child.id();
        assert_eq!(code_at_end(id, |_| false), None, "another program has the number: not waited for");
        let waits = std::thread::spawn(move || code_at_end(id, |asked| asked == id));
        drop(child.stdin.take());
        assert_eq!(waits.join().unwrap(), Some(Some(7)));
        // Killed, as by the task manager.
        let mut child = start("set /p x= & exit 7");
        let id = child.id();
        let waits = std::thread::spawn(move || code_at_end(id, |_| true));
        std::thread::sleep(std::time::Duration::from_millis(100));
        child.kill().unwrap();
        assert_eq!(waits.join().unwrap(), Some(Some(1)));
        assert_eq!(code_at_end(0, |_| true), None);
    }
}
