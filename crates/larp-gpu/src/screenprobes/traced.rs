//! The trace of the probes: what every thread of it works out alike (the sky cube's levels, the level a ray that reaches
//! nothing takes, the views' inverses) is worked out once by a pass of one thread right before it, into the last part of
//! the sky's buffer, which the trace reads. So is what hangs at each opening's own plane, for both of its sides.
//!
//! The trace itself is three programs of one text, a kind of probe each: inside a room, outside, and outside by night
//! where the light kept by place is taken. Each holds what its probes need alone and runs over the list of them, which a
//! pass before makes from the placed probes (in the sky's buffer too). Probes that were not placed are in none. With more
//! probes than the lists hold each program goes over all of them and takes those of its kind.
//!
//! What a probe is given does not hang on its place in a list, which is another each frame: all it writes is its own.
use super::*;
use windows::core::s;

/// The probes the lists hold (the shader's `LISTED`): enough for 4K with tiles of 8 pixels, 129,600.
pub(super) const LISTED: u64 = 131_072;
/// The record's bytes (`trace_frame`), then 16 for each of up to 256 openings (`trace_planes`), then how many probes of
/// each kind there are and the places of them (`trace_lists`).
pub(super) const BYTES: u64 = 256 + 256 * 16 + 16 + LISTED * 4;
/// The passes before the lists, which touch nothing of each other's, with their groups.
const BEFORE: [(windows::core::PCSTR, u32); 2] = [(s!("trace_frame"), 1), (s!("trace_planes"), 256 / 64)];
/// What makes the text's trace that of a kind: rooms, outside, outside by night.
pub(super) const KINDS: [&str; 3] = ["", "#define TRACE_STREET 1\r\n", "#define TRACE_NIGHT 1\r\n"];

struct Lists {
    before: [ID3D12PipelineState; 2],
    lists: ID3D12PipelineState,
    groups: ID3D12PipelineState,
    traces: [ID3D12PipelineState; 3],
}

pub(super) struct Traced {
    by: Lists,
    /// The three dispatches over the lists.
    pub(super) args: ID3D12Resource,
    pub(super) dispatch: ID3D12CommandSignature,
}

impl Traced {
    /// With the programs of the pass's `text`.
    pub(super) fn new(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8], text: &str) -> windows::core::Result<Traced> {
        Ok(Traced { by: Traced::lists(device, root, root_bytes, text)?, args: buffer_for(device, "the trace's dispatches", 256)?, dispatch: histfill::dispatches(device)? })
    }

    fn one(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8], text: &str) -> windows::core::Result<ID3D12PipelineState> {
        crate::pipeline::ours_compute(device, root, root_bytes, &crate::ours::codes(text, &[s!("trace")], s!("cs_5_1"))?[0])
    }

    fn lists(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8], text: &str) -> windows::core::Result<Lists> {
        let codes = crate::ours::codes(text, &[BEFORE[0].0, BEFORE[1].0, s!("trace_lists"), s!("trace_groups")], s!("cs_5_1"))?;
        let made = |code: &[u8]| crate::pipeline::ours_compute(device, root, root_bytes, code);
        let trace = |kind: &str| Traced::one(device, root, root_bytes, &format!("{kind}{text}"));
        Ok(Lists {
            before: [made(&codes[0])?, made(&codes[1])?],
            lists: made(&codes[2])?,
            groups: made(&codes[3])?,
            traces: [trace(KINDS[0])?, trace(KINDS[1])?, trace(KINDS[2])?],
        })
    }

    /// The trace of `probes` probes. Its views are bound (`words` what lies at u0), and what they hold was waited for; the
    /// caller waits for the trace. `left`: so many of the kinds are left to who writes them behind it, rooms first.
    ///
    /// # Safety
    /// An open list with our heap, root signature and live resources bound.
    pub(super) unsafe fn record(&self, l: &ID3D12GraphicsCommandList, list7: &ID3D12GraphicsCommandList7, probes: u64, words: u64, left: usize, wait: impl Fn(), pick: impl Fn()) {
        let by = &self.by;
        if probes > LISTED {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::info!(probes, most = LISTED, "screen probes: more probes than the trace's lists hold; each kind's trace goes over all"));
        }
        // SAFETY: as the function's.
        unsafe {
            for (pipe, (_, groups)) in by.before.iter().zip(BEFORE) {
                l.SetPipelineState(pipe);
                l.Dispatch(groups, 1, 1);
            }
            wait();
            l.SetPipelineState(&by.lists);
            l.Dispatch(probes.div_ceil(64) as u32, 1, 1);
            wait();
            // (Our own rays' surfaces take their turns: fewer of the rooms' probes.)
            pick();
            histfill::use_list(list7, &self.args, false);
            l.SetComputeRootUnorderedAccessView(P_WORDS, self.args.GetGPUVirtualAddress());
            l.SetPipelineState(&by.groups);
            l.Dispatch(1, 1, 1);
            histfill::use_list(list7, &self.args, true);
            l.SetComputeRootUnorderedAccessView(P_WORDS, words);
            for (k, pipe) in by.traces.iter().enumerate().skip(left) {
                l.SetPipelineState(pipe);
                l.ExecuteIndirect(&self.dispatch, 1, &self.args, k as u64 * 12, None, 0);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The passes as in play, for the benches that record their passes themselves, each with its groups (`[0, 0, 1]`: one a
    /// probe). The traces run over all probes' groups here; those past a list's end do nothing.
    pub(in crate::screenprobes) fn steps(card: &super::super::worldcache::tests::Card, text: &str) -> Vec<(ID3D12PipelineState, [u32; 3])> {
        let before = BEFORE.map(|(entry, groups)| (card.pso(text, entry), [groups, 1, 1]));
        let lists = (card.pso(text, s!("trace_lists")), [0, 0, 1]);
        let traces = KINDS.map(|kind| (card.pso(&format!("{kind}{text}"), s!("trace")), [0, 0, 1]));
        before.into_iter().chain([lists]).chain(traces).collect()
    }

    /// Its words lie past all else in the sky's buffer.
    #[test]
    fn its_words_are_its_own() {
        assert!(SOURCE.contains("static const uint TRACE_AT = 256 + 64 * 64 * 16 + 96 + 13664256 + 319520;"));
        assert!(SOURCE.contains(&format!("static const uint LISTED = {LISTED};")));
        assert_eq!(256 + 64 * 64 * 16 + 96 + 13664256 + 319520 + BYTES, SKY_BYTES);
    }
}
