//! Cumulative lifecycle ledger with exact planned = terminal + pending identity.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;
pub struct Life {
    start: Instant,
    counts: BTreeMap<&'static str, u64>,
    pending: BTreeSet<u64>,
    trace: VecDeque<String>,
}
impl Default for Life {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            counts: BTreeMap::new(),
            pending: BTreeSet::new(),
            trace: VecDeque::new(),
        }
    }
}
impl Life {
    pub fn add(&mut self, key: &'static str, n: u64) {
        crate::benchmark::event(0, 0, key, n);
        *self.counts.entry(key).or_default() += n;
    }
    pub fn event(&mut self, id: u64, event: &'static str) {
        *self.counts.entry(event).or_default() += 1;
        crate::benchmark::event(0, id, event, 1);
        if self.trace.len() == 96 {
            self.trace.pop_front();
        }
        self.trace.push_back(format!(
            "t={:.6} source={id} {event}",
            self.start.elapsed().as_secs_f64()
        ));
    }
    pub fn plan(&mut self, id: u64) {
        assert!(self.pending.insert(id));
        self.event(id, "planned");
    }
    pub fn terminal(&mut self, id: u64, reason: &'static str) {
        if self.pending.remove(&id) {
            self.add("terminal", 1);
            self.event(id, reason);
        } else {
            self.add("duplicate_terminal_bug", 1);
        }
    }
    pub fn snapshot(&self) -> String {
        let mut s = format!(
            "Lifecycle session_elapsed_s={:.3} pending={} planned_balance_ok={} cumulative (not sliding FPS)\n",
            self.start.elapsed().as_secs_f64(),
            self.pending.len(),
            self.counts.get("planned").copied().unwrap_or(0)
                == self.counts.get("terminal").copied().unwrap_or(0) + self.pending.len() as u64
        );
        for (k, v) in &self.counts {
            s += &format!("{k}={v} ");
        }
        s + "\nRecent source-linked events:\n"
            + &self.trace.iter().cloned().collect::<Vec<_>>().join("\n")
    }
    pub fn finish(&mut self) {
        let ids = self.pending.iter().copied().collect::<Vec<_>>();
        for id in ids {
            self.terminal(id, "stream_stop");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_reasons() {
        let mut l = Life::default();
        l.plan(1);
        l.plan(2);
        l.terminal(1, "egl_generated");
        assert_eq!(l.pending.len(), 1);
        assert!(l.snapshot().contains("planned_balance_ok=true"));
        l.finish();
        assert!(l.pending.is_empty());
        assert!(l.snapshot().contains("planned_balance_ok=true"));
        l.terminal(1, "wrong");
        assert_eq!(l.counts["duplicate_terminal_bug"], 1);
    }
}
