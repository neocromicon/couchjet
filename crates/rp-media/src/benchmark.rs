//! Opt-in bounded measurement capture. No shader, scheduler or presentation decisions.
use std::fmt::Write;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};
static ENABLED: AtomicBool = AtomicBool::new(false);
static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
#[derive(Clone, Copy, Default)]
struct Event {
    kind: u8,
    at: u64,
    source: u64,
    key: &'static str,
    value: u64,
}
#[derive(Clone, Copy, Default)]
struct Presentation {
    observed: u64,
    id: u64,
    source: u64,
    generated: bool,
    requested: i64,
    display: i64,
    ok: bool,
}
struct Capture {
    events: Vec<Event>,
    presentations: Vec<Presentation>,
    event_limit: usize,
    display_limit: usize,
    dropped_events: u64,
    dropped_presentations: u64,
    failures: u64,
    fatal: bool,
}
impl Capture {
    fn new(seconds: usize) -> Self {
        let event_limit = (seconds * 30 * 28).clamp(30_000, 810_000);
        let display_limit = (seconds * 70).clamp(2500, 70_000);
        // Prefault bounded storage before the stream, so capture growth is not mistaken for a leak.
        let mut events = vec![Event::default(); event_limit];
        events.clear();
        let mut presentations = vec![Presentation::default(); display_limit];
        presentations.clear();
        Self {
            events,
            presentations,
            event_limit,
            display_limit,
            dropped_events: 0,
            dropped_presentations: 0,
            failures: 0,
            fatal: false,
        }
    }
    fn event(&mut self, event: Event) {
        if matches!(event.key, "quality_fallback" | "generation_failed") {
            self.fatal = true;
        }
        if matches!(
            event.key,
            "render_failed"
                | "import_failed"
                | "image_import_failed"
                | "compute_failed"
                | "acquire_fence_failed"
                | "decode_error"
        ) {
            self.failures += event.value;
        }
        if self.events.len() < self.event_limit {
            self.events.push(event)
        } else {
            self.dropped_events += 1;
        }
    }
    fn json(&self) -> String {
        let mut out = format!(
            "{{\"schema\":1,\"clock\":\"CLOCK_MONOTONIC ns\",\"event_overflow\":{},\"display_overflow\":{},\"failures\":{},\"fatal\":{},\"event_capacity\":{},\"display_capacity\":{},\"events\":[",
            self.dropped_events,
            self.dropped_presentations,
            self.failures,
            self.fatal,
            self.event_limit,
            self.display_limit
        );
        for (i, e) in self.events.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "[{},{},{},\"{}\",{}]",
                e.kind, e.at, e.source, e.key, e.value
            );
        }
        out.push_str("],\"presentations\":[");
        for (i, p) in self.presentations.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "[{},{},{},{},{},{},{}]",
                p.observed, p.id, p.source, p.generated, p.requested, p.display, p.ok
            );
        }
        out.push_str("]}");
        out
    }
}
pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}
pub fn start(seconds: u32) {
    ENABLED.store(false, Relaxed);
    *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Capture::new(seconds.clamp(1, 960) as usize));
    ENABLED.store(true, Relaxed);
}
pub fn stop() {
    ENABLED.store(false, Relaxed);
}
pub fn release() {
    stop();
    *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
pub fn failed() -> bool {
    let c = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    c.as_ref().is_some_and(|c| {
        c.fatal || c.failures >= 3 || c.dropped_events > 0 || c.dropped_presentations > 0
    })
}
pub fn dump() -> String {
    CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or_else(|| "{}".into(), Capture::json)
}
pub fn event(kind: u8, source: u64, key: &'static str, value: u64) {
    if !enabled() || kind != 2 && value == 0 {
        return;
    }
    let at = now_ns();
    if let Some(c) = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.event(Event {
            kind,
            at,
            source,
            key,
            value,
        });
    }
}
pub fn presentation(id: u64, source: u64, generated: bool, requested: i64, display: i64, ok: bool) {
    if !enabled() {
        return;
    }
    let observed = now_ns();
    if let Some(c) = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if c.presentations.len() < c.display_limit {
            c.presentations.push(Presentation {
                observed,
                id,
                source,
                generated,
                requested,
                display,
                ok,
            })
        } else {
            c.dropped_presentations += 1;
        }
    }
}
#[cfg(target_os = "android")]
fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
#[cfg(not(target_os = "android"))]
fn now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_is_bounded_and_reports_overflow() {
        let mut c = Capture::new(1);
        c.event_limit = 2;
        for at in 0..3 {
            c.event(Event {
                kind: 0,
                at,
                source: 7,
                key: "planned",
                value: 1,
            });
        }
        assert_eq!(c.events.len(), 2);
        assert_eq!(c.dropped_events, 1);
        assert!(c.json().contains("\"event_overflow\":1"));
    }
    #[test]
    fn failures_and_source_ids_survive_capture() {
        let mut c = Capture::new(1);
        c.event(Event {
            kind: 1,
            at: 1,
            source: 22,
            key: "render_failed",
            value: 1,
        });
        c.event(Event {
            kind: 0,
            at: 2,
            source: 33,
            key: "quality_fallback",
            value: 1,
        });
        assert_eq!(c.failures, 1);
        assert!(c.fatal);
        assert!(c.json().contains("[1,1,22,\"render_failed\",1]"));
    }
}
