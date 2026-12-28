// SPDX-License-Identifier: GPL-3.0-or-later
//! A small bounded cache for values that are expensive to build.
//!
//! Every value is built at most once per key: when several renders ask for the
//! same key at the same time, one builds it and the others wait for it instead
//! of reading the same file in parallel. Beyond `capacity` the least recently
//! used entries are dropped (handles that still hold a value keep it alive).
//! Failures are not kept, so the next call tries again.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

type Slot<V, E> = Arc<OnceLock<Result<Arc<V>, E>>>;

struct State<K, V, E> {
    tick: u64,
    slots: HashMap<K, (Slot<V, E>, u64)>,
}

pub struct Memo<K, V, E> {
    capacity: usize,
    state: Mutex<State<K, V, E>>,
}

impl<K: Clone + Eq + Hash, V, E: Clone> Memo<K, V, E> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            state: Mutex::new(State {
                tick: 0,
                slots: HashMap::new(),
            }),
        }
    }

    /// The value for `key`, built with `build` if it is not cached.
    pub fn get(&self, key: &K, build: impl FnOnce() -> Result<V, E>) -> Result<Arc<V>, E> {
        let slot = {
            let mut state = self.lock();
            state.tick += 1;
            let tick = state.tick;
            let slot = match state.slots.get_mut(key) {
                Some(entry) => {
                    entry.1 = tick;
                    entry.0.clone()
                }
                None => {
                    let slot = Slot::default();
                    state.slots.insert(key.clone(), (slot.clone(), tick));
                    slot
                }
            };
            while state.slots.len() > self.capacity {
                let Some(oldest) = state
                    .slots
                    .iter()
                    .min_by_key(|(_, (_, used))| *used)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                state.slots.remove(&oldest);
            }
            slot
        };
        // Built outside the lock: other keys stay available meanwhile
        let result = slot.get_or_init(|| build().map(Arc::new)).clone();
        if result.is_err() {
            let mut state = self.lock();
            if state
                .slots
                .get(key)
                .is_some_and(|(held, _)| Arc::ptr_eq(held, &slot))
            {
                state.slots.remove(key);
            }
        }
        result
    }

    /// A panic elsewhere must not disable the cache for the rest of the session.
    fn lock(&self) -> MutexGuard<'_, State<K, V, E>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn builds_once_and_drops_the_least_recently_used() {
        let memo: Memo<u32, u32, ()> = Memo::new(2);
        let builds = AtomicUsize::new(0);
        let get = |k: u32| {
            *memo
                .get(&k, || {
                    builds.fetch_add(1, Ordering::SeqCst);
                    Ok(k * 10)
                })
                .unwrap()
        };
        assert_eq!(get(1), 10);
        assert_eq!(get(2), 20);
        assert_eq!(get(1), 10); // cached, and now more recent than 2
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        assert_eq!(get(3), 30); // drops 2
        assert_eq!(get(1), 10);
        assert_eq!(builds.load(Ordering::SeqCst), 3);
        assert_eq!(get(2), 20);
        assert_eq!(builds.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn failures_are_retried() {
        let memo: Memo<u32, u32, &str> = Memo::new(4);
        assert_eq!(memo.get(&1, || Err("not yet")), Err("not yet"));
        assert_eq!(*memo.get(&1, || Ok(5)).unwrap(), 5);
    }

    #[test]
    fn concurrent_requests_share_one_build() {
        let memo: Memo<u32, u32, &str> = Memo::new(4);
        let builds = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let v = memo.get(&7, || {
                        builds.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        Ok(70)
                    });
                    assert_eq!(*v.unwrap(), 70);
                });
            }
        });
        assert_eq!(builds.load(Ordering::SeqCst), 1);
    }
}
