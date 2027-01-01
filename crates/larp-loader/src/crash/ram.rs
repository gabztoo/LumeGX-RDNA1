//! Signs in crash records that the PC's memory gives back other numbers than were put in it: a pointer with one bit
//! wrong, or with its highest byte wrong (one chip of a memory module holds that byte of every eight). One such crash
//! can still be a fault of the code. The same damage in several runs, each at another place, is hardly that.

/// What is wrong with a pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Damage {
    /// This one bit.
    Bit(u32),
    /// The highest byte.
    TopByte,
}

/// The bit an address has that would else be an empty pointer plus a field's place: one bit from 32 on, and
/// nothing else above the first 64 KiB. No memory of the title's or ours lies there. A program seldom makes
/// such a number; a memory module with a bad cell or line does, and always with the same bit.
fn stray_bit(address: u64) -> Option<u32> {
    let high = address >> 32;
    (high.is_power_of_two() && address >> 47 == 0 && address & 0xffff_ffff < 0x1_0000).then(|| 32 + high.trailing_zeros())
}

/// Whether this can be a pointer of the process': above the first 4 GiB, below what only Windows itself may use.
fn pointer(n: u64) -> bool {
    n >> 32 != 0 && n >> 47 == 0
}

/// The damage that an access violation at `address` with these `registers` shows. A damaged pointer is known by a whole
/// one: with that one bit put right it leads to where another register points to, or, without its highest byte, into the
/// same part of memory. (Such a byte makes the address one that the processor does not take, which Windows tells as -1.
/// Numbers that are no pointers have other bits set above the 47th too.)
pub(super) fn damage(address: u64, registers: &[u64]) -> Option<Damage> {
    let beside = |whole: u64, within: u64| pointer(whole) && registers.iter().any(|&r| pointer(r) && r.abs_diff(whole) < within);
    if let Some(bit) = stray_bit(address) {
        return Some(Damage::Bit(bit));
    }
    if pointer(address)
        && let Some(bit) = (32..47).find(|bit| beside(address ^ (1 << bit), 0x1_0000))
    {
        return Some(Damage::Bit(bit));
    }
    let top_byte = registers.iter().any(|&r| r >> 56 != 0 && beside(r & (u64::MAX >> 8), 1 << 34));
    top_byte.then_some(Damage::TopByte)
}

/// The number behind `0x` at the start of `s`.
fn number(s: &str) -> Option<u64> {
    let digits = s.strip_prefix("0x")?;
    let end = digits.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], 16).ok()
}

/// Where in the code the records of `log` faulted that show this damage, but for those of the process `but`: threads
/// of one run may fail one after another of the same thing.
pub(super) fn earlier(log: &[u8], of: Damage, but: u32) -> Vec<String> {
    let log = String::from_utf8_lossy(log);
    let (mut places, mut ours) = (Vec::new(), false);
    let mut lines = log.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("unix time ") {
            let process = rest.split(", ").nth(1).and_then(|p| p.strip_prefix("process "));
            ours = process.is_some_and(|p| p.parse() == Ok(but));
        }
        let Some((place, fault)) = line.strip_prefix("larp: unhandled exception 0xc0000005 at ").and_then(|l| l.rsplit_once(" (")) else {
            continue;
        };
        let Some(address) = fault.split_once(' ').and_then(|(_, at)| number(at)) else { continue };
        let mut registers = Vec::new();
        while let Some(line) = lines.next_if(|l| l.starts_with("  ")) {
            if line.starts_with("  rax ") || line.starts_with("  r8 ") {
                registers.extend(line.split(' ').filter_map(number));
            }
        }
        if !ours && damage(address, &registers) == Some(of) {
            places.push(place.to_owned());
        }
    }
    places
}

/// What a record says of the damage of its fault at `here`; `before`: the places of the [`earlier`] ones. (At one place
/// it can be a fault of the code: two numbers of 32 bits read as one pointer.)
pub(super) fn said(address: u64, damage: Damage, here: &str, before: &[String]) -> String {
    let what = match damage {
        Damage::Bit(bit) if stray_bit(address).is_some() => format!("  that address is an empty pointer with bit {bit} set"),
        Damage::Bit(bit) => format!("  but for its bit {bit} that address is where another register points to"),
        Damage::TopByte => "  a register holds a pointer that is whole but for its highest byte".to_owned(),
    };
    if before.iter().all(|place| place == here) {
        return what;
    }
    format!("{what}\n{}{} earlier crashes of this PC at other places show the same damage", larp_core::runlog::FAULTY_RAM, before.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_pointer_with_one_bit_set_is_told() {
        assert_eq!([0x8_0000_0000, 0x8_0000_00b0, 0x2_0000_000c].map(stray_bit), [Some(35), Some(35), Some(33)]);
        assert_eq!([0, 0x18, 0x5be_c05d_9600, 0xd_0000_00aa, 0x8_0002_0000, 0x8000_0000_0000].map(stray_bit), [None; 6]);
        let log = "unix time 1, process 2\nlarp: unhandled exception 0xc0000005 at title.dll+0x1 (read 0x800000008: reserved, never committed)\n  rax 0x0\n\
            larp: unhandled exception 0xc0000005 at title.dll+0x2 (write 0x800000000: reserved, never committed)\n\
            larp: unhandled exception 0xc0000005 at title.dll+0x3 (read 0x0: nothing mapped there)\n\
            larp: unhandled exception 0xc0000374 at ntdll.dll+0x4 (memory of the heap was written over: by whom, the frames below need not say)\n";
        let bit = Damage::Bit(35);
        let before = earlier(log.as_bytes(), bit, 3);
        assert_eq!(before, ["title.dll+0x1", "title.dll+0x2"]);
        assert!(earlier(log.as_bytes(), Damage::Bit(33), 3).is_empty());
        let told = said(0x8_0000_0008, bit, "title.dll+0x1", &before);
        assert_eq!(told.lines().next(), Some("  that address is an empty pointer with bit 35 set"));
        assert!(told.lines().nth(1).unwrap().starts_with(larp_core::runlog::FAULTY_RAM) && told.contains(" 2 earlier"), "{told}");
        // At one place alone, once or more: not said.
        let same = [before[0].clone(), before[0].clone()];
        assert!([&[][..], &same].iter().all(|before| !said(0x8_0000_0008, bit, "title.dll+0x1", before).contains("faulty")));
    }

    /// A thread that fails of what another one of its run met shows nothing new, nor does this crash's own short record.
    #[test]
    fn records_of_the_same_run_do_not_count() {
        let log = b"unix time 1, process 2, LumeGX 1.0.17\nlarp: unhandled exception 0xc0000005 at a+0x1 (read 0x800000008: thread 7)\n";
        assert_eq!(earlier(log, Damage::Bit(35), 2), [""; 0]);
        assert_eq!(earlier(log, Damage::Bit(35), 3), ["a+0x1"]);
    }

    /// The numbers of two crashes of one PC, in the title and in LumeGX: bit 39 both times.
    #[test]
    fn a_pointer_with_one_bit_wrong_is_known_by_the_whole_one_beside_it() {
        assert_eq!(damage(0x86_4b71_d9b8, &[0, 0x86_4b71_d990, 0x6_4b5c_06b0, 0x6_4b71_d990]), Some(Damage::Bit(39)));
        assert_eq!(damage(0x2fa_a42b_2f80, &[0x2fa_a42b_2f80, 0x51923, 0x27a_a42b_77c0]), Some(Damage::Bit(39)));
        // The damaged one alone, one that is two bits off, and one that is low in memory.
        assert_eq!(damage(0x2fa_a42b_2f80, &[0x2fa_a42b_2f80, 0x51923]), None);
        assert_eq!(damage(0x2fa_a42b_2f80, &[0x26a_a42b_77c0]), None);
        assert_eq!(damage(0x18, &[0x100_0000_0000, 0x1_0000_0018]), None);
        // The bad bit may be missing as well as set.
        assert_eq!(damage(0x6_4b71_d9b8, &[0x86_4b71_d990]), Some(Damage::Bit(39)));
    }

    /// The numbers of three runs of another PC, each at another place: always the highest byte.
    #[test]
    fn a_pointer_with_its_highest_byte_wrong_is_known() {
        let log = "unix time 1797273943, process 18848\nlarp: unhandled exception 0xc0000005 at larp.exe+0x5389b8 (read 0xffffffffffffffff: outside the address space)\n  \
            rax 0x6d00016d96abfa00 rbx 0x9886aee84 rcx 0x16dae887110 rdx 0x6bc8 rsi 0x16d358d20c8 rdi 0x4b5 rsp 0x1c365feb00 rbp 0x1c365feb80\n  \
            r8 0x6bc9 r9 0x7fff r10 0x1 r11 0x0 r12 0x7ff62977c7c0 r13 0x636 r14 0x9886aea80 r15 0x7ff62977c7b8\n  #0  larp.exe+0x5389b8\n\n\
            unix time 1798065047, process 25888, LumeGX 1.0.13 (commit 2f484bed1a1e)\nlarp: unhandled exception 0xc0000005 at larp.exe+0xef1d33 (read 0x2af1817a858: nothing mapped there)\n  \
            rax 0x2a018170000 rbx 0x3c0002a16ba435c0 rcx 0x3c0002a16ba435c0 rdx 0x1e000150b rsi 0xbc45ff9d00 rdi 0xbc45ff9d18 rsp 0xbc45ff9ca0 rbp 0xbc45ff9e10\n  \
            r8 0x2 r9 0xba4 r10 0x3c0002a16ba435c0 r11 0x7ffd79f7e73f r12 0x16 r13 0x20 r14 0x7ff6d4edd780 r15 0xed0000000000003a\n";
        assert_eq!(damage(u64::MAX, &[0x450_05c2_9688, 0x7400_044f_be6c_0900, 0xeb00_000e_4e53_4100]), Some(Damage::TopByte));
        let before = earlier(log.as_bytes(), Damage::TopByte, 18844);
        assert_eq!(before, ["larp.exe+0x5389b8", "larp.exe+0xef1d33"]);
        assert!(said(u64::MAX, Damage::TopByte, "larp.exe+0x646ce8", &before).contains("\n  the PC's memory (RAM) may be faulty"));
        // Numbers that are no pointers: hashes, two floats, minus one, a kernel's address, and a tag in the 16 bits above.
        for other in [0x9e37_79b9_7f4a_7c15, 0x3f80_0000_3f80_0000, u64::MAX, 0xffff_f800_0000_1000, 0x0041_044f_be6c_0900, 0x0041_8937_4bc6_a7f0] {
            assert_eq!(damage(u64::MAX, &[0x450_05c2_9688, other]), None, "{other:#x}");
        }
        // Far from all that the others point to.
        assert_eq!(damage(u64::MAX, &[0x7ff6_d4ed_d780, 0x7400_044f_be6c_0900]), None);
    }
}
