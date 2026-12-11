//! Reading many small files at once: the start waits on the disk (and the
//! virus scanner), not the processor.

use std::sync::{Mutex, PoisonError};

/// Most threads used.
const THREADS: usize = 8;

/// `f` of each of `items`, in their order.
pub(crate) fn map<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(THREADS)
        .min(items.len());
    if threads < 2 {
        return items.into_iter().map(f).collect();
    }
    let todo = Mutex::new(items.into_iter().enumerate());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let next = todo.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((i, item)) = next else { break };
                let r = f(item);
                done.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((i, r));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_order() {
        let n: Vec<u32> = (0..500).collect();
        let want: Vec<u32> = n.iter().map(|i| i * 2).collect();
        assert_eq!(super::map(n, |i| i * 2), want);
        assert!(super::map(Vec::<u32>::new(), |i| i).is_empty());
        assert_eq!(super::map(vec![7], |i| i), [7]);
    }
}
