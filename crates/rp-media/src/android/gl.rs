//! EGL and OpenGL ES 3.0, as far as the frame generator ([`super::framegen`]) needs them: the
//! bindings, a context on the app's window, decoded frames as textures, and the passes that
//! [`crate::motion`] describes.
//!
//! Everything here belongs to one thread, the one that called [`Gl::new`]: the context is
//! current on it from then until the [`Gl`] is dropped, and a [`Held`] frame is made, drawn
//! and dropped there.
//!
//! The bindings are written out by hand: about fifty functions, all of them exported by the
//! NDK's `libEGL` and `libGLESv3` at API 30 (checked with `llvm-nm`), except the three of
//! `EGL_ANDROID_get_frame_timestamps`, which are looked up at run time and done without when
//! missing.

use std::collections::VecDeque;
#[path = "profiling.rs"]
mod profiling;
use profiling::Profiler;
#[path = "retire.rs"]
mod retire;
use retire::Retirement;
#[path = "reduction.rs"]
mod reduction;
use reduction::Reduction;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use ndk::media::image_reader::Image;
use ndk::native_window::NativeWindow;

use super::framegen::log;
use crate::dedup::{self, Detector, Seen};
use crate::frame_quality::{self, Config};
use crate::motion::{self, LEVELS};

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_setFrameRate(window: *mut c_void, rate: f32, compatibility: i8) -> i32;
}
type EGLint = i32;
type EGLBoolean = u32;
type Handle = *mut c_void;

const EGL_NONE: EGLint = 0x3038;
const EGL_TRUE: EGLint = 1;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_WINDOW_BIT: EGLint = 0x0004;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_NATIVE_VISUAL_ID: EGLint = 0x302E;
const EGL_EXTENSIONS: EGLint = 0x3055;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
/// `EGL_KHR_image_base`.
const EGL_IMAGE_PRESERVED_KHR: EGLint = 0x30D2;
/// `EGL_ANDROID_image_native_buffer`.
const EGL_NATIVE_BUFFER_ANDROID: u32 = 0x3140;
/// `EGL_ANDROID_get_frame_timestamps` (values from the extension's text in the Khronos
/// registry).
const EGL_TIMESTAMPS_ANDROID: EGLint = 0x3430;
const EGL_COMPOSITE_INTERVAL_ANDROID: EGLint = 0x3432;
const EGL_DISPLAY_PRESENT_TIME_ANDROID: EGLint = 0x343A;

const GL_TRIANGLES: u32 = 0x0004;
const GL_BLEND: u32 = 0x0BE2;
const GL_DEPTH_TEST: u32 = 0x0B71;
const GL_DITHER: u32 = 0x0BD0;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_EXTERNAL_OES: u32 = 0x8D65;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_NEAREST: i32 = 0x2600;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_R8: u32 = 0x8229;
const GL_RGBA8: u32 = 0x8058;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE0: u32 = 0x84C0;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(native: *mut c_void) -> Handle;
    fn eglInitialize(display: Handle, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglQueryString(display: Handle, name: EGLint) -> *const c_char;
    fn eglChooseConfig(
        display: Handle,
        attributes: *const EGLint,
        configs: *mut Handle,
        size: EGLint,
        count: *mut EGLint,
    ) -> EGLBoolean;
    fn eglGetConfigAttrib(
        display: Handle,
        config: Handle,
        attribute: EGLint,
        value: *mut EGLint,
    ) -> EGLBoolean;
    fn eglCreateWindowSurface(
        display: Handle,
        config: Handle,
        window: *mut c_void,
        attributes: *const EGLint,
    ) -> Handle;
    fn eglCreateContext(
        display: Handle,
        config: Handle,
        share: Handle,
        attributes: *const EGLint,
    ) -> Handle;
    fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> EGLBoolean;
    fn eglSwapBuffers(display: Handle, surface: Handle) -> EGLBoolean;
    fn eglSwapInterval(display: Handle, interval: EGLint) -> EGLBoolean;
    fn eglSurfaceAttrib(
        display: Handle,
        surface: Handle,
        attribute: EGLint,
        value: EGLint,
    ) -> EGLBoolean;
    fn eglDestroySurface(display: Handle, surface: Handle) -> EGLBoolean;
    fn eglDestroyContext(display: Handle, context: Handle) -> EGLBoolean;
    fn eglReleaseThread() -> EGLBoolean;
    fn eglGetError() -> EGLint;
    fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
    /// `EGL_KHR_image_base`.
    fn eglCreateImageKHR(
        display: Handle,
        context: Handle,
        target: u32,
        buffer: Handle,
        attributes: *const EGLint,
    ) -> Handle;
    fn eglDestroyImageKHR(display: Handle, image: Handle) -> EGLBoolean;
    /// `EGL_ANDROID_get_native_client_buffer`: takes an `AHardwareBuffer*`.
    fn eglGetNativeClientBufferANDROID(buffer: *const c_void) -> Handle;
    /// `EGL_ANDROID_presentation_time`: nanoseconds on `CLOCK_MONOTONIC`.
    fn eglPresentationTimeANDROID(display: Handle, surface: Handle, time: i64) -> EGLBoolean;
}

#[link(name = "GLESv3")]
unsafe extern "C" {
    fn glGetError() -> u32;
    fn glGetString(name: u32) -> *const u8;
    fn glGetIntegerv(name: u32, value: *mut i32);
    fn glDisable(capability: u32);
    fn glPixelStorei(name: u32, value: i32);
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
    fn glFinish();
    fn glFlush();
    fn glBlitFramebuffer(
        a: i32,
        b: i32,
        c: i32,
        d: i32,
        e: i32,
        f: i32,
        g: i32,
        h: i32,
        mask: u32,
        filter: u32,
    );
    fn glFenceSync(condition: u32, flags: u32) -> Handle;
    fn glClientWaitSync(sync: Handle, flags: u32, timeout: u64) -> u32;
    fn glDeleteSync(sync: Handle);
    fn glGenVertexArrays(count: i32, arrays: *mut u32);
    fn glBindVertexArray(array: u32);
    fn glDrawArrays(mode: u32, first: i32, count: i32);
    fn glGenTextures(count: i32, textures: *mut u32);
    fn glDeleteTextures(count: i32, textures: *const u32);
    fn glActiveTexture(unit: u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glTexStorage2D(target: u32, levels: i32, format: u32, width: i32, height: i32);
    fn glGenFramebuffers(count: i32, framebuffers: *mut u32);
    fn glBindFramebuffer(target: u32, framebuffer: u32);
    fn glFramebufferTexture2D(
        target: u32,
        attachment: u32,
        texture_target: u32,
        texture: u32,
        level: i32,
    );
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glReadPixels(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        kind: u32,
        pixels: *mut c_void,
    );
    fn glCreateShader(kind: u32) -> u32;
    fn glShaderSource(shader: u32, count: i32, strings: *const *const c_char, lengths: *const i32);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, name: u32, value: *mut i32);
    fn glGetShaderInfoLog(shader: u32, size: i32, length: *mut i32, log: *mut c_char);
    fn glDeleteShader(shader: u32);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
    fn glGetProgramInfoLog(program: u32, size: i32, length: *mut i32, log: *mut c_char);
    fn glUseProgram(program: u32);
    fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
    fn glUniform1i(location: i32, value: i32);
    fn glUniform1f(location: i32, value: f32);
    fn glUniform2f(location: i32, x: f32, y: f32);
    fn glUniform4f(location: i32, x: f32, y: f32, z: f32, w: f32);
    /// `GL_OES_EGL_image_external`.
    fn glEGLImageTargetTexture2DOES(target: u32, image: Handle);
}

/// `EGL_ANDROID_get_frame_timestamps`, when the device has it.
#[derive(Clone, Copy)]
struct FrameTimes {
    next_frame_id: unsafe extern "C" fn(Handle, Handle, *mut u64) -> EGLBoolean,
    frame_timestamps:
        unsafe extern "C" fn(Handle, Handle, u64, EGLint, *const EGLint, *mut i64) -> EGLBoolean,
    compositor_timing:
        unsafe extern "C" fn(Handle, Handle, EGLint, *const EGLint, *mut i64) -> EGLBoolean,
}

// Pending compositor IDs are retained in a bounded 64-entry queue.

/// The display's refresh rate when the compositor does not say.
const REFRESH_HZ: f64 = 60.0;

/// Frames between two questions about the refresh rate.
const REFRESH_POLL: u32 = 120;

/// Failures written to logcat before going quiet: one that repeats does so every frame.
const COMPLAINTS: u32 = 8;

/// This many frames in a row that the driver would not take as textures, and it never will.
const REFUSALS: u32 = 30;

const VERTEX: &str = include_str!("shaders/quad.vert");
const BLIT: &str = include_str!("shaders/blit.frag");
const SAMPLE: &str = include_str!("shaders/sample.frag");
const LUMA: &str = include_str!("shaders/luma.frag");
const HALF: &str = include_str!("shaders/half.frag");
const MATCH: &str = include_str!("shaders/match.frag");
const MEDIAN: &str = include_str!("shaders/median.frag");
const WARP: &str = include_str!("shaders/warp.frag");
const QUALITY_COMMON: &str = include_str!("shaders/quality.glsl");
const ANALYZE: &str = include_str!("shaders/analyze.frag");
const ADAPTIVE: &str = include_str!("shaders/adaptive.frag");

/// A single shared analysis pass, with double-buffered source-space reliability.
/// Allocated only for enhanced profiles. A compile/allocation failure leaves Original.
struct Quality {
    config: Config,
    analyze: Program,
    filter: Program,
    refine: Option<Program>,
    reconstruct: Program,
    masks: [Target; 2],
    next: usize,
    previous_pts: u64,
    valid: bool,
    debug_age: u32,
}

impl Quality {
    fn new(config: Config, sizes: motion::Sizes) -> Result<Self, String> {
        let marker = "// quality.glsl is inserted here by the host.";
        let analysis = ANALYZE.replace(marker, QUALITY_COMMON);
        let reconstruction = (if config.profile >= 4 {
            if config.profile >= 5 {
                include_str!("shaders/adaptive_mobile.frag")
            } else {
                include_str!("shaders/mobile.frag")
            }
        } else {
            ADAPTIVE
        })
        .replace(marker, QUALITY_COMMON);
        let mut defines = String::from(match config.profile {
            1 => "#define PERFORMANCE\n",
            3 => "#define QUALITY\n",
            4..=6 => "#define PERFORMANCE\n",
            _ => "",
        });
        for (bit, name) in [
            (1, "NO_OCCLUSION"),
            (2, "NO_CONFIDENCE"),
            (4, "NO_EDGE"),
            (8, "NO_ADAPTIVE"),
        ] {
            if !config.enabled(bit) {
                defines.push_str(&format!("#define {name}\n"));
            }
        }
        if config.features & 3 == 0 {
            defines.push_str("#define NO_MASK\n");
        }
        let size = config.analysis_size(sizes.luma[0], sizes.flow[0]);
        Ok(Self {
            config,
            analyze: Program::new(
                "analyze.frag",
                &defines,
                &analysis,
                &[c"flow", c"luma_earlier", c"luma_later", c"history"],
            )?,
            filter: Program::new(
                "filter.frag",
                &if config.profile == 5 {
                    format!("{defines}#define CACHED_ALL\n")
                } else {
                    defines.clone()
                },
                if config.profile >= 4 {
                    if config.profile >= 5 {
                        include_str!("shaders/adaptive_filter.frag")
                    } else {
                        include_str!("shaders/mobile_filter.frag")
                    }
                } else {
                    include_str!("shaders/filter.frag")
                },
                &[
                    c"flow",
                    c"luma_earlier",
                    c"luma_later",
                    c"earlier",
                    c"later",
                ],
            )?,
            refine: if config.profile == 4 {
                Some(Program::new(
                    "mobile_refine",
                    &format!("{defines}#define REFINE_ONLY\n"),
                    include_str!("shaders/mobile_filter.frag"),
                    &[
                        c"flow",
                        c"luma_earlier",
                        c"luma_later",
                        c"earlier",
                        c"later",
                    ],
                )?)
            } else {
                None
            },
            reconstruct: Program::new(
                "adaptive.frag",
                &defines,
                &reconstruction,
                &[
                    c"earlier",
                    c"later",
                    c"flow",
                    c"luma_earlier",
                    c"luma_later",
                    c"masks",
                ],
            )?,
            masks: [
                Target::new(size, GL_RGBA8, GL_LINEAR)?,
                Target::new(size, GL_RGBA8, GL_LINEAR)?,
            ],
            next: 0,
            previous_pts: 0,
            valid: false,
            debug_age: 0,
        })
    }

    fn options(&self) -> [f32; 4] {
        [1, 2, 4, 8].map(|bit| if self.config.enabled(bit) { 1.0 } else { 0.0 })
    }
}

/// The display connection, the context and the window surface. Dropping it lets go of the
/// window, so that a decoder or another context can take it.
struct Egl {
    display: Handle,
    surface: Handle,
    context: Handle,
    window: NativeWindow,
    retirement_after_context: std::rc::Rc<Retirement>,
}

impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: handles this object made on this display, each destroyed once. The display
        // itself is the process's, shared with the app's own drawing, and stays initialised.
        unsafe {
            glFinish();
            eglMakeCurrent(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            self.retirement_after_context.closed.set(true);
            eglReleaseThread();
        }
        // Back to the window's own size and format for whoever draws into it next.
        let _ = self.window.set_buffers_geometry(0, 0, None);
    }
}

/// A texture the passes draw into.
struct Target {
    texture: u32,
    framebuffer: u32,
    size: (u32, u32),
}

impl Target {
    /// `filter`: how the texture is read by the pass after.
    fn new(size: (u32, u32), format: u32, filter: i32) -> Result<Self, String> {
        let (mut texture, mut framebuffer) = (0, 0);
        // SAFETY: the context is current on this thread (the caller is `Gl::new`); the
        // out-pointers are to locals.
        let status = unsafe {
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            glTexStorage2D(GL_TEXTURE_2D, 1, format, size.0 as i32, size.1 as i32);
            parameters(GL_TEXTURE_2D, filter);
            glGenFramebuffers(1, &mut framebuffer);
            glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                texture,
                0,
            );
            glCheckFramebufferStatus(GL_FRAMEBUFFER)
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            return Err(format!(
                "a {}x{} target is incomplete ({status:#x})",
                size.0, size.1
            ));
        }
        Ok(Self {
            texture,
            framebuffer,
            size,
        })
    }
}

/// Filtering and edge handling for the texture bound to `target`.
///
/// # Safety
///
/// The context is current on this thread.
unsafe fn parameters(target: u32, filter: i32) {
    // SAFETY: plain state changes on the bound texture.
    unsafe {
        glTexParameteri(target, GL_TEXTURE_MIN_FILTER, filter);
        glTexParameteri(target, GL_TEXTURE_MAG_FILTER, filter);
        glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
}

/// A linked program. Its samplers are bound to texture units in the order given to
/// [`Program::new`].
struct Program(u32);

impl Program {
    /// `defines`: extra lines for this build of `fragment`.
    fn new(name: &str, defines: &str, fragment: &str, samplers: &[&CStr]) -> Result<Self, String> {
        let header = motion::glsl_defines();
        let vertex = compile(GL_VERTEX_SHADER, &format!("{header}{VERTEX}"))
            .map_err(|log| format!("quad.vert: {log}"))?;
        let fragment = compile(GL_FRAGMENT_SHADER, &format!("{header}{defines}{fragment}"))
            .map_err(|log| format!("{name}: {log}"))?;
        // SAFETY: the context is current; the shaders are the two just compiled. Deleting them
        // after attaching leaves them alive for as long as the program is.
        unsafe {
            let program = glCreateProgram();
            glAttachShader(program, vertex);
            glAttachShader(program, fragment);
            glLinkProgram(program);
            glDeleteShader(vertex);
            glDeleteShader(fragment);
            let mut linked = 0;
            glGetProgramiv(program, GL_LINK_STATUS, &mut linked);
            if linked == 0 {
                let mut log = [0 as c_char; 1024];
                glGetProgramInfoLog(program, log.len() as i32, ptr::null_mut(), log.as_mut_ptr());
                return Err(format!(
                    "{name}: {}",
                    CStr::from_ptr(log.as_ptr()).to_string_lossy()
                ));
            }
            glUseProgram(program);
            for (unit, sampler) in samplers.iter().enumerate() {
                glUniform1i(glGetUniformLocation(program, sampler.as_ptr()), unit as i32);
            }
            Ok(Self(program))
        }
    }

    /// Makes the program the one drawn with.
    fn select(&self) {
        // SAFETY: a program this context linked; the context is current.
        unsafe { glUseProgram(self.0) }
    }

    /// Sets a uniform of the selected program. A name the compiler removed is ignored.
    fn set(&self, name: &CStr, value: &[f32]) {
        // SAFETY: `name` is NUL-terminated; location -1 (no such uniform) is ignored by GL.
        unsafe {
            let location = glGetUniformLocation(self.0, name.as_ptr());
            match *value {
                [x] => glUniform1f(location, x),
                [x, y] => glUniform2f(location, x, y),
                [x, y, z, w] => glUniform4f(location, x, y, z, w),
                _ => {}
            }
        }
    }
}

fn compile(kind: u32, source: &str) -> Result<u32, String> {
    let source = CString::new(source).map_err(|_| "NUL in the source".to_string())?;
    // SAFETY: the context is current; one NUL-terminated string, so no lengths are needed.
    unsafe {
        let shader = glCreateShader(kind);
        glShaderSource(shader, 1, &source.as_ptr(), ptr::null());
        glCompileShader(shader);
        let mut compiled = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &mut compiled);
        if compiled == 0 {
            let mut log = [0 as c_char; 1024];
            glGetShaderInfoLog(shader, log.len() as i32, ptr::null_mut(), log.as_mut_ptr());
            glDeleteShader(shader);
            return Err(CStr::from_ptr(log.as_ptr()).to_string_lossy().into_owned());
        }
        Ok(shader)
    }
}

/// Binds `texture` to texture unit `unit`.
fn bind(unit: u32, target: u32, texture: u32) {
    // SAFETY: the context is current; a texture of this context, or one made for `target`.
    unsafe {
        glActiveTexture(GL_TEXTURE0 + unit);
        glBindTexture(target, texture);
    }
}

/// A decoded frame as a texture. The decoder's buffer stays out of circulation for as long as
/// this lives, so few are kept (see `framegen::MAX_IMAGES`).
pub(super) struct Held {
    texture: u32,
    egl_image: Handle,
    display: Handle,
    /// Where the picture lies in the buffer, as the shaders' `crop` and `bounds`.
    crop: [f32; 4],
    bounds: [f32; 4],
    /// The picture's size, and the buffer's: frames with the same ones can be compared.
    layout: [u32; 4],
    /// The presentation time the frame was queued with: `Shared::us` at `submit`.
    pub pts_us: u64,
    /// Tells this frame from every other, for the luma levels made from it.
    pub serial: u64,
    /// Declared last: the texture and the EGL image go first (in `drop`), the buffer after.
    _image: Option<Image>,
    retirement: std::rc::Rc<Retirement>,
    profiler: std::rc::Rc<Profiler>,
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: on the thread whose context made the texture (a `Held` is not `Send`).
        // Whatever was drawn from the buffer is finished before it goes back to the decoder;
        // the image is destroyed before the `AImage` it was made from.
        let start = self.profiler.stamp();
        if self.retirement.enabled.get() || self.retirement.fault.get() {
            if let Some(image) = self._image.take() {
                self.retirement
                    .retire(self.texture, self.egl_image, self.display, image);
            }
            self.profiler.cpu(2, start);
            return;
        }
        unsafe {
            glFinish();
            glDeleteTextures(1, &self.texture);
            eglDestroyImageKHR(self.display, self.egl_image);
        }
        self.profiler.cpu(2, start);
    }
}

/// The context, the programs and the textures of one stream.
pub(super) struct Gl {
    /// The picture's size.
    size: (u32, u32),
    sizes: motion::Sizes,
    blit: Program,
    sample: Program,
    luma: Program,
    half: Program,
    /// Block matching for each level, finest first.
    matches: [Program; LEVELS],
    median: Program,
    warp: Program,
    /// The detector's samples, four to a pixel.
    sampled: Target,
    /// Luma levels for two frames, and the serial of the frame each set was made from.
    levels: [[Target; LEVELS]; 2],
    level_of: [u64; 2],
    luma_hits: u64,
    luma_builds: u64,
    /// Vectors of each level, finest first, and the finest ones smoothed.
    flow: [Target; LEVELS],
    smooth: Target,
    quality: Option<Quality>,
    profiler: std::rc::Rc<Profiler>,
    load: crate::frame_quality::Load,
    auto_load: bool,
    retirement: std::rc::Rc<Retirement>,
    completion: Handle,
    completion_started: Option<std::time::Instant>,
    readback: Vec<u8>,
    reduction: Option<Reduction>,
    serial: u64,
    /// A pass failed: no more generated frames from this context.
    broken: bool,
    /// Failures written to logcat so far, frames in a row the driver would not take, and
    /// frames in a row the window would not take.
    complaints: u32,
    refusals: u32,
    swap_failures: u32,
    presentation_time: bool,
    frame_times: Option<FrameTimes>,
    frame_ids: VecDeque<(u64, f64, bool, u64)>,
    display_trace: VecDeque<String>,
    compositor_real: u64,
    compositor_generated: u64,
    compositor_invalid: u64,
    compositor_expired: u64,
    timestamp_supported: bool,
    last_display: f64,
    display_gaps: Vec<f64>,
    display_errors: Vec<f64>,
    refresh_hz: f64,
    refresh_age: u32,
    /// Last: the context goes after everything made in it.
    egl: Egl,
}

impl Gl {
    /// A context on `window`, drawing pictures of `size`, with every program built: a device
    /// that cannot run one of them fails here, before the decoder is pointed away from the
    /// window.
    pub(super) fn new(window: NativeWindow, size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: plain EGL calls with valid arguments; the default display.
        let display = unsafe { eglGetDisplay(ptr::null_mut()) };
        // SAFETY: as above; the version is not wanted.
        if display.is_null()
            || unsafe { eglInitialize(display, ptr::null_mut(), ptr::null_mut()) } == 0
        {
            return Err("no EGL display".into());
        }
        // SAFETY: a static string owned by EGL, or null.
        let extensions = unsafe {
            let names = eglQueryString(display, EGL_EXTENSIONS);
            if names.is_null() {
                String::new()
            } else {
                CStr::from_ptr(names).to_string_lossy().into_owned()
            }
        };
        let has = |name: &str| extensions.split_ascii_whitespace().any(|e| e == name);
        for needed in [
            "EGL_KHR_image_base",
            "EGL_ANDROID_image_native_buffer",
            "EGL_ANDROID_get_native_client_buffer",
        ] {
            if !has(needed) {
                return Err(format!("no {needed}"));
            }
        }
        let wanted = [
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_NONE,
        ];
        let (mut configs, mut count, mut visual) = ([ptr::null_mut(); 32], 0, 0);
        // SAFETY: a NONE-terminated list, and room for as many configs as are asked for.
        let chosen = unsafe {
            eglChooseConfig(
                display,
                wanted.as_ptr(),
                configs.as_mut_ptr(),
                configs.len() as EGLint,
                &mut count,
            )
        };
        if chosen == 0 || count < 1 {
            return Err("no EGL config for OpenGL ES 3 on a window".into());
        }
        // The deepest come first (10 bits a colour where there are any); the passes are 8-bit.
        let offered = &configs[..(count as usize).min(configs.len())];
        let config = offered
            .iter()
            .copied()
            .find(|config| {
                let mut red = 0;
                // SAFETY: a config from the list just filled.
                unsafe { eglGetConfigAttrib(display, *config, EGL_RED_SIZE, &mut red) };
                red == 8
            })
            .unwrap_or(offered[0]);
        // SAFETY: the config just chosen.
        unsafe { eglGetConfigAttrib(display, config, EGL_NATIVE_VISUAL_ID, &mut visual) };
        // Buffers the size of the picture, which the compositor scales to the view as it does
        // the decoder's own; the format is the one the config draws.
        window
            .set_buffers_geometry(size.0 as i32, size.1 as i32, Some(visual.into()))
            .map_err(|e| format!("ANativeWindow_setBuffersGeometry: {e}"))?;
        // API 30 hint only: compositor may choose 60 or a compatible 120 Hz mode.
        unsafe {
            ANativeWindow_setFrameRate(window.ptr().as_ptr().cast(), 60.0, 1);
        }
        let retirement = std::rc::Rc::new(Retirement::new());
        let mut egl = Egl {
            display,
            surface: ptr::null_mut(),
            context: ptr::null_mut(),
            window,
            retirement_after_context: retirement.clone(),
        };
        let version = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
        // SAFETY: a live window, whose reference `egl` holds for longer than the surface; a
        // NONE-terminated list. Failing calls leave null handles, which `Egl::drop` skips.
        unsafe {
            egl.surface = eglCreateWindowSurface(
                display,
                config,
                egl.window.ptr().as_ptr().cast(),
                ptr::null(),
            );
            if egl.surface.is_null() {
                return Err(format!("eglCreateWindowSurface: {:#x}", eglGetError()));
            }
            egl.context = eglCreateContext(display, config, ptr::null_mut(), version.as_ptr());
            if egl.context.is_null() {
                return Err(format!("eglCreateContext: {:#x}", eglGetError()));
            }
            if eglMakeCurrent(display, egl.surface, egl.surface, egl.context) == 0 {
                return Err(format!("eglMakeCurrent: {:#x}", eglGetError()));
            }
            // A swap hands the frame over and returns: when each frame is shown is this
            // module's caller's business (it wakes shortly before each slot), and a swap that
            // waited for the display would add a frame or two of standing delay. The price: a
            // frame handed over before the compositor took the one before replaces it.
            eglSwapInterval(display, 0);
            glDisable(GL_BLEND);
            glDisable(GL_DEPTH_TEST);
            glDisable(GL_DITHER);
            glPixelStorei(GL_PACK_ALIGNMENT, 1);
            // Drawing without one is an error in a core context; no attributes are used.
            let mut vertices = 0;
            glGenVertexArrays(1, &mut vertices);
            glBindVertexArray(vertices);
        }
        let frame_times = has("EGL_ANDROID_get_frame_timestamps")
            .then(|| frame_times(&egl))
            .flatten();

        let sizes = motion::sizes(size.0, size.1);
        let (across, down) = dedup::sampled_size((size.0 as usize, size.1 as usize));
        let sampled = Target::new(
            (across.div_ceil(4) as u32, down as u32),
            GL_RGBA8,
            GL_NEAREST,
        )?;
        let level = |n: usize| Target::new(sizes.luma[n], GL_R8, GL_LINEAR);
        let levels = [
            [level(0)?, level(1)?, level(2)?],
            [level(0)?, level(1)?, level(2)?],
        ];
        let vectors = |n: usize| Target::new(sizes.flow[n], GL_RGBA8, GL_NEAREST);
        let flow = [vectors(0)?, vectors(1)?, vectors(2)?];
        // Read between blocks by the full-size pass.
        let smooth = Target::new(sizes.flow[0], GL_RGBA8, GL_LINEAR)?;
        let pair = [c"earlier", c"later", c"coarse"];
        let coarse = format!("#define RADIUS {}\n", motion::COARSE_RADIUS);
        let config = frame_quality::current();
        let quality = if config.profile == 0 || config.features == 0 {
            None
        } else {
            match Quality::new(config, sizes) {
                Ok(quality) => {
                    log(&format!(
                        "framegen profile={} features={} analysis={:?} debug={}",
                        config.profile, config.features, quality.masks[0].size, config.debug
                    ));
                    Some(quality)
                }
                Err(why) => {
                    log(&format!(
                        "framegen quality unavailable, using Original: {why}"
                    ));
                    // Clear errors from the rejected optional allocation before checking
                    // the original pipeline. Original itself still has to work.
                    unsafe {
                        for _ in 0..16 {
                            if glGetError() == 0 {
                                break;
                            }
                        }
                    }
                    None
                }
            }
        };
        if quality.is_some() {
            // Enhanced reconstruction performs its own guided interpolation.
            // Failed optional setup must retain Original's linear sampling.
            unsafe {
                glBindTexture(GL_TEXTURE_2D, smooth.texture);
                parameters(GL_TEXTURE_2D, GL_NEAREST);
            }
        }
        let this = Self {
            size,
            sizes,
            blit: Program::new("blit.frag", "", BLIT, &[c"frame"])?,
            sample: Program::new("sample.frag", "", SAMPLE, &[c"frame"])?,
            luma: Program::new("luma.frag", "", LUMA, &[c"frame"])?,
            half: Program::new("half.frag", "", HALF, &[c"finer"])?,
            matches: [
                Program::new(
                    "match.frag (finest)",
                    "#define CROSS\n#define REFINE\n",
                    MATCH,
                    &pair,
                )?,
                Program::new(
                    "match.frag (middle)",
                    "#define RADIUS 1\n#define REFINE\n",
                    MATCH,
                    &pair,
                )?,
                Program::new("match.frag (coarsest)", &coarse, MATCH, &pair)?,
            ],
            median: Program::new("median.frag", "", MEDIAN, &[c"flow"])?,
            warp: Program::new(
                "warp.frag",
                "",
                WARP,
                &[
                    c"earlier",
                    c"later",
                    c"flow",
                    c"luma_earlier",
                    c"luma_later",
                ],
            )?,
            sampled,
            levels,
            level_of: [0; 2],
            luma_hits: 0,
            luma_builds: 0,
            flow,
            smooth,
            quality,
            retirement: retirement.clone(),
            completion: ptr::null_mut(),
            completion_started: None,
            profiler: std::rc::Rc::new(Profiler::new()),
            load: crate::frame_quality::Load::default(),
            auto_load: crate::frame_quality::auto_load()
                && config.profile == 4
                && config.features != 0,
            reduction: if crate::frame_quality::reduction() {
                match Reduction::new((across.div_ceil(4) as u32, down as u32)) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        log(&format!(
                            "Detector reduction unavailable, using synchronous samples: {e}"
                        ));
                        None
                    }
                }
            } else {
                None
            },
            readback: Vec::new(),
            serial: 0,
            broken: false,
            complaints: 0,
            refusals: 0,
            swap_failures: 0,
            presentation_time: has("EGL_ANDROID_presentation_time"),
            frame_times,
            frame_ids: VecDeque::with_capacity(64),
            display_trace: VecDeque::with_capacity(32),
            compositor_real: 0,
            compositor_generated: 0,
            compositor_invalid: 0,
            compositor_expired: 0,
            timestamp_supported: frame_times.is_some(),
            last_display: 0.0,
            display_gaps: Vec::new(),
            display_errors: Vec::new(),
            refresh_hz: REFRESH_HZ,
            refresh_age: 0,
            egl,
        };
        // SAFETY: the context is current.
        match unsafe { glGetError() } {
            0 => {
                crate::frame_quality::pin(
                    "runtime_profile",
                    format!(
                        "requested_profile={} effective_profile={} source_size={}x{}",
                        config.profile,
                        this.quality.as_ref().map_or(0, |q| q.config.profile),
                        size.0,
                        size.1
                    ),
                );
                Ok(this)
            }
            error => Err(format!("OpenGL error {error:#x} while setting up")),
        }
    }

    /// Writes a failure to logcat, the first few times.
    fn complain(&mut self, what: &str, code: i64) {
        if self.complaints < COMPLAINTS {
            self.complaints += 1;
            log(&format!("framegen: {what} ({code:#x})"));
        }
    }

    /// The driver has refused so many frames in a row as textures, or the window so many
    /// swaps, that this way of showing the stream does not work on this device.
    pub(super) fn refused(&self) -> bool {
        self.retirement.fault.get() || self.refusals >= REFUSALS || self.swap_failures >= REFUSALS
    }

    /// Takes a frame from the decoder as a texture. `None` when the driver refuses the buffer.
    pub(super) fn hold(&mut self, image: Image) -> Option<Held> {
        if self.retirement.fault.get() {
            return None;
        }
        let Ok(buffer) = image.hardware_buffer() else {
            self.refusals += 1;
            self.complain("a decoded frame has no hardware buffer", 0);
            return None;
        };
        let described = buffer.describe();
        let (wide, high) = (described.width.max(1), described.height.max(1));
        // The picture within the buffer; right and bottom are one past the last pixel. Without
        // a usable rectangle it starts at the buffer's top left. Never more than the stream's
        // size: some decoders give the whole buffer, padding rows included.
        let (left, top, right, bottom) = image
            .crop_rect()
            .ok()
            .map(|r| {
                (
                    r.left.max(0) as u32,
                    r.top.max(0) as u32,
                    r.right.max(0) as u32,
                    r.bottom.max(0) as u32,
                )
            })
            .filter(|&(l, t, r, b)| l < r && t < b && r <= wide && b <= high)
            .unwrap_or((0, 0, wide, high));
        let (right, bottom) = (right.min(left + self.size.0), bottom.min(top + self.size.1));
        let (w, h) = (wide as f32, high as f32);
        // The last pixels' centres, or half a pixel further in where padding follows: chroma
        // has half the rows and columns, and would be blended with the padding's.
        let inset = |edge: u32, end: u32| if edge < end { 1.0 } else { 0.5 };
        let pts_us = image.timestamp().map_or(0, |ns| ns.max(0) as u64 / 1000);
        let attributes = [EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE];
        let mut texture = 0;
        // SAFETY: `buffer` belongs to `image`, which the `Held` keeps for longer than the EGL
        // image made from it; the context is current and the list is NONE-terminated.
        let egl_image = unsafe {
            let client = eglGetNativeClientBufferANDROID(buffer.as_ptr().cast());
            let egl_image = eglCreateImageKHR(
                self.egl.display,
                ptr::null_mut(),
                EGL_NATIVE_BUFFER_ANDROID,
                client,
                attributes.as_ptr(),
            );
            if egl_image.is_null() {
                let error = eglGetError();
                self.refusals += 1;
                self.complain(
                    "the driver would not take a decoded frame as an image",
                    error.into(),
                );
                return None;
            }
            glGenTextures(1, &mut texture);
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_EXTERNAL_OES, texture);
            // Errors from before are not this call's (there are a handful of flags at most).
            for _ in 0..16 {
                if glGetError() == 0 {
                    break;
                }
            }
            glEGLImageTargetTexture2DOES(GL_TEXTURE_EXTERNAL_OES, egl_image);
            let error = glGetError();
            if error != 0 {
                // Not a texture: drawn, it would be black.
                glDeleteTextures(1, &texture);
                eglDestroyImageKHR(self.egl.display, egl_image);
                self.refusals += 1;
                self.complain(
                    "the driver would not take a decoded frame as a texture",
                    error.into(),
                );
                return None;
            }
            parameters(GL_TEXTURE_EXTERNAL_OES, GL_LINEAR);
            egl_image
        };
        self.serial += 1;
        self.refusals = 0;
        Some(Held {
            texture,
            egl_image,
            display: self.egl.display,
            crop: [
                left as f32 / w,
                top as f32 / h,
                (right - left) as f32 / w,
                (bottom - top) as f32 / h,
            ],
            bounds: [
                (left as f32 + 0.5) / w,
                (top as f32 + 0.5) / h,
                (right as f32 - inset(right, wide)) / w,
                (bottom as f32 - inset(bottom, high)) / h,
            ],
            layout: [right - left, bottom - top, wide, high],
            pts_us,
            serial: self.serial,
            _image: Some(image),
            retirement: std::rc::Rc::clone(&self.retirement),
            profiler: std::rc::Rc::clone(&self.profiler),
        })
    }

    /// A picture can be made in front of `frame`: it has the size the textures were made for,
    /// and no pass has failed.
    pub(super) fn able(&self, frame: &Held) -> bool {
        !self.broken && (frame.layout[0], frame.layout[1]) == self.size
    }

    /// Draws the selected program into `target`, or into the window.
    fn draw(&self, target: Option<&Target>) {
        let (framebuffer, size) = target.map_or((0, self.size), |t| (t.framebuffer, t.size));
        // SAFETY: the context is current; a framebuffer of this context or the window's. The
        // vertex shader makes the triangle from the vertex number alone.
        unsafe {
            glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
            glViewport(0, 0, size.0 as i32, size.1 as i32);
            glDrawArrays(GL_TRIANGLES, 0, 3);
        }
    }

    /// Selects `program` to read `frame` in texture unit 0.
    fn reading(&self, program: &Program, frame: &Held, to_window: bool) {
        program.select();
        program.set(c"flip", &[if to_window { 1.0 } else { 0.0 }]);
        program.set(c"crop", &frame.crop);
        program.set(c"bounds", &frame.bounds);
        bind(0, GL_TEXTURE_EXTERNAL_OES, frame.texture);
    }

    /// Draws `frame` into the window's back buffer.
    pub(super) fn blit(&mut self, frame: &Held) {
        self.reading(&self.blit, frame, true);
        self.draw(None);
    }

    /// What `frame` is next to the last new picture `detector` saw.
    pub(super) fn look(&mut self, detector: &mut Detector, frame: &Held) -> Seen {
        if (frame.layout[0], frame.layout[1]) != self.size {
            detector.reset();
            return Seen::default();
        }
        let size = (self.size.0 as usize, self.size.1 as usize);
        let (across, down) = dedup::sampled_size(size);
        let packed = self.sampled.size.0 as usize * 4;
        self.reading(&self.sample, frame, false);
        self.sample
            .set(c"size", &[self.size.0 as f32, self.size.1 as f32]);
        self.draw(Some(&self.sampled));
        if let Some(mut reduction) = self.reduction.take() {
            let start = self.profiler.stamp();
            let result = reduction.judge(self, detector, size, across, down);
            self.profiler.cpu(1, start);
            if let Ok(seen) = result {
                self.reduction = Some(reduction);
                if seen.cut || seen.still {
                    self.reset_quality();
                }
                return seen;
            }
            detector.reset();
            crate::frame_quality::note(
                "Detector reduction failed: original same-frame readback restored".into(),
            );
            // Restore the sampled framebuffer: a failed reduction may have bound another target.
            unsafe {
                glBindFramebuffer(GL_FRAMEBUFFER, self.sampled.framebuffer);
            }
        }
        self.readback.resize(packed * down, 0);
        // SAFETY: the target just drawn is the framebuffer bound; the buffer holds its
        // width x height RGBA pixels, rows packed without padding (`GL_PACK_ALIGNMENT` 1).
        let start = self.profiler.stamp();
        let read = unsafe {
            glReadPixels(
                0,
                0,
                self.sampled.size.0 as i32,
                down as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                self.readback.as_mut_ptr().cast(),
            );
            glGetError()
        };
        self.profiler.cpu(1, start);
        if read != 0 {
            self.complain("reading back the detector's samples failed", read.into());
            detector.reset();
            return Seen::default();
        }
        let rows = &self.readback;
        let seen = detector.look_sampled(size, |samples| {
            for row in rows.chunks_exact(packed) {
                samples.extend_from_slice(&row[..across]);
            }
        });
        if seen.cut || seen.still {
            self.reset_quality();
        }
        seen
    }

    pub(super) fn async_pipeline(&self) -> bool {
        self.retirement.enabled.get() && !crate::frame_quality::hybrid()
    }
    pub(super) fn completion_cost_us(&mut self) -> Option<u64> {
        let cost = self
            .completion_started
            .take()
            .map(|t| t.elapsed().as_micros() as u64);
        if let Some(cost) = cost
            && self.auto_load
        {
            self.load.update(cost as f64 / 1000.0);
        }
        cost
    }
    pub(super) fn generated_ready(&mut self) -> bool {
        self.retirement.collect(false);
        if self.retirement.fault.get() {
            return false;
        }
        if self.completion.is_null() {
            return true;
        }
        let status = unsafe { glClientWaitSync(self.completion, 0, 0) };
        if status == 0x911D {
            unsafe { glFinish() };
            self.retirement.enabled.set(false);
            if unsafe { glGetError() } == 0x0507 {
                self.retirement.fault.set(true);
                return false;
            }
            return true;
        }
        status == 0x911A || status == 0x911C
    }
    pub(super) fn reset_quality(&mut self) {
        if let Some(q) = &mut self.quality {
            q.valid = false;
        }
    }

    /// The set of luma levels made from `frame`, making them when there is none. `spare` is a
    /// set that must stay as it is.
    fn levels_of(&mut self, frame: &Held, spare: Option<usize>) -> usize {
        if let Some(set) = self
            .level_of
            .iter()
            .position(|serial| *serial == frame.serial)
        {
            crate::benchmark::event(0, frame.pts_us, "luma_cache_hit", 1);
            self.luma_hits += 1;
            return set;
        }
        crate::benchmark::event(0, frame.pts_us, "luma_cache_build", 1);
        self.luma_builds += 1;
        if self.luma_builds.is_multiple_of(30) {
            crate::frame_quality::pin(
                "luma_cache",
                format!(
                    "luma_pyramid builds={} cache_hits={} by_image_serial; detector point samples and matcher area averages intentionally distinct",
                    self.luma_builds, self.luma_hits
                ),
            );
        }
        let set = if spare == Some(0) { 1 } else { 0 };
        self.level_of[set] = frame.serial;
        self.reading(&self.luma, frame, false);
        self.luma.set(
            c"pixel",
            &[1.0 / self.size.0 as f32, 1.0 / self.size.1 as f32],
        );
        self.draw(Some(&self.levels[set][0]));
        self.half.select();
        self.half.set(c"flip", &[0.0]);
        for level in 1..LEVELS {
            bind(0, GL_TEXTURE_2D, self.levels[set][level - 1].texture);
            self.draw(Some(&self.levels[set][level]));
        }
        set
    }

    /// Draws the picture halfway between `earlier` and `later` into the window's back buffer
    /// and waits for the GPU to finish it, so the caller's clock measures the work. False when
    /// that cannot be done; the back buffer is then to be drawn over.
    pub(super) fn interpolate(&mut self, earlier: &Held, later: &Held) -> bool {
        if !self.able(later) || earlier.layout != later.layout {
            return false;
        }
        let generation_started = std::time::Instant::now();
        let adaptive_start = self.auto_load.then(std::time::Instant::now);
        let wall = self.profiler.stamp();
        self.profiler.begin(0);
        let kept = self
            .level_of
            .iter()
            .position(|serial| *serial == later.serial);
        let before = self.levels_of(earlier, kept);
        let after = self.levels_of(later, Some(before));
        self.profiler.end();
        self.profiler.begin(1);
        // Coarsest first; each level starts from the vectors of the one above.
        for level in (0..LEVELS).rev() {
            let program = &self.matches[level];
            let (w, h) = self.sizes.luma[level];
            program.select();
            program.set(c"flip", &[0.0]);
            program.set(c"px", &[1.0 / w as f32, 1.0 / h as f32]);
            bind(0, GL_TEXTURE_2D, self.levels[before][level].texture);
            bind(1, GL_TEXTURE_2D, self.levels[after][level].texture);
            if level + 1 < LEVELS {
                bind(2, GL_TEXTURE_2D, self.flow[level + 1].texture);
            }
            self.draw(Some(&self.flow[level]));
        }
        self.profiler.end();
        if self.quality.is_some() {
            self.enhanced(earlier, later, before, after);
        } else {
            self.profiler.begin(2);
            self.median.select();
            self.median.set(c"flip", &[0.0]);
            bind(0, GL_TEXTURE_2D, self.flow[0].texture);
            self.draw(Some(&self.smooth));

            self.profiler.end();
            self.profiler.begin(4);
            self.reading(&self.warp, later, true);
            let (w, h) = self.sizes.luma[0];
            self.warp.set(c"cell", &[1.0 / w as f32, 1.0 / h as f32]);
            bind(0, GL_TEXTURE_EXTERNAL_OES, earlier.texture);
            bind(1, GL_TEXTURE_EXTERNAL_OES, later.texture);
            bind(2, GL_TEXTURE_2D, self.smooth.texture);
            bind(3, GL_TEXTURE_2D, self.levels[before][0].texture);
            bind(4, GL_TEXTURE_2D, self.levels[after][0].texture);
            self.draw(None);
        }
        self.profiler.end();
        let finish = self.profiler.stamp();
        // SAFETY: the context is current.
        let error = unsafe {
            if self.retirement.enabled.get() && !crate::frame_quality::hybrid() {
                if !self.completion.is_null() {
                    glDeleteSync(self.completion);
                }
                self.completion = glFenceSync(0x9117, 0);
                self.completion_started = Some(generation_started);
                glFlush();
                if self.completion.is_null() {
                    glFinish();
                    self.retirement.enabled.set(false);
                }
            } else {
                glFinish();
            }
            glGetError()
        };
        if error == 0x0507 {
            self.retirement.fault.set(true);
        }
        if error != 0 {
            if self.quality.take().is_some() {
                crate::benchmark::event(0, 0, "quality_fallback", 1);
                // Discard this generated frame, then try the unchanged reference
                // on the next pair. A second failure disables generation as before.
                unsafe {
                    glBindTexture(GL_TEXTURE_2D, self.smooth.texture);
                    parameters(GL_TEXTURE_2D, GL_LINEAR);
                }
                self.complain("quality pass failed, returning to Original", error.into());
            } else {
                crate::benchmark::event(0, 0, "generation_failed", 1);
                self.broken = true;
                self.complain("making a frame failed, no more are made", error.into());
            }
        }
        if !self.async_pipeline()
            && let Some(start) = adaptive_start
        {
            self.load.update(start.elapsed().as_secs_f64() * 1000.0);
        }
        self.profiler.cpu(0, finish);
        self.profiler.cpu(4, wall);
        self.profiler.frame();
        error == 0
    }

    fn enhanced(&mut self, earlier: &Held, later: &Held, before: usize, after: usize) {
        let q = self.quality.as_ref().expect("enhanced profile");
        let (w, h) = self.sizes.luma[0];
        let cell = [1.0 / w as f32, 1.0 / h as f32];
        // A repeat may refine the last source (different serial, same moment).
        // Never carry reliability across a gap, reverse time, cut or restart.
        let history = q.valid
            && earlier.pts_us >= q.previous_pts
            && earlier.pts_us.saturating_sub(q.previous_pts) < 45_000
            && later.pts_us > earlier.pts_us
            && later.pts_us - earlier.pts_us < 45_000;
        let tuning = [
            q.config.consistency,
            q.config.residual,
            if history { 1.0 } else { 0.0 },
            0.0,
        ];
        let started = std::time::Instant::now();
        self.profiler.begin(2);
        q.filter.select();
        q.filter.set(c"flip", &[0.0]);
        q.filter.set(c"cell", &cell);
        q.filter.set(c"options", &q.options());
        q.filter.set(
            c"refine_enabled",
            &[
                if (q.config.profile == 5
                    || (q.config.profile == 4 && crate::frame_quality::fuse()))
                    && !(self.auto_load && self.load.reduced())
                {
                    1.0
                } else {
                    0.0
                },
            ],
        );
        q.filter.set(c"crop", &later.crop);
        q.filter.set(c"bounds", &later.bounds);
        bind(0, GL_TEXTURE_2D, self.flow[0].texture);
        bind(1, GL_TEXTURE_2D, self.levels[before][0].texture);
        bind(2, GL_TEXTURE_2D, self.levels[after][0].texture);
        bind(3, GL_TEXTURE_EXTERNAL_OES, earlier.texture);
        bind(4, GL_TEXTURE_EXTERNAL_OES, later.texture);
        self.draw(Some(&self.smooth));
        self.profiler.end();
        let vectors = if let Some(refine) = q.refine.as_ref().filter(|_| {
            !(self.auto_load && self.load.reduced()
                || q.config.profile == 4 && crate::frame_quality::fuse())
        }) {
            self.profiler.begin(5);
            refine.select();
            refine.set(c"flip", &[0.0]);
            refine.set(c"cell", &cell);
            refine.set(c"crop", &later.crop);
            refine.set(c"bounds", &later.bounds);
            refine.set(c"refine_enabled", &[1.0]);
            bind(0, GL_TEXTURE_2D, self.smooth.texture);
            self.draw(Some(&self.flow[0]));
            self.profiler.end();
            self.flow[0].texture
        } else {
            self.smooth.texture
        };
        if q.config.features & 3 != 0 || q.config.debug != 0 {
            self.profiler.begin(3);
            q.analyze.select();
            q.analyze.set(c"flip", &[0.0]);
            q.analyze.set(c"cell", &cell);
            q.analyze.set(c"options", &q.options());
            q.analyze.set(c"tuning", &tuning);
            bind(0, GL_TEXTURE_2D, vectors);
            bind(1, GL_TEXTURE_2D, self.levels[before][0].texture);
            bind(2, GL_TEXTURE_2D, self.levels[after][0].texture);
            bind(3, GL_TEXTURE_2D, q.masks[1 - q.next].texture);
            self.draw(Some(&q.masks[q.next]));
            self.profiler.end();
            if q.config.debug != 0 && q.debug_age.is_multiple_of(120) {
                // Explicit debug mode only: read source-space masks at low frequency.
                // Includes queue wait; not an isolated GPU timer for this pass.
                let size = q.masks[q.next].size;
                let mut bytes = vec![0u8; size.0 as usize * size.1 as usize * 4];
                unsafe {
                    glReadPixels(
                        0,
                        0,
                        size.0 as i32,
                        size.1 as i32,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        bytes.as_mut_ptr().cast(),
                    );
                }
                let mut uncertain = 0usize;
                let mut occlusion = 0u64;
                let mut fallback = 0usize;
                for px in bytes.as_chunks::<4>().0 {
                    uncertain += usize::from(px[0].min(px[1]) < 128);
                    occlusion += u64::from(px[2]);
                    fallback += usize::from(px[0].max(px[1]) < 166);
                }
                let count = (bytes.len() / 4).max(1) as f64;
                log(&format!(
                    "framegen debug uncertain={:.3} occlusion_disocclusion={:.3} fallback_candidates={:.3} analysis_queue_readback_ms={:.3}",
                    uncertain as f64 / count,
                    occlusion as f64 / (count * 255.0),
                    fallback as f64 / count,
                    started.elapsed().as_secs_f64() * 1000.0
                ));
            }
        }
        self.profiler.begin(4);
        self.reading(&q.reconstruct, later, true);
        q.reconstruct.set(c"cell", &cell);
        q.reconstruct.set(
            c"pixel",
            &[1.0 / self.size.0 as f32, 1.0 / self.size.1 as f32],
        );
        q.reconstruct.set(c"options", &q.options());
        q.reconstruct.set(c"tuning", &tuning);
        q.reconstruct.set(c"debug_view", &[q.config.debug as f32]);
        bind(0, GL_TEXTURE_EXTERNAL_OES, earlier.texture);
        bind(1, GL_TEXTURE_EXTERNAL_OES, later.texture);
        bind(2, GL_TEXTURE_2D, vectors);
        bind(3, GL_TEXTURE_2D, self.levels[before][0].texture);
        bind(4, GL_TEXTURE_2D, self.levels[after][0].texture);
        bind(5, GL_TEXTURE_2D, q.masks[q.next].texture);
        self.draw(None);
        self.profiler.end();
        if q.config.debug != 0 && q.debug_age.is_multiple_of(120) {
            // Sample the actual reconstruction decision, including RGB conflicts,
            // on the detector's reusable target. Never executed in normal play.
            q.reconstruct.set(c"flip", &[0.0]);
            q.reconstruct.set(c"debug_view", &[5.0]);
            self.draw(Some(&self.sampled));
            let size = self.sampled.size;
            let mut bytes = vec![0u8; size.0 as usize * size.1 as usize * 4];
            // SAFETY: bound RGBA8 target, tightly packed destination of its size.
            unsafe {
                glReadPixels(
                    0,
                    0,
                    size.0 as i32,
                    size.1 as i32,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    bytes.as_mut_ptr().cast(),
                );
            }
            let mut affected = 0usize;
            let mut strength = 0u64;
            for px in bytes.as_chunks::<4>().0 {
                affected += usize::from(px[0] > 127);
                strength += u64::from(px[0]);
            }
            let count = (bytes.len() / 4).max(1) as f64;
            log(&format!(
                "framegen debug adaptive_fallback_area={:.3} adaptive_fallback_mean_weight={:.3}",
                affected as f64 / count,
                strength as f64 / (count * 255.0)
            ));
        }
        let q = self.quality.as_mut().expect("enhanced profile");
        q.next = 1 - q.next;
        q.previous_pts = later.pts_us;
        q.valid = true;
        q.debug_age = q.debug_age.wrapping_add(1);
    }

    /// Hands the back buffer to the compositor, to be shown at `at` (seconds on
    /// `CLOCK_MONOTONIC`) where the device takes a time. False when the window refused it.
    pub(super) fn swap(&mut self, at: f64, generated: bool, source_id: u64) -> bool {
        self.poll_compositor();
        let start = self.profiler.stamp();
        let (display, surface) = (self.egl.display, self.egl.surface);
        // SAFETY: this context's display and surface, current on this thread; the function
        // pointers were looked up for this display's extension.
        let error = unsafe {
            if let Some(times) = self.frame_times {
                let mut id = 0;
                if (times.next_frame_id)(display, surface, &mut id) != 0 {
                    if self.frame_ids.len() == 64 {
                        self.frame_ids.pop_front();
                        self.compositor_expired += 1;
                    }
                    self.frame_ids.push_back((id, at, generated, source_id));
                }
            }
            if self.presentation_time {
                // The time stays set on the window, so every frame gives its own.
                eglPresentationTimeANDROID(display, surface, (at * 1e9) as i64);
            }
            if eglSwapBuffers(display, surface) != 0 {
                0
            } else {
                eglGetError()
            }
        };
        self.profiler.cpu(3, start);
        if error != 0 {
            if self.frame_ids.back().is_some_and(|p| p.1 == at) {
                self.frame_ids.pop_back();
            }
            self.swap_failures += 1;
            self.complain("the window would not take a frame", error.into());
        } else {
            self.swap_failures = 0;
        }
        error == 0
    }

    /// The last time a frame of this window reached the screen, in seconds on
    /// `CLOCK_MONOTONIC`; 0 when the device does not say or nothing recent is known. It gives
    /// `Pacer::place` the phase of the display's refresh.
    pub(super) fn last_shown(&mut self, now: f64) -> f64 {
        self.poll_compositor();
        if self.last_display > 0.0 && now - self.last_display < 1.0 {
            self.last_display
        } else {
            0.0
        }
    }
    pub(super) fn finish_benchmark_timestamps(&mut self) {
        if !crate::benchmark::enabled() {
            return;
        }
        let until = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while !self.frame_ids.is_empty() && std::time::Instant::now() < until {
            self.poll_compositor();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    fn poll_compositor(&mut self) {
        if !self.timestamp_supported {
            crate::frame_quality::pin(
                "compositor",
                "Compositor presented=unavailable (display timestamp unsupported)".into(),
            );
            return;
        }
        let Some(times) = self.frame_times else {
            crate::frame_quality::pin(
                "compositor",
                "Compositor presented=unavailable (extension absent)".into(),
            );
            return;
        };
        let mut pending = VecDeque::new();
        while let Some((id, target, generated, source_id)) = self.frame_ids.pop_front() {
            let mut at = [-2i64];
            let names = [EGL_DISPLAY_PRESENT_TIME_ANDROID];
            let ok = unsafe {
                (times.frame_timestamps)(
                    self.egl.display,
                    self.egl.surface,
                    id,
                    1,
                    names.as_ptr(),
                    at.as_mut_ptr(),
                )
            };
            if ok == 0 || at[0] != -2 {
                crate::benchmark::presentation(
                    id,
                    source_id,
                    generated,
                    (target * 1e9) as i64,
                    at[0],
                    ok != 0,
                );
                if self.display_trace.len() == 32 {
                    self.display_trace.pop_front();
                }
                self.display_trace.push_back(format!("egl_id={id} source={source_id} generated={generated} requested_s={target:.6} display_ns={} query_ok={}", at[0], ok != 0));
            }
            if ok == 0 {
                self.compositor_expired += 1;
                let error = unsafe { eglGetError() };
                if error == 0x300C {
                    self.timestamp_supported = false;
                }
            } else if at[0] == -2 {
                pending.push_back((id, target, generated, source_id));
            } else if at[0] < 0 {
                self.compositor_invalid += 1;
            } else {
                let shown = at[0] as f64 / 1e9;
                if generated {
                    self.compositor_generated += 1;
                } else {
                    self.compositor_real += 1;
                }
                if self.last_display > 0.0 && shown > self.last_display {
                    if self.display_gaps.len() >= 256 {
                        self.display_gaps.remove(0);
                    }
                    self.display_gaps.push((shown - self.last_display) * 1000.0);
                }
                self.last_display = self.last_display.max(shown);
                if self.display_errors.len() >= 256 {
                    self.display_errors.remove(0);
                }
                self.display_errors.push((shown - target) * 1000.0);
            }
        }
        self.frame_ids = pending;
        crate::frame_quality::pin(
            "compositor_trace",
            self.display_trace
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let summary = |v: &[f64]| {
            if v.is_empty() {
                return "unavailable".into();
            }
            let mut a = v.to_vec();
            a.sort_by(f64::total_cmp);
            let q = |p: usize| {
                a[(a.len() * p)
                    .div_ceil(100)
                    .saturating_sub(1)
                    .min(a.len() - 1)]
            };
            format!(
                "n={} mean={:.3} median={:.3} p90={:.3} p95={:.3} max={:.3}",
                a.len(),
                a.iter().sum::<f64>() / a.len() as f64,
                q(50),
                q(90),
                q(95),
                q(100)
            )
        };
        crate::frame_quality::pin(
            "compositor",
            format!(
                "Compositor cumulative (zero is not proof of no presentation; valid timestamps required) presented_real={} presented_generated={} invalid_not_presented={} expired_or_unsupported={} pending={}\nactual_display_gap_ms {}\nactual_minus_requested_ms {}",
                self.compositor_real,
                self.compositor_generated,
                self.compositor_invalid,
                self.compositor_expired,
                self.frame_ids.len(),
                summary(&self.display_gaps),
                summary(&self.display_errors)
            ),
        );
    }
    /// The display's refresh rate, asked of the compositor now and then.
    pub(super) fn planning_stamp(&self) -> Option<std::time::Instant> {
        self.profiler.stamp()
    }
    pub(super) fn planning_done(&self, start: Option<std::time::Instant>) {
        self.profiler.cpu(5, start);
    }

    pub(super) fn refresh_hz(&mut self) -> f64 {
        if self.refresh_age == 0
            && let Some(times) = self.frame_times
        {
            let (name, mut interval) = ([EGL_COMPOSITE_INTERVAL_ANDROID], [0i64]);
            // SAFETY: one name and room for one value.
            let known = unsafe {
                (times.compositor_timing)(
                    self.egl.display,
                    self.egl.surface,
                    1,
                    name.as_ptr(),
                    interval.as_mut_ptr(),
                )
            };
            // Between 24 and 250 Hz, or it is not a refresh interval.
            if known != 0 && (4_000_000..=42_000_000).contains(&interval[0]) {
                self.refresh_hz = 1e9 / interval[0] as f64;
            }
        }
        self.refresh_age = (self.refresh_age + 1) % REFRESH_POLL;
        self.refresh_hz
    }
}

/// Looks up `EGL_ANDROID_get_frame_timestamps` and switches it on for the surface.
fn frame_times(egl: &Egl) -> Option<FrameTimes> {
    let find = |name: &CStr| {
        // SAFETY: a NUL-terminated name; null when the function is not there.
        let found = unsafe { eglGetProcAddress(name.as_ptr()) };
        (!found.is_null()).then_some(found)
    };
    let (next, stamps, timing) = (
        find(c"eglGetNextFrameIdANDROID")?,
        find(c"eglGetFrameTimestampsANDROID")?,
        find(c"eglGetCompositorTimingANDROID")?,
    );
    // SAFETY: the signatures are the extension's (Khronos registry,
    // EGL_ANDROID_get_frame_timestamps): EGLuint64KHR is u64, EGLnsecsANDROID is i64. The
    // attribute is the one the extension adds to window surfaces.
    unsafe {
        if eglSurfaceAttrib(egl.display, egl.surface, EGL_TIMESTAMPS_ANDROID, EGL_TRUE) == 0 {
            return None;
        }
        Some(FrameTimes {
            next_frame_id: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(Handle, Handle, *mut u64) -> EGLBoolean,
            >(next),
            frame_timestamps: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(
                    Handle,
                    Handle,
                    u64,
                    EGLint,
                    *const EGLint,
                    *mut i64,
                ) -> EGLBoolean,
            >(stamps),
            compositor_timing: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(Handle, Handle, EGLint, *const EGLint, *mut i64) -> EGLBoolean,
            >(timing),
        })
    }
}
