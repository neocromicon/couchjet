//! Keep the image and its producer fence owned through waits and cancellation.
#[derive(Clone, Copy)]
pub enum Poll {
    Pending,
    Ready,
    Failed,
}
#[must_use]
pub enum Outcome<T> {
    Ready(T),
    Cancelled(T),
    Failed(T),
}
pub fn wait<T>(
    owner: T,
    mut stopped: impl FnMut() -> bool,
    mut poll: impl FnMut() -> Poll,
) -> Outcome<T> {
    loop {
        if stopped() {
            return Outcome::Cancelled(owner);
        }
        match poll() {
            Poll::Pending => {}
            Poll::Ready => return Outcome::Ready(owner),
            Poll::Failed => return Outcome::Failed(owner),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };
    struct Owner(Arc<AtomicUsize>);
    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.fetch_add(1, Relaxed);
        }
    }
    #[test]
    fn cancelled_owner_is_returned_without_early_release() {
        let drops = Arc::new(AtomicUsize::new(0));
        let calls = std::cell::Cell::new(0);
        let result = wait(
            Owner(drops.clone()),
            || calls.get() >= 3,
            || {
                assert_eq!(drops.load(Relaxed), 0);
                calls.set(calls.get() + 1);
                Poll::Pending
            },
        );
        assert_eq!(drops.load(Relaxed), 0);
        assert!(matches!(result, Outcome::Cancelled(_)));
        drop(result);
        assert_eq!(drops.load(Relaxed), 1);
    }
    #[test]
    fn signal_and_failure_both_keep_the_owner() {
        for state in [Poll::Ready, Poll::Failed] {
            let drops = Arc::new(AtomicUsize::new(0));
            let result = wait(Owner(drops.clone()), || false, || state);
            assert_eq!(drops.load(Relaxed), 0);
            drop(result);
            assert_eq!(drops.load(Relaxed), 1);
        }
    }
}
