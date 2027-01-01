//! Why draws and dispatches were skipped, and what title state draws went without, counted by reason and logged with
//! the memory report, so a run says what it left out.

use std::sync::Mutex;

/// What was skipped, why, and how often.
type Row = (&'static str, &'static str, u64);

/// The reasons (a program's texts, few) with the direct and indirect skips of each since the last report.
static SKIPS: Mutex<Vec<Row>> = Mutex::new(Vec::new());

fn add(rows: &mut Vec<Row>, (what, why, n): Row) {
    match rows.iter_mut().find(|r| r.0 == what && r.1 == why) {
        Some(r) => r.2 += n,
        None => rows.push((what, why, n)),
    }
}

/// One `what` ("draw", "dispatch", "indirect") skipped for `why`.
pub fn count(what: &'static str, why: &'static str) {
    add(&mut SKIPS.lock().unwrap_or_else(|e| e.into_inner()), (what, why, 1));
}

/// The skips of one list, told to the run's count with its command buffer: a refused pipeline can cost a list
/// thousands of draws, and they take no lock.
#[derive(Default)]
pub struct Skips(Vec<Row>);

impl Skips {
    pub fn count(&mut self, what: &'static str, why: &'static str) {
        add(&mut self.0, (what, why, 1));
    }

    pub fn tell(&mut self) {
        if !self.0.is_empty() {
            let mut all = SKIPS.lock().unwrap_or_else(|e| e.into_inner());
            self.0.drain(..).for_each(|r| add(&mut all, r));
        }
    }
}

impl Drop for Skips {
    fn drop(&mut self) {
        self.tell();
    }
}

/// The reasons counted since the last call, most first: `what: why = n`.
pub fn take() -> Vec<String> {
    let mut rows = std::mem::take(&mut *SKIPS.lock().unwrap_or_else(|e| e.into_inner()));
    rows.sort_by_key(|r| std::cmp::Reverse(r.2));
    rows.iter().map(|(what, why, n)| format!("{what}: {why} = {n}")).collect()
}

#[cfg(test)]
mod tests {
    /// Reasons are kept apart by what was skipped, come most first, and start over once taken.
    #[test]
    fn counted_by_reason_most_first() {
        super::count("test a", "x");
        let mut of_a_list = super::Skips::default();
        of_a_list.count("test b", "x");
        of_a_list.count("test b", "x");
        drop(of_a_list);
        let got: Vec<String> = super::take().into_iter().filter(|r| r.starts_with("test ")).collect();
        assert_eq!(got, ["test b: x = 2", "test a: x = 1"]);
        assert!(super::take().iter().all(|r| !r.starts_with("test ")));
    }
}
