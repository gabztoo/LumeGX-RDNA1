//! The water's reflection takes a colour of the rays' picture only where a ray was sent ([`super::WATER_RAYS`]).
use super::{TEST_WATER_ASKS, WATER_RAYS, asks_ray_at, enter_hash, rules_for};

fn asking<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let was = TEST_WATER_ASKS.replace(Some(on));
    let r = f();
    TEST_WATER_ASKS.set(was);
    r
}

/// The ten loads that asked nothing, in that program alone, and none with the switch off.
#[test]
fn ten_loads_of_one_program_ask() {
    let _program = enter_hash(WATER_RAYS.hash);
    asking(true, || {
        assert_eq!((0..0x132c0).step_by(4).filter(|&at| asks_ray_at(at) == Some(0x5cc)).collect::<Vec<_>>(), WATER_RAYS.loads);
        let _another = enter_hash(1);
        assert!(WATER_RAYS.loads.iter().all(|&at| asks_ray_at(at).is_none()));
    });
    asking(false, || assert!(WATER_RAYS.loads.iter().all(|&at| asks_ray_at(at).is_none())));
}

/// The title's program and another of the rays' passes, from `LARP_SHADER_CORPUS` (a private folder of containers): the first
/// alone is another program with the switch, under another key.
#[test]
fn the_waters_program_alone_is_changed() {
    let Some(dir) = std::env::var_os("LARP_SHADER_CORPUS").map(std::path::PathBuf::from) else {
        return eprintln!("LARP_SHADER_CORPUS names no folder: skipped");
    };
    let made = |bytes: &[u8], on| asking(on, || (rules_for(bytes), crate::emit::translate(bytes).expect("translates").dxil));
    for (hash, changes) in [(WATER_RAYS.hash, true), (0x7188_3e40_620a_567a, false)] {
        let bytes = std::fs::read(dir.join(format!("{hash:016x}.bin"))).expect("the program is in the folder");
        let (off, on) = (made(&bytes, false), made(&bytes, true));
        assert_eq!((off.0 != on.0, off.1 != on.1), (changes, changes), "{hash:016x}");
    }
}
