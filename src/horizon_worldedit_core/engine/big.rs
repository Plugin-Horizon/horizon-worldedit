//! Edits too big for one go. Up to `SCAN_LIMIT` blocks (10 million) a `//set`, `//replace`, `//walls` or `//faces` runs
//! as before. A bigger plain cuboid (up to `BIG_LIMIT`, one billion) is cut into tiles of 8 x 8 chunks, worked off one
//! after the other, a slice of each tick:
//!
//! * the chunks of the next few tiles are asked for ahead of time (`World::hold_chunks`): an edit that skipped the chunks
//!   nobody had loaded left ragged edges, and the game generates one the save lacks;
//! * a plain fill (one block, or one block replaced by another) is made natively as whole columns
//!   (`World::fill_columns`); everything else is scanned and written block by block, a few columns at a time;
//! * the player is told how far it is, and the server log gets the same lines.
//!
//! Before a batch is written the blocks it overwrites are read and appended to a file (`engine/bighist.rs`), so `//undo`
//! takes such an edit back too, tile by tile. `//undo` while the edit still runs stops it first.

use super::bighist::{batch_budget, learn_ns_per_block, read_old, BigHist, CoolDown, Recorder, Run, FIRST_NS_PER_BLOCK};
use crate::horizon_worldedit_core::edit::BoxStates;
use super::*;
use std::time::{Duration, Instant};

/// The most blocks a sectioned edit may cover.
pub const BIG_LIMIT: u64 = 1_000_000_000;
/// A tile is this many chunks wide in x and z.
pub const TILE_CHUNKS: i32 = 8;
/// About how many blocks one batch of a tile covers (a batch is whole x-rows of the tile, full height).
pub const BATCH_BLOCKS: u64 = 400_000;
/// How many tiles ahead their chunks are asked for (at most 64 chunks each, the game queues 1024 requests).
const PREFETCH_TILES: usize = 4;
/// How often the player is told how far the edit is.
const REPORT_EVERY: Duration = Duration::from_secs(3);
/// A tile whose chunks are not there after this long is skipped (and said so).
const WAIT_LIMIT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub(super) enum BigKind {
    Set,
    Walls,
    Faces,
    Replace(Mask),
}

/// A fill the game can make natively: this block, over the blocks named `only` (or over anything).
#[derive(Debug, Clone)]
struct Native {
    state: StateId,
    only: Option<String>,
}

/// The tile being worked on.
#[derive(Debug)]
struct Current {
    /// The tile's columns inside the selection, and the next x-row of them to do.
    x: (i32, i32),
    z: (i32, i32),
    next_x: i32,
    chunks: Vec<[i32; 2]>,
    ready: bool,
    waiting_since: Option<Instant>,
}

#[derive(Debug)]
pub(super) struct BigJob {
    player: u128,
    dimension: String,
    kind: BigKind,
    region: Cuboid,
    pattern: Pattern,
    salt: u64,
    gmask: Option<Mask>,
    native: Option<Native>,
    /// The tile grid: the first tile's chunk-tile coordinates and how many tiles along x and z.
    first: [i32; 2],
    tiles: [i64; 2],
    /// The tile being worked on, and how many tiles had their chunks asked for.
    next: i64,
    requested: i64,
    current: Option<Current>,
    columns_total: u64,
    columns_done: u64,
    changed: u64,
    skipped_tiles: u64,
    started: Instant,
    last_report: Instant,
    logged_decile: u64,
    /// The old blocks, for `//undo`.
    recorder: Recorder,
    at_ms: i64,
    cool: CoolDown,
    /// Batches are sized to what is left of the tick (no mask looks at a neighbour, so where a batch ends changes nothing);
    /// otherwise every batch is `BATCH_BLOCKS`. And how long a block took lately (ns).
    adaptive: bool,
    ns_per_block: f64,
}

/// `region`'s chunk range as tile coordinates: the first tile and how many tiles along x and z.
fn tile_grid(region: &Cuboid) -> ([i32; 2], [i64; 2]) {
    let t = |c: i32| c.div_euclid(TILE_CHUNKS);
    let (x0, x1) = (t(region.min[0] >> 4), t(region.max[0] >> 4));
    let (z0, z1) = (t(region.min[2] >> 4), t(region.max[2] >> 4));
    ([x0, z0], [i64::from(x1) - i64::from(x0) + 1, i64::from(z1) - i64::from(z0) + 1])
}

impl BigJob {
    fn total(&self) -> i64 {
        self.tiles[0] * self.tiles[1]
    }

    /// Tile `index` (x-major): its columns inside the selection and the chunks they lie in.
    fn tile(&self, index: i64) -> ([i32; 2], [i32; 2], Vec<[i32; 2]>) {
        let (ix, iz) = (index / self.tiles[1], index % self.tiles[1]);
        let span = i64::from(TILE_CHUNKS) * 16;
        let lo = |a: usize, first: i32, i: i64| (i64::from(first) * span + i * span).max(i64::from(self.region.min[a]));
        let hi = |a: usize, first: i32, i: i64| (i64::from(first) * span + (i + 1) * span - 1).min(i64::from(self.region.max[a]));
        let (x0, x1) = (lo(0, self.first[0], ix) as i32, hi(0, self.first[0], ix) as i32);
        let (z0, z1) = (lo(2, self.first[1], iz) as i32, hi(2, self.first[1], iz) as i32);
        let mut chunks = Vec::new();
        for cx in (x0 >> 4)..=(x1 >> 4) {
            for cz in (z0 >> 4)..=(z1 >> 4) {
                chunks.push([cx, cz]);
            }
        }
        ([x0, x1], [z0, z1], chunks)
    }

    /// The columns of the next batch: whole x-rows of the tile, `max_blocks` or fewer blocks (one row at least).
    fn batch(&self, cur: &Current, max_blocks: u64) -> Cuboid {
        let height = (i64::from(self.region.max[1]) - i64::from(self.region.min[1]) + 1).max(1) as u64;
        let row = height * (i64::from(cur.z.1) - i64::from(cur.z.0) + 1) as u64;
        let rows = (max_blocks / row.max(1)).max(1) as i64;
        let last = (i64::from(cur.next_x) + rows - 1).min(i64::from(cur.x.1)) as i32;
        Cuboid { min: [cur.next_x, self.region.min[1], cur.z.0], max: [last, self.region.max[1], cur.z.1] }
    }

    /// The positions of `sub` this kind of edit touches (the block-by-block way).
    fn positions<'a>(&'a self, sub: &'a Cuboid) -> Box<dyn Iterator<Item = Pos> + 'a> {
        let r = &self.region;
        let touches_wall = sub.min[0] == r.min[0] || sub.max[0] == r.max[0] || sub.min[2] == r.min[2] || sub.max[2] == r.max[2];
        match self.kind {
            BigKind::Set | BigKind::Replace(_) => Box::new(sub.positions()),
            BigKind::Walls if touches_wall => Box::new(sub.positions().filter(move |&p| r.is_wall(p))),
            BigKind::Walls => Box::new(std::iter::empty()),
            BigKind::Faces if touches_wall => Box::new(sub.positions().filter(move |&p| r.is_face(p))),
            // Inside the edit only the bottom and top layers are faces.
            BigKind::Faces => {
                let layer = |y: i32| Cuboid { min: [sub.min[0], y, sub.min[2]], max: [sub.max[0], y, sub.max[2]] };
                let mut v: Vec<Pos> = layer(r.min[1]).positions().collect();
                if r.max[1] != r.min[1] {
                    v.extend(layer(r.max[1]).positions());
                }
                Box::new(v.into_iter())
            }
        }
    }

    /// The runs a native fill makes for `sub`: whole columns, or for the faces of the inside the top and the bottom block.
    fn runs(&self, sub: &Cuboid) -> Vec<(i32, i32, i32, u32)> {
        let r = &self.region;
        let height = (i64::from(r.max[1]) - i64::from(r.min[1]) + 1) as u32;
        let mut runs = Vec::new();
        for x in sub.min[0]..=sub.max[0] {
            for z in sub.min[2]..=sub.max[2] {
                let wall = r.is_wall([x, r.min[1], z]);
                match self.kind {
                    BigKind::Set | BigKind::Replace(_) => runs.push((x, z, r.min[1], height)),
                    BigKind::Walls if wall => runs.push((x, z, r.min[1], height)),
                    BigKind::Walls => {}
                    BigKind::Faces if wall => runs.push((x, z, r.min[1], height)),
                    BigKind::Faces => {
                        runs.push((x, z, r.min[1], 1));
                        if height > 1 {
                            runs.push((x, z, r.max[1], 1));
                        }
                    }
                }
            }
        }
        runs
    }

    /// Does one batch of the current tile; how many blocks it wrote.
    fn do_batch(&mut self, world: &mut dyn World, sub: &Cuboid) -> u64 {
        if let Some(native) = self.native.clone() {
            let runs = self.runs(sub);
            // The old blocks go to the history before they are overwritten.
            let old = read_old(world, &runs);
            self.recorder.add(&runs, &old);
            match world.fill_columns(&runs, native.state, native.only.as_deref()) {
                Some(n) => return n,
                // The game refused: the rest goes block by block (what was recorded is the old state all the same).
                None => self.native = None,
            }
        }
        let mut writes: Vec<(Pos, StateId)> = Vec::new();
        let mut olds: Vec<StateId> = Vec::new();
        // Every block of the batch is looked at: read them in one go where the game can (nothing is written before the end).
        let known = match self.kind {
            BigKind::Set | BigKind::Replace(_) => BoxStates::read(&*world, sub),
            BigKind::Walls | BigKind::Faces => None,
        };
        for p in self.positions(sub) {
            let old = match &known {
                Some(k) => k.read_or(&*world, p),
                None => world.get(p),
            };
            let Some(old) = old else { continue };
            if let BigKind::Replace(mask) = &self.kind {
                if !mask.hits_at(&*world, p, old) {
                    continue;
                }
            }
            let new = self.pattern.pick_with(&*world, self.salt, p);
            if new == old {
                continue;
            }
            if let Some(g) = &self.gmask {
                if !g.hits_at(&*world, p, old) {
                    continue;
                }
            }
            writes.push((p, new));
            olds.push(old);
        }
        let attached = crate::horizon_worldedit_core::pattern::take_pending_nbt();
        let n = writes.len() as u64;
        if n > 0 {
            let runs: Vec<Run> = writes.iter().map(|&(p, _)| (p[0], p[2], p[1], 1)).collect();
            self.recorder.add(&runs, &olds);
            world.write(&writes);
            if !attached.is_empty() {
                let written: std::collections::HashSet<Pos> = writes.iter().map(|(p, _)| *p).collect();
                load_entities(world, attached.into_iter().filter(|(p, _)| written.contains(p)).collect());
            }
        }
        n
    }

    fn recorder_file(&self) -> &Path {
        self.recorder.file()
    }

    fn percent(&self) -> u64 {
        100 * self.columns_done / self.columns_total.max(1)
    }

    /// Works for a slice of a tick: asks for chunks ahead, waits for the current tile's chunks, does batches. True when
    /// the whole edit is done.
    fn advance(&mut self, world: &mut dyn World, deadline: Instant, lines: &mut Vec<String>) -> bool {
        self.cool.tick(world);
        loop {
            if self.next >= self.total() {
                return self.cool.is_empty();
            }
            while self.requested < self.total() && self.requested < self.next + PREFETCH_TILES as i64 {
                let (_, _, chunks) = self.tile(self.requested);
                world.hold_chunks(&chunks);
                self.requested += 1;
            }
            if self.current.is_none() {
                let (x, z, chunks) = self.tile(self.next);
                self.current = Some(Current { x: (x[0], x[1]), z: (z[0], z[1]), next_x: x[0], chunks, ready: false, waiting_since: None });
            }
            let mut cur = self.current.take().expect("set above");
            if !cur.ready {
                if world.chunks_ready(&cur.chunks) {
                    cur.ready = true;
                } else if cur.waiting_since.get_or_insert_with(Instant::now).elapsed() > WAIT_LIMIT {
                    lines.push(format!("big edit: tile {} of {} skipped, its chunks did not load in {} s", self.next + 1, self.total(), WAIT_LIMIT.as_secs()));
                    self.columns_done += (i64::from(cur.x.1 - cur.x.0 + 1) * i64::from(cur.z.1 - cur.z.0 + 1)) as u64;
                    self.skipped_tiles += 1;
                    world.release_chunks(&cur.chunks);
                    self.next += 1;
                    continue;
                } else {
                    self.current = Some(cur);
                    return false;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                self.current = Some(cur);
                return false;
            }
            let budget = if self.adaptive { batch_budget(deadline - now, self.ns_per_block, BATCH_BLOCKS) } else { BATCH_BLOCKS };
            let sub = self.batch(&cur, budget);
            let wrote = self.do_batch(world, &sub);
            self.ns_per_block = learn_ns_per_block(self.ns_per_block, now.elapsed(), sub.volume());
            self.changed += wrote;
            self.columns_done += (i64::from(sub.max[0] - sub.min[0] + 1) * i64::from(cur.z.1 - cur.z.0 + 1)) as u64;
            cur.next_x = sub.max[0] + 1;
            if cur.next_x > cur.x.1 {
                self.recorder.flush();
                self.cool.add(world, cur.chunks);
                self.next += 1;
            } else {
                self.current = Some(cur);
            }
        }
    }

    /// Gives back every chunk still held (the edit was stopped).
    fn release_all(&mut self, world: &mut dyn World) {
        self.recorder.flush();
        self.cool.release_all(world);
        for i in self.next..self.requested {
            let (_, _, chunks) = self.tile(i);
            world.release_chunks(&chunks);
        }
        self.current = None;
        self.requested = self.next;
    }
}

impl Engine {
    pub(super) fn big_busy(&self, player: u128) -> bool {
        self.big.iter().any(|j| j.player == player) || self.big_undo.iter().any(|u| u.player == player)
    }

    /// Sectioned edits take a plain cuboid: a shaped selection is listed block by block and keeps the one-go limit.
    pub(super) fn big_needs_plain_cuboid(&mut self, actor: &Actor, c: &Cuboid) -> Result<(), String> {
        if self.shape_of(actor).is_some() {
            return Err(format!("The selection is {} blocks; a shaped selection handles at most {} in one edit", c.volume(), self.one_go));
        }
        Ok(())
    }

    /// Starts a sectioned edit of the plain cuboid `region`.
    pub(super) fn start_big(&mut self, world: &mut dyn World, actor: &Actor, kind: BigKind, region: Cuboid, pattern: Pattern) -> R {
        if actor.inventory.is_some() {
            return Err(format!("The selection is {} blocks; with use-inventory one edit handles at most {}", region.volume(), self.one_go));
        }
        let gmask = match self.sessions.get(actor.uuid).global_mask.clone() {
            Some(text) => Some(Mask::parse(world, &text, None)?),
            None => None,
        };
        let history_file = self.new_history_file()?;
        let salt = self.salt(actor);
        // What the game can fill natively: one plain block, over everything or over one plain block.
        let only = match &kind {
            BigKind::Replace(mask) => mask.plain_block().map(|n| Some(n.to_owned())),
            _ => Some(None),
        };
        let native = match (pattern.as_single(), only, &gmask) {
            (Some(state), Some(only), None) if world.fill_columns(&[], state, None).is_some() => Some(Native { state, only }),
            _ => None,
        };
        let (first, tiles) = tile_grid(&region);
        let neighbours = matches!(&kind, BigKind::Replace(mask) if mask.reads_neighbours()) || gmask.as_ref().is_some_and(Mask::reads_neighbours);
        let size = |a: usize| (i64::from(region.max[a]) - i64::from(region.min[a]) + 1) as u64;
        let (volume, columns_total) = (region.volume(), size(0) * size(2));
        let job = BigJob {
            player: actor.uuid,
            dimension: actor.dimension.clone(),
            kind,
            region,
            pattern,
            salt,
            gmask,
            native,
            first,
            tiles,
            next: 0,
            requested: 0,
            current: None,
            columns_total,
            columns_done: 0,
            changed: 0,
            skipped_tiles: 0,
            started: Instant::now(),
            last_report: Instant::now(),
            logged_decile: 0,
            recorder: Recorder::new(history_file),
            at_ms: self.now_ms,
            cool: CoolDown::default(),
            adaptive: !neighbours,
            ns_per_block: FIRST_NS_PER_BLOCK,
        };
        let (total, fast) = (job.total(), job.native.is_some());
        self.log_lines.push(format!("big edit of {} started: {volume} blocks, {total} tiles, {}", actor.name, if fast { "native fill" } else { "block by block" }));
        self.big.push(job);
        Ok(vec![format!("Big edit started: {volume} blocks in {total} tiles of {TILE_CHUNKS}x{TILE_CHUNKS} chunks. Progress follows here; //undo stops it, and again takes back what was written.")])
    }

    /// `//undo` while a big edit runs stops it; what it wrote can be undone with the next `//undo`.
    pub(super) fn stop_big(&mut self, world: &mut dyn World, player: u128) -> Option<String> {
        if let Some(line) = self.stop_big_undo(world, player) {
            return Some(line);
        }
        let at = self.big.iter().position(|j| j.player == player)?;
        let mut job = self.big.remove(at);
        job.release_all(world);
        self.log_lines.push(format!("big edit stopped at {}%, {} blocks changed", job.percent(), job.changed));
        let undoable = self.finish_history(player, &job);
        Some(format!(
            "Stopped the big edit at {}% ({} blocks changed so far). {}",
            job.percent(),
            job.changed,
            if undoable { "//undo again takes back what was written." } else { "It cannot be undone." }
        ))
    }

    /// Keeps the history of `job` for `//undo`; false when there is none to keep.
    fn finish_history(&mut self, player: u128, job: &BigJob) -> bool {
        if job.recorder.failed {
            self.log_lines.push("big edit: the undo history could not be written".into());
            return false;
        }
        if job.recorder.blocks == 0 {
            return false;
        }
        let hist = BigHist { file: job.recorder_file().to_path_buf(), at_ms: job.at_ms, dimension: job.dimension.clone(), blocks: job.recorder.blocks };
        self.keep_history(player, hist);
        true
    }

    /// Works on the big edits of `dimension` for a slice of this tick.
    pub(super) fn tick_big(&mut self, world: &mut dyn World, dimension: &str) {
        // How long one tick may spend on big edits and their undos (`big_edit_tick_ms`).
        let deadline = Instant::now() + Duration::from_millis(self.config.big_edit_tick_ms);
        let mut i = 0;
        while i < self.big.len() {
            if self.big[i].dimension != dimension {
                i += 1;
                continue;
            }
            let mut lines = Vec::new();
            let finished = self.big[i].advance(world, deadline, &mut lines);
            self.log_lines.append(&mut lines);
            let job = &mut self.big[i];
            if finished {
                job.recorder.flush();
                let secs = job.started.elapsed().as_secs_f64();
                let skipped = if job.skipped_tiles > 0 { format!(", {} tiles skipped", job.skipped_tiles) } else { String::new() };
                let player = job.player;
                let mut line = format!("Operation completed ({} blocks affected) in {secs:.1} s{skipped}", job.changed);
                self.log_lines.push(format!("big edit done: {} blocks in {secs:.1} s{skipped}", job.changed));
                let job = self.big.remove(i);
                if !self.finish_history(player, &job) {
                    line.push_str(" (no //undo for this edit)");
                }
                self.outbox.push((player, line));
                continue;
            }
            let decile = job.percent() / 10;
            if decile > job.logged_decile {
                job.logged_decile = decile;
                self.log_lines.push(format!("big edit {}%: {} blocks changed, {:.0} s", job.percent(), job.changed, job.started.elapsed().as_secs_f64()));
            }
            if job.last_report.elapsed() >= REPORT_EVERY {
                job.last_report = Instant::now();
                let line = format!("Big edit {}% ({} blocks changed so far)", job.percent(), job.changed);
                self.outbox.push((job.player, line));
            }
            i += 1;
        }
        self.tick_big_undo(world, dimension, deadline);
    }

    /// Whether `tick` has anything to do: queued writes, a big edit or a big undo. When not, the glue need not build its view
    /// of the level for the tick.
    pub fn has_tick_work(&self) -> bool {
        !self.queue.is_empty() || !self.big.is_empty() || !self.big_undo.is_empty()
    }

    /// The chat lines the glue still has to deliver, by player.
    pub fn take_messages(&mut self) -> Vec<(u128, String)> {
        std::mem::take(&mut self.outbox)
    }

    /// The lines for the server log.
    pub fn take_log_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log_lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(region: Cuboid) -> BigJob {
        let (first, tiles) = tile_grid(&region);
        BigJob {
            player: 1,
            dimension: String::new(),
            kind: BigKind::Set,
            region,
            pattern: Pattern::single(0, "air"),
            salt: 0,
            gmask: None,
            native: None,
            first,
            tiles,
            next: 0,
            requested: 0,
            current: None,
            columns_total: 0,
            columns_done: 0,
            changed: 0,
            skipped_tiles: 0,
            started: Instant::now(),
            last_report: Instant::now(),
            logged_decile: 0,
            recorder: Recorder::new(PathBuf::new()),
            at_ms: 0,
            cool: CoolDown::default(),
            adaptive: true,
            ns_per_block: FIRST_NS_PER_BLOCK,
        }
    }

    #[test]
    fn tiles_cover_every_column_and_chunk_once() {
        for (min, max) in [([0, 0, 0], [99, 9, 99]), ([-300, -3, 7], [5, 60, 400]), ([-7, 0, -9], [30, 20, 41]), ([127, 0, 127], [128, 5, 128])] {
            let region = Cuboid { min, max };
            let job = job(region);
            let (mut columns, mut chunks) = (0i64, std::collections::HashSet::new());
            for i in 0..job.total() {
                let (x, z, c) = job.tile(i);
                assert!(x[0] >= min[0] && x[1] <= max[0] && z[0] >= min[2] && z[1] <= max[2], "{x:?} {z:?}");
                columns += i64::from(x[1] - x[0] + 1) * i64::from(z[1] - z[0] + 1);
                for chunk in c {
                    assert!(chunks.insert(chunk), "chunk {chunk:?} in two tiles");
                }
            }
            let want = (i64::from(max[0] - min[0]) + 1) * (i64::from(max[2] - min[2]) + 1);
            assert_eq!(columns, want, "{min:?}..{max:?}");
        }
    }

    #[test]
    fn batches_walk_the_tile_row_by_row() {
        let region = Cuboid { min: [0, 0, 0], max: [127, 255, 127] };
        let job = job(region);
        let (x, z, chunks) = job.tile(0);
        let mut cur = Current { x: (x[0], x[1]), z: (z[0], z[1]), next_x: x[0], chunks, ready: true, waiting_since: None };
        let mut rows = 0;
        while cur.next_x <= cur.x.1 {
            let b = job.batch(&cur, BATCH_BLOCKS);
            assert_eq!(b.min[0], cur.next_x);
            rows += b.max[0] - b.min[0] + 1;
            cur.next_x = b.max[0] + 1;
        }
        assert_eq!(rows, 128);
    }
}
