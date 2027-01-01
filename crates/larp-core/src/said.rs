//! `print!`, `println!`, `eprint!` and `eprintln!` for what runs beside the game: a line that cannot be
//! written is passed over.
//!
//! Those of the standard library panic then. The game's output goes to the play log, so on a full drive
//! each of them ended the thread it was said in: the stall watch, a menu's, or, said while a panic was
//! told, the game. The crates of the game's process take these in their place, all of them at once, by
//! `#[macro_use] extern crate larp_core` at their root (their tests keep the library's, whose output is
//! kept with the test's).

use std::fmt::Arguments;
use std::io::Write;

fn passed_over(mut to: impl Write, what: Arguments) {
    let _ = to.write_fmt(what);
}

#[doc(hidden)]
pub fn out(what: Arguments) {
    passed_over(std::io::stdout(), what);
}

#[doc(hidden)]
pub fn err(what: Arguments) {
    passed_over(std::io::stderr(), what);
}

/// The library's, but for a write that fails ([`said`](crate::said)).
#[macro_export]
macro_rules! print {
    ($($what:tt)*) => {{ $crate::said::out(::std::format_args!($($what)*)); }};
}

/// The library's, but for a write that fails ([`said`](crate::said)).
#[macro_export]
macro_rules! println {
    () => {{ $crate::said::out(::std::format_args!("\n")); }};
    ($($what:tt)*) => {{ $crate::said::out(::std::format_args!("{}\n", ::std::format_args!($($what)*))); }};
}

/// The library's, but for a write that fails ([`said`](crate::said)).
#[macro_export]
macro_rules! eprint {
    ($($what:tt)*) => {{ $crate::said::err(::std::format_args!($($what)*)); }};
}

/// The library's, but for a write that fails ([`said`](crate::said)).
#[macro_export]
macro_rules! eprintln {
    () => {{ $crate::said::err(::std::format_args!("\n")); }};
    ($($what:tt)*) => {{ $crate::said::err(::std::format_args!("{}\n", ::std::format_args!($($what)*))); }};
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const CHILD: &str = "LARP_TEST_SAID_CHILD";
    const THIS: &str = "said::tests::a_line_that_cannot_be_written_ends_nothing";

    /// This program again, its error output a file that takes no write, as on a full drive: a line of the
    /// library's panics there, ours and the log's do not. (The test program itself needs its output.)
    #[test]
    fn a_line_that_cannot_be_written_ends_nothing() {
        if let Ok(which) = std::env::var(CHILD) {
            // (A thread of its own: the test's own thread keeps the library's lines for the test.)
            let said = std::thread::spawn(move || {
                if which == "library" {
                    std::eprintln!("a");
                }
                crate::eprintln!("a {}", 1);
                crate::eprintln!();
                crate::eprint!("a");
                crate::logqueue::Lines::direct().write_all(b"a line of the log\n").expect("passed over");
            });
            std::process::exit(if said.join().is_ok() { 0 } else { 7 });
        }
        let file = std::env::temp_dir().join(format!("larp-said-{}", std::process::id()));
        std::fs::write(&file, "").expect("the scratch file");
        let run = |which: &str| {
            let closed = Stdio::from(std::fs::File::open(&file).expect("to read only"));
            let mut child = Command::new(std::env::current_exe().expect("this program"));
            child.args(["--exact", THIS, "--nocapture"]).env(CHILD, which).stdout(Stdio::null()).stderr(closed);
            child.status().expect("started").code()
        };
        let codes = (run("library"), run("ours"));
        let _ = std::fs::remove_file(&file);
        assert_eq!(codes, (Some(7), Some(0)));
    }

    #[test]
    fn a_failed_write_is_passed_over() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from_raw_os_error(112))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        super::passed_over(Full, format_args!("a {}", 1));
    }

    #[test]
    fn a_line_is_what_the_librarys_would_be() {
        let mut to = Vec::new();
        super::passed_over(&mut to, format_args!("{}\n", format_args!("{:>3}|{x}", 7, x = "y")));
        assert_eq!(to, b"  7|y\n");
    }
}
