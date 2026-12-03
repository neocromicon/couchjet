//! Non-nested EXT timer queries, pooled and consumed only when available.
//! No GPU waits, pixel readbacks or visual debug required. Total is stage sum.
use super::*;
use std::cell::RefCell;
use std::time::Instant;
type Gen = unsafe extern "C" fn(i32, *mut u32);
type Begin = unsafe extern "C" fn(u32, u32);
type End = unsafe extern "C" fn(u32);
type Get = unsafe extern "C" fn(u32, u32, *mut u32);
type Get64 = unsafe extern "C" fn(u32, u32, *mut u64);
const ELAPSED: u32 = 0x88BF;
struct Pending {
    id: u32,
    stage: usize,
    valid: bool,
    age: u32,
}
struct State {
    api: Option<(Gen, Begin, End, Get, Get64)>,
    pending: Vec<Pending>,
    free: Vec<u32>,
    active: Option<(u32, usize)>,
    gpu: [u64; 6],
    counts: [u32; 6],
    cpu: [u128; 6],
    cpu_counts: [u32; 6],
    frames: u32,
}
pub(super) struct Profiler {
    on: bool,
    state: RefCell<State>,
}
impl Profiler {
    pub fn new() -> Self {
        crate::frame_quality::reset_report();
        let on = crate::frame_quality::profiling();
        crate::frame_quality::note(format!("profiling_enabled={on}"));
        let c = crate::frame_quality::current();
        crate::frame_quality::note(format!(
            "requested_profile={} features={} debug={} effective_original={} auto_load={}",
            c.profile,
            c.features,
            c.debug,
            c.profile == 0 || c.features == 0,
            crate::frame_quality::auto_load()
        ));
        let mut api = None;
        if on {
            // SAFETY: current context, driver-owned extension string and functions.
            unsafe {
                let p = glGetString(0x1F03);
                let ext = if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p.cast()).to_string_lossy().into_owned()
                };
                if ext
                    .split_ascii_whitespace()
                    .any(|e| e == "GL_EXT_disjoint_timer_query")
                {
                    let names = [
                        c"glGenQueriesEXT",
                        c"glBeginQueryEXT",
                        c"glEndQueryEXT",
                        c"glGetQueryObjectuivEXT",
                        c"glGetQueryObjectui64vEXT",
                    ];
                    let f = names.map(|n| eglGetProcAddress(n.as_ptr()));
                    if f.iter().all(|p| !p.is_null()) {
                        api = Some((
                            std::mem::transmute::<Handle, Gen>(f[0]),
                            std::mem::transmute::<Handle, Begin>(f[1]),
                            std::mem::transmute::<Handle, End>(f[2]),
                            std::mem::transmute::<Handle, Get>(f[3]),
                            std::mem::transmute::<Handle, Get64>(f[4]),
                        ));
                    }
                }
            }
            crate::frame_quality::note(format!(
                "GPU profiling timer_queries={} total=nonoverlapping_stage_sum legacy_refinement=fused_with_filter mobile_refinement=separate",
                api.is_some()
            ));
        }
        Self {
            on,
            state: RefCell::new(State {
                api,
                pending: Vec::new(),
                free: Vec::new(),
                active: None,
                gpu: [0; 6],
                counts: [0; 6],
                cpu: [0; 6],
                cpu_counts: [0; 6],
                frames: 0,
            }),
        }
    }
    pub fn begin(&self, stage: usize) {
        if !self.on {
            return;
        }
        let mut s = self.state.borrow_mut();
        let Some((generate, begin, _, _, _)) = s.api else {
            return;
        };
        if s.active.is_some() || s.pending.len() >= 40 {
            return;
        }
        let id = s.free.pop().unwrap_or_else(|| {
            let mut id = 0;
            unsafe { generate(1, &mut id) };
            id
        });
        unsafe { begin(ELAPSED, id) };
        s.active = Some((id, stage));
    }
    pub fn end(&self) {
        if !self.on {
            return;
        }
        let mut s = self.state.borrow_mut();
        if let Some((id, stage)) = s.active.take() {
            unsafe { (s.api.unwrap().2)(ELAPSED) };
            s.pending.push(Pending {
                id,
                stage,
                valid: true,
                age: 0,
            });
        }
    }
    pub fn stamp(&self) -> Option<Instant> {
        self.on.then(Instant::now)
    }
    pub fn cpu(&self, stage: usize, start: Option<Instant>) {
        if let Some(start) = start {
            let mut s = self.state.borrow_mut();
            s.cpu[stage] += start.elapsed().as_nanos();
            s.cpu_counts[stage] += 1;
        }
    }
    pub fn frame(&self) {
        if !self.on {
            return;
        }
        let mut s = self.state.borrow_mut();
        if let Some((_, _, _, get, get64)) = s.api {
            let mut disjoint = 0;
            unsafe { glGetIntegerv(0x8FBB, &mut disjoint) };
            if disjoint != 0 {
                for p in &mut s.pending {
                    p.valid = false;
                }
                s.gpu = [0; 6];
                s.counts = [0; 6];
                crate::frame_quality::note("GPU disjoint: pending samples discarded".into());
            }
            let pending = std::mem::take(&mut s.pending);
            for mut p in pending {
                p.age += 1;
                let mut ready = 0;
                if p.age >= 3 {
                    unsafe { get(p.id, 0x8867, &mut ready) }
                }
                if ready != 0 {
                    if p.valid {
                        let mut ns = 0;
                        unsafe { get64(p.id, 0x8866, &mut ns) };
                        s.gpu[p.stage] += ns;
                        s.counts[p.stage] += 1;
                    }
                    s.free.push(p.id);
                } else {
                    s.pending.push(p);
                }
            }
        }
        s.frames += 1;
        if s.frames.is_multiple_of(120) {
            let names = [
                "luma",
                "matching",
                "filter_with_fused_refinement",
                "analysis",
                "reconstruction",
                "optional_refinement",
            ];
            let mut total = 0.0;
            for (i, name) in names.iter().enumerate() {
                if s.counts[i] > 0 {
                    let ms = s.gpu[i] as f64 / s.counts[i] as f64 / 1e6;
                    total += ms;
                    crate::frame_quality::note(format!(
                        "gpu_ms {name}={ms:.3} samples={}",
                        s.counts[i]
                    ));
                }
            }
            if s.api.is_some() {
                crate::frame_quality::note(format!("gpu_ms total_stage_mean_sum={total:.3}"));
            }
            for (i, name) in [
                "finish_wait",
                "detector_readback",
                "buffer_release_finish",
                "egl_swap",
                "framegen_cpu_wall",
                "presentation_planning",
            ]
            .iter()
            .enumerate()
            {
                if s.cpu_counts[i] > 0 {
                    crate::frame_quality::note(format!(
                        "cpu_ms {name}={:.3} samples={}",
                        s.cpu[i] as f64 / s.cpu_counts[i] as f64 / 1e6,
                        s.cpu_counts[i]
                    ));
                }
            }
            s.gpu = [0; 6];
            s.counts = [0; 6];
            s.cpu = [0; 6];
            s.cpu_counts = [0; 6];
        }
    }
}
