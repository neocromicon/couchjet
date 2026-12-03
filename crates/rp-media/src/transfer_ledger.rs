//! Codec/reader observations share the exact codec PTS, one bounded ledger and one epoch.
use std::collections::{BTreeMap, VecDeque};
#[derive(Clone, Copy)]
pub enum Stage {
    Decoded,
    RenderStart,
    Rendered,
    Hidden,
    RenderFailed,
    Acquired,
    Superseded,
    Processed,
    ImportFailed,
    Stop,
}
impl Stage {
    fn bit(self) -> u16 {
        1 << self as u16
    }
    fn name(self) -> &'static str {
        match self {
            Self::Decoded => "decoded",
            Self::RenderStart => "render_start",
            Self::Rendered => "rendered_ok",
            Self::Hidden => "hidden",
            Self::RenderFailed => "render_failed",
            Self::Acquired => "acquired",
            Self::Superseded => "superseded",
            Self::Processed => "processed",
            Self::ImportFailed => "import_failed",
            Self::Stop => "stopped_unprocessed",
        }
    }
}
#[derive(Default)]
struct Entry {
    flags: u16,
    decoded: u64,
    released: u64,
    acquired: u64,
}
#[derive(Default)]
pub struct TransferLedger {
    entries: BTreeMap<u64, Entry>,
    counts: BTreeMap<&'static str, u64>,
    trace: VecDeque<String>,
    evicted_unknown: u64,
    latencies: Vec<u64>,
    acquire_waits: Vec<u64>,
}
impl TransferLedger {
    pub fn event(&mut self, pts: u64, stage: Stage, now: u64) {
        let e = self.entries.entry(pts).or_default();
        if e.flags & stage.bit() != 0 {
            return;
        }
        e.flags |= stage.bit();
        crate::benchmark::event(1, pts, stage.name(), 1);
        *self.counts.entry(stage.name()).or_default() += 1;
        match stage {
            Stage::Decoded => e.decoded = now,
            Stage::Rendered => e.released = now,
            Stage::Acquired => {
                e.acquired = now;
                if e.decoded > 0 {
                    if self.latencies.len() == 256 {
                        self.latencies.remove(0);
                    }
                    self.latencies.push(now.saturating_sub(e.decoded));
                }
            }
            _ => {}
        }
        if self.trace.len() == 96 {
            self.trace.pop_front();
        }
        self.trace
            .push_back(format!("t_us={now} pts={pts} {}", stage.name()));
        if self.entries.len() > 256
            && let Some((_, old)) = self.entries.pop_first()
            && old.flags
                & (Stage::Processed.bit()
                    | Stage::Superseded.bit()
                    | Stage::Hidden.bit()
                    | Stage::RenderFailed.bit())
                == 0
        {
            self.evicted_unknown += 1;
        }
    }
    pub fn count(&mut self, name: &'static str) {
        crate::benchmark::event(1, 0, name, 1);
        *self.counts.entry(name).or_default() += 1;
    }
    pub fn acquire_wait(&mut self, us: u64) {
        crate::benchmark::event(2, 0, "acquire_wait_us", us);
        if self.acquire_waits.len() == 256 {
            self.acquire_waits.remove(0);
        }
        self.acquire_waits.push(us);
    }
    pub fn snapshot(&self, now: u64) -> String {
        let n = |name| self.counts.get(name).copied().unwrap_or(0);
        let route_pending = n("decoded").saturating_sub(n("hidden") + n("render_start"));
        let release_pending_total =
            n("render_start").saturating_sub(n("rendered_ok") + n("render_failed"));
        let reader_retained = n("acquired").saturating_sub(
            n("processed") + n("superseded") + n("stopped_unprocessed") + n("import_failed"),
        );
        let balance = n("decoded")
            == n("hidden")
                + n("rendered_ok")
                + n("render_failed")
                + route_pending
                + release_pending_total;
        let acquire_pending = n("acquire_handles_received").saturating_sub(
            n("acquired") + n("stopped_before_acquire_ready") + n("acquire_fence_failed"),
        );
        let mut waits = self.acquire_waits.clone();
        waits.sort_unstable();
        let acquire_stats = if waits.is_empty() {
            "unavailable".into()
        } else {
            format!(
                "n={} median_us={} p95_us={} max_us={}",
                waits.len(),
                waits[waits.len() / 2],
                waits[(waits.len() * 95).div_ceil(100).saturating_sub(1)],
                waits[waits.len() - 1]
            )
        };
        let mut pending = 0;
        let mut aged = 0;
        let mut release_pending = 0;
        for e in self.entries.values() {
            if e.flags & Stage::Rendered.bit() != 0 && e.flags & Stage::Acquired.bit() == 0 {
                pending += 1;
                aged += usize::from(now.saturating_sub(e.released) > 100_000);
            }
            if e.flags & Stage::RenderStart.bit() != 0
                && e.flags & (Stage::Rendered.bit() | Stage::RenderFailed.bit()) == 0
            {
                release_pending += 1;
            }
        }
        let mut a = self.latencies.clone();
        a.sort_unstable();
        let stats = if a.is_empty() {
            "unavailable".into()
        } else {
            format!(
                "n={} median_us={} p95_us={} max_us={}",
                a.len(),
                a[a.len() / 2],
                a[(a.len() * 95).div_ceil(100).saturating_sub(1)],
                a[a.len() - 1]
            )
        };
        format!(
            "CodecReader same_pts_epoch cumulative {:?} decoded_balance_ok={balance} route_pending={route_pending} release_pending_total={release_pending_total} acquired_retained_or_pending={reader_retained} acquire_handle_pending={acquire_pending}\nacquire_fence_wait {acquire_stats}\nrendered_not_yet_acquired={pending} age_over_100ms_unknown={aged} release_call_pending={release_pending} evicted_unresolved={}; these are observations, not confirmed decoder losses\ndecode_to_acquire {}\n{}",
            self.counts,
            self.evicted_unknown,
            stats,
            self.trace.iter().cloned().collect::<Vec<_>>().join("\n")
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acquire_can_race_release_return() {
        let mut x = TransferLedger::default();
        x.event(7, Stage::Decoded, 10);
        x.event(7, Stage::RenderStart, 11);
        x.event(7, Stage::Acquired, 12);
        x.event(7, Stage::Rendered, 13);
        x.event(7, Stage::Processed, 15);
        assert!(x.snapshot(200_000).contains("rendered_not_yet_acquired=0"));
        assert_eq!(x.counts["acquired"], 1);
        x.event(7, Stage::Acquired, 22);
        assert_eq!(x.counts["acquired"], 1);
    }
    #[test]
    fn pending_and_hidden_are_not_losses() {
        let mut x = TransferLedger::default();
        x.event(1, Stage::Decoded, 1);
        x.event(1, Stage::Hidden, 2);
        x.event(2, Stage::Decoded, 3);
        x.event(2, Stage::Rendered, 4);
        assert!(x.snapshot(200_000).contains("age_over_100ms_unknown=1"));
        assert_eq!(x.counts["hidden"], 1);
    }
    #[test]
    fn bounded_unknowns_remain_explicit() {
        let mut x = TransferLedger::default();
        for n in 0..300 {
            x.event(n, Stage::Rendered, n + 1);
        }
        assert_eq!(x.entries.len(), 256);
        assert_eq!(x.evicted_unknown, 44);
    }
}
