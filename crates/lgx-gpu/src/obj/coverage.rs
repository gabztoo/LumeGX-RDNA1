//! Which slots of each title-facing table are written, from the tables themselves.
//!
//! A slot is written when it is not the table's "log once and return `E_NOTIMPL`" entry of
//! [`lgx_gpu_common::object::missing_table`] (AddRef and Release, which that table fills, count as written). The tables are longer than the interfaces (a newer title's method logs
//! instead of jumping past the table), so "of" counts table slots, not interface methods.

use lgx_gpu_common::object::{
    self, ALLOCATOR, COMMAND_SIGNATURE, DESCRIPTOR_HEAP, DEVICE, FENCE, LIST, PIPELINE, QUERY_HEAP, QUEUE, RESOURCE,
    ROOT_SIGNATURE, Table,
};

use super::{descriptor_heap, device, fence, list, list_signature, pso, query, queue, resource, root};

/// One table's coverage: its name, its length, and the byte offsets of its written slots.
#[derive(Debug, Clone)]
pub struct Coverage {
    pub object: &'static str,
    pub slots: usize,
    pub written: Vec<usize>,
}

fn of<const KIND: usize, const N: usize>(object: &'static str, t: &Table<N>) -> Coverage {
    let missing = object::missing_table::<KIND, N>();
    // `missing_table` itself fills AddRef and Release (slots 1 and 2).
    let written = (0..N).filter(|&i| i == 1 || i == 2 || t.0[i] != missing[i]).map(|i| i * 8).collect();
    Coverage { object, slots: N, written }
}

/// Every title-facing table.
pub fn tables() -> Vec<Coverage> {
    let (list_old, list_newer, allocator) = list::tables();
    let (queue_old, queue_newer) = queue::tables();
    vec![
        of::<DEVICE, { device::SLOTS }>("device", device::table()),
        of::<LIST, { list::SLOTS }>("command list (newer)", list_newer),
        of::<LIST, { list::SLOTS }>("command list (older)", list_old),
        of::<ALLOCATOR, { list::ALLOCATOR_SLOTS }>("command allocator", allocator),
        of::<QUEUE, { queue::SLOTS }>("queue (newer)", queue_newer),
        of::<QUEUE, { queue::SLOTS }>("queue (older)", queue_old),
        of::<FENCE, { fence::SLOTS }>("fence", fence::table()),
        of::<RESOURCE, { resource::SLOTS }>("resource", resource::table()),
        of::<DESCRIPTOR_HEAP, { descriptor_heap::SLOTS }>("descriptor heap", descriptor_heap::table()),
        of::<ROOT_SIGNATURE, { root::SLOTS }>("root signature", root::table()),
        of::<PIPELINE, { pso::SLOTS }>("pipeline state", pso::table()),
        of::<QUERY_HEAP, { query::SLOTS }>("query heap", query::table()),
        of::<COMMAND_SIGNATURE, { list_signature::SLOTS }>("command signature", list_signature::table()),
    ]
}

/// The markdown table of [`tables`].
pub fn markdown() -> String {
    let mut s = String::from("| object | written / table slots | written slots (byte offsets) |\n|---|---|---|\n");
    for c in tables() {
        let offs: Vec<String> = c.written.iter().map(|o| format!("{o:#x}")).collect();
        s += &format!("| {} | {} / {} | {} |\n", c.object, c.written.len(), c.slots, offs.join(" "));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slot_coverage_comes_from_the_tables() {
        let t = tables();
        let find = |name: &str| t.iter().find(|c| c.object == name).unwrap();
        let device = find("device");
        // Known written and unwritten slots, so the comparison with the missing entries holds.
        for o in [0x0, 0x8, 0x10, 0x18, 0x40, 0x90, 0x188, 0x230, 0x238, 0x428] {
            assert!(device.written.contains(&o), "device {o:#x} written");
        }
        for o in [0x28, 0x1c8, 0x250, 0x328] {
            assert!(!device.written.contains(&o), "device {o:#x} not written");
        }
        assert!(find("command list (newer)").written.contains(&0x490));
        assert!(!find("command list (older)").written.contains(&0x490));
        println!("{}", markdown());
    }
}
