//! Work spread over a few threads of the standard library (no thread-pool crate).

use std::sync::atomic::{AtomicUsize, Ordering};

/// `f` over `items` on up to `threads` threads, results in the order of `items`. Items are handed
/// out one at a time, so one long item does not hold up a fixed share of the list. `None` when a
/// thread died.
pub fn map<T: Sync, R: Send>(threads: usize, items: &[T], f: impl Fn(&T) -> R + Sync) -> Option<Vec<R>> {
    let n = threads.max(1).min(items.len());
    if n <= 1 {
        return Some(items.iter().map(f).collect());
    }
    let next = AtomicUsize::new(0);
    let parts: Vec<Option<Vec<(usize, R)>>> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..n)
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        done.push((i, f(item)));
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().ok()).collect()
    });
    let mut all: Vec<(usize, R)> = Vec::with_capacity(items.len());
    for part in parts {
        all.extend(part?);
    }
    all.sort_by_key(|(i, _)| *i);
    (all.len() == items.len()).then(|| all.into_iter().map(|(_, r)| r).collect())
}

#[cfg(test)]
mod tests {
    use super::map;

    #[test]
    fn results_keep_the_order_of_the_items() {
        let items: Vec<usize> = (0..500).collect();
        for threads in [0, 1, 3, 8, 1000] {
            assert_eq!(map(threads, &items, |i| i * 2), Some(items.iter().map(|i| i * 2).collect::<Vec<_>>()), "{threads} threads");
        }
        assert_eq!(map(4, &[] as &[usize], |i| *i), Some(Vec::new()));
    }

    #[test]
    #[allow(clippy::panic)]
    fn a_dead_thread_gives_no_result() {
        let items: Vec<usize> = (0..50).collect();
        assert_eq!(map(4, &items, |i| if *i == 7 { panic!("stand-in for a thread that dies") } else { *i }), None);
    }
}
