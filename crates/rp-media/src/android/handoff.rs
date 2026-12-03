//! A single acquisition owner hands off at most one not-yet-consumed image.
use super::framegen::{Reader, Signal};
use super::*;
use crate::acquire_wait::{Outcome, Poll};
use crate::latest::Latest;
use crate::transfer_ledger::Stage;
use ndk::media::image_reader::{AcquireResult, Image};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Mutex;
/// No GL object or borrowed plane travels. Ownership moves once, under a mutex;
/// the Arc<Reader> outlives both acquisition and the consuming GL thread.
pub(super) struct Acquired(pub Image);
// SAFETY: AImage has no thread affinity. This wrapper is exclusively owned; no
// plane data or hardware-buffer borrow survives a handoff, and access never overlaps.
unsafe impl Send for Acquired {}
pub(super) type Inbox = Mutex<Latest<Acquired>>;
pub(super) fn acquire(
    reader: &Reader,
    callbacks: &Signal,
    ready: &Signal,
    inbox: &Inbox,
    shared: &Shared,
    stop: &AtomicBool,
) {
    while !stop.load(Relaxed) {
        // SAFETY: the returned acquire fence is awaited or returned with the image below.
        match unsafe { reader.0.acquire_next_image_async() } {
            Ok(AcquireResult::Image((image, fence))) => {
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("acquire_handles_received");
                let Some(image) = await_image(image, fence, shared, stop) else {
                    continue;
                };
                let pts = image.timestamp().unwrap_or(0).max(0) as u64 / 1000;
                shared.observe(pts, Stage::Acquired);
                let old = inbox
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace(Acquired(image));
                if let Some(old) = old {
                    let pts = old.0.timestamp().unwrap_or(0).max(0) as u64 / 1000;
                    shared.observe(pts, Stage::Superseded);
                    Counters::add(&shared.counters.dropped_superseded);
                    drop(old);
                }
                ready.raise();
            }
            Ok(AcquireResult::MaxImagesAcquired) => {
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("reader_limit");
                callbacks.wait(Duration::from_millis(1));
            }
            Ok(AcquireResult::NoBufferAvailable) => callbacks.wait(Duration::from_millis(10)),
            Err(_) => {
                shared
                    .transfer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .count("reader_error");
                callbacks.wait(Duration::from_millis(2));
            }
        }
    }
    if let Some(old) = inbox.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let pts = old.0.timestamp().unwrap_or(0).max(0) as u64 / 1000;
        shared.observe(pts, Stage::Stop);
        drop(old);
    }
    ready.raise();
}

fn await_image(
    image: Image,
    fence: Option<OwnedFd>,
    shared: &Shared,
    stop: &AtomicBool,
) -> Option<Image> {
    let Some(fence) = fence else {
        return Some(image);
    };
    let fd = fence.as_raw_fd();
    let start = Instant::now();
    let outcome = crate::acquire_wait::wait(
        (image, fence),
        || stop.load(Relaxed),
        || {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: fd stays owned by the wait outcome, one valid pollfd, timeout in ms.
            let result = unsafe { libc::poll(&mut p, 1, 2) };
            if result == 0
                || result < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                Poll::Pending
            } else if result > 0
                && p.revents & libc::POLLIN != 0
                && p.revents & (libc::POLLERR | libc::POLLNVAL) == 0
            {
                Poll::Ready
            } else {
                Poll::Failed
            }
        },
    );
    shared
        .transfer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .acquire_wait(start.elapsed().as_micros() as u64);
    match outcome {
        Outcome::Ready((image, fence)) => {
            drop(fence);
            Some(image)
        }
        Outcome::Cancelled((image, fence)) => {
            shared
                .transfer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .count("stopped_before_acquire_ready");
            image.delete_async(fence);
            None
        }
        Outcome::Failed((image, fence)) => {
            shared
                .transfer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .count("acquire_fence_failed");
            image.delete_async(fence);
            None
        }
    }
}
