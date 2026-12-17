//! The undo history of a big edit (`engine/big.rs`), kept on disk. A big edit changes far more blocks than fit in memory,
//! so before each batch the blocks it will overwrite are read and appended to one file per edit, a record per tile:
//! the runs `(x, z, y, height)` the edit wrote and the old block states along them, run-length coded and deflated.
//! `//undo` plays the file back (`BigUndo`) tile by tile, asking for the chunks first as the edit itself does.

use super::*;
use crate::horizon_worldedit_core::world::UNKNOWN_STATE;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// `(x, z, y, height)`: a column piece.
pub type Run = (i32, i32, i32, u32);

/// How many records are read ahead (and their chunks held) while one is written back.
const READ_AHEAD: usize = 4;
/// About how many blocks one write back covers.
const UNDO_BATCH_BLOCKS: u64 = 400_000;
const WAIT_LIMIT: Duration = Duration::from_secs(120);
const REPORT_EVERY: Duration = Duration::from_secs(3);

/// What a block is guessed to cost before a big edit or undo has measured it (ns): about what a block by block write costs
/// in game, so the first batch does not overrun the tick.
pub(super) const FIRST_NS_PER_BLOCK: f64 = 200.0;

/// How many blocks the next batch may cover: what fits in `left` at the measured speed, at least one, at most `max`.
pub(super) fn batch_budget(left: Duration, ns_per_block: f64, max: u64) -> u64 {
    let fit = left.as_nanos() as f64 / ns_per_block.max(1.0);
    (fit as u64).clamp(1, max)
}

/// The speed estimate after a batch of `blocks` took `took`: the mean of the last estimate and this batch's speed.
pub(super) fn learn_ns_per_block(last: f64, took: Duration, blocks: u64) -> f64 {
    if blocks == 0 {
        return last;
    }
    let now = took.as_nanos() as f64 / blocks as f64;
    ((last + now) / 2.0).max(1.0)
}

/// A finished (or stopped) big edit the player can undo.
#[derive(Debug, Clone)]
pub(super) struct BigHist {
    pub file: PathBuf,
    pub at_ms: i64,
    pub dimension: String,
    pub blocks: u64,
}

/// One tile's worth of old blocks, collected while the tile is edited.
#[derive(Debug, Default)]
pub(super) struct Recorder {
    file: PathBuf,
    runs: Vec<Run>,
    /// The old states along `runs`, run-length coded.
    old: Vec<(StateId, u32)>,
    /// Blocks recorded in total (flushed ones included).
    pub blocks: u64,
    /// The file could not be written: the edit goes on, but cannot be undone.
    pub failed: bool,
}

impl Recorder {
    pub fn new(file: PathBuf) -> Self {
        Self { file, ..Default::default() }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Adds runs and the states they held before.
    pub fn add(&mut self, runs: &[Run], old: &[StateId]) {
        debug_assert_eq!(runs.iter().map(|r| r.3 as usize).sum::<usize>(), old.len());
        // A run that goes on where the last one ended (the next block up the same column) lengthens it: an edit written
        // block by block records one run per column piece, not one per block.
        for &r in runs {
            match self.runs.last_mut() {
                Some(last) if last.0 == r.0 && last.1 == r.1 && i64::from(last.2) + i64::from(last.3) == i64::from(r.2) && last.3.checked_add(r.3).is_some() => last.3 += r.3,
                _ => self.runs.push(r),
            }
        }
        for &s in old {
            match self.old.last_mut() {
                Some((last, n)) if *last == s && *n < u32::MAX => *n += 1,
                _ => self.old.push((s, 1)),
            }
        }
        self.blocks += old.len() as u64;
    }

    /// Appends what was collected as one record.
    pub fn flush(&mut self) {
        if self.runs.is_empty() || self.failed {
            self.runs.clear();
            self.old.clear();
            return;
        }
        let record = encode(&self.runs, &self.old);
        self.runs.clear();
        self.old.clear();
        let written = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).and_then(|mut f| {
            f.write_all(&(record.len() as u32).to_le_bytes())?;
            f.write_all(&record)
        });
        if written.is_err() {
            self.failed = true;
        }
    }
}

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// `runs` and the run-length coded old states as one deflated record.
fn encode(runs: &[Run], old: &[(StateId, u32)]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(runs.len() * 16 + old.len() * 8 + 8);
    put(&mut raw, runs.len() as u32);
    for &(x, z, y, h) in runs {
        put(&mut raw, x as u32);
        put(&mut raw, z as u32);
        put(&mut raw, y as u32);
        put(&mut raw, h);
    }
    put(&mut raw, old.len() as u32);
    for &(s, n) in old {
        put(&mut raw, s);
        put(&mut raw, n);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw).expect("writing to memory");
    enc.finish().expect("writing to memory")
}

/// What `encode` made: the runs and the old states along them.
fn decode(bytes: &[u8]) -> Option<(Vec<Run>, Vec<(StateId, u32)>)> {
    let mut raw = Vec::new();
    ZlibDecoder::new(bytes).read_to_end(&mut raw).ok()?;
    let mut at = 0usize;
    let mut next = || -> Option<u32> {
        let v = u32::from_le_bytes(raw.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        Some(v)
    };
    let n = next()? as usize;
    let mut runs = Vec::with_capacity(n);
    for _ in 0..n {
        runs.push((next()? as i32, next()? as i32, next()? as i32, next()?));
    }
    let m = next()? as usize;
    let mut old = Vec::with_capacity(m);
    for _ in 0..m {
        old.push((next()?, next()?));
    }
    Some((runs, old))
}

/// The pieces to write back: every run cut where the old state changes, without the blocks that could not be read.
fn segments(runs: &[Run], old: &[(StateId, u32)]) -> Vec<(i32, i32, i32, u32, StateId)> {
    let mut out = Vec::new();
    let mut at = old.iter();
    let mut left = (0u32, 0u32);
    for &(x, z, y, h) in runs {
        let mut done = 0u32;
        while done < h {
            if left.1 == 0 {
                let Some(&(s, n)) = at.next() else { return out };
                left = (s, n);
            }
            let take = left.1.min(h - done);
            if left.0 != UNKNOWN_STATE {
                out.push((x, z, y + done as i32, take, left.0));
            }
            left.1 -= take;
            done += take;
        }
    }
    out
}

/// The chunks the columns of `runs` lie in.
fn chunks_of(runs: &[Run]) -> Vec<[i32; 2]> {
    let set: std::collections::BTreeSet<[i32; 2]> = runs.iter().map(|&(x, z, _, _)| [x >> 4, z >> 4]).collect();
    set.into_iter().collect()
}

/// The old blocks along `runs`: read in bulk where the game can, else one by one.
pub(super) fn read_old(world: &mut dyn World, runs: &[Run]) -> Vec<StateId> {
    if let Some(v) = world.read_runs(runs) {
        return v;
    }
    let mut out = Vec::new();
    for &(x, z, y, h) in runs {
        for y in y..y + h as i32 {
            out.push(world.get([x, y, z]).unwrap_or(UNKNOWN_STATE));
        }
    }
    out
}

/// Writes pieces back: in bulk where the game can, else one block at a time.
fn write_back(world: &mut dyn World, segments: &[(i32, i32, i32, u32, StateId)]) -> u64 {
    if let Some(n) = world.write_runs(segments) {
        return n;
    }
    let mut writes: Vec<(Pos, StateId)> = Vec::new();
    for &(x, z, y, h, s) in segments {
        for y in y..y + h as i32 {
            if world.get([x, y, z]).is_some_and(|old| old != s) {
                writes.push(([x, y, z], s));
            }
        }
    }
    world.write(&writes) as u64
}

/// How many ticks a finished tile's chunks stay held after their light was asked for: the light jobs run at the level's next
/// light updates and need the chunks (and their ring) loaded.
const COOL_TICKS: u32 = 30;

#[derive(Debug)]
struct Cooling {
    chunks: Vec<[i32; 2]>,
    ring: Vec<[i32; 2]>,
    relit: bool,
    ticks: u32,
}

/// The finished tiles whose light is being redone: one central place for the light of every big edit and undo.
#[derive(Debug, Default)]
pub(super) struct CoolDown {
    list: VecDeque<Cooling>,
}

impl CoolDown {
    /// A tile is written: its chunks stay held (with the ring of neighbours the light needs) until the light is done.
    pub fn add(&mut self, world: &mut dyn World, chunks: Vec<[i32; 2]>) {
        let own: std::collections::BTreeSet<[i32; 2]> = chunks.iter().copied().collect();
        let mut ring = std::collections::BTreeSet::new();
        for &[x, z] in &chunks {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let c = [x + dx, z + dz];
                    if !own.contains(&c) {
                        ring.insert(c);
                    }
                }
            }
        }
        let ring: Vec<[i32; 2]> = ring.into_iter().collect();
        world.hold_chunks(&ring);
        self.list.push_back(Cooling { chunks, ring, relit: false, ticks: 0 });
    }

    /// Once a tick: asks for the light of what is not asked yet (in order; a full light queue waits for the next tick),
    /// lets the asked ones cool, gives back the cooled ones.
    pub fn tick(&mut self, world: &mut dyn World) {
        for c in self.list.iter_mut() {
            if !c.relit {
                if !world.relight_chunks(&c.chunks) {
                    break;
                }
                c.relit = true;
            }
            c.ticks += 1;
        }
        while self.list.front().is_some_and(|c| c.relit && c.ticks >= COOL_TICKS) {
            let c = self.list.pop_front().expect("checked");
            world.release_chunks(&c.chunks);
            world.release_chunks(&c.ring);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Gives everything back (the edit was stopped): the light of what was written is asked for first.
    pub fn release_all(&mut self, world: &mut dyn World) {
        for c in self.list.drain(..) {
            if !c.relit {
                let _ = world.relight_chunks(&c.chunks);
            }
            world.release_chunks(&c.chunks);
            world.release_chunks(&c.ring);
        }
    }
}

/// A record read ahead: its pieces and the chunks held for it.
struct Loaded {
    segments: Vec<(i32, i32, i32, u32, StateId)>,
    chunks: Vec<[i32; 2]>,
    cursor: usize,
    ready: bool,
    waiting_since: Option<Instant>,
}

/// An `//undo` of a big edit, played back over the next ticks.
pub(super) struct BigUndo {
    pub player: u128,
    pub dimension: String,
    file: PathBuf,
    bytes: std::io::BufReader<std::fs::File>,
    size: u64,
    read: u64,
    queue: VecDeque<Loaded>,
    cool: CoolDown,
    restored: u64,
    skipped: u64,
    started: Instant,
    last_report: Instant,
    logged_decile: u64,
    /// How long one block took to write back lately (ns): a batch is sized to what is left of the tick's budget.
    ns_per_block: f64,
}

impl BigUndo {
    pub fn open(player: u128, hist: &BigHist) -> std::io::Result<Self> {
        let f = std::fs::File::open(&hist.file)?;
        let size = f.metadata()?.len();
        Ok(Self {
            player,
            dimension: hist.dimension.clone(),
            file: hist.file.clone(),
            bytes: std::io::BufReader::new(f),
            size,
            read: 0,
            queue: VecDeque::new(),
            cool: CoolDown::default(),
            restored: 0,
            skipped: 0,
            started: Instant::now(),
            last_report: Instant::now(),
            logged_decile: 0,
            ns_per_block: FIRST_NS_PER_BLOCK,
        })
    }

    fn percent(&self) -> u64 {
        100 * self.read / self.size.max(1)
    }

    /// The next record of the file, None at its end.
    fn next_record(&mut self) -> Option<(Vec<Run>, Vec<(StateId, u32)>)> {
        let mut len = [0u8; 4];
        self.bytes.read_exact(&mut len).ok()?;
        let n = u32::from_le_bytes(len) as usize;
        let mut buf = vec![0u8; n];
        self.bytes.read_exact(&mut buf).ok()?;
        self.read += 4 + n as u64;
        decode(&buf)
    }

    /// Works for a slice of a tick; true when everything is written back.
    pub fn advance(&mut self, world: &mut dyn World, deadline: Instant, lines: &mut Vec<String>) -> bool {
        self.cool.tick(world);
        loop {
            while self.queue.len() < READ_AHEAD {
                let Some((runs, old)) = self.next_record() else { break };
                let chunks = chunks_of(&runs);
                world.hold_chunks(&chunks);
                self.queue.push_back(Loaded { segments: segments(&runs, &old), chunks, cursor: 0, ready: false, waiting_since: None });
            }
            let Some(front) = self.queue.front_mut() else { return self.cool.is_empty() };
            if !front.ready {
                if world.chunks_ready(&front.chunks) {
                    front.ready = true;
                } else if front.waiting_since.get_or_insert_with(Instant::now).elapsed() > WAIT_LIMIT {
                    lines.push("big undo: a tile skipped, its chunks did not load".into());
                    world.release_chunks(&front.chunks);
                    self.skipped += 1;
                    self.queue.pop_front();
                    continue;
                } else {
                    return false;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let budget = batch_budget(deadline - now, self.ns_per_block, UNDO_BATCH_BLOCKS);
            let mut end = front.cursor;
            let mut blocks = 0u64;
            while end < front.segments.len() && blocks < budget {
                blocks += u64::from(front.segments[end].3);
                end += 1;
            }
            self.restored += write_back(world, &front.segments[front.cursor..end]);
            self.ns_per_block = learn_ns_per_block(self.ns_per_block, now.elapsed(), blocks);
            front.cursor = end;
            if front.cursor >= front.segments.len() {
                let done = self.queue.pop_front().expect("front");
                self.cool.add(world, done.chunks);
            }
        }
    }

    /// Gives back every chunk still held.
    fn release_all(&mut self, world: &mut dyn World) {
        for l in self.queue.drain(..) {
            world.release_chunks(&l.chunks);
        }
        self.cool.release_all(world);
    }
}

impl Engine {
    /// Where the big histories live (`plugins/WorldEdit/bighistory`).
    pub(super) fn set_big_dir(&mut self, env: &Env) {
        self.big_dir = match env.schematics_dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.join("bighistory"),
            _ => std::env::temp_dir().join("worldedit-bighistory"),
        };
    }

    /// A fresh file for the history of a big edit. Files are named by process and engine, so the first time the folder is
    /// used the files of earlier runs go (the index of the histories is in memory only: they could never be undone).
    pub(super) fn new_history_file(&mut self) -> Result<PathBuf, String> {
        static NEXT_ENGINE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let pid = std::process::id();
        std::fs::create_dir_all(&self.big_dir).map_err(|e| format!("Could not make the undo history folder: {e}"))?;
        if !self.big_cleaned {
            self.big_cleaned = true;
            self.big_engine = NEXT_ENGINE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Ok(entries) = std::fs::read_dir(&self.big_dir) {
                for e in entries.flatten() {
                    if !e.file_name().to_string_lossy().starts_with(&format!("{pid}-")) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
        self.big_seq += 1;
        let file = self.big_dir.join(format!("{pid}-{}-{}.hist", self.big_engine, self.big_seq));
        std::fs::File::create(&file).map_err(|e| format!("Could not make the undo history file: {e}"))?;
        Ok(file)
    }

    /// Remembers a finished big edit for `//undo`; the oldest beyond `history.size` go.
    pub(super) fn keep_history(&mut self, player: u128, hist: BigHist) {
        let size = self.config.history_size.max(1);
        let list = self.big_hist.entry(player).or_default();
        list.push(hist);
        while list.len() > size {
            let old = list.remove(0);
            let _ = std::fs::remove_file(old.file);
        }
    }

    /// `//clearhistory`: the big edits' files go too.
    pub(super) fn drop_big_history(&mut self, player: u128) {
        for h in self.big_hist.remove(&player).unwrap_or_default() {
            let _ = std::fs::remove_file(h.file);
        }
    }

    /// Whether the player's newest edit is a big one (else the ordinary history has it).
    pub(super) fn big_is_newest(&mut self, player: u128) -> bool {
        let Some(big) = self.big_hist.get(&player).and_then(|l| l.last()).map(|h| h.at_ms) else { return false };
        match self.sessions.get(player).undo.back() {
            Some(c) => big >= c.at_ms,
            None => true,
        }
    }

    /// Starts the undo of the player's newest big edit.
    pub(super) fn start_big_undo(&mut self, actor: &Actor) -> R {
        let hist = self.big_hist.get_mut(&actor.uuid).and_then(|l| l.pop()).ok_or("Nothing left to undo.")?;
        if hist.dimension != actor.dimension {
            let dim = hist.dimension.clone();
            self.big_hist.entry(actor.uuid).or_default().push(hist);
            return Err(format!("That edit was made in {dim}: go there to undo"));
        }
        let undo = BigUndo::open(actor.uuid, &hist).map_err(|e| format!("Could not read the undo history: {e}"))?;
        self.log_lines.push(format!("big undo of {} started: {} blocks", actor.name, hist.blocks));
        self.big_undo.push(undo);
        Ok(vec![format!("Big undo started: {} blocks. Progress follows here.", hist.blocks)])
    }

    /// Works on the big undos of `dimension` for a slice of this tick.
    pub(super) fn tick_big_undo(&mut self, world: &mut dyn World, dimension: &str, deadline: Instant) {
        let mut i = 0;
        while i < self.big_undo.len() {
            if self.big_undo[i].dimension != dimension {
                i += 1;
                continue;
            }
            let mut lines = Vec::new();
            let finished = self.big_undo[i].advance(world, deadline, &mut lines);
            self.log_lines.append(&mut lines);
            let u = &mut self.big_undo[i];
            if finished {
                let secs = u.started.elapsed().as_secs_f64();
                let skipped = if u.skipped > 0 { format!(", {} tiles skipped", u.skipped) } else { String::new() };
                self.log_lines.push(format!("big undo done: {} blocks in {secs:.1} s{skipped}", u.restored));
                self.outbox.push((u.player, format!("Undid the big edit ({} blocks restored) in {secs:.1} s{skipped}", u.restored)));
                let _ = std::fs::remove_file(&u.file);
                self.big_undo.remove(i);
                continue;
            }
            let decile = u.percent() / 10;
            if decile > u.logged_decile {
                u.logged_decile = decile;
                self.log_lines.push(format!("big undo {}%: {} blocks restored", u.percent(), u.restored));
            }
            if u.last_report.elapsed() >= REPORT_EVERY {
                u.last_report = Instant::now();
                self.outbox.push((u.player, format!("Big undo {}% ({} blocks restored so far)", u.percent(), u.restored)));
            }
            i += 1;
        }
    }

    /// Stops a running big undo of the player (what is restored stays restored).
    pub(super) fn stop_big_undo(&mut self, world: &mut dyn World, player: u128) -> Option<String> {
        let at = self.big_undo.iter().position(|u| u.player == player)?;
        let mut u = self.big_undo.remove(at);
        u.release_all(world);
        let _ = std::fs::remove_file(&u.file);
        Some(format!("Stopped the big undo at {}% ({} blocks restored; the rest cannot be undone now).", u.percent(), u.restored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_round_trips_and_cuts_where_the_state_changes() {
        let runs: Vec<Run> = vec![(0, 0, 0, 4), (1, 0, 2, 3)];
        let old = vec![(7, 3), (9, 1), (UNKNOWN_STATE, 2), (7, 1)];
        let (r, o) = decode(&encode(&runs, &old)).unwrap();
        assert_eq!((&r, &o), (&runs, &old));
        // Run 1 is 7,7,7,9; run 2 is unknown,unknown,7.
        assert_eq!(segments(&r, &o), vec![(0, 0, 0, 3, 7), (0, 0, 3, 1, 9), (1, 0, 4, 1, 7)]);
        assert_eq!(chunks_of(&[(0, 0, 0, 1), (17, -1, 0, 1), (3, 3, 0, 1)]), vec![[0, 0], [1, -1]]);
    }
}
