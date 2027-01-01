//! What draws the game: DirectX 12, or the Vulkan layer. The choice goes to the game as `LUMEGX_RENDER`; whether this PC
//! can run Vulkan, `larp.exe vulkan-check` says, and the row tells it before PLAY does.

use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::settings::Settings;

pub const KEY: &str = "graphics_api";
/// The longest a driver is waited for: as long as the game's own start waits.
const PATIENCE: Duration = Duration::from_secs(30);

/// The driver, or why there is none.
pub type Said = Result<String, String>;

/// What is known of Vulkan on this PC. It is asked while Vulkan is chosen, and anew when it is chosen again.
#[derive(Default)]
pub struct Check {
    pub rx: Option<Receiver<Said>>,
    pub said: Option<Said>,
}

pub fn vulkan(s: &Settings) -> bool {
    s.get(KEY) == "vulkan"
}

/// What `check` says, by its last line and its exit code.
pub fn ask(mut check: Command) -> Said {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    check.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    let mut child = check.spawn().map_err(|e| e.to_string())?;
    let begun = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if begun.elapsed() > PATIENCE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", PATIENCE.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let text = child.stdout.take().map(std::io::read_to_string).and_then(Result::ok).unwrap_or_default();
    let text = text.lines().last().unwrap_or_default().trim().to_owned();
    match status.code() {
        Some(0) => Ok(text),
        Some(1) if !text.is_empty() => Err(text),
        _ => Err(status.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_is_told_by_its_last_line_and_its_code() {
        let run = |line: &str| {
            let mut c = Command::new("cmd");
            c.args(["/c", line]);
            ask(c)
        };
        assert_eq!(run("echo a line of the driver&echo Some Card&exit 0"), Ok("Some Card".to_owned()));
        assert_eq!(run("echo no device&exit 1"), Err("no device".to_owned()));
        assert!(run("exit 1").is_err() && run("echo x&exit 5").is_err_and(|why| why != "x"));
        assert!(ask(Command::new("no-such-program-of-lumegx")).is_err());
    }
}
