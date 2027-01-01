//! A table's views from one place (`LARP_LIST_BASE`, `Lower::list_byte`): what a lane does is the same with it and without.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::bitcode::trace::{BY_PLACE, End};
use super::{TEST_LIST_BASE, path_tests, translate};

/// The title's own programs named in `TEST_PROGRAMS` (a list of containers' paths), where a buffer gives each dword by its place.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn the_titles_programs_do_the_same_with_one_place_for_a_table() {
    thread_local!(static CODE: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });
    thread_local!(static STUCK: Cell<u64> = const { Cell::new(0) });
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let next = AtomicUsize::new(0);
    // Programs, those with another code, lanes compared, runs past the limit of rounds.
    let sums = std::sync::Mutex::new([0u64; 4]);
    let wrong = std::sync::Mutex::new(Vec::new());
    let of = |bytes: &[u8], on: bool| {
        TEST_LIST_BASE.set(Some(on));
        CODE.take();
        let lanes = path_tests::of_module(
            |m| {
                let lane = |seed: u64| m.trace(seed * 977 + 13, 100, &|_, _| None);
                let runs: Vec<_> = (0..12).map(lane).collect();
                STUCK.set(STUCK.get() + runs.iter().filter(|r| r.1 == End::Stuck).count() as u64);
                runs
            },
            || {
                if let Ok(h) = translate(bytes) {
                    CODE.set(h.dxil);
                }
            },
        );
        TEST_LIST_BASE.set(None);
        (lanes, CODE.take())
    };
    let work = || {
        super::set_host_amd(true);
        BY_PLACE.set(true);
        while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
            let bytes = std::fs::read(path).expect("a container");
            let [plain, one] = [false, true].map(|on| of(&bytes, on));
            let changed = plain.1 != one.1;
            if plain.0 != one.0 || plain.1.is_empty() != one.1.is_empty() {
                wrong.lock().unwrap().push(path.to_string());
            }
            let lanes = if changed { one.0.len() as u64 } else { 0 };
            for (t, s) in sums.lock().unwrap().iter_mut().zip([1, u64::from(changed), lanes, STUCK.take()]) {
                *t += s;
            }
        }
    };
    std::thread::scope(|sc| {
        for _ in 0..8 {
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(sc, work).unwrap();
        }
    });
    let wrong = wrong.into_inner().unwrap();
    println!("programs, changed, lanes compared, stuck: {:?}; different {}", sums.into_inner().unwrap(), wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}
