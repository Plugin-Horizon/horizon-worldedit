//! What WorldEdit keeps for each player: the selection, the clipboard, the edit history and the
//! brushes bound to items. Kept by UUID, so builders on one server never share a selection, a
//! clipboard or an `//undo`.

use crate::horizon_worldedit_core::clipboard::Clipboard;
use crate::horizon_worldedit_core::edit::Change;
use crate::horizon_worldedit_core::pattern::Pattern;
use crate::horizon_worldedit_core::region::Cuboid;
use crate::horizon_worldedit_core::world::Pos;
use std::collections::{BTreeMap, HashMap, VecDeque};

/// A player's UUID from a file name, as WorldEdit writes it (`8-4-4-4-12` hex digits, dashes optional).
pub fn uuid_from_stem(stem: &str) -> Option<u128> {
    let digits: String = stem.chars().filter(|c| *c != '-').collect();
    if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u128::from_str_radix(&digits, 16).ok()
}

/// `useServerCUI` of a player's session file (`plugins/WorldEdit/sessions/<uuid>.json`). Missing means WorldEdit's
/// default, on. A file that is not JSON is an error; the other keys (wand items) are not read.
pub fn use_server_cui(text: &str) -> Result<bool, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "not JSON".to_string())?;
    Ok(value.get("useServerCUI").and_then(serde_json::Value::as_bool).unwrap_or(true))
}

#[derive(Clone, Debug, PartialEq)]
pub enum BrushShape {
    Sphere { radius: f64, hollow: bool },
    Cylinder { radius: f64, height: i32, hollow: bool },
    Smooth { radius: f64, iterations: u32 },
    /// `/brush splatter <pattern> [radius] [decay]` (`SplatterBrush`).
    Splatter { radius: f64, decay: i32 },
    /// `/brush gravity [radius] [-h height]` (`GravityBrush`); `height` is the `-h` offset.
    Gravity { radius: f64, height: Option<i32> },
    /// `/brush set|raise|lower <sphere|cylinder|cuboid> [radius] ...` (operation brushes). `kind`: 0 set, 1 raise, 2 lower;
    /// `shape`: 0 sphere, 1 cylinder, 2 cuboid. `fill`: the pattern of `set` (the operation's own, not `/material`).
    Region { kind: u8, shape: u8, radius: f64, fill: Option<Pattern> },
    /// `/brush snow <sphere|cylinder|cuboid> [radius] [-s]` (`ApplyLayer` with `Snow`).
    Snow { shape: u8, radius: f64, stack: bool },
    /// `/brush morph|erode|dilate` (`MorphBrush`): faces and iterations of the erode and the dilate pass.
    Morph { radius: f64, min_erode: i32, erode_iter: i32, min_dilate: i32, dilate_iter: i32 },
    /// `/brush butcher [radius] [-pngabtfrw]`: `flags` are `brushes::butcher_flags`, already cut to what the player may.
    Butcher { radius: f64, flags: u8 },
    /// `/brush heightmap <image> [radius] [intensity] [-efr]` (`ImageHeightmapBrush`).
    Heightmap { image: std::sync::Arc<crate::horizon_worldedit_core::heightmap::HeightImage>, radius: f64, intensity: f64, erase: bool, flatten: bool, randomize: bool },
    /// `/brush snowsmooth [radius] [iterations] [-l layers] [-m mask]`: `mask` is the height map's filter (`-m`),
    /// not the `/mask` of the brush.
    SnowSmooth { radius: f64, iterations: u32, layers: i32, mask: Option<String> },
    /// `/brush clipboard [-a -v -o -m mask]`: the clipboard as it was when the brush was equipped (WorldEdit keeps
    /// the holder, not a copy of it later). `structure_void`: `-v`, paste structure voids too.
    Paste { clip: Clipboard, ignore_air: bool, use_origin: bool, structure_void: bool, mask: Option<String>, entities: bool, biomes: bool },
    /// `/brush forest|feature|biome <shape> [radius] [density] <type>` (`kind` 0, 1, 2; `shape` as `Region`): `arg` is the
    /// tree type, the feature id or the biome; `density` in percent; `column` is `-c` of the biome brush (the whole height).
    Terrain { kind: u8, shape: u8, radius: f64, density: f64, arg: String, column: bool },
    /// `/brush apply|paint <shape> <radius> [density] forest|item|set` (`ApplyBrushCommands`, `PaintBrushCommands`): `paint` acts on
    /// the ground of a share (`density`, percent) of the shape's columns, apply on every block of the shape.
    Apply { paint: bool, op: ApplyOp, shape: u8, radius: f64, density: f64 },
    /// `/brush deform <shape> [radius] [expression] [-r] [-o]` (`Deform`): `mode` 0 unit cube, 1 raw coordinates (`-r`), 2 offset by
    /// `offset`, the placement position when bound (`-o`).
    Deform { shape: u8, radius: f64, expression: String, mode: u8, offset: [i32; 3] },
}

/// What an apply or paint brush does to a block.
#[derive(Clone, Debug, PartialEq)]
pub enum ApplyOp {
    /// Plant this tree type (`TreeGeneratorFactory`).
    Forest(String),
    /// Use this item on the block, from this side (`ItemUseFactory`).
    Item(String, [i32; 3]),
    /// Replace the block by the pattern (`ReplaceFactory`).
    Set(Pattern),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Brush {
    pub shape: BrushShape,
    /// What a sphere or cylinder brush writes (smooth writes the ground it moves).
    pub pattern: Option<Pattern>,
    /// `/mask`: only blocks this accepts are changed.
    pub mask: Option<String>,
}

/// What an item type does on a click (`/tool ...`): WorldEdit's block tools that need no more than
/// the clicked block.
#[derive(Clone, Debug, PartialEq)]
pub enum Tool {
    /// `/tool selwand`: left click position 1, right click position 2, on any item.
    SelWand,
    /// `/tool info`: right click tells what the block is.
    Info,
    /// `/tool navwand`: right click jumps to the block in sight (`NavigationWand.actSecondary`). Handled by
    /// `nav_use`, which also serves the configured navigation wand item; the left click (pass through walls)
    /// is not ported.
    NavWand,
    /// `/tool repl <pattern>`: right click places the pattern, left click takes the block as the pattern.
    Replacer { pattern: Pattern },
    /// `/tool cycler`: right click cycles the selected property of the block, left click selects the next.
    Cycler { property: Option<String> },
    /// `/tool floodfill <pattern> <range>`: right click replaces the connected blocks of that type.
    FloodFill { pattern: Pattern, range: i32 },
    /// `/tool farwand`: the wand's corners, taken from the block the player looks at (WorldEdit's `DistanceWand`).
    /// Left click is position #1, right click position #2, as with the wand; a right click in the air works too.
    FarWand,
    /// `/tool tree [type]`: right click plants a tree on the block (`TreePlanter`); `kind` is the feature id.
    Tree { kind: String },
    /// `/tool deltree`: right click removes the floating tree the block belongs to (`FloatingTreeRemover`).
    DelTree,
    /// `/tool stacker [range] [mask]`: right click stacks the block along the clicked face (`StackTool`).
    Stacker { range: i32, mask: String },
    /// `/tool lrbuild <primary> <secondary>`: right click places `primary`, left click `secondary`, at the block in
    /// sight (`LongRangeBuildTool`, whose two patterns are used in that order).
    LrBuild { primary: Pattern, secondary: Pattern },
}

/// What `/mask`, `/material`, `/range`, `/size` and `/tracemask` keep for an item that has a brush (`BrushTool`),
/// or a far wand or long-range build tool, which are `BrushTool`s too. The brush's own mask and material live in
/// `Brush`; these are for the tools that have no `Brush`, and for the settings a `Brush` does not have.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrushOpts {
    /// `/range`: the longest trace (`None`: the default, 500; negative also means the default).
    pub range: Option<i32>,
    /// `/size`: the brush radius; cleared when the item is bound to a new brush.
    pub size: Option<f64>,
    /// `/tracemask`: the blocks that stop the trace (`None`: any block that is not air).
    pub trace_mask: Option<String>,
    /// `/mask` for a tool that is not a brush.
    pub mask: Option<String>,
    /// `/material` for a tool that is not a brush.
    pub material: Option<Pattern>,
}

/// The super pickaxe's mode (`//`, `/sp single|area|recursive`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Pickaxe {
    #[default]
    Single,
    Area(i32),
    Recursive(f64),
}

/// The state of one side effect (`//perf`): WorldEdit's `SideEffect.State`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideState {
    Off,
    On,
    Delayed,
}

impl SideState {
    /// The word WorldEdit prints for the state.
    pub fn word(self) -> &'static str {
        match self {
            SideState::Off => "Off",
            SideState::On => "On",
            SideState::Delayed => "Delayed",
        }
    }

    /// The state a `//perf` argument names (`on`, `off`, `delayed`), any case.
    pub fn parse(word: &str) -> Option<SideState> {
        match word.to_ascii_lowercase().as_str() {
            "on" => Some(SideState::On),
            "off" => Some(SideState::Off),
            "delayed" => Some(SideState::Delayed),
            _ => None,
        }
    }
}

/// WorldEdit's exposed side effects: the name `//perf` takes, the name it prints and the default state.
pub const SIDE_EFFECTS: [(&str, &str, SideState); 6] = [
    ("lighting", "Lighting", SideState::On),
    ("neighbors", "Neighbors", SideState::On),
    ("update", "Update", SideState::On),
    ("validation", "Validation", SideState::Off),
    ("entity_ai", "Entity AI", SideState::Off),
    ("events", "Mod/Plugin Events", SideState::Off),
];

/// What the placement point is counted from (WorldEdit's `PlacementType`, `HERE` being `World` plus the player's block).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaceKind {
    World,
    #[default]
    Player,
    Pos1,
    Min,
    Max,
}

/// A player whose client has the WorldEditCUI mod: the protocol version it said it speaks, and what the player's
/// selection looked like when it was last described to it.
#[derive(Clone, Debug, PartialEq)]
pub struct CuiClient {
    pub version: i32,
    pub sent: Option<String>,
}

#[derive(Debug, Default)]
pub struct Session {
    pub pos1: Option<Pos>,
    pub pos2: Option<Pos>,
    /// The level the corners were set in.
    pub dimension: String,
    pub clipboard: Option<Clipboard>,
    pub undo: VecDeque<Change>,
    pub redo: Vec<Change>,
    /// Brushes by item id.
    pub brushes: HashMap<String, Brush>,
    pub salt: u64,
    /// `//sel extend`: the second corner grows the box instead of replacing the first.
    pub extend: bool,
    /// The selector chosen with `//sel` and the shape it has made (`pos1`/`pos2` then hold the shape's bounding box).
    pub kind: crate::horizon_worldedit_core::selector::SelKind,
    pub shape: Option<crate::horizon_worldedit_core::selector::Shape>,
    /// `//sel -d`: the selector chosen as default (this session only).
    pub default_kind: crate::horizon_worldedit_core::selector::SelKind,
    /// The last `//distr`: block name and count, most frequent first (`//distr -p <page>`).
    pub distribution: Option<Vec<(String, u64)>>,
    /// Tools by item id (`/tool ...`); an item has a brush or a tool, never both.
    pub tools: HashMap<String, Tool>,
    /// `/mask`, `/range`, `/size`, `/tracemask` and `/material` of the item's tool, by item id.
    pub brush_opts: HashMap<String, BrushOpts>,
    /// The super pickaxe mode, and whether it is on (`//`).
    pub pickaxe: Pickaxe,
    pub pickaxe_on: bool,
    /// `//placement`, `//toggleplace`: where shapes and the like are made, and the offset from it.
    pub place_kind: PlaceKind,
    pub place_offset: Pos,
    /// `//limit`: this player's most blocks changed in one operation (`None`: the server's).
    pub block_limit: Option<i64>,
    /// `//gmask`: only blocks this accepts are changed, by every edit.
    pub global_mask: Option<String>,
    /// `/we trace`.
    pub trace: bool,
    /// `/we tz`: the offset from UTC in minutes, and how the player wrote it.
    pub timezone: Option<(i32, String)>,
    /// `//timeout`: the evaluation timeout in milliseconds (`None`: the server's default).
    pub timeout_ms: Option<i64>,
    /// `//fast`: WorldEdit's fast mode flag. Recorded only: writes here already skip neighbour updates.
    pub fast: bool,
    /// `//perf`: the side effects this player changed, by their `//perf` name (the others keep `SIDE_EFFECTS`).
    pub side_effects: BTreeMap<String, SideState>,
    /// `//reorder`: `multi`, `fast` or `none` (`None`: `multi`). Recorded only.
    pub reorder: Option<&'static str>,
    /// `/snapshot use|sel|before|after`: the name of the snapshot `//restore` takes (`None`: the newest).
    pub snapshot: Option<String>,
    /// The WorldEditCUI client of this connection (`None`: the player has no such client, or has not said hello).
    pub cui: Option<CuiClient>,
}

impl Session {
    /// The selection, in `dimension`; `Err` says what is missing.
    pub fn selection(&self, dimension: &str) -> Result<Cuboid, String> {
        match (self.pos1, self.pos2) {
            (Some(a), Some(b)) if self.dimension == dimension => Ok(Cuboid::new(a, b)),
            (Some(_), Some(_)) => Err(format!("Your selection is in {}; go there or make a new one", self.dimension)),
            _ => Err("Make a region selection first.".into()),
        }
    }
    pub fn set_corner(&mut self, first: bool, dimension: &str, p: Pos) {
        if self.dimension != dimension {
            // Corners in two levels make no region: the other one goes.
            self.pos1 = None;
            self.pos2 = None;
            self.dimension = dimension.to_owned();
        }
        if first {
            self.pos1 = Some(p);
        } else {
            self.pos2 = Some(p);
        }
    }
    pub fn set_selection(&mut self, c: Cuboid, dimension: &str) {
        self.shape = None;
        self.pos1 = Some(c.min);
        self.pos2 = Some(c.max);
        self.dimension = dimension.to_owned();
    }
    pub fn clear_selection(&mut self) {
        self.pos1 = None;
        self.pos2 = None;
        self.shape = None;
    }
    /// Remembers an edit for `//undo`, the oldest dropped past `size`; a new edit ends the redos.
    pub fn remember(&mut self, change: Change, size: usize) {
        if change.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push_back(change);
        while self.undo.len() > size.max(1) {
            self.undo.pop_front();
        }
    }
}

/// Every player's session.
#[derive(Debug, Default)]
pub struct Sessions {
    map: HashMap<u128, Session>,
}

impl Sessions {
    pub fn get(&mut self, player: u128) -> &mut Session {
        self.map.entry(player).or_default()
    }
    /// A player's session if they have one; unlike `get` it makes none, so a read for a player who never used
    /// WorldEdit (every bot swing) allocates nothing and grows nothing.
    pub fn peek(&self, player: u128) -> Option<&Session> {
        self.map.get(&player)
    }
    /// The players whose session holds a selection corner: the only ones whose outline can be shown.
    pub fn with_selection(&self) -> Vec<u128> {
        self.map.iter().filter(|(_, s)| s.pos1.is_some() || s.pos2.is_some()).map(|(&id, _)| id).collect()
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
    /// The players whose client said hello on the CUI channel.
    pub fn with_cui(&self) -> Vec<u128> {
        self.map.iter().filter(|(_, s)| s.cui.is_some()).map(|(&id, _)| id).collect()
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_names_parse_with_or_without_dashes() {
        assert_eq!(uuid_from_stem("00000000-0000-0000-0000-000000000001"), Some(1));
        assert_eq!(uuid_from_stem("0000000000000000000000000000000a"), Some(10));
        assert_eq!(uuid_from_stem("not-a-uuid"), None);
        assert_eq!(uuid_from_stem("0000000000000000000000000000000g"), None);
    }

    #[test]
    fn cui_flag_is_read_and_defaults_on() {
        assert_eq!(use_server_cui(r#"{"useServerCUI": false, "wandItem": "minecraft:wooden_axe"}"#), Ok(false));
        assert_eq!(use_server_cui(r#"{"useServerCUI": true}"#), Ok(true));
        assert_eq!(use_server_cui("{}"), Ok(true));
        assert!(use_server_cui("{ broken").is_err());
    }
}
