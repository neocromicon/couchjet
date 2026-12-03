//! One owned, unprocessed item. Replacement never touches a consumer-owned item.
pub struct Latest<T> {
    value: Option<T>,
}
impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self { value: None }
    }
}
impl<T> Latest<T> {
    pub fn replace(&mut self, value: T) -> Option<T> {
        self.value.replace(value)
    }
    pub fn take(&mut self) -> Option<T> {
        self.value.take()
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
    fn replace_stop_and_consumed_ownership() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut q = Latest { value: None };
        q.replace(Owner(drops.clone()));
        let owned = q.take().unwrap();
        for _ in 0..100 {
            drop(q.replace(Owner(drops.clone())));
        }
        assert_eq!(drops.load(Relaxed), 99);
        drop(q);
        assert_eq!(drops.load(Relaxed), 100);
        drop(owned);
        assert_eq!(drops.load(Relaxed), 101);
    }
}
