//! Sparse query batches; availability precedes the closing disjoint check.
use super::*;
use std::cell::RefCell;
use std::time::Instant;
type Gen = unsafe extern "C" fn(i32, *mut u32);
type Delete = unsafe extern "C" fn(i32, *const u32);
type Begin = unsafe extern "C" fn(u32, u32);
type End = unsafe extern "C" fn(u32);
type Get = unsafe extern "C" fn(u32, u32, *mut u32);
type Get64 = unsafe extern "C" fn(u32, u32, *mut u64);
const ELAPSED: u32 = 0x88BF;
struct Api {
    generate: Gen,
    delete: Delete,
    begin: Begin,
    end: End,
    get: Get,
    get64: Get64,
}
struct State {
    api: Option<Api>,
    pending: Vec<(u32, usize)>,
    free: Vec<u32>,
    active: Option<(u32, usize)>,
    gpu: [Vec<u64>; 6],
    cpu: [Vec<u64>; 6],
    invasive: [Vec<u64>; 6],
    start: Option<(usize, Instant)>,
    frames: u64,
    valid: u64,
    invalid: u64,
    disjoint: u64,
    dropped: u64,
    collecting: bool,
}
pub(super) struct Profiler {
    on: bool,
    state: RefCell<State>,
}
impl Profiler {
    pub fn new() -> Self {
        crate::frame_quality::reset_report();
        let on = crate::frame_quality::profiling();
        let c = crate::frame_quality::current();
        crate::frame_quality::pin(
            "config",
            format!(
                "profiling_enabled={on} requested_profile={} features={} debug={} consistency={} residual={} effective_original={} auto_load={} experimental_fences={} detector_reduction={} invasive_cpu_stage_measurements={}",
                c.profile,
                c.features,
                c.debug,
                c.consistency,
                c.residual,
                c.profile == 0 || c.features == 0,
                crate::frame_quality::auto_load(),
                crate::frame_quality::experiment(),
                crate::frame_quality::reduction(),
                crate::frame_quality::invasive()
            ),
        );
        crate::frame_quality::pin(
            "fusion",
            format!(
                "fused_mobile_refinement={} stable_source_clock={} reader_handoff={} hybrid_retirement={}",
                crate::frame_quality::fuse(),
                crate::frame_quality::stable_clock(),
                crate::frame_quality::handoff(),
                crate::frame_quality::hybrid()
            ),
        );
        let mut api = None;
        if on {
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
                    let f = [
                        c"glGenQueriesEXT",
                        c"glDeleteQueriesEXT",
                        c"glBeginQueryEXT",
                        c"glEndQueryEXT",
                        c"glGetQueryObjectuivEXT",
                        c"glGetQueryObjectui64vEXT",
                        c"glGetQueryivEXT",
                    ]
                    .map(|n| eglGetProcAddress(n.as_ptr()));
                    if f.iter().all(|p| !p.is_null()) {
                        let query: unsafe extern "C" fn(u32, u32, *mut i32) =
                            std::mem::transmute(f[6]);
                        let mut bits = 0;
                        query(ELAPSED, 0x8864, &mut bits);
                        if bits > 0 {
                            api = Some(Api {
                                generate: std::mem::transmute::<Handle, Gen>(f[0]),
                                delete: std::mem::transmute::<Handle, Delete>(f[1]),
                                begin: std::mem::transmute::<Handle, Begin>(f[2]),
                                end: std::mem::transmute::<Handle, End>(f[3]),
                                get: std::mem::transmute::<Handle, Get>(f[4]),
                                get64: std::mem::transmute::<Handle, Get64>(f[5]),
                            });
                        }
                    }
                }
            }
        }
        crate::frame_quality::pin(
            "timer",
            format!(
                "timer_queries={} GPU_times=unavailable_until_valid_batch sample_period=30_generated_frames",
                api.is_some()
            ),
        );
        Self {
            on,
            state: RefCell::new(State {
                api,
                pending: Vec::new(),
                free: Vec::new(),
                active: None,
                gpu: Default::default(),
                cpu: Default::default(),
                invasive: Default::default(),
                start: None,
                frames: 0,
                valid: 0,
                invalid: 0,
                disjoint: 0,
                dropped: 0,
                collecting: false,
            }),
        }
    }
    pub fn begin(&self, stage: usize) {
        if !self.on {
            return;
        }
        let mut s = self.state.borrow_mut();
        if crate::frame_quality::invasive() {
            unsafe { glFinish() };
            s.start = Some((stage, Instant::now()));
        }
        if s.active.is_some() {
            return;
        }
        if stage == 0 && s.frames.is_multiple_of(30) && s.pending.is_empty() {
            let mut d = 0;
            if s.api.is_some() {
                unsafe { glGetIntegerv(0x8FBB, &mut d) }
            }
            if d != 0 {
                s.disjoint += 1;
            }
            s.collecting = true;
        }
        if !s.collecting {
            return;
        }
        let Some(api) = s.api.as_ref() else { return };
        let generate = api.generate;
        let begin = api.begin;
        if s.pending.len() >= 8 {
            s.dropped += 1;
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
            unsafe { (s.api.as_ref().unwrap().end)(ELAPSED) };
            s.pending.push((id, stage));
        }
        if let Some((stage, start)) = s.start.take() {
            unsafe { glFinish() };
            push(&mut s.invasive[stage], start.elapsed().as_nanos() as u64);
        }
    }
    pub fn stamp(&self) -> Option<Instant> {
        self.on.then(Instant::now)
    }
    pub fn cpu(&self, i: usize, start: Option<Instant>) {
        if let Some(start) = start {
            push(
                &mut self.state.borrow_mut().cpu[i],
                start.elapsed().as_nanos() as u64,
            );
        }
    }
    pub fn frame(&self) {
        if !self.on {
            return;
        }
        let mut s = self.state.borrow_mut();
        s.collecting = false;
        s.frames += 1;
        if let Some(api) = s.api.as_ref()
            && let Some((id, _)) = s.pending.last()
        {
            let mut ready = 0;
            unsafe { (api.get)(*id, 0x8867, &mut ready) };
            if ready != 0 {
                let get64 = api.get64;
                let mut d = 0;
                unsafe { glGetIntegerv(0x8FBB, &mut d) };
                if d != 0 {
                    s.disjoint += 1;
                }
                let pending = std::mem::take(&mut s.pending);
                for (id, stage) in pending {
                    if d == 0 {
                        let mut ns = 0;
                        unsafe { get64(id, 0x8866, &mut ns) };
                        if ns > 0 {
                            push(&mut s.gpu[stage], ns);
                            s.valid += 1;
                        } else {
                            s.invalid += 1;
                        }
                    } else {
                        s.invalid += 1;
                    }
                    s.free.push(id);
                }
            }
        }
        if s.frames.is_multiple_of(120) {
            let names = [
                "luma",
                "matching",
                "vector_filter_legacy_refine_fused",
                "analysis",
                "reconstruction",
                "optional_refinement",
            ];
            let mut lines = vec![format!(
                "GPU query valid={} invalid={} pending={} dropped={} disjoint={} (cumulative); bounded last-256 stage samples",
                s.valid,
                s.invalid,
                s.pending.len(),
                s.dropped,
                s.disjoint
            )];
            for (i, name) in names.iter().enumerate() {
                lines.push(format!("gpu_ms {name}: {}", summary(&s.gpu[i])));
                if !s.invasive[i].is_empty() {
                    lines.push(format!(
                        "INVASIVE_cpu_completed_ms {name}: {}",
                        summary(&s.invasive[i])
                    ));
                }
            }
            lines.push(
                "gpu_ms total=unavailable (no nested total query; no false 0ms or unweighted sum)"
                    .into(),
            );
            for (i, name) in [
                "completion_fence_or_finish_cpu",
                "detector_readback",
                "buffer_release",
                "egl_swap",
                "framegen_cpu_wall",
                "presentation_planning",
            ]
            .iter()
            .enumerate()
            {
                lines.push(format!("cpu_ms {name}: {}", summary(&s.cpu[i])));
            }
            crate::frame_quality::pin("timings", lines.join("\n"));
        }
    }
}
fn push(v: &mut Vec<u64>, n: u64) {
    if v.len() == 256 {
        v.remove(0);
    }
    v.push(n);
}
fn summary(v: &[u64]) -> String {
    if v.is_empty() {
        return "unavailable".into();
    }
    let mut a = v.to_vec();
    a.sort_unstable();
    let q = |p: usize| {
        a[((a.len() * p).div_ceil(100))
            .saturating_sub(1)
            .min(a.len() - 1)] as f64
            / 1e6
    };
    format!(
        "n={} mean={:.3} median={:.3} p90={:.3} p95={:.3} max={:.3}",
        a.len(),
        a.iter().map(|x| *x as f64).sum::<f64>() / a.len() as f64 / 1e6,
        q(50),
        q(90),
        q(95),
        q(100)
    )
}
impl Drop for Profiler {
    fn drop(&mut self) {
        let s = self.state.get_mut();
        if let Some(api) = &s.api {
            if s.active.is_some() {
                unsafe { (api.end)(ELAPSED) }
            }
            let mut ids = std::mem::take(&mut s.free);
            ids.extend(s.pending.iter().map(|p| p.0));
            if let Some((id, _)) = s.active.take() {
                ids.push(id);
            }
            if !ids.is_empty() {
                unsafe { (api.delete)(ids.len() as i32, ids.as_ptr()) }
            }
        }
    }
}
