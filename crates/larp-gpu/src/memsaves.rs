//! The defaults that save the card's memory, chosen by the card once, while the device is made, and said in one line:
//! small uploaded copies and small copies the card writes as parts of shared buffers (`crate::uppack`,
//! `crate::ownedslab`), and our light's buffers made when they are needed (`crate::screenprobes`).

use std::sync::OnceLock;

use crate::caps::{Caps, Resolved, Switch};

/// A switch chosen by the card.
pub(crate) struct Choice(OnceLock<bool>);

impl Choice {
    pub(crate) const fn new() -> Choice {
        Choice(OnceLock::new())
    }

    /// Whether it is on. Asked before the card is known, it stays for the run what `unknown` says: the host's queues
    /// and the shared buffers must never go by two answers. Not from the host here: its making would wait for itself.
    pub(crate) fn on(&self, unknown: impl FnOnce() -> bool) -> bool {
        *self.0.get_or_init(unknown)
    }

    fn settle(&self, chosen: Resolved) -> Resolved {
        let on = *self.0.get_or_init(|| chosen.on);
        if on == chosen.on { chosen } else { Resolved { on, why: "asked for before the card was known".to_owned() } }
    }
}

/// A card with memory of its own: not graphics in the processor, nor one that does not tell.
pub(crate) fn own_memory(caps: &Caps) -> bool {
    !caps.uma && caps.dedicated_memory > 0
}

/// What `asked` for `var` gives where `auto` is `auto`, for the reason `why`; `never`: what rules it out.
pub(crate) fn choose(var: &str, asked: Switch, (auto, why): (bool, &str), never: Option<&str>) -> Resolved {
    let (on, why) = match (asked, never) {
        (Switch::Off, _) => (false, format!("{var}=0")),
        (_, Some(never)) if auto || asked == Switch::On => (false, format!("not with {never}")),
        (Switch::On, _) => (true, format!("{var}=1")),
        (Switch::Auto, _) => (auto, why.to_owned()),
    };
    Resolved { on, why }
}

/// Chooses them by the card's facts, and says so. While the device is made: before any copy is, or a queue is asked for.
pub(crate) fn settle(caps: &Caps) {
    let states = [
        ("LARP_SHARE_UPLOADED", crate::uppack::SHARES.settle(crate::uppack::chosen(Some(caps)))),
        ("LARP_SHARE_WRITTEN", crate::ownedslab::SHARES.settle(crate::ownedslab::chosen(Some(caps)))),
        ("LARP_LIGHT_BUFFERS", crate::screenprobes::light_buffers_chosen()),
    ];
    tracing::info!("{}", line(&states));
}

fn line(states: &[(&str, Resolved)]) -> String {
    let of = |on: bool| {
        let those: Vec<String> = states.iter().filter(|s| s.1.on == on).map(|(name, s)| format!("{name} ({})", s.why)).collect();
        if those.is_empty() { "none".to_owned() } else { those.join(", ") }
    };
    format!("switches that save the card's memory: on: {}; off: {}", of(true), of(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(vendor: u32, gb: u64, uma: bool) -> Caps {
        Caps { ids: Some((vendor, 1)), dedicated_memory: gb << 30, uma, ..Caps::default() }
    }

    /// With nothing set. (Skipped where the environment sets one of them.)
    #[test]
    fn uploads_are_shared_on_every_card_with_its_own_memory_and_written_copies_on_those_of_amd() {
        if ["LARP_SHARE_UPLOADED", "LARP_SHARE_WRITTEN", "LARP_ROOT_END", "LARP_ASYNC_COMPUTE"].iter().any(|v| std::env::var_os(v).is_some()) {
            println!("a switch is set: nothing tested");
            return;
        }
        let on = |caps: &Caps| [crate::uppack::chosen(Some(caps)).on, crate::ownedslab::chosen(Some(caps)).on];
        for gb in [4, 6, 8, 32] {
            assert_eq!(on(&card(0x1002, gb, false)), [true, true], "AMD, {gb} GB");
            assert_eq!(on(&card(0x10de, gb, false)), [true, false], "NVIDIA, {gb} GB");
            assert_eq!(on(&card(0x8086, gb, false)), [true, false], "Intel, {gb} GB");
        }
        for vendor in [0x1002, 0x8086] {
            assert_eq!(on(&card(vendor, 1, true)), [false; 2], "in the processor");
        }
        assert_eq!(on(&card(0x1002, 0, false)), [false; 2], "does not tell");
        assert_eq!([crate::uppack::chosen(None).on, crate::ownedslab::chosen(None).on], [false; 2], "not known yet");
    }

    #[test]
    fn a_setting_goes_before_the_card_and_what_rules_it_out_before_both() {
        let of = |asked, auto, never| choose("X", asked, (auto, "the card"), never);
        let is = |r: Resolved, on, why: &str| assert_eq!((r.on, r.why.as_str()), (on, why));
        is(of(Switch::Auto, true, None), true, "the card");
        is(of(Switch::Auto, false, None), false, "the card");
        is(of(Switch::Auto, false, Some("Y=1")), false, "the card");
        is(of(Switch::Auto, true, Some("Y=1")), false, "not with Y=1");
        is(of(Switch::On, false, Some("Y=1")), false, "not with Y=1");
        is(of(Switch::On, false, None), true, "X=1");
        is(of(Switch::Off, true, None), false, "X=0");
    }

    #[test]
    fn an_answer_given_stays() {
        let yes = || Resolved { on: true, why: "the card".to_owned() };
        let early = Choice::new();
        assert!(!early.on(|| false));
        assert!(!early.settle(yes()).on && !early.on(|| true));
        let settled = Choice::new();
        assert_eq!(settled.settle(yes()), yes());
        assert!(settled.on(|| false));
    }

    #[test]
    fn the_line_says_each_with_its_reason() {
        let s = |on, why: &str| Resolved { on, why: why.to_owned() };
        assert_eq!(line(&[("A", s(true, "x")), ("B", s(false, "y"))]), "switches that save the card's memory: on: A (x); off: B (y)");
        assert_eq!(line(&[("A", s(true, "x"))]), "switches that save the card's memory: on: A (x); off: none");
    }
}
