//! Small helpers for the loops that touch every block of an edit: a quick hasher for block positions and state ids (the
//! standard one is made to resist hostile keys, which costs about as much as the rest of the loop), and a per-state memo
//! for questions such as "is this air" whose answer depends only on the state.

use crate::horizon_worldedit_core::world::{Pos, StateId};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// A multiply-rotate hasher (the scheme of rustc's `FxHasher`) with a final mix, for keys that are small integers or
/// positions. Not for keys an outsider chooses to collide on purpose: positions and states come from the edit itself.
#[derive(Clone, Copy, Default)]
pub struct QuickHasher {
    hash: u64,
}

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl QuickHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for QuickHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().expect("eight bytes")));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(u64::from(i));
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(u64::from(i));
    }
    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.add(u64::from(i as u32));
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // The table picks buckets from the low bits and a tag from the top bits: spread every input bit over both.
        let mut h = self.hash;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ (h >> 33)
    }
}

pub type QuickBuild = BuildHasherDefault<QuickHasher>;
pub type QuickMap<K, V> = HashMap<K, V, QuickBuild>;

/// A map keyed by position with the quick hasher, sized for `n` entries.
pub fn pos_map<V>(n: usize) -> QuickMap<Pos, V> {
    QuickMap::with_capacity_and_hasher(n, QuickBuild::default())
}

/// The answer to a yes/no question about a block state, remembered per state id: state ids are small numbers, so a list
/// indexed by the id is the cheapest memo. Ids past `LIMIT` (and `UNKNOWN_STATE`) are asked every time.
#[derive(Clone, Debug, Default)]
pub struct StateFlags {
    /// 0: not asked yet, 1: no, 2: yes.
    known: Vec<u8>,
}

impl StateFlags {
    const LIMIT: usize = 1 << 20;

    /// The remembered answer for `state`, or `ask()`'s, which is then remembered.
    #[inline]
    pub fn get(&mut self, state: StateId, ask: impl FnOnce() -> bool) -> bool {
        let i = state as usize;
        if i >= Self::LIMIT {
            return ask();
        }
        if let Some(&k) = self.known.get(i) {
            if k != 0 {
                return k == 2;
            }
        } else {
            self.known.resize(i + 1, 0);
        }
        let answer = ask();
        self.known[i] = if answer { 2 } else { 1 };
        answer
    }

    /// The remembered answer, if `state` was asked about.
    #[inline]
    pub fn peek(&self, state: StateId) -> Option<bool> {
        match self.known.get(state as usize) {
            Some(1) => Some(false),
            Some(2) => Some(true),
            _ => None,
        }
    }

    /// Remembers `answer` for `state`.
    #[inline]
    pub fn put(&mut self, state: StateId, answer: bool) {
        let i = state as usize;
        if i >= Self::LIMIT {
            return;
        }
        if i >= self.known.len() {
            self.known.resize(i + 1, 0);
        }
        self.known[i] = if answer { 2 } else { 1 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_flags_ask_once_per_state_and_pass_big_ids_through() {
        let mut f = StateFlags::default();
        let mut asked = 0;
        for s in [3, 3, 7, 3, 7] {
            f.get(s, || {
                asked += 1;
                s == 3
            });
        }
        assert_eq!(asked, 2);
        assert_eq!((f.peek(3), f.peek(7), f.peek(9)), (Some(true), Some(false), None));
        let mut big = 0;
        for _ in 0..3 {
            assert!(f.get(u32::MAX, || {
                big += 1;
                true
            }));
        }
        assert_eq!(big, 3);
    }

    #[test]
    fn quick_maps_keep_every_position_apart() {
        let mut m = pos_map(0);
        for x in -20..20 {
            for y in -20..20 {
                for z in -20..20 {
                    m.insert([x, y, z], x * 10_000 + y * 100 + z);
                }
            }
        }
        assert_eq!(m.len(), 64_000);
        assert_eq!(m[&[-3, 7, 19]], -3 * 10_000 + 7 * 100 + 19);
    }
}
