//! FIFO reclamation: an unsignalled front keeps itself and all later owners alive.
use std::collections::VecDeque;
pub fn drain_ready<T>(queue: &mut VecDeque<T>, mut ready: impl FnMut(&T) -> bool) -> Vec<T> {
    let mut out = Vec::new();
    while queue.front().is_some_and(&mut ready) {
        out.push(queue.pop_front().unwrap());
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    struct Owner(Rc<Cell<usize>>);
    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    #[test]
    fn retains_until_signal_and_shutdown_releases_once() {
        let count = Rc::new(Cell::new(0));
        let mut q = VecDeque::from([Owner(count.clone()), Owner(count.clone())]);
        assert_eq!(q.len(), 2);
        assert!(drain_ready(&mut q, |_| false).is_empty());
        assert_eq!(count.get(), 0);
        drop(drain_ready(&mut q, |_| true));
        assert_eq!(count.get(), 2);
        assert!(q.is_empty());
    }
    #[test]
    fn fifo_backpressure_does_not_skip_unsignalled_front() {
        let mut q = VecDeque::from([(1, false), (2, true)]);
        assert!(drain_ready(&mut q, |x| x.1).is_empty());
        q.front_mut().unwrap().1 = true;
        assert_eq!(drain_ready(&mut q, |x| x.1).len(), 2);
    }
}
