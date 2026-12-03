//! Arrival jitter is not media time. Reconstruct only after observing a stable sequence clock.
use std::collections::VecDeque;
#[derive(Default)]
pub struct SourceClock {
    previous: Option<(u16, u64)>,
    intervals: VecDeque<u64>,
    media: u64,
}
impl SourceClock {
    pub fn stamp(&mut self, index: u16, arrival: u64) -> (u64, bool) {
        let old = self.previous.replace((index, arrival));
        let Some((before, time)) = old else {
            self.media = arrival;
            return (arrival, false);
        };
        let steps = index.wrapping_sub(before) as u64;
        if steps == 0 || steps > 8 || arrival <= time || arrival - time > 300_000 {
            self.intervals.clear();
            self.media = arrival;
            return (arrival, false);
        }
        let per_frame = (arrival - time) / steps;
        if (8_000..=50_000).contains(&per_frame) {
            if self.intervals.len() == 17 {
                self.intervals.pop_front();
            }
            self.intervals.push_back(per_frame);
        }
        if self.intervals.len() < 5 {
            self.media = arrival;
            return (arrival, false);
        }
        let mut sorted = self.intervals.iter().copied().collect::<Vec<_>>();
        sorted.sort_unstable();
        let period = sorted[sorted.len() / 2];
        // Missing sequence indices stay missing: never convert a 2-frame gap into one.
        self.media = self.media.saturating_add(period * steps);
        (self.media, true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jitter_wrap_and_missing_source_are_distinct() {
        let mut c = SourceClock::default();
        let mut last = 0;
        for n in 0..80u64 {
            let arrival = 1_000_000 + n * 33_333 + if n % 9 == 0 { 14_000 } else { 0 };
            let (at, locked) = c.stamp((65500 + n) as u16, arrival);
            if n > 25 {
                assert!(locked);
                assert!((at - last).abs_diff(33_333) < 2);
            }
            last = at;
        }
        let (at, locked) = c.stamp((65500 + 81) as u16, 1_000_000 + 81 * 33_333);
        assert!(locked);
        assert!((at - last).abs_diff(66_666) < 2);
    }
    #[test]
    fn reset_never_invents_a_short_gap() {
        let mut c = SourceClock::default();
        for n in 0..30 {
            c.stamp(n, n as u64 * 16_667);
        }
        assert!(!c.stamp(900, 2_000_000).1);
        assert!(!c.stamp(900, 2_000_001).1);
    }
}

#[cfg(test)]
mod pacing_tests {
    use super::*;
    use crate::dedup::Seen;
    use crate::pace::{Arrival, Pacer};
    #[test]
    fn jitter_is_filtered_but_a_missing_source_is_still_rejected() {
        let mut clock = SourceClock::default();
        let mut pacer = Pacer::new(true);
        for n in 0..80u16 {
            let raw = 1_000_000 + n as u64 * 33_333 + if n % 9 == 0 { 14_000 } else { 0 };
            let (at, _) = clock.stamp(n, raw);
            let step = pacer.frame(Arrival {
                at_us: at,
                seen: Seen::default(),
                shown: false,
                able: true,
            });
            if n > 25 {
                assert_ne!(step.reason, Some("not_started_gap_out_of_range"));
            }
        }
        let (at, _) = clock.stamp(81, 1_000_000 + 81 * 33_333);
        let step = pacer.frame(Arrival {
            at_us: at,
            seen: Seen::default(),
            shown: false,
            able: true,
        });
        assert_eq!(step.reason, Some("not_started_gap_out_of_range"));
    }
}
