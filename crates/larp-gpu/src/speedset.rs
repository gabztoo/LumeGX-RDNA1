//! Which of the switches that save time are on in this run, and why the others are not, in one
//! line of the log: some go by the card, by ray tracing or by how the title's heap is reached,
//! and the lines they write themselves stand far apart.

/// A switch and whether it acts, or why it does not.
pub type State = (&'static str, Result<(), String>);

/// Why a switch that is off is off, where nothing but the setting decides.
pub fn unset_or_set(name: &str) -> String {
    if larp_core::switch::is_set(name) { "as set" } else { "by default" }.to_owned()
}

const RAYS: &str = "ray tracing in use";

/// The switches of the graphics layer. Asked once the graphics device is known.
pub fn states() -> [State; 5] {
    let rays = larp_shader::emit::host_ray_queries();
    let light = |name, on: fn() -> bool| (name, if rays { Err(RAYS.to_owned()) } else if on() { Ok(()) } else { Err(unset_or_set(name)) });
    [
        ("LARP_MESH_CLAMP_EARLY", crate::meshrecords::early_state()),
        light("LARP_LIGHT_MEANS", crate::ambient::mean_by_cells),
        light("LARP_LIGHT_EXITS", crate::screenprobes::lean::exits_asked),
        light("LARP_LIGHT_STORE", crate::screenprobes::lean::small_store),
        light("LARP_LAMP_REST", crate::screenprobes::lean::lamps_rest),
    ]
}

/// Those that act on the game's own work, which `placed` says are in its code: off with ray tracing.
pub fn without_rays(name: &'static str, placed: Result<(), String>) -> State {
    let rays = crate::rtbooks::host_traces() == Some(true);
    (name, placed.and(if rays { Err(RAYS.to_owned()) } else { Ok(()) }))
}

/// The line.
pub fn line(states: &[State]) -> String {
    let on: Vec<&str> = states.iter().filter(|s| s.1.is_ok()).map(|s| s.0).collect();
    let off: Vec<String> = states.iter().filter_map(|(name, s)| s.as_ref().err().map(|why| format!("{name} ({why})"))).collect();
    let or_none = |s: String| if s.is_empty() { "none".to_owned() } else { s };
    format!("switches that save time: on: {}; off: {}", or_none(on.join(", ")), or_none(off.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn the_line_names_each_switch_once_with_the_reason_of_those_off() {
        let states = [("A", Ok(())), ("B", Err("as set".to_owned())), ("C", Ok(()))];
        assert_eq!(line(&states), "switches that save time: on: A, C; off: B (as set)");
        assert_eq!(line(&states[1..2]), "switches that save time: on: none; off: B (as set)");
        assert_eq!(line(&states[..1]), "switches that save time: on: A; off: none");
    }
}
