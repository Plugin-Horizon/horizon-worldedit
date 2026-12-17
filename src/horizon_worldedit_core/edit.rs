//! Turning what a command wants into writes: what was there (for `//undo`), only blocks that change,
//! and the column runs Horizon's bulk edit (`native_edit_blocks`) takes.

use crate::horizon_worldedit_core::nbt::Tag;
use crate::horizon_worldedit_core::region::Cuboid;
use crate::horizon_worldedit_core::fast::{pos_map, QuickMap, StateFlags};
use crate::horizon_worldedit_core::world::{Pos, StateId, World, UNKNOWN_STATE};
use std::collections::HashMap;

/// An entity an edit created (`//paste -e`), kept so `//undo` can remove it and `//redo` make it again.
#[derive(Clone, Debug, PartialEq)]
pub struct Spawned {
    pub id: u64,
    pub kind: String,
    pub pos: [f64; 3],
    pub nbt: Tag,
}

/// What an edit did besides blocks: the entities it created and the biome cells it set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub spawned: Vec<Spawned>,
    /// A position in the cell, the biome before and the biome after.
    pub biomes: Vec<(Pos, String, String)>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.spawned.is_empty() && self.biomes.is_empty()
    }
}

/// One edit, as `//undo` and `//redo` replay it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub dimension: String,
    /// Position, the block before, the block after.
    pub blocks: Vec<(Pos, StateId, StateId)>,
    /// When the edit was made (ms, the server's clock); `history.expiration` reads it.
    pub at_ms: i64,
    /// Block entity data of the blocks before the edit, by position (`//undo` puts it back).
    pub entities_before: HashMap<Pos, Tag>,
    /// Block entity data the edit brought (`//redo` puts it back).
    pub entities_after: HashMap<Pos, Tag>,
    /// Entities and biomes the edit made.
    pub extras: Extras,
}

impl Change {
    pub fn len(&self) -> usize {
        self.blocks.len()
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.extras.is_empty()
    }
    /// The writes that make it.
    pub fn forward(&self) -> Vec<(Pos, StateId)> {
        self.blocks.iter().map(|&(p, _, new)| (p, new)).collect()
    }
    /// The writes that take it back, newest first.
    pub fn backward(&self) -> Vec<(Pos, StateId)> {
        self.blocks.iter().rev().map(|&(p, old, _)| (p, old)).collect()
    }
    /// The block entity data that goes with [`Change::forward`].
    pub fn forward_entities(&self) -> HashMap<Pos, Tag> {
        self.entities_after.clone()
    }
    /// The block entity data that goes with [`Change::backward`].
    pub fn backward_entities(&self) -> HashMap<Pos, Tag> {
        self.entities_before.clone()
    }
}

/// The edit `ops` make in `world`: a later op on the same position wins (`//move` clears, then
/// places), unloaded positions and blocks already right are left out.
pub fn plan(world: &dyn World, dimension: &str, ops: impl IntoIterator<Item = (Pos, StateId)>) -> Change {
    plan_with(world, dimension, ops, HashMap::new())
}

/// [`plan`] for an edit that brings block entity data (`entities`, by position): a block already right is kept
/// when it brings data, and the data the blocks held before is remembered.
pub fn plan_with(world: &dyn World, dimension: &str, ops: impl IntoIterator<Item = (Pos, StateId)>, entities: HashMap<Pos, Tag>) -> Change {
    plan_known(world, dimension, ops, entities, None)
}

/// [`plan_with`] with the blocks of a box read already (`known`, read before anything was written): the old blocks inside it
/// are taken from there instead of being read again.
pub fn plan_known(world: &dyn World, dimension: &str, ops: impl IntoIterator<Item = (Pos, StateId)>, entities: HashMap<Pos, Tag>, known: Option<&BoxStates>) -> Change {
    let ops: Vec<(Pos, StateId)> = ops.into_iter().collect();
    let mut blocks: Vec<(Pos, StateId, StateId)> = Vec::with_capacity(ops.len());
    // Which op made each entry of `blocks`: a list over the ops' box where the ops fill most of it (a region, a shape),
    // else a map. The first op on a position reads the old block, a later one only changes what is written.
    let index = match DenseIndex::over(&ops) {
        Some(mut dense) => {
            // The old blocks of the box in one bulk read, unless the caller has them already.
            let bulk = match known {
                Some(k) if k.covers(dense.min) && k.covers(dense.max) => None,
                _ if dense.slots.len() < BoxStates::MIN_CELLS => None,
                _ => world.read_box(dense.min, dense.max).filter(|b| b.len() == dense.slots.len()),
            };
            for (p, new) in ops {
                let cell = dense.cell(p);
                let at = dense.slots[cell];
                if at != u32::MAX {
                    blocks[at as usize].2 = new;
                    continue;
                }
                let old = match (&bulk, known) {
                    (Some(b), _) => Some(b[cell]).filter(|&s| s != UNKNOWN_STATE),
                    (None, Some(k)) => k.read_or(world, p),
                    (None, None) => world.get(p),
                };
                let Some(old) = old else { continue };
                dense.slots[cell] = blocks.len() as u32;
                blocks.push((p, old, new));
            }
            Index::Dense(dense)
        }
        None => {
            let mut index: QuickMap<Pos, usize> = pos_map(ops.len());
            for (p, new) in ops {
                if let Some(&i) = index.get(&p) {
                    blocks[i].2 = new;
                    continue;
                }
                let old = match known {
                    Some(k) => k.read_or(world, p),
                    None => world.get(p),
                };
                let Some(old) = old else { continue };
                index.insert(p, blocks.len());
                blocks.push((p, old, new));
            }
            Index::Map(index)
        }
    };
    blocks.retain(|&(p, old, new)| old != new || entities.contains_key(&p));
    let (mut air, mut holds) = (StateFlags::default(), StateFlags::default());
    let mut entities_before = HashMap::new();
    for &(p, old, _) in &blocks {
        if air.get(old, || world.is_air(old)) || !holds.get(old, || world.may_hold_block_entity(old)) {
            continue;
        }
        if let Some(tag) = world.block_entity_at(p) {
            entities_before.insert(p, tag);
        }
    }
    let entities_after = entities.into_iter().filter(|(p, _)| index.contains(*p)).collect();
    Change { dimension: dimension.to_owned(), blocks, at_ms: 0, entities_before, entities_after, extras: Extras::default() }
}

/// The blocks of a box as they were when it was read (`World::read_box`): an edit that looks at every block of its region
/// (to test a mask) and then plans its writes reads the region once.
pub struct BoxStates {
    min: Pos,
    max: Pos,
    size_z: usize,
    size_y: usize,
    states: Vec<StateId>,
}

impl BoxStates {
    /// A box smaller than this (one chunk section) is read block by block: the game reads whole sections in bulk.
    pub const MIN_CELLS: usize = 4096;

    /// The blocks of `c`, `None` where the game cannot read a box in bulk (or the box is too small to gain or too big to keep).
    pub fn read(world: &dyn World, c: &Cuboid) -> Option<Self> {
        let volume = c.volume();
        if volume < Self::MIN_CELLS as u64 || volume > DenseIndex::MAX_CELLS {
            return None;
        }
        let states = world.read_box(c.min, c.max)?;
        if states.len() as u64 != volume {
            return None;
        }
        let size = c.size();
        Some(Self { min: c.min, max: c.max, size_z: size[2] as usize, size_y: size[1] as usize, states })
    }

    /// Whether `p` is in the box.
    #[inline]
    pub fn covers(&self, p: Pos) -> bool {
        (0..3).all(|a| p[a] >= self.min[a] && p[a] <= self.max[a])
    }

    /// The block at `p` as `World::get` answered it when the box was read; `p` must be in the box.
    #[inline]
    pub fn get(&self, p: Pos) -> Option<StateId> {
        let i = ((p[0] - self.min[0]) as usize * self.size_z + (p[2] - self.min[2]) as usize) * self.size_y + (p[1] - self.min[1]) as usize;
        Some(self.states[i]).filter(|&s| s != UNKNOWN_STATE)
    }

    /// The block at `p`: from the box when it is in it, else from `world`.
    #[inline]
    pub fn read_or(&self, world: &dyn World, p: Pos) -> Option<StateId> {
        if self.covers(p) { self.get(p) } else { world.get(p) }
    }
}

/// The positions `plan_with` read, and where in its list each one went.
enum Index {
    Dense(DenseIndex),
    Map(QuickMap<Pos, usize>),
}

impl Index {
    fn contains(&self, p: Pos) -> bool {
        match self {
            Index::Dense(d) => d.inside(p) && d.slots[d.cell(p)] != u32::MAX,
            Index::Map(m) => m.contains_key(&p),
        }
    }
}

/// A slot for every position of a box, x-major, then z, then y (the order regions are walked in).
struct DenseIndex {
    min: Pos,
    max: Pos,
    /// The box's size along z and y.
    size_z: usize,
    size_y: usize,
    slots: Vec<u32>,
}

impl DenseIndex {
    /// The most cells the list may have, and how many cells per op at most (a sphere fills about half its box).
    const MAX_CELLS: u64 = 1 << 25;
    const CELLS_PER_OP: u64 = 2;

    /// The index over the box of `ops`, `None` when they are too few for their box (a long thin line) or too many.
    fn over(ops: &[(Pos, StateId)]) -> Option<Self> {
        if ops.is_empty() || ops.len() >= u32::MAX as usize {
            return None;
        }
        let (mut min, mut max) = (ops[0].0, ops[0].0);
        for (p, _) in ops {
            for a in 0..3 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
        let size = |a: usize| (i64::from(max[a]) - i64::from(min[a]) + 1) as u64;
        let cells = size(0).checked_mul(size(1))?.checked_mul(size(2))?;
        if cells > Self::MAX_CELLS || cells > (ops.len() as u64).saturating_mul(Self::CELLS_PER_OP).saturating_add(4096) {
            return None;
        }
        Some(Self { min, max, size_z: size(2) as usize, size_y: size(1) as usize, slots: vec![u32::MAX; cells as usize] })
    }

    fn inside(&self, p: Pos) -> bool {
        (0..3).all(|a| p[a] >= self.min[a] && p[a] <= self.max[a])
    }

    #[inline]
    fn cell(&self, p: Pos) -> usize {
        let x = (p[0] - self.min[0]) as usize;
        let y = (p[1] - self.min[1]) as usize;
        let z = (p[2] - self.min[2]) as usize;
        (x * self.size_z + z) * self.size_y + y
    }
}

/// A run of blocks up a column: `height` blocks from `y`, all palette entry `block`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub x: i32,
    pub z: i32,
    pub y: i32,
    pub height: u32,
    pub block: u32,
}

/// `writes` as a palette and column runs: equal blocks stacked in a column become one run.
pub fn runs(writes: &[(Pos, StateId)]) -> (Vec<StateId>, Vec<Run>) {
    let key = |p: &Pos| (p[0], p[2], p[1]);
    // Writes of a region come in this order already, each position once: then there is nothing to sort or drop.
    let ordered = writes.windows(2).all(|w| key(&w[0].0) < key(&w[1].0));
    // An undo writes an edit's blocks backward: the same order turned round.
    let reversed = !ordered && writes.windows(2).all(|w| key(&w[0].0) > key(&w[1].0));
    let sorted_copy;
    let sorted: &[(Pos, StateId)] = if ordered {
        writes
    } else if reversed {
        sorted_copy = writes.iter().rev().copied().collect::<Vec<_>>();
        &sorted_copy
    } else {
        let mut v: Vec<(Pos, StateId)> = writes.to_vec();
        v.sort_by_key(|&(p, _)| key(&p));
        v.dedup_by_key(|&mut (p, _)| p);
        sorted_copy = v;
        &sorted_copy
    };
    let mut palette: Vec<StateId> = Vec::new();
    let mut slot: QuickMap<StateId, u32> = QuickMap::default();
    let mut last: Option<(StateId, u32)> = None;
    let mut out: Vec<Run> = Vec::new();
    for &(p, s) in sorted {
        let block = match last {
            Some((state, block)) if state == s => block,
            _ => {
                let block = *slot.entry(s).or_insert_with(|| {
                    palette.push(s);
                    palette.len() as u32 - 1
                });
                last = Some((s, block));
                block
            }
        };
        if let Some(last) = out.last_mut() {
            if last.x == p[0] && last.z == p[2] && last.block == block && last.y + last.height as i32 == p[1] {
                last.height += 1;
                continue;
            }
        }
        out.push(Run { x: p[0], z: p[2], y: p[1], height: 1, block });
    }
    (palette, out)
}

/// Writes that did not fit in one tick, made over the next ones.
#[derive(Debug, Default)]
pub struct Queue {
    jobs: Vec<Job>,
}

#[derive(Debug)]
struct Job {
    player: u128,
    dimension: String,
    writes: Vec<(Pos, StateId)>,
    /// Block entity data still to load, by position.
    entities: HashMap<Pos, Tag>,
    done: usize,
}

impl Queue {
    pub fn push(&mut self, player: u128, dimension: &str, writes: Vec<(Pos, StateId)>) {
        self.push_with(player, dimension, writes, HashMap::new());
    }
    pub fn push_with(&mut self, player: u128, dimension: &str, writes: Vec<(Pos, StateId)>, entities: HashMap<Pos, Tag>) {
        self.jobs.push(Job { player, dimension: dimension.to_owned(), writes, entities, done: 0 });
    }
    /// Whether an edit of `player` is still being written.
    pub fn busy(&self, player: u128) -> bool {
        self.jobs.iter().any(|j| j.player == player)
    }
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
    /// The next `budget` writes for `dimension`, oldest job first, and the players whose jobs that
    /// finished.
    pub fn take(&mut self, dimension: &str, budget: usize) -> (Vec<(Pos, StateId)>, Vec<u128>) {
        let (out, _, finished) = self.take_with(dimension, budget);
        (out, finished)
    }
    /// [`Queue::take`], and the block entity data of the blocks taken.
    pub fn take_with(&mut self, dimension: &str, budget: usize) -> (Vec<(Pos, StateId)>, Vec<(Pos, Tag)>, Vec<u128>) {
        let mut out = Vec::new();
        let mut entities = Vec::new();
        let mut finished = Vec::new();
        for job in self.jobs.iter_mut().filter(|j| j.dimension == dimension) {
            if out.len() >= budget {
                break;
            }
            let n = (budget - out.len()).min(job.writes.len() - job.done);
            out.extend_from_slice(&job.writes[job.done..job.done + n]);
            // (An empty map is not asked: a removal hashes the key even then.)
            if !job.entities.is_empty() {
                for &(p, _) in &job.writes[job.done..job.done + n] {
                    if let Some(tag) = job.entities.remove(&p) {
                        entities.push((p, tag));
                    }
                }
            }
            job.done += n;
            if job.done == job.writes.len() {
                finished.push(job.player);
            }
        }
        self.jobs.retain(|j| j.done < j.writes.len());
        (out, entities, finished)
    }
    /// Drops everything (the world closed).
    pub fn clear(&mut self) {
        self.jobs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::horizon_worldedit_core::world::fake::FakeWorld;

    #[test]
    fn plan_skips_unchanged_and_merges() {
        let mut w = FakeWorld::new();
        let stone = w.id("stone");
        let dirt = w.id("dirt");
        w.fill([0, 0, 0], [0, 0, 0], "stone");
        let c = plan(&w, "d", vec![([0, 0, 0], stone), ([1, 0, 0], 0), ([2, 0, 0], stone), ([2, 0, 0], dirt), ([3, 0, 0], stone), ([3, 0, 0], 0)]);
        assert_eq!(c.blocks, vec![([2, 0, 0], 0, dirt)]);
        assert_eq!(c.backward(), vec![([2, 0, 0], 0)]);
        w.unloaded.push((0, 0));
        assert!(plan(&w, "d", vec![([5, 0, 5], stone)]).is_empty());
    }

    #[test]
    fn plan_remembers_block_entities() {
        let mut w = FakeWorld::new();
        let stone = w.id("stone");
        let dirt = w.id("dirt");
        w.fill([0, 0, 0], [1, 0, 0], "stone");
        let chest = Tag::Compound([("id".to_string(), Tag::String("minecraft:chest".into()))].into_iter().collect());
        w.entities.insert([0, 0, 0], chest.clone());
        // Position 0 loses its chest; position 1 is stone already but is given data.
        let c = plan_with(&w, "d", vec![([0, 0, 0], dirt), ([1, 0, 0], stone)], HashMap::from([([1, 0, 0], chest.clone()), ([9, 9, 9], chest.clone())]));
        assert_eq!(c.blocks.len(), 2);
        assert_eq!(c.entities_before, HashMap::from([([0, 0, 0], chest.clone())]));
        assert_eq!(c.forward_entities(), HashMap::from([([1, 0, 0], chest.clone())]));
        assert_eq!(c.backward_entities(), HashMap::from([([0, 0, 0], chest)]));
    }

    #[test]
    fn queue_hands_out_block_entities_with_their_blocks() {
        let mut q = Queue::default();
        let tag = Tag::Byte(1);
        q.push_with(1, "a", (0..4).map(|i| ([i, 0, 0], 1)).collect(), HashMap::from([([0, 0, 0], tag.clone()), ([3, 0, 0], tag.clone())]));
        let (w, e, done) = q.take_with("a", 2);
        assert_eq!((w.len(), e, done), (2, vec![([0, 0, 0], tag.clone())], vec![]));
        let (_, e, done) = q.take_with("a", 2);
        assert_eq!((e, done), (vec![([3, 0, 0], tag)], vec![1]));
    }

    #[test]
    fn column_runs() {
        let writes = vec![([0, 3, 0], 7), ([0, 1, 0], 7), ([0, 2, 0], 7), ([0, 4, 0], 9), ([1, 1, 0], 7)];
        let (palette, runs) = runs(&writes);
        assert_eq!(palette, vec![7, 9]);
        assert_eq!(
            runs,
            vec![
                Run { x: 0, z: 0, y: 1, height: 3, block: 0 },
                Run { x: 0, z: 0, y: 4, height: 1, block: 1 },
                Run { x: 1, z: 0, y: 1, height: 1, block: 0 },
            ]
        );
    }

    #[test]
    fn queue_spreads_over_ticks() {
        let mut q = Queue::default();
        q.push(1, "a", (0..5).map(|i| ([i, 0, 0], 1)).collect());
        q.push(2, "b", vec![([0, 0, 0], 1)]);
        assert!(q.busy(1) && q.busy(2));
        let (w, done) = q.take("a", 3);
        assert_eq!((w.len(), done), (3, vec![]));
        let (w, done) = q.take("a", 3);
        assert_eq!((w.len(), done), (2, vec![1]));
        assert!(!q.busy(1) && q.busy(2));
        assert_eq!(q.take("b", 10).1, vec![2]);
        assert!(q.is_empty());
    }
}
