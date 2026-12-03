//! Generated frames ("Smoother motion"): one made-up frame is shown between each pair of
//! decoded ones, so a game at 30 is presented at 60. Off unless the sink's owner asks
//! ([`super::McSink::set_frame_generation`]) or `RP_MEDIA_FRAMEGEN=1` does; with it off, none of
//! this runs and the decoder renders into the window itself, as in [`super`].
//!
//! Android has no frame interpolation of its own, and the decoder gives out no motion vectors,
//! so the picture in between is made here, on the GPU ([`crate::motion`] says how). For that
//! the decoder renders into an `AImageReader` instead of the window; each of its images is a
//! GPU buffer, sampled as an external texture (the driver turns YUV into RGB), and everything
//! shown is drawn with OpenGL ES into the window. No frame is copied through memory; the
//! detector reads back a sixteenth of the luma.
//!
//! When frames are generated, and when each is shown, is decided by the same [`Pacer`] and
//! [`Detector`] as on Apple (`apple::framegen` describes the reasoning): only while the game
//! renders 30 pictures a second, with the repeat of each picture left out and its place given
//! to the picture made between two new ones; not across a cut, not in front of a picture that
//! stands still; rested when making one takes longer than the time between two pictures.
//! `RP_MEDIA_FRAMEGEN=always` generates whatever the rate, for measuring.
//!
//! Differences from Apple:
//!
//! - While nothing is generated (a game at 60) frames still go through OpenGL: one draw of the
//!   frame as it is, shown at once. The decoder cannot be pointed back at the window while the
//!   stream runs, because a window takes one producer and this context is it.
//! - One thread does everything, where Apple has one to make frames and one to show them: an
//!   OpenGL context belongs to a thread. A generated frame is drawn straight into the window's
//!   back buffer and handed over shortly before its slot; the real frame behind it is drawn
//!   and handed over shortly before its own. Both also carry their slot as the presentation
//!   time, which a compositor may or may not go by.
//! - What stands still is kept by the full-size pass itself (see [`crate::motion::keep`]),
//!   from quarter-size luma. Small still things over a moving background (thin HUD text) are
//!   not told apart, where Apple's `hud` pass does that at full size.
//!
//! HDR, 10-bit and anything larger than 1920x1080 are left to the decoder and the window, as
//! with generated frames off.
//!
//! Nothing here has run on a device (2026-11-29): it compiles, and the arithmetic is tested on
//! the CPU. The progress line in logcat (tag `rp-media`) is there for the first run.

use std::ffi::{CString, c_char, c_int};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ndk::hardware_buffer::HardwareBufferUsage;
use ndk::media::image_reader::{AcquireResult, Image, ImageFormat, ImageReader};
use ndk::media::media_codec::{DequeuedOutputBufferInfoResult, MediaCodec};
use ndk::native_window::NativeWindow;

use super::gl::{Gl, Held};
use super::{FLAG_END_OF_STREAM, OUTPUT_WAIT, Shared, monotonic_ns};
use crate::dedup::Detector;
use crate::pace::{Arrival, GENERATED_LATE, Pacer, Turn};
use crate::windows::Counters;
use crate::{ColorSpace, VideoFormat};

const ENV: &str = "RP_MEDIA_FRAMEGEN";

/// Images the reader lends out at once. This thread holds four at most (the earlier picture,
/// the one waiting for its slot, and two while the newest of those that arrived is picked);
/// the rest is room for the decoder to render into while they are held.
const MAX_IMAGES: i32 = 6;

/// How long before its slot a generated frame is handed to the compositor, in seconds: it is
/// drawn already.
const GENERATED_EARLY: f64 = 0.001;
/// And a real frame, which has to be drawn first.
const REAL_EARLY: f64 = 0.003;

/// The longest the thread sleeps without looking at the stop flag.
const POLL: Duration = Duration::from_millis(50);

/// Real frames between two lines of the progress report.
const REPORT_EVERY: u32 = 300;

#[link(name = "log")]
unsafe extern "C" {
    /// `<android/log.h>`.
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// A line in logcat under the tag `rp-media`.
pub(super) fn log(line: &str) {
    const INFO: c_int = 4;
    if let Ok(text) = CString::new(line) {
        // SAFETY: two NUL-terminated strings, read during the call only.
        unsafe { __android_log_write(INFO, c"rp-media".as_ptr(), text.as_ptr()) };
    }
}

/// Whether generated frames are asked for, and at any rate (`Some(true)`) or only for a game
/// at 30. `asked` is the sink owner's wish; the environment can add to it, not take away.
pub(super) fn mode(asked: bool) -> Option<bool> {
    let env = std::env::var(ENV);
    let always = env.as_deref() == Ok("always");
    (asked || always || env.as_deref() == Ok("1")).then_some(always)
}

/// A picture can be made between frames of this stream: 8-bit SDR, 1920x1080 at most. The
/// passes work in 8-bit RGB, and are sized for no more than that.
pub(super) fn fits(format: &VideoFormat) -> bool {
    format.bit_depth == 8
        && format.color == ColorSpace::Sdr709
        && format.width <= 1920
        && format.height <= 1080
}

/// Wakes the thread when the decoder has rendered a frame.
#[derive(Default)]
pub(super) struct Signal {
    arrived: Mutex<bool>,
    wake: Condvar,
}

impl Signal {
    pub(super) fn raise(&self) {
        *self.arrived.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.wake.notify_one();
    }

    /// Returns when a frame has arrived since the last call, or after `longest`.
    pub(super) fn wait(&self, longest: Duration) {
        let mut arrived = self.arrived.lock().unwrap_or_else(|p| p.into_inner());
        if !*arrived {
            arrived = self
                .wake
                .wait_timeout(arrived, longest)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        *arrived = false;
    }
}

/// The reader the decoder renders into.
pub(super) struct Reader(pub ImageReader);
// SAFETY: `AImageReader` takes calls from any thread (AOSP `NdkImageReader.cpp` guards its
// state with a mutex); the listener it holds is `Send`. Images are acquired on one thread only.
unsafe impl Send for Reader {}
// SAFETY: as above.
unsafe impl Sync for Reader {}

/// The reader and the thread that draws its images into the window. Owned by a
/// [`super::Session`], which stops it once the decoder's output thread has ended and deletes
/// it after the decoder.
pub(super) struct FrameGen {
    /// The reader's window, which the decoder renders into.
    target: NativeWindow,
    signal: Arc<Signal>,
    /// The session's stop flag.
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    collector: Option<JoinHandle<()>>,
    callbacks: Arc<Signal>,
    collector_stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
    /// Last: deleted once the thread has given back its images.
    _reader: Arc<Reader>,
}

impl FrameGen {
    /// Starts drawing into `window`. `None` when this device cannot do it (no OpenGL ES 3, a
    /// shader it refuses, no reader): the window is then left as it was, for the decoder.
    /// Returns once the context is up and its ten shaders are compiled, however long that
    /// takes: the caller is the decode thread, opening the decoder for an IDR.
    /// `stop` ends the thread; `always` generates whatever the game's rate.
    pub(super) fn start(
        window: &NativeWindow,
        format: &VideoFormat,
        shared: &Arc<Shared>,
        stop: &Arc<AtomicBool>,
        always: bool,
    ) -> Option<Self> {
        *shared.transfer.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        let size = (format.width, format.height);
        // GPU-only buffers in the decoder's own format; no CPU access is asked for.
        let mut reader = match ImageReader::new_with_usage(
            size.0 as i32,
            size.1 as i32,
            ImageFormat::PRIVATE,
            HardwareBufferUsage::GPU_SAMPLED_IMAGE,
            if crate::frame_quality::experiment() {
                8
            } else {
                MAX_IMAGES
            },
        ) {
            Ok(reader) => reader,
            Err(e) => {
                log(&format!("frame generation off: no image reader ({e})"));
                return None;
            }
        };
        let signal = Arc::new(Signal::default());
        let callbacks = Arc::new(Signal::default());
        let raised = Arc::clone(&signal);
        let notify = Arc::clone(&callbacks);
        let stats = Arc::clone(shared);
        if reader
            .set_image_listener(Box::new(move |_| {
                stats
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("reader_callbacks");
                notify.raise();
                raised.raise();
            }))
            .is_err()
        {
            log("frame generation off: no image listener");
            return None;
        }
        let Ok(target) = reader.window() else {
            log("frame generation off: the image reader has no window");
            return None;
        };
        let reader = Arc::new(Reader(reader));
        let inbox =
            crate::frame_quality::handoff().then(|| Arc::new(super::handoff::Inbox::default()));
        let collector_stop = Arc::new(AtomicBool::new(false));
        let collector = if let Some(inbox) = inbox.as_ref() {
            let (reader, callbacks, signal, inbox, shared, stop) = (
                Arc::clone(&reader),
                Arc::clone(&callbacks),
                Arc::clone(&signal),
                Arc::clone(inbox),
                Arc::clone(shared),
                Arc::clone(&collector_stop),
            );
            match std::thread::Builder::new()
                .name("rp-media-acquire".into())
                .spawn(move || {
                    super::handoff::acquire(&reader, &callbacks, &signal, &inbox, &shared, &stop)
                }) {
                Ok(t) => Some(t),
                Err(_) => return None,
            }
        } else {
            None
        };
        let (ready, started) = mpsc::sync_channel(1);
        let thread = {
            let (window, reader, signal) =
                (window.clone(), Arc::clone(&reader), Arc::clone(&signal));
            let (shared, stop) = (Arc::clone(shared), Arc::clone(stop));
            std::thread::Builder::new()
                .name("rp-media-framegen".into())
                .spawn(move || {
                    // Everything OpenGL lives and dies on this thread.
                    let gl = match Gl::new(window, size) {
                        Ok(gl) => {
                            let _ = ready.send(Ok(()));
                            gl
                        }
                        Err(why) => {
                            let _ = ready.send(Err(why));
                            return;
                        }
                    };
                    run(
                        gl,
                        &reader.0,
                        &signal,
                        &shared,
                        &stop,
                        always,
                        inbox.as_deref(),
                    );
                })
        };
        let Ok(thread) = thread else {
            collector_stop.store(true, Relaxed);
            callbacks.raise();
            if let Some(c) = collector {
                let _ = c.join();
            }
            log("frame generation off: could not start its thread");
            return None;
        };
        match started.recv() {
            Ok(Ok(())) => {
                log(&format!("frame generation ready, {}x{}", size.0, size.1));
                Some(Self {
                    target,
                    signal,
                    stop: Arc::clone(stop),
                    thread: Some(thread),
                    collector,
                    callbacks,
                    collector_stop,
                    shared: Arc::clone(shared),
                    _reader: reader,
                })
            }
            failed => {
                collector_stop.store(true, Relaxed);
                callbacks.raise();
                if let Some(c) = collector {
                    let _ = c.join();
                }
                // The thread is ending (it said why, or it panicked) and lets go of the window
                // before it does.
                let _ = thread.join();
                let why = match failed {
                    Ok(Err(why)) => why,
                    Err(_) => "the OpenGL context did not come up".into(),
                    Ok(Ok(())) => unreachable!("matched above"),
                };
                log(&format!("frame generation off: {why}"));
                None
            }
        }
    }

    /// The window the decoder is to render into.
    pub(super) fn window(&self) -> &NativeWindow {
        &self.target
    }

    /// Ends the thread, and with it every image it held and its hold on the app's window.
    /// Raises the session's stop flag: call it once the decoder's output thread has ended.
    pub(super) fn stop(&mut self) {
        self.stop.store(true, Relaxed);
        self.signal.raise();
        self.collector_stop.store(true, Relaxed);
        self.callbacks.raise();
        if let Some(collector) = self.collector.take() {
            let _ = collector.join();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        crate::frame_quality::pin(
            "codec_reader_final",
            self.shared
                .transfer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot(self.shared.us(Instant::now())),
        );
    }
}

impl Drop for FrameGen {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The decoder's output thread while frames go through the reader: every frame is rendered
/// into it, in order, and none is held back for a newer one. Which of them reach the screen is
/// the drawing thread's business; it takes the newest when several are waiting, as Apple's
/// one-frame slot does, so the detector misses a frame only when that thread was busy.
pub(super) fn drain(codec: &MediaCodec, stop: &AtomicBool, shared: &Shared, software: bool) {
    let c = &shared.counters;
    let mut dead = false;
    while !stop.load(Relaxed) {
        match codec.dequeue_output_buffer(OUTPUT_WAIT) {
            Ok(DequeuedOutputBufferInfoResult::Buffer(b))
                if b.info().flags() & FLAG_END_OF_STREAM != 0 =>
            {
                let _ = codec.release_output_buffer(b, false);
                shared.eos.store(true, Relaxed);
            }
            Ok(DequeuedOutputBufferInfoResult::Buffer(b)) => {
                let now = shared.us(Instant::now());
                let pts = b.info().presentation_time_us().max(0) as u64;
                shared.observe(pts, crate::transfer_ledger::Stage::Decoded);
                Counters::add(&c.decoded);
                if software {
                    Counters::add(&c.software_decode_samples);
                }
                Counters::record(&c.last_decode_us, &c.decode_us_sum, now.saturating_sub(pts));
                dead = false;
                // Rendered without a time of its own, the image carries the frame's
                // presentation time, by which the drawing thread knows it. A hidden picture is
                // not rendered at all.
                let visible = shared.presenting.load(Relaxed);
                if !visible {
                    Counters::add(&c.skipped_hidden);
                }
                shared.observe(
                    pts,
                    if visible {
                        crate::transfer_ledger::Stage::RenderStart
                    } else {
                        crate::transfer_ledger::Stage::Hidden
                    },
                );
                if codec.release_output_buffer(b, visible).is_err() {
                    if visible {
                        shared.observe(pts, crate::transfer_ledger::Stage::RenderFailed);
                    } else {
                        shared
                            .transfer
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .count("hidden_release_failed");
                    }
                    Counters::add(&c.decode_errors);
                } else if visible {
                    shared.observe(pts, crate::transfer_ledger::Stage::Rendered);
                }
            }
            Ok(DequeuedOutputBufferInfoResult::TryAgainLater) => {}
            Ok(DequeuedOutputBufferInfoResult::OutputFormatChanged) => {
                let f = codec.output_format();
                if let (Some(w), Some(h)) = (f.i32("width"), f.i32("height")) {
                    c.width.store(w.max(0) as u64, Relaxed);
                    c.height.store(h.max(0) as u64, Relaxed);
                }
            }
            Ok(DequeuedOutputBufferInfoResult::OutputBuffersChanged) => {}
            Err(_) => {
                // As in `super::drain`: counted once, then wait instead of spinning.
                if !dead {
                    crate::benchmark::event(1, 0, "decode_error", 1);
                    Counters::add(&c.decode_errors);
                    shared.need_idr.store(true, Relaxed);
                    dead = true;
                }
                std::thread::sleep(OUTPUT_WAIT);
            }
        }
    }
}

/// Seconds on `CLOCK_MONOTONIC`, the clock presentation times are on.
fn seconds() -> f64 {
    monotonic_ns() as f64 / 1e9
}

/// What is waiting for its slot: the generated frame in the window's back buffer, and the
/// real frame that follows it.
#[derive(Default)]
struct Due {
    generated: Option<f64>,
    retry: Option<f64>,
    generated_id: Option<u64>,
    generated_async: bool,
    real: Option<(Rc<Held>, f64)>,
}

impl Due {
    /// When the thread has to be awake next, in seconds on [`seconds`]' clock.
    fn next(&self) -> Option<f64> {
        let real = self.real.as_ref().map(|(_, at)| at - REAL_EARLY);
        self.generated
            .map(|at| (at - GENERATED_EARLY).max(self.retry.unwrap_or(0.0)))
            .or(real)
    }

    /// Hands over what is due at `now`, the generated frame first.
    fn present(
        &mut self,
        gl: &mut Gl,
        shared: &Shared,
        report: &mut Report,
        now: f64,
        pacer: &mut Pacer,
    ) {
        if let Some(at) = self.generated {
            if now < at - GENERATED_EARLY {
                return;
            }
            let ready = gl.generated_ready();
            if !ready && now - at <= GENERATED_LATE {
                self.retry = Some(now + 0.0005);
                return;
            }
            if let Some(cost) = gl.completion_cost_us() {
                report.rests += u32::from(pacer.ran(if ready { cost } else { cost.max(34_000) }));
            }
            self.retry = None;
            self.generated = None;
            let id = self.generated_id.take().expect("planned generation id");
            if ready && self.generated_async {
                report.life.event(id, "computed");
            }
            let c = &shared.counters;
            // A generated frame this late would only delay the real one behind it.
            if now - at > GENERATED_LATE {
                shared.gen_uncounted.fetch_add(1, Relaxed);
                shared.gen_skips.add(crate::skip::Skip::GeneratedLate);
                report.late += 1;
                report.life.terminal(
                    id,
                    if ready {
                        "slot_expired_ready_at_poll"
                    } else {
                        "slot_expired_gpu_pending"
                    },
                );
            } else if shared.presenting.load(Relaxed) && gl.swap(at, true, id) {
                Counters::add(&c.presented);
                Counters::add(&c.generated);
                report.life.terminal(id, "egl_generated");
                report.presented_generated += 1;
                report.submission(seconds(), at);
            } else {
                shared.gen_uncounted.fetch_add(1, Relaxed);
                report.life.terminal(
                    id,
                    if shared.presenting.load(Relaxed) {
                        "egl_generated_failed"
                    } else {
                        "hidden_generated"
                    },
                );
            }
        }
        if let Some((frame, at)) = self.real.take_if(|(_, at)| now >= *at - REAL_EARLY) {
            show(gl, shared, &frame, at, report);
            report.submission(seconds(), at);
        }
    }

    /// Waits for everything to have its turn: the back buffer is needed for the next picture.
    fn settle(
        &mut self,
        gl: &mut Gl,
        shared: &Shared,
        report: &mut Report,
        stop: &AtomicBool,
        pacer: &mut Pacer,
    ) {
        while let Some(next) = self.next() {
            let now = seconds();
            if next <= now {
                self.present(gl, shared, report, now, pacer);
            } else if stop.load(Relaxed) {
                return;
            } else {
                std::thread::sleep(Duration::from_secs_f64(next - now).min(POLL));
            }
        }
    }

    /// Frames go straight to the screen again: what is waiting is older than what is shown
    /// next. Counted like a decoded frame replaced by a newer one.
    fn cancel(&mut self, counters: &Counters, report: &mut Report, shared: &Shared) {
        if let Some(id) = self.generated_id.take() {
            shared.gen_uncounted.fetch_add(1, Relaxed);
            report.life.terminal(id, "cadence_cancelled");
        }
        self.generated = None;
        if self.real.take().is_some() {
            Counters::add(&counters.dropped_superseded);
        }
    }
}

/// Draws a decoded frame and hands it to the compositor, for the time `at`.
fn show(gl: &mut Gl, shared: &Shared, frame: &Held, at: f64, report: &mut Report) {
    let c = &shared.counters;
    if !shared.presenting.load(Relaxed) {
        Counters::add(&c.skipped_hidden);
        report.life.event(frame.pts_us, "hidden_real");
        return;
    }
    gl.blit(frame);
    if !gl.swap(at, false, frame.pts_us) {
        // The window is gone, or would not take the frame.
        report.life.event(frame.pts_us, "egl_real_failed");
        Counters::add(&c.dropped_no_drawable);
        return;
    }
    report.life.event(frame.pts_us, "egl_real");
    let now = shared.us(Instant::now());
    let since = now.saturating_sub(frame.pts_us);
    Counters::add(&c.presented);
    Counters::record(&c.last_present_us, &c.present_us_sum, since);
    Counters::record(
        &c.last_total_us,
        &c.total_us_sum,
        since + shared.lag(frame.pts_us).unwrap_or(0),
    );
}

/// The newest image the reader has, and how many older ones it replaced. `None`: nothing new.
fn newest(
    reader: &ImageReader,
    life: &mut crate::lifecycle::Life,
    shared: &Shared,
    inbox: Option<&super::handoff::Inbox>,
) -> Option<(Image, u64)> {
    if let Some(inbox) = inbox {
        return inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|image| (image.0, 0));
    }
    let mut found: Option<(Image, u64)> = None;
    // Each image taken here is given back before the next is asked for, so the reader's limit
    // is never met; the loop ends when the queue is empty.
    loop {
        let image = match reader.acquire_next_image() {
            Ok(AcquireResult::Image(image)) => image,
            Ok(AcquireResult::MaxImagesAcquired) => {
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("reader_limit");
                break;
            }
            Ok(AcquireResult::NoBufferAvailable) => break,
            Err(_) => {
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("reader_error");
                break;
            }
        };
        shared.observe(
            image.timestamp().unwrap_or(0).max(0) as u64 / 1000,
            crate::transfer_ledger::Stage::Acquired,
        );
        life.event(
            image.timestamp().unwrap_or(0).max(0) as u64 / 1000,
            "reader_received",
        );
        let replaced = found.take().map_or(0, |(old, replaced)| {
            shared.observe(
                old.timestamp().unwrap_or(0).max(0) as u64 / 1000,
                crate::transfer_ledger::Stage::Superseded,
            );
            life.event(
                old.timestamp().unwrap_or(0).max(0) as u64 / 1000,
                "reader_superseded_source",
            );
            replaced + 1
        });
        found = Some((image, replaced));
    }
    found
}

/// The window is this thread's alone, so when it stops drawing the picture stops. Says so to
/// the sink, which opens the decoder again on the window itself at the IDR this asks for.
fn give_up(shared: &Shared, why: &str) {
    if !shared.framegen_failed.swap(true, Relaxed) {
        crate::benchmark::event(0, 0, "generation_failed", 1);
        log(&format!("frame generation off: {why}"));
        shared.need_idr.store(true, Relaxed);
    }
}

/// Gives up when the drawing thread ends for any reason but the session's: a panic, mostly.
struct Watch<'a> {
    shared: &'a Shared,
    stop: &'a AtomicBool,
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() || !self.stop.load(Relaxed) {
            give_up(self.shared, "its thread ended");
        }
    }
}

/// Body of the drawing thread.
fn run(
    mut gl: Gl,
    reader: &ImageReader,
    signal: &Signal,
    shared: &Shared,
    stop: &AtomicBool,
    always: bool,
    inbox: Option<&super::handoff::Inbox>,
) {
    // First, so it is dropped after everything else made here.
    let _watch = Watch { shared, stop };
    let c = &shared.counters;
    let mut detector = Detector::default();
    let mut pacer = Pacer::new(always);
    // The frame before the one in hand. A repeat that is left out replaces it: the encoder has
    // refined the picture since.
    let mut before: Option<Rc<Held>> = None;
    let mut due = Due::default();
    // Frames wait here for a slot (and maybe a generated frame in front), as opposed to being
    // shown the moment they arrive.
    let mut through = always;
    let mut report = Report::default();
    crate::frame_quality::pin(
        "media_start",
        format!(
            "media_start received_process={} submitted={} decoded={} (carry-in retained for window reconciliation)",
            crate::frame_quality::received_total(),
            c.submitted.load(Relaxed),
            c.decoded.load(Relaxed)
        ),
    );

    while !stop.load(Relaxed) {
        if gl.refused() {
            // Nothing reaches the screen this way; the frames go on being taken until the
            // sink closes the session, so the decoder is never left waiting for a buffer.
            give_up(
                shared,
                "this device does not take decoded frames as textures, or the window does not take them",
            );
        }
        let now = seconds();
        due.present(&mut gl, shared, &mut report, now, &mut pacer);
        let Some((image, replaced)) = newest(reader, &mut report.life, shared, inbox) else {
            let until = due
                .next()
                .map_or(POLL, |next| Duration::from_secs_f64((next - now).max(0.0)));
            signal.wait(until.min(POLL));
            continue;
        };
        // Replaced before their turn: this thread was busy when they arrived.
        c.dropped_superseded.fetch_add(replaced, Relaxed);
        report.replaced += replaced as u32;
        report.life.add(
            if inbox.is_some() {
                "handoff_consumed"
            } else {
                "reader_acquired"
            },
            replaced + 1,
        );
        report.life.add("reader_superseded", replaced);
        let source_id = image.timestamp().unwrap_or(0).max(0) as u64 / 1000;
        let Some(frame) = gl.hold(image).map(Rc::new) else {
            shared.observe(source_id, crate::transfer_ledger::Stage::ImportFailed);
            report.life.event(source_id, "image_import_failed");
            Counters::add(&c.decode_errors);
            continue;
        };
        if !through {
            // Shown first, without a moment's delay; then only looked at.
            due.cancel(c, &mut report, shared);
            show(&mut gl, shared, &frame, seconds(), &mut report);
        }
        let looked = Instant::now();
        let seen = gl.look(&mut detector, &frame);
        report.cuts += u32::from(seen.cut);
        report.stills += u32::from(seen.still);
        let looked_us = looked.elapsed().as_micros() as u64;
        let at_us = frame
            .pts_us
            .saturating_sub(shared.lag(frame.pts_us).unwrap_or(0));
        shared.observe(frame.pts_us, crate::transfer_ledger::Stage::Processed);
        report.life.event(frame.pts_us, "reader_processed");
        report.life.add("repeat_detected", u64::from(seen.repeat));
        report.life.add("still_detected", u64::from(seen.still));
        report.life.add("cut_detected", u64::from(seen.cut));
        let at_us = if crate::frame_quality::stable_clock() {
            shared.media_time(frame.pts_us).unwrap_or(at_us)
        } else {
            at_us
        };
        let step = pacer.frame(Arrival {
            at_us,
            seen,
            shown: !through,
            able: gl.able(&frame),
        });
        c.framegen_behind.store(pacer.behind(), Relaxed);
        report.repeats += u32::from(step.repeat);
        report.held += u32::from(step.held);
        if !seen.repeat
            && let Some(reason) = step.reason
        {
            report.life.event(frame.pts_us, reason);
        }
        match step.turn {
            Turn::LeftOut => {
                report.life.event(frame.pts_us, "repeat_suppressed");
                shared.gen_left_out.fetch_add(u64::from(through), Relaxed);
                report.left_out += u32::from(through);
            }
            Turn::Watched => {}
            Turn::Show { between } => {
                // One frame at a time waits for its slot; the one before goes out first, at
                // its own time.
                due.settle(&mut gl, shared, &mut report, stop, &mut pacer);
                let made = before.as_ref().filter(|_| between).is_some_and(|earlier| {
                    report.life.event(frame.pts_us, "eligible_pair");
                    report.life.plan(frame.pts_us);
                    let started = Instant::now();
                    let made = gl.interpolate(earlier, &frame);
                    // The look for a repeat counts: it is time this frame's turn took.
                    let took_us = started.elapsed().as_micros() as u64 + looked_us;
                    if made {
                        report.life.event(frame.pts_us, "compute_submitted");
                        if !gl.async_pipeline() {
                            report.life.event(frame.pts_us, "computed");
                        }
                        report.made(took_us);
                    }
                    if !made {
                        report.life.terminal(frame.pts_us, "compute_failed");
                    }
                    // Async submission wall is not GPU completion time; deadline failures are counted separately.
                    if !gl.async_pipeline() {
                        report.rests += u32::from(pacer.ran(took_us));
                    }
                    made
                });
                let now = seconds();
                let (anchor, refresh) = (gl.last_shown(now), gl.refresh_hz());
                let planning = gl.planning_stamp();
                let slots = pacer.place(made, now, anchor, refresh);
                gl.planning_done(planning);
                report.skipped += u32::from(slots.skipped);
                // A picture made and then given up stays in the back buffer until the real
                // frame is drawn over it.
                due.generated = slots.generated.filter(|_| made);
                if made {
                    if due.generated.is_some() {
                        due.generated_id = Some(frame.pts_us);
                        due.generated_async = gl.async_pipeline();
                    } else {
                        shared.gen_uncounted.fetch_add(1, Relaxed);
                        report.life.terminal(frame.pts_us, "scheduler_no_room");
                    }
                }
                due.real = Some((Rc::clone(&frame), slots.real));
            }
        }
        before = Some(frame);
        through = always || pacer.generating();
        if report.frames.is_multiple_of(30) {
            crate::frame_quality::pin(
                "codec_reader",
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .snapshot(shared.us(Instant::now())),
            );
            crate::frame_quality::pin(
                "lifecycle",
                format!(
                    "received_au_calls_process_total={} media_submitted_total={} media_decoded_total={} media_hidden_total={}\n{}",
                    crate::frame_quality::received_total(),
                    c.submitted.load(Relaxed),
                    c.decoded.load(Relaxed),
                    c.skipped_hidden.load(Relaxed),
                    report.life.snapshot()
                ),
            );
        }
        report.frame(pacer.behind());
    }
    // Before the context: the frames' textures are deleted in it.
    if let Some((frame, _)) = &due.real {
        report.life.event(frame.pts_us, "real_stream_stop");
    }
    if due.generated_id.is_some() {
        shared.gen_uncounted.fetch_add(1, Relaxed);
    }
    report.life.finish();
    gl.finish_benchmark_timestamps();
    crate::frame_quality::pin(
        "codec_reader_final",
        shared
            .transfer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(shared.us(Instant::now())),
    );
    crate::frame_quality::pin(
        "media_end",
        format!(
            "media_end received_process={} submitted={} decoded={} generation_uncounted={}",
            crate::frame_quality::received_total(),
            c.submitted.load(Relaxed),
            c.decoded.load(Relaxed),
            shared.gen_uncounted.load(Relaxed)
        ),
    );
    crate::frame_quality::pin("lifecycle_final", report.life.snapshot());
    drop((before, due));
    c.framegen_behind.store(false, Relaxed);
}

/// A line in logcat every [`REPORT_EVERY`] frames, so a run can be judged.
#[derive(Default)]
struct Report {
    life: crate::lifecycle::Life,
    frames: u32,
    made: u32,
    made_us: u64,
    /// Frames that repeated the picture before them, and how many of those were not shown.
    repeats: u32,
    left_out: u32,
    /// Times making a frame was found too slow and rested.
    rests: u32,
    /// Generated frames thrown away to catch up with the display, and those past their slot.
    skipped: u32,
    late: u32,
    /// Generated frames not made: a cut, or a picture that stood still.
    held: u32,
    /// Decoded frames replaced by a newer one before this thread took them.
    replaced: u32,
    presented_generated: u32,
    cuts: u32,
    stills: u32,
    submission_count: u32,
    submission_abs_us: f64,
    submission_max_us: f64,
    started: Option<Instant>,
}

impl Report {
    fn submission(&mut self, now: f64, slot: f64) {
        let error = (now - slot).abs() * 1e6;
        self.submission_count += 1;
        self.submission_abs_us += error;
        self.submission_max_us = self.submission_max_us.max(error);
    }

    fn made(&mut self, took_us: u64) {
        self.made += 1;
        self.made_us += took_us;
    }

    fn frame(&mut self, behind: bool) {
        let started = *self.started.get_or_insert_with(Instant::now);
        self.frames += 1;
        if self.frames < REPORT_EVERY {
            return;
        }
        let avg_ms = self.made_us as f64 / 1000.0 / f64::from(self.made.max(1));
        log(&format!(
            "framegen made {} of {} frames, {} repeats ({} left out), {avg_ms:.1} ms each, rested {} \
             times{}, skipped {} to catch up, {} late, held {} at cuts and stills, {} replaced \
             before their turn",
            self.made,
            self.frames,
            self.repeats,
            self.left_out,
            self.rests,
            if behind { " (too slow)" } else { "" },
            self.skipped,
            self.late,
            self.held,
            self.replaced,
        ));
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        log(&format!(
            "framegen input_fps={:.2} unique_observed_fps={:.2} generated_submitted_fps={:.2} generated_command_batches={} repeats={} repeats_not_shown={} generated_discarded={} source_superseded={} cuts={} stills={} slot_submission_abs_mean_us={:.0} slot_submission_abs_max_us={:.0}",
            f64::from(self.frames + self.replaced) / elapsed,
            f64::from(self.frames - self.repeats) / elapsed,
            f64::from(self.presented_generated) / elapsed,
            self.made,
            self.repeats,
            self.left_out,
            self.skipped + self.late,
            self.replaced,
            self.cuts,
            self.stills,
            self.submission_abs_us / f64::from(self.submission_count.max(1)),
            self.submission_max_us,
        ));
        let life = std::mem::take(&mut self.life);
        *self = Self::default();
        self.life = life;
        self.started = Some(Instant::now());
    }
}
