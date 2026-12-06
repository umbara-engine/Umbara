//! Telling whether a cached thing was made from the very same shared data (an `Arc`) as
//! now. Comparing the addresses alone isn't enough: once the old data is dropped, new data
//! can be put at the same address, and would be taken for the old (a file read again after
//! an undo, a model imported again). [`Same`] keeps the old allocation from being reused.

use std::sync::{Arc, Weak};

/// Which `Arc` something was made from. While it's held, no other `Arc` can have the same
/// address (what the old one held is still dropped with its last `Arc`: only its small
/// header stays).
pub struct Same<T>(Weak<T>);

impl<T> Same<T> {
    pub fn of(a: &Arc<T>) -> Self {
        Same(Arc::downgrade(a))
    }

    /// Whether `a` is the `Arc` this was made from.
    pub fn is(&self, a: &Arc<T>) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(a))
    }

    /// The `Arc` this was made from, if it's still kept somewhere.
    pub fn get(&self) -> Option<Arc<T>> {
        self.0.upgrade()
    }
}

impl<T> Clone for Same<T> {
    fn clone(&self) -> Self {
        Same(self.0.clone())
    }
}

impl<T> std::fmt::Debug for Same<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Same({:p})", self.0.as_ptr())
    }
}

/// Whether each of `now` is the one `then` was made from (both `None` counts).
pub fn all_same<T>(then: &[Option<Same<T>>], now: &[Option<&Arc<T>>]) -> bool {
    then.len() == now.len()
        && then.iter().zip(now).all(|(a, b)| match (a, b) {
            (Some(a), Some(b)) => a.is(b),
            (None, None) => true,
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Data dropped and made again (of the same size, as allocators like to reuse): never
    /// taken for the old.
    #[test]
    fn new_data_is_never_taken_for_old() {
        let first = Arc::new(String::from("before"));
        let same = Same::of(&first);
        assert!(same.is(&first));
        assert!(same.is(&first.clone()));
        drop(first);
        for _ in 0..1000 {
            let again = Arc::new(String::from("before"));
            assert!(!same.is(&again));
        }
        let a = Arc::new(1u32);
        let b = Arc::new(2u32);
        assert!(all_same(&[Some(Same::of(&a)), None], &[Some(&a), None]));
        assert!(!all_same(&[Some(Same::of(&a)), None], &[Some(&b), None]));
        assert!(!all_same(&[None], &[Some(&a)]));
    }
}
