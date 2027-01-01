//! Summarises an lgx capture (`.lgxcap`): calls by object kind and slot, presents, memory records.
//!
//! ```text
//! cargo run --release -p lgx-gpu --example lgx-capdump -- FILE [--calls N]
//! ```
//! `--calls N` also prints the first N calls in order.

use std::collections::BTreeMap;

use lgx_gpu::capture::{Record, read};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: lgx-capdump FILE [--calls N]");
        std::process::exit(2);
    };
    let show: usize = args.iter().position(|a| a == "--calls").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(0);
    let bytes = std::fs::read(path).expect("read the capture");
    let (first, records) = read(&bytes).expect("a capture file");
    let mut by_slot: BTreeMap<(String, usize), u64> = BTreeMap::new();
    let (mut presents, mut memory, mut memory_bytes, mut shown) = (0u64, 0u64, 0u64, 0usize);
    for r in &records {
        match r {
            Record::Call(c) => {
                *by_slot.entry((format!("{:?}", c.which), c.slot)).or_default() += 1;
                if shown < show {
                    println!("{:?} {:#x} this={:#x} thread={} args={:x?}", c.which, c.slot, c.this, c.thread, &c.args);
                    for (arg, bytes) in &c.copies {
                        let floats: Vec<f32> =
                            bytes.chunks_exact(4).take(8).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
                        let words: Vec<String> =
                            bytes.chunks_exact(8).take(8).map(|b| format!("{:x}", u64::from_le_bytes(b.try_into().unwrap()))).collect();
                        println!("    arg {arg}: {} bytes, u64 {words:?}, f32 {floats:?}", bytes.len());
                    }
                    shown += 1;
                }
            }
            Record::Present(_) => presents += 1,
            Record::Memory { bytes, .. } => {
                memory += 1;
                memory_bytes += bytes.len() as u64;
            }
        }
    }
    println!("first present {first}; {} records, {presents} presents, {memory} memory records ({memory_bytes} bytes)", records.len());
    for ((which, slot), n) in by_slot {
        println!("{which:>10} {slot:#06x} {n}");
    }
}
