//! Work split over the CPU's cores: a pool of worker threads made once (not threads made
//! each frame), for loops whose items don't depend on each other. In the browser, and for
//! a few items (where handing them over costs more than doing them), on the calling thread.
//! Either way the results are the same, in the same order: what runs in parallel stays
//! deterministic.

/// `f` of each item, in order: on the worker threads when there are at least `min_parallel`
/// items (and the platform has threads).
pub fn map<T, R, F>(items: &[T], min_parallel: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync + Send,
{
    // (The browser has one thread: there's no number of items worth sharing out.)
    #[cfg(target_arch = "wasm32")]
    let _ = min_parallel;
    #[cfg(not(target_arch = "wasm32"))]
    if items.len() >= min_parallel.max(2) && threads() > 1 {
        use rayon::prelude::*;
        return items.par_iter().map(f).collect();
    }
    items.iter().map(f).collect()
}

/// `f` on each item, changing it: on the worker threads when there are at least
/// `min_parallel`.
pub fn for_each_mut<T, F>(items: &mut [T], min_parallel: usize, f: F)
where
    T: Send,
    F: Fn(&mut T) + Sync + Send,
{
    // (The browser has one thread: there's no number of items worth sharing out.)
    #[cfg(target_arch = "wasm32")]
    let _ = min_parallel;
    #[cfg(not(target_arch = "wasm32"))]
    if items.len() >= min_parallel.max(2) && threads() > 1 {
        use rayon::prelude::*;
        items.par_iter_mut().for_each(f);
        return;
    }
    items.iter_mut().for_each(f);
}

/// How many threads share the work (1 where there are no others).
pub fn threads() -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        rayon::current_num_threads()
    }
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_in_order_whichever_thread_made_them() {
        let items: Vec<u64> = (0..10_000).collect();
        let many = map(&items, 1, |&i| i * i + 1);
        let one = map(&items, usize::MAX, |&i| i * i + 1);
        assert_eq!(many, one);
        assert_eq!(many[9_999], 9_999 * 9_999 + 1);
        let mut v = items.clone();
        for_each_mut(&mut v, 1, |x| *x *= 3);
        assert!(v.iter().enumerate().all(|(i, &x)| x == i as u64 * 3));
        assert!(threads() >= 1);
    }
}
