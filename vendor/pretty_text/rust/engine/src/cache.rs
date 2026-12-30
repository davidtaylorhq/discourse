//! Compiled patterns kept across engines. The engine can live as long as a server process, so each cache has a limit.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{LazyLock, Mutex};

pub struct Cache<K, V> {
    entries: LazyLock<Mutex<HashMap<K, V>>>,
    limit: usize,
}

impl<K: Eq + Hash, V: Clone> Cache<K, V> {
    pub const fn new(limit: usize) -> Self {
        Cache { entries: LazyLock::new(Default::default), limit }
    }

    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).get(key).cloned()
    }

    /// Adds an entry, dropping all the others first when the cache is full.
    pub fn insert(&self, key: K, value: V) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries.len() >= self.limit {
            entries.clear();
        }
        entries.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::Cache;

    #[test]
    fn starts_again_when_full() {
        let cache = Cache::new(2);
        for n in 0..3 {
            cache.insert(n, n);
        }
        assert_eq!((cache.get(&0), cache.get(&2)), (None, Some(2)));
    }
}
