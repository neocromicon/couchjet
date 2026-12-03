//! Android frame-generation configuration, snapshotted when its GL context starts.
//! No pixel transfers or per-frame locks. Other backends do not use this module.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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
            1 => flow,
            2 => (luma.0.div_ceil(2), luma.1.div_ceil(2)),
            _ => luma,
        }
    }

    fn unpack(value: u64) -> Self {
        Self {
            profile: (value & 3) as u32,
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
        profile.clamp(0, 3) as u64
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
            .map(|p| Config::unpack(p).analysis_size((480, 270), (120, 68)))
            .collect();
        assert_eq!(sizes, [(120, 68), (240, 135), (480, 270)]);
        assert_eq!(Config::unpack(0).profile, 0);
    }
    #[test]
    fn invalid_jni_input_is_bounded() {
        configure(99, -1, 99, f32::NAN, f32::INFINITY);
        let c = current();
        assert_eq!((c.profile, c.features, c.debug), (3, 15, 5));
        assert!((c.consistency - 1.5).abs() < 0.01);
        assert!((c.residual - 0.12).abs() < 0.005);
    }
}
