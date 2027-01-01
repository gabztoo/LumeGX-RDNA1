//! Dispatches: the bound title compute pipeline becomes a card pipeline ([`crate::pso::table`]); user
//! data dword i is push-constant dword i (15 for compute); `vkCmdDispatch` with the title's group counts.

use std::collections::BTreeSet;
use std::sync::Mutex;

use ash::vk;

use super::ListState;
use super::draw::no_pipeline;
use crate::counters::{Counter, bump};
use crate::host::Host;
use crate::obj::list::state;
use crate::obj::pso::template_of;
use crate::obj::This;
use crate::pso::key::Hash;
use crate::pso::table::{COMPUTE_WORDS, Made, Targets};
use crate::pso::template::Template;

/// A dispatch's user data.
pub(super) type User = [u32; COMPUTE_WORDS as usize];

pub(super) fn skip<T>(s: &mut ListState, why: &'static str) -> Option<T> {
    s.skip = why;
    s.skips.count("dispatch", why);
    s.stats.skipped += 1;
    None
}

/// The list's command buffer, the card and the bound title pipeline's card pipeline, or `None` (skipped). Nothing is
/// recorded.
pub(super) fn ready(s: &mut ListState) -> Option<(vk::CommandBuffer, &'static Host, &'static Made)> {
    let (Some(cb), Some(host)) = (s.recording(), crate::host::vk()) else { return skip(s, "no command buffer") };
    // SAFETY: a packet copied from a live pipeline.
    let Some((_, Template::Compute(t), answers)) = (unsafe { template_of(&s.c.packet) }) else {
        return skip(s, "no compute pipeline bound");
    };
    let made = match answers.get(&Targets::default(), || crate::pso::table::compute(&t.cs)) {
        Ok(made) => made,
        Err(why) => {
            let why = if crate::pso::fog_lamps::left_out(&t.cs) {
                crate::pso::fog_lamps::LEFT_OUT
            } else if crate::pso::wild::left_out(&t.cs) {
                crate::pso::wild::LEFT_OUT
            } else if crate::pso::simple::left_out(&t.cs) {
                crate::pso::simple::WHY
            } else {
                no_pipeline(why)
            };
            crate::tex::look::call([t.cs, [0; 32]], why);
            return skip(s, why);
        }
    };
    crate::tex::look::call([t.cs, [0; 32]], "");
    Some((cb, host, made))
}

/// Everything before is over when anything after begins, for the programs `LGX_APART` names (the shader index's names or
/// their first digits, with commas): a search for work that must not overlap.
fn apart(cb: vk::CommandBuffer, host: &Host, made: &Made) {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| std::env::var("LGX_APART").unwrap_or_default().split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect());
    if names.is_empty() || !crate::pso::admit::name_of(&made.names[0]).is_some_and(|name| names.iter().any(|n| name.starts_with(n.as_str()))) {
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::warn!(?names, "lgx: these programs run apart from all other work"));
    let (stage, access) = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    let all = [vk::MemoryBarrier2::default().src_stage_mask(stage).src_access_mask(access).dst_stage_mask(stage).dst_access_mask(access)];
    // SAFETY: a recording command buffer of this thread, outside a pass.
    unsafe { host.dev.raw.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&all)) };
}

/// Binds `made` and sends the title's user data: the dispatch call comes next, then [`finish`]. `None`: skipped.
pub(super) fn bind(s: &mut ListState, cb: vk::CommandBuffer, host: &Host, made: &Made) -> Option<User> {
    let mut user = [0u32; COMPUTE_WORDS as usize];
    user.copy_from_slice(&s.c.user[..COMPUTE_WORDS as usize]);
    made.fill_heaps(&s.heaps, &mut user);
    let spill = if made.spirv { super::draw::spill_table(s, &s.c, crate::obj::root::CS_LIMIT) } else { Some(0) };
    let Some(spill) = spill else { return skip(s, super::draw::SPILL) };
    if spill == 0 && !made.user_ok(&user) {
        return skip(s, "a zero address in user data");
    }
    super::ledger::note("dispatch", made, &user);
    if !super::tables::sound("dispatch", made, &user, &s.heaps) {
        return skip(s, super::tables::NOT_A_TEXTURE);
    }
    if crate::rec::trail::skipping("dispatches") {
        return skip(s, "LGX_SKIP dispatches");
    }
    // (Only now: a dispatch that is skipped leaves the open pass as it is.)
    s.outside_for(super::pass::work::DISPATCHES);
    if made.stores {
        s.stores_images(super::scope::COMPUTE_WRITE);
    }
    apart(cb, host, made);
    super::inputs::before(cb, host, s, made, &user);
    s.bind_pipeline(&mut super::held::Card(host, cb), made.pipeline.bind_point, crate::pso::native::bound(crate::pso::own::bound(made.pipeline.raw)));
    super::draw::send(s, host, cb, made, &user, 0, spill);
    crate::pso::simple::note(host, cb, &made.names[0], &user);
    Some(user)
}

/// Notes and counts the dispatch just recorded.
pub(super) fn finish(s: &mut ListState, cb: vk::CommandBuffer, made: &Made, user: &User) {
    super::program_time::dispatch_stamp(cb, s.kind, made.names, false);
    crate::rec::trail::note(cb, "dispatch", made.names, user);
    if let Some(host) = crate::host::vk() {
        apart(cb, host, made);
    }
    s.stats.dispatches += 1;
    s.work = true;
    bump(Counter::Dispatches);
}

/// DispatchX: x, y and z count threads. Vulkan runs whole groups, including a partial last group.
const BY_THREADS: u32 = 0x20;

fn checked_groups(counts: [u32; 3], flags: u32, threads: [u32; 3], limits: [u32; 3]) -> Option<[u32; 3]> {
    let mut groups = counts;
    if flags & BY_THREADS != 0 {
        if threads.contains(&0) {
            return None;
        }
        groups = std::array::from_fn(|i| counts[i].div_ceil(threads[i]));
    }
    (0..3).all(|i| groups[i] <= limits[i]).then_some(groups)
}

fn dispatch(this: This, groups: [u32; 3], flags: u32) {
    let s = state(this);
    s.stats.calls += 1;
    let Some((cb, host, made)) = ready(s) else { return };
    if groups.contains(&0) {
        return;
    }
    let asked = groups;
    let Some(groups) = checked_groups(asked, flags, made.threads, host.dispatch_limits.unwrap_or([u32::MAX; 3])) else {
        skip::<()>(s, "invalid compute dimensions");
        return;
    };
    if flags & BY_THREADS != 0 {
        s.threads = Some(asked);
        if !made.by_threads && (0..3).any(|i| asked[i] % made.threads[i] != 0) {
            static SAID: Mutex<BTreeSet<Hash>> = Mutex::new(BTreeSet::new());
            if SAID.lock().unwrap_or_else(|e| e.into_inner()).insert(made.names[0]) {
                tracing::warn!(program = crate::pso::admit::name_of(&made.names[0]).unwrap_or_default(), ?asked, group = ?made.threads, "lgx: a dispatch by threads whose last group starts whole");
            }
        }
    }
    let bound = bind(s, cb, host, made);
    s.threads = None;
    let Some(user) = bound else { return };
    super::program_time::dispatch_stamp(cb, s.kind, made.names, true);
    // SAFETY: a recording command buffer of this thread, its compute pipeline and user data just bound.
    unsafe { host.dev.raw.cmd_dispatch(cb, groups[0], groups[1], groups[2]) };
    super::freeze::dispatch(cb, s, &made.names[0], &user, groups);
    finish(s, cb, made, &user);
}

/// 0x70 `Dispatch(x, y, z)`.
pub(crate) extern "system" fn dispatch_direct(this: This, x: u32, y: u32, z: u32) {
    dispatch(this, [x, y, z], 0);
}

/// 0x270 (0x280 newer) `DispatchX(x, y, z, flags)`.
pub(crate) extern "system" fn dispatch_x(this: This, x: u32, y: u32, z: u32, flags: u32) {
    dispatch(this, [x, y, z], flags);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obj::This;
    use crate::rec::state::ListState;

    #[test]
    fn dispatch_dimensions_are_checked_after_conversion() {
        let limits = [3, 2, 1];
        for flags in [0x20, 0x8020] {
            assert_eq!(checked_groups([188, 9, 1], flags, [64, 8, 1], limits), Some(limits));
            assert_eq!(checked_groups([193, 9, 1], flags, [64, 8, 1], limits), None);
            assert_eq!(checked_groups([1; 3], flags, [64, 0, 1], limits), None);
        }
        assert_eq!(checked_groups(limits, 0x8000, [0; 3], limits), Some(limits));
        assert_eq!(checked_groups([1, 1, 2], 0, [1; 3], limits), None);
        assert_eq!(checked_groups([u32::MAX; 3], 32, [2; 3], [u32::MAX; 3]), Some([1 << 31; 3]));
    }

    /// The title's program that shades probes by rays (CS_Primary_GatherVBuffer_WithFar), with what makes it start
    /// one in its buffers: it takes the tree's address out of the view and reads the tree's head there itself, so a
    /// view of no tree must still lead to one (from an empty slot it reads address 0x30, and the card is lost).
    #[test]
    fn rays_into_views_of_no_tree_hit_nothing() {
        use windows::Win32::Graphics::Direct3D12::*;
        if !crate::pso::spirv::on() {
            return println!("skipped: the programs' other route has no trees");
        }
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let Some(code) = crate::rec::indirect::tests::container("3592426e3e9142d8") else { return println!("skipped: no pipeline cache") };
        crate::setup::install().unwrap();
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() };
        let mut pso: This = std::ptr::null();
        assert_eq!(crate::obj::pso::create_compute(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        const ALL: u64 = 2 << 20;
        let base = title.reserve_served(ALL, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        host.memory.show(base, ALL).unwrap();
        let (heap, table, data) = (base + 0x1_0000, base + 0x2_0000, base + (1 << 20));
        let buffer = crate::desc::create::words(host.desc.in_bytes(data, 4, 1 << 20, lgx_vk::desc::BufferKind::Storage));
        // SAFETY: committed title memory of this test.
        unsafe {
            std::slice::from_raw_parts_mut(data as *mut u32, 1 << 18).fill(0x3F80_0000);
            // Buffers everywhere, but for the textures and samplers (none).
            for (at, slots, but) in [(heap, 0x100, &[0xB20u64][..]), (table, 0x12, &[0x1E0])] {
                for slot in (0..slots).map(|k| 32 * k).filter(|o| !but.contains(o)) {
                    ((at + slot) as *mut [u32; 8]).write_volatile([buffer[0], buffer[1], buffer[2], buffer[3], 0, 0, 0, 0]);
                }
            }
        }
        // The three trees: of no address, of one the card does not know, of memory no tree was built in.
        for (slot, tree) in [(0x40, 0), (0x80, 0x12_3456_7800), (0xC0, base)] {
            let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: tree } },
                ..Default::default()
            };
            crate::desc::create::create_srv(std::ptr::null(), std::ptr::null(), &d, table + slot);
        }
        let sub = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
        let cmd = sub.begin().unwrap();
        let mut s = ListState::new(0);
        s.record_into(Some(cmd.cb));
        // SAFETY: the pipeline just made, alive to the end of the test.
        s.c.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
        (s.c.user[4], s.c.user[5], s.c.user[8], s.c.user[9]) = (heap as u32, table as u32, 1, 1);
        (s.c.user[10], s.c.user[11]) = (heap as u32, table as u32);
        let (cb, host, made) = ready(&mut s).expect("a pipeline");
        let user = bind(&mut s, cb, host, &made).expect("bound");
        // SAFETY: a recording command buffer of this thread, its pipeline and user data just bound.
        unsafe { host.dev.raw.cmd_dispatch(cb, 1, 1, 1) };
        finish(&mut s, cb, &made, &user);
        sub.submit_wait(cmd).unwrap();
        assert!(crate::rec::trail::alive(&host.dev), "the card is lost: {:?}", host.dev.fault_report());
    }

    /// Runs the dispatches of a submission the trail wrote out, each alone, and asks after each whether the card is
    /// still there. `LGX_REPLAY`: a list of `seq id name words..`; `LGX_REPLAY_TABLES`: the folder of its tables;
    /// `LGX_FROM`: the first line. Empty slots stay empty, textures become empty, buffers are of this test's memory.
    #[test]
    fn a_lost_submission_again() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE};
        let (Ok(list), Ok(tables)) = (std::env::var("LGX_REPLAY"), std::env::var("LGX_REPLAY_TABLES")) else { return println!("skipped") };
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let from = std::env::var("LGX_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        crate::setup::install().unwrap();
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        const ALL: u64 = 4 << 20;
        let base = title.reserve_served(ALL, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        host.memory.show(base, ALL).unwrap();
        let data = base + (2 << 20);
        // (for the check of this test itself: textures nothing is behind)
        let keep = std::env::var("LGX_REPLAY_KEEP").is_ok();
        // (what the buffers hold: a word)
        let fill = std::env::var("LGX_REPLAY_FILL").ok().and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0);
        let wait = std::env::var("LGX_REPLAY_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let sub = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
        for (line, text) in std::fs::read_to_string(list).unwrap().lines().enumerate().skip(from) {
            let f: Vec<&str> = text.split_whitespace().collect();
            let (seq, id, name) = (f[0], f[1], f[2]);
            let user: Vec<u32> = f[3..].iter().map(|w| w.parse().unwrap()).collect();
            let Some(code) = crate::rec::indirect::tests::container(id) else {
                println!("{line} {seq} {name}: absent");
                continue;
            };
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() };
            let mut pso: This = std::ptr::null();
            assert_eq!(crate::obj::pso::create_compute(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
            let mut s = ListState::new(0);
            // SAFETY: committed title memory of this test; the card is done with it.
            unsafe {
                (base as *mut u8).write_bytes(0, ALL as usize);
                std::slice::from_raw_parts_mut(data as *mut u32, 2 << 18).fill(fill);
            }
            for (i, &w) in user.iter().enumerate() {
                s.c.user[i] = w;
                let Ok(bytes) = std::fs::read(format!("{tables}/trail-{seq}-{i}.bin")) else { continue };
                let mut words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
                for d in words.chunks_exact_mut(8).filter(|d| d[3] >> 31 != 0 && !keep || d[3] & 0xFFF == 0xFAC) {
                    if d[3] >> 31 != 0 {
                        d.fill(0);
                    } else {
                        (d[0], d[1], d[2]) = (data as u32, d[1] & 0xFFFF_0000 | (data >> 32) as u32, d[2].min((1 << 20) / (d[1] >> 16 & 0x3FFF).max(1)));
                    }
                }
                let at = base + 0x4000 * (i as u64 + 1);
                // SAFETY: as above.
                unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), at as *mut u32, words.len()) };
                s.c.user[i] = at as u32;
            }
            let cmd = sub.begin().unwrap();
            s.record_into(Some(cmd.cb));
            // SAFETY: the pipeline just made, alive to the end of the test.
            s.c.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
            if let Some((cb, host, made)) = ready(&mut s)
                && let Some(user) = bind(&mut s, cb, host, &made)
            {
                // SAFETY: a recording command buffer of this thread, its pipeline and user data just bound.
                unsafe { host.dev.raw.cmd_dispatch(cb, 1, 1, 1) };
                finish(&mut s, cb, &made, &user);
            }
            let ran = s.stats.dispatches;
            let sent = sub.submit_wait(cmd);
            std::thread::sleep(std::time::Duration::from_millis(wait));
            let alive = crate::rec::trail::alive(&host.dev);
            println!("{line} {seq} {name}: ran {ran} {} sent {:?} alive {alive}", s.skip, sent.is_ok());
            if !alive || sent.is_err() {
                println!("{data:#x} is the data, {base:#x} the tables: {:?}", host.dev.fault_report());
                println!("LOST at {line}");
                std::process::exit(3);
            }
        }
        println!("all done");
    }
}
