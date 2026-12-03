//! Android frame-generation configuration, snapshotted when its GL context starts.
//! No pixel transfers or per-frame locks. Other backends do not use this module.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
static STABLE_CLOCK: AtomicBool = AtomicBool::new(false);
static HANDOFF: AtomicBool = AtomicBool::new(false);
static HYBRID: AtomicBool = AtomicBool::new(false);
pub fn stable_clock() -> bool {
    STABLE_CLOCK.load(Relaxed)
}
pub fn handoff() -> bool {
    HANDOFF.load(Relaxed)
}
pub fn hybrid() -> bool {
    HYBRID.load(Relaxed)
}
pub fn set_research(clock: bool, handoff: bool, hybrid: bool) {
    STABLE_CLOCK.store(clock, Relaxed);
    HANDOFF.store(handoff, Relaxed);
    HYBRID.store(hybrid, Relaxed);
}
static FUSE: AtomicBool = AtomicBool::new(false);
pub fn fuse() -> bool {
    FUSE.load(Relaxed)
}
static RECEIVED: AtomicU64 = AtomicU64::new(0);
pub fn received() {
    RECEIVED.fetch_add(1, Relaxed);
}
pub fn received_total() -> u64 {
    RECEIVED.load(Relaxed)
}
static EXPERIMENT: AtomicBool = AtomicBool::new(false);
static REDUCE: AtomicBool = AtomicBool::new(false);
static INVASIVE: AtomicBool = AtomicBool::new(false);
pub fn experiment() -> bool {
    EXPERIMENT.load(Relaxed)
}
pub fn reduction() -> bool {
    REDUCE.load(Relaxed)
}
pub fn invasive() -> bool {
    INVASIVE.load(Relaxed)
}
pub fn set_pipeline(experiment: bool, reduce: bool, invasive: bool, fuse: bool) {
    FUSE.store(fuse, Relaxed);
    EXPERIMENT.store(experiment, Relaxed);
    REDUCE.store(reduce, Relaxed);
    INVASIVE.store(invasive, Relaxed);
}
static PINNED: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
pub fn pin(key: &str, value: String) {
    PINNED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.into(), value);
}
static AUTO_LOAD: AtomicBool = AtomicBool::new(false);
pub fn set_auto_load(on: bool) {
    AUTO_LOAD.store(on, Relaxed);
}
pub fn auto_load() -> bool {
    AUTO_LOAD.load(Relaxed)
}
pub fn reset_report() {
    REPORT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    PINNED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}
static PROFILING: AtomicBool = AtomicBool::new(false);
pub fn set_profiling(on: bool) {
    PROFILING.store(on, Relaxed);
}
pub fn profiling() -> bool {
    PROFILING.load(Relaxed)
}
static REPORT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn note(line: String) {
    let mut r = REPORT.lock().unwrap_or_else(|e| e.into_inner());
    if r.len() >= 160 {
        r.remove(0);
    }
    r.push(line);
}
pub fn report() -> String {
    let pinned = PINNED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{}\n{}",
        pinned,
        REPORT.lock().unwrap_or_else(|e| e.into_inner()).join("\n")
    )
}

/// Bits: occlusion, confidence, edges, adaptive reconstruction.
pub const ALL: u32 = 15;
static CONFIG: AtomicU64 = AtomicU64::new(0); // Original until explicitly configured.

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// 0 Original, 1 Performance, 2 Balanced, 3 Quality.
    pub profile: u32,
    pub features: u32,
    /// 0 picture, 1 motion, 2 confidence, 3 edges, 4 occlusion, 5 fallback.
    pub debug: u32,
    pub consistency: f32,
    pub residual: f32,
}

impl Config {
    pub fn enabled(self, bit: u32) -> bool {
        self.features & bit != 0
    }

    pub fn analysis_size(self, luma: (u32, u32), flow: (u32, u32)) -> (u32, u32) {
        match self.profile {
            1 | 4..=6 => flow,
            2 => (luma.0.div_ceil(2), luma.1.div_ceil(2)),
            _ => luma,
        }
    }

    fn unpack(value: u64) -> Self {
        Self {
            profile: ((value >> 25) & 7) as u32,
            features: ((value >> 2) & 15) as u32,
            debug: ((value >> 6) & 7).min(5) as u32,
            consistency: ((value >> 9) & 255).max(4) as f32 / 16.0,
            residual: ((value >> 17) & 255).max(4) as f32 / 255.0,
        }
    }
}

/// Validated JNI side channel; changes apply to the next stream, like Smoother motion.
pub fn configure(profile: i32, features: i32, debug: i32, consistency: f32, residual: f32) {
    let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
    let fb = (finite(consistency, 1.5).clamp(0.25, 8.0) * 16.0).round() as u64;
    let photo = (finite(residual, 0.12).clamp(0.02, 0.5) * 255.0).round() as u64;
    CONFIG.store(
        ((profile.clamp(0, 6) as u64) << 25)
            | ((features as u64 & ALL as u64) << 2)
            | ((debug.clamp(0, 5) as u64) << 6)
            | (fb << 9)
            | (photo << 17),
        Relaxed,
    );
}

pub fn current() -> Config {
    Config::unpack(CONFIG.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_have_distinct_work_sizes() {
        let sizes: Vec<_> = (1..=3)
            .map(|p| Config::unpack(p << 25).analysis_size((480, 270), (120, 68)))
            .collect();
        assert_eq!(sizes, [(120, 68), (240, 135), (480, 270)]);
        assert_eq!(Config::unpack(0).profile, 0);
    }
    #[test]
    fn invalid_jni_input_is_bounded() {
        configure(99, -1, 99, f32::NAN, f32::INFINITY);
        let c = current();
        assert_eq!((c.profile, c.features, c.debug), (6, 15, 5));
        assert!((c.consistency - 1.5).abs() < 0.01);
        assert!((c.residual - 0.12).abs() < 0.005);
    }
}

/// Slow recovery and fast reduction; never substitutes duplicated frames.
#[derive(Default)]
pub struct Load {
    reduced: bool,
    hot: u32,
    cool: u32,
}
impl Load {
    pub fn reduced(&self) -> bool {
        self.reduced
    }
    pub fn update(&mut self, ms: f64) {
        if ms > 18.0 {
            self.hot += 1;
            self.cool = 0;
        } else if ms < 12.0 {
            self.cool += 1;
            self.hot = 0;
        } else {
            self.hot = 0;
            self.cool = 0;
        }
        if !self.reduced && self.hot >= 8 {
            self.reduced = true;
            note("load: optional refinement reduced (CPU completed-work wall >18ms)".into());
        }
        if self.reduced && self.cool >= 120 {
            self.reduced = false;
            self.cool = 0;
            self.hot = 0;
            note("load: optional refinement restored after sustained headroom".into());
        }
    }
}
#[cfg(test)]
mod load_tests {
    use super::*;
    #[test]
    fn hysteresis() {
        let mut l = Load::default();
        for _ in 0..7 {
            l.update(20.0);
        }
        assert!(!l.reduced());
        l.update(20.0);
        assert!(l.reduced());
        for _ in 0..119 {
            l.update(10.0);
        }
        assert!(l.reduced());
        l.update(10.0);
        assert!(!l.reduced());
    }
}
