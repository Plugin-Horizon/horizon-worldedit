//! The commands end to end, on a world in memory: what a builder types and what the world holds
//! afterwards.

use crate::horizon_worldedit_core::engine::{Actor, Engine, Env};
use crate::horizon_worldedit_core::world::fake::FakeWorld;
use crate::horizon_worldedit_core::pattern::{Mask, Pattern};
use crate::horizon_worldedit_core::world::World;
use crate::horizon_worldedit_core::Config;
use std::path::PathBuf;

fn actor(uuid: u128) -> Actor {
    Actor {
        uuid,
        name: format!("builder{uuid}"),
        permission: 2,
        dimension: "minecraft:overworld".into(),
        position: [0.5, 64.0, 0.5],
        yaw: 0.0,
        pitch: 0.0,
        game_mode: 1,
        held: None,
        offhand: None,
        granted: Default::default(),
        inventory: None,
    }
}

fn env(tag: &str) -> Env {
    let base = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
    let dir = base.join("we-tests").join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config_file = dir.join("worldedit.toml");
    Env { schematics_dir: dir, config_file, data_version: 4440, now_ms: 0 }
}

fn run(e: &mut Engine, w: &mut FakeWorld, a: &Actor, line: &str) -> String {
    let r = e.command(w, a, line, &env("none"));
    let text = r.text();
    assert!(r.lines.iter().all(|l| !l.error), "`{line}` failed: {text}");
    text
}

fn fails(e: &mut Engine, w: &mut FakeWorld, a: &Actor, line: &str) -> String {
    let r = e.command(w, a, line, &env("none"));
    assert!(r.lines.iter().any(|l| l.error), "`{line}` should fail: {}", r.text());
    r.text()
}

#[test]
fn wand_corners_and_set() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    let r = e.command(&mut w, &a, "wand", &env("none"));
    assert_eq!(r.give, vec!["minecraft:wooden_axe".to_string()]);
    a.held = Some("minecraft:wooden_axe".into());
    assert!(e.wand_click(&w, &a, true, [0, 64, 0], 0).is_some());
    // A dig packet sent twice at once: the corner is not said again.
    assert_eq!(e.wand_click(&w, &a, true, [0, 64, 0], 50).unwrap().lines.len(), 0);
    let second = e.wand_click(&w, &a, false, [2, 66, 2], 1000).unwrap();
    assert_eq!(second.text(), "Second position set to (2, 66, 2) (27).");
    // The same corner again (a held button, a click heard twice): the wand takes the click and says
    // nothing, as WorldEdit's SelectionWand does when `selectSecondary` reports no change. Only
    // `//pos2` answers "Position already set.".
    let again = e.wand_click(&w, &a, false, [2, 66, 2], 1050).unwrap();
    assert!(again.lines.is_empty(), "{}", again.text());
    let again = e.wand_click(&w, &a, true, [0, 64, 0], 5000).unwrap();
    assert!(again.lines.is_empty(), "{}", again.text());
    assert_eq!(fails(&mut e, &mut w, &a, "//pos2 2,66,2"), "Position already set.");
    // Without the wand the click is the game's.
    a.held = Some("minecraft:stone".into());
    assert!(e.wand_click(&w, &a, true, [9, 9, 9], 2000).is_none());
    assert_eq!(run(&mut e, &mut w, &a, "//set stone"), "Operation completed (27 blocks affected)");
    assert_eq!(w.count("stone"), 27);
    // Only the changed blocks count the second time.
    assert_eq!(run(&mut e, &mut w, &a, "set stone"), "Operation completed (0 blocks affected)");
    a.held = Some("minecraft:wooden_axe".into());
    // A new place is said, left click first, right click second, and the corners are the clicked blocks.
    assert_eq!(e.wand_click(&w, &a, true, [5, 64, 5], 6000).unwrap().text(), "First position set to (5, 64, 5) (48).");
    assert_eq!(e.wand_click(&w, &a, false, [7, 64, 5], 6001).unwrap().text(), "Second position set to (7, 64, 5) (3).");
    assert_eq!(e.outline_of(1).unwrap().1, crate::horizon_worldedit_core::region::Cuboid::new([5, 64, 5], [7, 64, 5]));
}

#[test]
fn permission_and_creative_only() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.permission = 1;
    assert!(fails(&mut e, &mut w, &a, "//pos1").contains("not permitted"));
    assert!(e.command(&mut w, &a, "wand", &env("none")).give.is_empty());
    a.held = Some("minecraft:wooden_axe".into());
    assert!(e.wand_click(&w, &a, true, [0, 0, 0], 0).is_none());
    // The wand's own node: a server may lower it for the wand alone.
    let mut e = Engine::new(Config { node_levels: [("worldedit.selection.pos".to_string(), 1u8)].into(), ..Config::default() });
    assert!(e.wand_click(&w, &a, true, [0, 0, 0], 0).is_some());
    let mut e = Engine::new(Config { creative_only: true, ..Config::default() });
    a.permission = 2;
    a.game_mode = 0;
    assert!(fails(&mut e, &mut w, &a, "//pos1").contains("creative"));
}

#[test]
fn sessions_are_per_player() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let (a, b) = (actor(1), actor(2));
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 1 64 1");
    assert!(fails(&mut e, &mut w, &b, "//set stone").contains("selection"));
    run(&mut e, &mut w, &a, "//set dirt");
    assert!(fails(&mut e, &mut w, &b, "//undo").contains("Nothing"));
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.count("dirt"), 0);
}

#[test]
fn replace_follows_worldedit() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    w.fill([0, 64, 0], [3, 64, 0], "stone");
    w.fill([0, 64, 0], [0, 64, 0], "dirt");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 4,65,0");
    // One argument: every block that isn't air becomes it.
    assert!(run(&mut e, &mut w, &a, "//replace glass").starts_with("4 blocks"));
    assert_eq!(w.count("glass"), 4);
    run(&mut e, &mut w, &a, "//undo");
    // Two: only the first's blocks.
    assert!(run(&mut e, &mut w, &a, "//replace dirt gold_block").starts_with("1 block"));
    assert!(run(&mut e, &mut w, &a, "//replace !air,stone sand").starts_with("1 block"));
}

#[test]
fn walls_faces_hollow_overlay_center() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 4,68,4");
    run(&mut e, &mut w, &a, "//walls stone");
    assert_eq!(w.count("stone"), 16 * 5);
    run(&mut e, &mut w, &a, "//undo");
    run(&mut e, &mut w, &a, "//faces glass");
    assert_eq!(w.count("glass"), 125 - 27);
    run(&mut e, &mut w, &a, "//set dirt");
    // WorldEdit's hollow floods in from the selection's faces through non-solid blocks, so the
    // selection must reach air around the object.
    run(&mut e, &mut w, &a, "//outset 1");
    assert!(run(&mut e, &mut w, &a, "//hollow").starts_with("27 blocks"));
    assert_eq!(w.count("dirt"), 125 - 27);
    assert_eq!(run(&mut e, &mut w, &a, "//center gold_block"), "Center set. (1 blocks changed)");
    assert_eq!(w.count("gold_block"), 1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 4,70,4");
    assert_eq!(run(&mut e, &mut w, &a, "//overlay sand"), "25 blocks have been overlaid.");
    assert_eq!(w.count("sand"), 25);
    assert_eq!(w.name_at([2, 69, 2]), "minecraft:sand");
}

#[test]
fn patterns_and_unknown_blocks() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 9,64,9");
    run(&mut e, &mut w, &a, "//set 50%stone,50%dirt");
    let (s, d) = (w.count("stone"), w.count("dirt"));
    assert_eq!(s + d, 100);
    assert!(s > 30 && d > 30, "{s} {d}");
    assert!(fails(&mut e, &mut w, &a, "//set unobtainium").contains("Block name 'unobtainium' was not recognized."));
    a.held = Some("minecraft:glass".into());
    run(&mut e, &mut w, &a, "//set hand");
    assert_eq!(w.count("glass"), 100);
    run(&mut e, &mut w, &a, "//set oak_stairs[facing=east]");
    assert_eq!(w.name_at([0, 64, 0]), "minecraft:oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]");
}

#[test]
fn expand_contract_shift_by_view() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 0,64,0");
    a.yaw = 180.0; // north
    assert_eq!(run(&mut e, &mut w, &a, "//expand 5"), "Region expanded 5 blocks");
    let size = run(&mut e, &mut w, &a, "//size");
    assert!(size.contains("Position 1: (0, 64, -5)") && size.contains("Size: (1, 1, 6)"), "{size}");
    assert_eq!(run(&mut e, &mut w, &a, "//expand 2 1 up"), "Region expanded 18 blocks");
    assert_eq!(run(&mut e, &mut w, &a, "//contract 1 down"), "Region contracted 6 blocks.");
    assert!(run(&mut e, &mut w, &a, "//size").contains("Size: (1, 3, 6)"));
    assert_eq!(run(&mut e, &mut w, &a, "//shift 10 east"), "Region shifted.");
    assert!(run(&mut e, &mut w, &a, "//size").contains("Position 1: (10, 63, -5)"));
    assert!(run(&mut e, &mut w, &a, "//expand vert").ends_with("(top-to-bottom)."));
    assert!(run(&mut e, &mut w, &a, "//size").contains("Position 1: (10, -64, -5)"));
    assert_eq!(run(&mut e, &mut w, &a, "//inset -h 0"), "Region inset.");
    assert!(run(&mut e, &mut w, &a, "//size").contains("# of blocks: 2304"));
    // WorldEdit's chunk is 256 blocks tall, counted in steps of 256.
    assert_eq!(run(&mut e, &mut w, &a, "//chunk"), "Chunk selected: 0, 0, 0");
    assert!(run(&mut e, &mut w, &a, "//size").contains("Size: (16, 256, 16)"));
    assert_eq!(run(&mut e, &mut w, &a, "//sel"), "Selection cleared.");
    assert!(fails(&mut e, &mut w, &a, "//size").contains("Make a region selection first."));
}

#[test]
fn copy_paste_is_relative_to_where_you_stand() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([5, 64, 5], [6, 65, 5], "stone");
    w.fill([5, 66, 5], [5, 66, 5], "oak_stairs[facing=north]");
    run(&mut e, &mut w, &a, "//pos1 5,64,5");
    run(&mut e, &mut w, &a, "//pos2 6,66,5");
    a.position = [5.5, 64.0, 3.5]; // two blocks north of the build
    assert_eq!(run(&mut e, &mut w, &a, "//copy"), "6 blocks affected\n0 biomes affected\n0 entities affected");
    a.position = [100.5, 70.0, 100.5];
    assert!(run(&mut e, &mut w, &a, "//paste").starts_with("The clipboard has been pasted at (100, 70, 100)"));
    assert_eq!(w.name_at([100, 70, 102]), "minecraft:stone");
    assert_eq!(w.name_at([100, 72, 102]), w.describe(w.id("oak_stairs[facing=north]")).to_string_full());
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.name_at([100, 70, 102]), "minecraft:air");
    // Turned a quarter clockwise: what lay south of the player lies west.
    assert_eq!(run(&mut e, &mut w, &a, "rotate 90"), "The clipboard copy has been rotated.");
    run(&mut e, &mut w, &a, "//paste -s");
    assert_eq!(w.name_at([98, 70, 100]), "minecraft:stone");
    assert!(w.name_at([98, 72, 100]).contains("facing=east"));
    assert!(run(&mut e, &mut w, &a, "//size").contains("Size: (1, 3, 2)"));
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(run(&mut e, &mut w, &a, "//flip up"), "The clipboard copy has been flipped.");
    // Mirrored through the feet: what stood above now hangs below, stairs upside down.
    run(&mut e, &mut w, &a, "//paste -a");
    assert_eq!(w.name_at([98, 69, 100]), "minecraft:stone");
    assert!(w.name_at([98, 68, 100]).contains("half=top"), "{}", w.name_at([98, 68, 100]));
    run(&mut e, &mut w, &a, "//undo");
    // Flipped back and turned back, -o puts it exactly where it was copied: nothing changes.
    a.position = [0.5, 64.0, 0.5];
    run(&mut e, &mut w, &a, "//flip up");
    run(&mut e, &mut w, &a, "//rotate -90");
    assert!(run(&mut e, &mut w, &a, "//paste -o").starts_with("The clipboard has been pasted at"));
    assert_eq!(w.count("stone"), 4);
    run(&mut e, &mut w, &a, "/clearclipboard");
    assert_eq!(fails(&mut e, &mut w, &a, "//paste"), "Your clipboard is empty. Use //copy first.");
    run(&mut e, &mut w, &a, "//copy");
    assert_eq!(run(&mut e, &mut w, &a, "//rotate 45"), "Note: Interpolation is not yet supported, so angles that are multiples of 90 is recommended.\nThe clipboard copy has been rotated.");
}

#[test]
fn cut_move_stack() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([0, 64, 0], [1, 64, 0], "stone");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 1,64,0");
    a.yaw = -90.0; // east
    assert_eq!(run(&mut e, &mut w, &a, "//stack 3"), "6 blocks changed. Undo with //undo");
    assert_eq!(w.count("stone"), 8);
    assert_eq!(w.name_at([7, 64, 0]), "minecraft:stone");
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(run(&mut e, &mut w, &a, "//move 2 up -s"), "2 blocks moved.");
    assert_eq!((w.name_at([0, 64, 0]).as_str(), w.name_at([0, 66, 0]).as_str()), ("minecraft:air", "minecraft:stone"));
    assert!(run(&mut e, &mut w, &a, "//size").contains("Position 1: (0, 66, 0)"));
    run(&mut e, &mut w, &a, "//cut");
    assert_eq!(w.count("stone"), 0);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.count("stone"), 2);
    run(&mut e, &mut w, &a, "//redo");
    assert_eq!(w.count("stone"), 0);
}

#[test]
fn shapes_at_the_feet() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    let full: usize = run(&mut e, &mut w, &a, "//sphere stone 3").split(' ').next().unwrap().parse().unwrap();
    assert_eq!(full, w.count("stone"));
    run(&mut e, &mut w, &a, "//undo");
    let hollow: usize = run(&mut e, &mut w, &a, "//hsphere glass 3").split(' ').next().unwrap().parse().unwrap();
    assert!(hollow < full && w.name_at([0, 64, 0]) == "minecraft:air");
    run(&mut e, &mut w, &a, "//cyl dirt 2 3");
    assert_eq!(w.name_at([2, 66, 0]), "minecraft:dirt");
    run(&mut e, &mut w, &a, "//pyramid sand 3");
    assert_eq!(w.name_at([0, 66, 0]), "minecraft:sand");
    run(&mut e, &mut w, &a, "//pos1 0,80,0");
    run(&mut e, &mut w, &a, "//pos2 5,80,0");
    assert_eq!(run(&mut e, &mut w, &a, "//line gold_block"), "6 blocks have been changed.");
    assert!(fails(&mut e, &mut w, &a, "//sphere stone").contains("Usage"));
    assert_eq!(fails(&mut e, &mut w, &a, "//sphere stone 1,2"), "You must either specify 1 or 3 radius values.");
    assert_eq!(fails(&mut e, &mut w, &a, "//cyl stone 1,2,3"), "You must either specify 1 or 2 radius values.");
    assert!(run(&mut e, &mut w, &a, "//cone stone 3 4").ends_with("blocks have been created."));
}

#[test]
fn undo_redo_and_history_size() {
    let mut e = Engine::new(Config { history_size: 2, ..Config::default() });
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 0,64,0");
    for b in ["stone", "dirt", "glass"] {
        run(&mut e, &mut w, &a, &format!("//set {b}"));
    }
    assert!(run(&mut e, &mut w, &a, "//undo 5").contains("Undid 2 available edits"));
    assert_eq!(w.name_at([0, 64, 0]), "minecraft:stone");
    run(&mut e, &mut w, &a, "//redo");
    assert_eq!(w.name_at([0, 64, 0]), "minecraft:dirt");
    run(&mut e, &mut w, &a, "//clearhistory");
    assert!(fails(&mut e, &mut w, &a, "//undo").contains("Nothing"));
    // An edit in another level is undone there only.
    run(&mut e, &mut w, &a, "//set sand");
    let mut nether = a.clone();
    nether.dimension = "minecraft:the_nether".into();
    assert!(fails(&mut e, &mut w, &nether, "//undo").contains("overworld"));
    run(&mut e, &mut w, &a, "//undo");
}

#[test]
fn limit_and_big_edits_over_ticks() {
    let mut e = Engine::new(Config { max_blocks: 10, ..Config::default() });
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 3,64,3");
    assert_eq!(fails(&mut e, &mut w, &a, "//set stone"), "Max blocks changed in an operation reached (10).");
    let mut e = Engine::new(Config { blocks_per_tick: 1000, ..Config::default() });
    e.config.blocks_per_tick = 1000;
    run(&mut e, &mut w, &a, "//pos1 0,0,0");
    run(&mut e, &mut w, &a, "//pos2 49,0,49");
    assert!(run(&mut e, &mut w, &a, "//set stone").contains("next 2 ticks"));
    assert_eq!(w.count("stone"), 1000);
    assert!(fails(&mut e, &mut w, &a, "//set dirt").contains("still being written"));
    // Another level's tick writes nothing of it.
    assert!(e.tick(&mut w, "minecraft:the_end").is_empty());
    assert!(e.tick(&mut w, "minecraft:overworld").is_empty());
    assert_eq!(e.tick(&mut w, "minecraft:overworld"), vec![1]);
    assert_eq!(w.count("stone"), 2500);
    run(&mut e, &mut w, &a, "//undo");
}

#[test]
fn block_entities_survive_copy_paste_cut_undo_and_schematics() {
    use crate::horizon_worldedit_core::nbt::Tag;
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    let env = env("schem_entities");
    w.fill([0, 64, 0], [1, 64, 0], "stone");
    let chest = Tag::Compound([("id".to_string(), Tag::String("minecraft:chest".into())), ("Lock".to_string(), Tag::String("key".into()))].into_iter().collect());
    w.entities.insert([1, 64, 0], chest.clone());
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 1,64,0");
    a.position = [0.5, 64.0, 0.5];
    run(&mut e, &mut w, &a, "//copy");
    a.position = [10.5, 70.0, 10.5];
    run(&mut e, &mut w, &a, "//paste");
    assert_eq!(w.entities.get(&[11, 70, 10]), Some(&chest));
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.entities.get(&[11, 70, 10]), None);
    // Cut takes the chest away, undo brings it back with its data.
    run(&mut e, &mut w, &a, "//cut");
    assert_eq!(w.entities.get(&[1, 64, 0]), None);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.entities.get(&[1, 64, 0]), Some(&chest));
    // The same through a schematic file.
    a.position = [0.5, 64.0, 0.5];
    run(&mut e, &mut w, &a, "//copy");
    assert_eq!(e.command(&mut w, &a, "/schem save chests", &env).text(), "(Please wait... saving schematic.)\nchests saved.");
    run(&mut e, &mut w, &a, "/clearclipboard");
    assert_eq!(e.command(&mut w, &a, "/schem load chests", &env).text(), "(Please wait... loading schematic.)\nchests loaded. Paste it with //paste");
    a.position = [30.5, 70.0, 30.5];
    run(&mut e, &mut w, &a, "//paste");
    assert_eq!(w.entities.get(&[31, 70, 30]), Some(&chest));
}

#[test]
fn schematics_round_trip_and_stay_in_their_folder() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    let env = env("schem");
    w.fill([0, 64, 0], [2, 64, 0], "stone");
    w.fill([1, 65, 0], [1, 65, 0], "oak_stairs[facing=west,half=top]");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 2,65,0");
    a.position = [1.5, 64.0, -1.5];
    run(&mut e, &mut w, &a, "//copy");
    let r = e.command(&mut w, &a, "/schem save house", &env);
    assert_eq!(r.text(), "(Please wait... saving schematic.)\nhouse saved.");
    assert!(env.schematics_dir.join("house.schem").is_file());
    assert_eq!(e.command(&mut w, &a, "/schem save house", &env).text(), "That schematic already exists. Use the -f flag to overwrite it.");
    assert_eq!(e.command(&mut w, &a, "/schem save house -f", &env).text(), "(Please wait... saving schematic.)\nhouse saved (overwriting previous file).");
    let r = e.command(&mut w, &a, "/schem save sub/tower", &env);
    assert!(!r.lines[0].error, "{}", r.text());
    for bad in ["/schem load ../secret", "/schem load /etc/passwd", "/schem save a\\b", "/schem delete ./x"] {
        assert!(e.command(&mut w, &a, bad, &env).lines[0].error, "{bad}");
    }
    let list = e.command(&mut w, &a, "/schem list", &env).text();
    assert!(list.starts_with("Available schematics") && list.contains("[L] house.schem") && list.contains("[L] sub/tower.schem"), "{list}");
    run(&mut e, &mut w, &a, "/clearclipboard");
    let r = e.command(&mut w, &a, "/schem load house", &env);
    assert_eq!(r.text(), "(Please wait... loading schematic.)\nhouse loaded. Paste it with //paste");
    a.position = [50.5, 64.0, 49.5];
    run(&mut e, &mut w, &a, "//paste -a");
    assert_eq!(w.name_at([49, 64, 51]), "minecraft:stone");
    assert_eq!(w.name_at([51, 64, 51]), "minecraft:stone");
    assert!(w.name_at([50, 65, 51]).contains("facing=west"));
    assert_eq!(e.command(&mut w, &a, "/schem delete house", &env).text(), "house has been deleted.");
    assert_eq!(e.command(&mut w, &a, "/schem load house", &env).text(), "Schematic house does not exist!");
}

#[test]
fn brushes_paint_where_you_look() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([-10, 60, -10], [10, 60, 30], "stone");
    a.position = [0.5, 61.0, 0.5];
    a.pitch = 45.0; // down, south
    a.held = Some("minecraft:wooden_axe".into());
    assert!(fails(&mut e, &mut w, &a, "/brush sphere dirt 2").contains("wand"));
    a.held = Some("minecraft:blaze_rod".into());
    assert_eq!(fails(&mut e, &mut w, &a, "/brush sphere dirt 9"), "Maximum brush radius (in configuration): 5");
    assert_eq!(run(&mut e, &mut w, &a, "/br sphere dirt 1"), "Sphere brush shape equipped (1).\nRun /brush unbind while holding the item to unbind it.");
    let r = e.brush_use(&mut w, &a, None, 0).unwrap();
    assert!(r.lines.is_empty(), "{}", r.text());
    assert!(w.count("dirt") > 0);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.count("dirt"), 0);
    run(&mut e, &mut w, &a, "/mask air");
    e.brush_use(&mut w, &a, Some([0, 60, 5]), 1000).unwrap();
    // Only air was painted: the stone floor stays stone.
    assert_eq!(w.name_at([0, 60, 5]), "minecraft:stone");
    assert_eq!(w.name_at([0, 61, 5]), "minecraft:dirt");
    assert_eq!(run(&mut e, &mut w, &a, "/brush none"), "Brush unbound from your current item.");
    // The extinguisher brush: air over fire only.
    w.fill([0, 61, 8], [0, 61, 8], "fire");
    w.fill([1, 61, 8], [1, 61, 8], "gold_block");
    assert_eq!(run(&mut e, &mut w, &a, "/brush ex 3"), "Extinguisher equipped (3).\nRun /brush unbind while holding the item to unbind it.");
    e.brush_use(&mut w, &a, Some([0, 60, 8]), 2000).unwrap();
    assert_eq!(w.name_at([0, 61, 8]), "minecraft:air");
    assert_eq!(w.name_at([1, 61, 8]), "minecraft:gold_block");
    run(&mut e, &mut w, &a, "/brush none");
    assert!(e.brush_use(&mut w, &a, None, 2000).is_none());
    assert_eq!(run(&mut e, &mut w, &a, "/tool none"), "Your current item is not bound.");
}

#[test]
fn rotate_is_ours_only_with_degrees() {
    assert!(crate::horizon_worldedit_core::is_rotate("rotate 90") && crate::horizon_worldedit_core::is_rotate("//rotate -90"));
    assert!(!crate::horizon_worldedit_core::is_rotate("rotate @s 90") && !crate::horizon_worldedit_core::is_rotate("rotate Steve 90 0"));
    assert!(crate::horizon_worldedit_core::is_command("//set stone") && crate::horizon_worldedit_core::is_command("schem list") && !crate::horizon_worldedit_core::is_command("give @s stone"));
    for u in crate::horizon_worldedit_core::usages() {
        let name = u.split(' ').next().unwrap();
        assert!(name.strip_prefix('/').unwrap_or(name).chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()), "{u}");
    }
}

#[test]
fn outline_follows_the_corners() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(7);
    assert!(e.outline_of(7).is_none());
    run(&mut e, &mut w, &a, "//pos1 1,2,3");
    assert_eq!(e.outline_of(7).unwrap().1, crate::horizon_worldedit_core::region::Cuboid::new([1, 2, 3], [1, 2, 3]));
    run(&mut e, &mut w, &a, "//pos2 4,5,6");
    assert_eq!(e.outline_of(7).unwrap(), ("minecraft:overworld".to_string(), crate::horizon_worldedit_core::region::Cuboid::new([1, 2, 3], [4, 5, 6])));
    e.config.server_side_cui = false;
    assert!(e.outline_of(7).is_none());
}

#[test]
fn near_commands_and_selection_modes() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    w.fill([-2, 64, -2], [2, 66, 2], "stone");
    assert_eq!(run(&mut e, &mut w, &a, "//removeabove 1 2"), "2 blocks have been removed.");
    assert_eq!(run(&mut e, &mut w, &a, "//replacenear 2 stone dirt"), "73 blocks have been replaced.");
    assert_eq!(run(&mut e, &mut w, &a, "//removenear dirt 1"), "0 blocks have been removed.");
    assert_eq!(fails(&mut e, &mut w, &a, "//replacenear 2"), "Missing argument for <to>.\nUsage: /replacenear <radius> [from] <to>");
    // `//sel extend`: the second click grows the box instead of replacing the first corner.
    assert_eq!(run(&mut e, &mut w, &a, "//sel extend"), "Cuboid: left click for a starting point, right click to extend");
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 0,64,0"), "Started selection at (0, 64, 0) (1).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 3,64,0"), "Extended selection to encompass (3, 64, 0) (4).");
    assert_eq!(fails(&mut e, &mut w, &a, "//pos2 1,64,0"), "Position already set.");
    assert_eq!(run(&mut e, &mut w, &a, "//sel cuboid"), "Cuboid: left click for point 1, right click for point 2");
    // A distribution, paged.
    assert!(run(&mut e, &mut w, &a, "//distr").starts_with("Block Distribution\nTotal Block Count: 4\n"));
    assert_eq!(fails(&mut e, &mut w, &a, "//distr -p 9"), "Invalid page number");
    assert_eq!(fails(&mut e, &mut w, &a, "//set stone,%"), "Block name '%' was not recognized.");
    assert_eq!(fails(&mut e, &mut w, &a, "//count nonsense"), "No match for 'nonsense'.");
}

/// Horizon's `usage_nodes` / `command_tree` rules (game/native_server.rs), replayed: a usage Horizon
/// would leave out never reaches a player's tab completion. Returns the reasons.
fn tree_problems(usages: &[String], vanilla: &[&str]) -> Vec<String> {
    use std::collections::HashMap;
    // (kind of the node at a path) per full path of keys.
    let mut tree: HashMap<String, String> = HashMap::new();
    let mut problems = Vec::new();
    'usage: for usage in usages {
        let (mut optional_seen, mut greedy_seen) = (false, false);
        let mut path = String::new();
        let mut first = true;
        for word in usage.split_whitespace() {
            if greedy_seen {
                problems.push(format!("`{usage}`: text must be last"));
                continue 'usage;
            }
            let (key, kind) = if let Some(w) = word.strip_prefix('<') {
                let Some((n, k)) = w.strip_suffix('>').and_then(|w| w.split_once(':')) else {
                    problems.push(format!("`{usage}`: bad `{word}`"));
                    continue 'usage;
                };
                if optional_seen {
                    problems.push(format!("`{usage}`: `{word}` follows an optional argument"));
                    continue 'usage;
                }
                (n.to_owned(), format!("arg:{}", if k == "text" { "greedy" } else { k }))
            } else if let Some(w) = word.strip_prefix('[') {
                let Some((n, k)) = w.strip_suffix(']').and_then(|w| w.split_once(':')) else {
                    problems.push(format!("`{usage}`: bad `{word}`"));
                    continue 'usage;
                };
                optional_seen = true;
                (n.to_owned(), format!("arg:{}", if k == "text" { "greedy" } else { k }))
            } else {
                // The first word of a command may start with slashes (`/set`, typed `//set`).
                let body = if first { word.trim_start_matches('/') } else { word };
                let literal = !body.is_empty() && body.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c));
                if !literal || optional_seen {
                    problems.push(format!("`{usage}`: `{word}` is not a command word (or follows an optional argument)"));
                    continue 'usage;
                }
                (word.to_owned(), "literal".to_owned())
            };
            if first && vanilla.contains(&key.as_str()) {
                problems.push(format!("`{usage}`: vanilla has /{key}"));
                continue 'usage;
            }
            first = false;
            greedy_seen |= kind == "arg:greedy";
            path = format!("{path}/{key}");
            match tree.get(&path) {
                Some(k) if *k != kind => {
                    problems.push(format!("`{usage}`: `{key}` is another kind in an earlier usage"));
                    continue 'usage;
                }
                Some(_) => {}
                None => {
                    tree.insert(path.clone(), kind);
                }
            }
        }
    }
    problems
}

/// Vanilla's root commands (26.x), which Horizon leaves a mod's command out for.
const VANILLA_ROOTS: &[&str] = &[
    "advancement", "attribute", "ban", "ban-ip", "banlist", "bossbar", "clear", "clone", "damage", "data", "datapack", "debug", "defaultgamemode",
    "deop", "dialog", "difficulty", "effect", "enchant", "execute", "experience", "xp", "fetchprofile", "fill", "fillbiome", "forceload", "function",
    "gamemode", "gamerule", "give", "help", "item", "jfr", "kick", "kill", "list", "locate", "loot", "me", "msg", "tell", "w", "op", "pardon",
    "pardon-ip", "particle", "perf", "place", "playsound", "publish", "random", "recipe", "reload", "return", "ride", "rotate", "save-all",
    "save-off", "save-on", "say", "schedule", "scoreboard", "seed", "setblock", "setidletimeout", "setworldspawn", "spawnpoint", "spectate",
    "spreadplayers", "stop", "stopsound", "stopwatch", "summon", "swing", "tag", "team", "teammsg", "tm", "teleport", "tp", "tellraw", "test", "tick",
    "time", "title", "transfer", "trigger", "version", "waypoint", "weather", "whitelist", "worldborder", "chase", "dialog",
];

#[test]
fn every_usage_reaches_the_command_tree() {
    let usages = crate::horizon_worldedit_core::usages();
    let problems = tree_problems(&usages, VANILLA_ROOTS);
    assert!(problems.is_empty(), "{} usages would be left out of the tree:\n{}", problems.len(), problems.join("\n"));
    // Every command word has at least one usage, under the root WorldEdit registers it with.
    for (name, _) in crate::horizon_worldedit_core::engine::COMMANDS {
        let root = |r: &str| usages.iter().any(|u| u.split(' ').next() == Some(r));
        let slashed = format!("/{name}");
        if crate::horizon_worldedit_core::engine::SINGLE_SLASH.contains(name) {
            assert!(root(name) && !root(&slashed), "{name}");
        } else if crate::horizon_worldedit_core::engine::BOTH_FORMS.contains(name) {
            assert!(root(name) && root(&slashed), "{name}");
        } else {
            assert!(root(&slashed) && !root(name), "{name}");
        }
    }
    for root in ["/set", "/pos1", "/wand", "/copy", "/sel", "/size"] {
        assert!(usages.iter().any(|u| u.split(' ').next() == Some(root)), "{root}");
    }
}

#[test]
fn wand_item_gets_its_namespace() {
    let (c, problem) = Config::parse("wand_item = \"Wooden_Axe\"\n");
    assert!(problem.is_none());
    assert_eq!(c.wand_item, "minecraft:wooden_axe");
    assert_eq!(Config::parse("wand_item = \"minecraft:stick\"\n").0.wand_item, "minecraft:stick");
}

// ---- the live test run's selection and shape bugs: a selection made with //pos1 and //pos2 is the
// one every command reads, whatever the argument form, and a fresh area is changed in full ----

#[test]
fn one_selection_for_every_command() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.position = [44.5, 65.0, 60.5];
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 42,65,58"), "First position set to (42, 65, 58).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 46 69 62"), "Second position set to (46, 69, 62) (125).");
    let size = run(&mut e, &mut w, &a, "//size");
    assert!(size.contains("Position 1: (42, 65, 58)") && size.contains("# of blocks: 125"), "{size}");
    assert_eq!(run(&mut e, &mut w, &a, "//set stone"), "Operation completed (125 blocks affected)");
    assert!(run(&mut e, &mut w, &a, "//count stone").contains("125"));
    assert_eq!(run(&mut e, &mut w, &a, "//faces glass"), "98 blocks have been changed.");
    assert_eq!(w.count("glass"), 98);
    assert_eq!(run(&mut e, &mut w, &a, "//stack 2 up"), "250 blocks changed. Undo with //undo");
    assert_eq!(run(&mut e, &mut w, &a, "//inset 1"), "Region inset.");
    assert_eq!(run(&mut e, &mut w, &a, "//outset 1"), "Region outset.");
    assert!(run(&mut e, &mut w, &a, "//size").contains("# of blocks:"));
}

#[test]
fn shapes_change_a_fresh_area() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.position = [44.5, 65.0, 60.5];
    let n = |t: String| -> usize { t.split(' ').next().unwrap().parse().unwrap() };
    // WorldEdit widens a radius by one half: 3 is a sphere of 179 blocks.
    let full = n(run(&mut e, &mut w, &a, "//sphere stone 3"));
    assert_eq!(full, 179);
    run(&mut e, &mut w, &a, "//undo");
    // -h hollows the sphere: the same shell as //hsphere makes.
    let hollow = n(run(&mut e, &mut w, &a, "//sphere -h stone 3"));
    assert!(hollow > 0 && hollow < full, "{hollow}");
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(n(run(&mut e, &mut w, &a, "//hsphere stone 3")), hollow);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(n(run(&mut e, &mut w, &a, "//pyramid stone 3")), 25 + 9 + 1);
    run(&mut e, &mut w, &a, "//undo");
    assert!(n(run(&mut e, &mut w, &a, "//hpyramid glass 3")) > 0);
    run(&mut e, &mut w, &a, "//undo");
    assert!(n(run(&mut e, &mut w, &a, "//cone stone 3 4")) > 0);
    run(&mut e, &mut w, &a, "//undo");
    assert!(n(run(&mut e, &mut w, &a, "//hcyl stone 3 4")) > 0);
    run(&mut e, &mut w, &a, "//undo");
    run(&mut e, &mut w, &a, "//pos1 42,65,58");
    run(&mut e, &mut w, &a, "//pos2 46,69,62");
    assert_eq!(n(run(&mut e, &mut w, &a, "//line stone")), 5);
}

#[test]
fn schematics_never_print_a_path() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    let env = env("nopath");
    let dir = env.schematics_dir.display().to_string();
    let say = |e: &mut Engine, w: &mut FakeWorld, line: &str| {
        let r = e.command(w, &a, line, &env);
        let t = r.text();
        assert!(!t.contains(&dir) && !t.contains("/tmp"), "`{line}` printed a path: {t}");
        t
    };
    w.fill([0, 64, 0], [2, 66, 2], "stone");
    say(&mut e, &mut w, "//pos1 0,64,0");
    say(&mut e, &mut w, "//pos2 2,66,2");
    say(&mut e, &mut w, "//copy");
    assert_eq!(say(&mut e, &mut w, "//schem save house"), "(Please wait... saving schematic.)\nhouse saved.");
    assert!(say(&mut e, &mut w, "//schem list").contains("[L] house.schem"));
    assert_eq!(say(&mut e, &mut w, "//schem load house"), "(Please wait... loading schematic.)\nhouse loaded. Paste it with //paste");
    assert_eq!(say(&mut e, &mut w, "//schem delete house"), "house has been deleted.");
    assert_eq!(say(&mut e, &mut w, "//schem load nowhere"), "Schematic nowhere does not exist!");
}

// ---- other mods read and write the selection (WorldGuard's /rg define) ----

#[test]
fn selection_is_shared_with_other_mods() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(7);
    assert_eq!(e.selection_of(7), None);
    run(&mut e, &mut w, &a, "//pos1 5,64,5");
    assert_eq!(e.selection_of(7), None, "one corner is no selection");
    run(&mut e, &mut w, &a, "//pos2 1,70,9");
    assert_eq!(e.selection_of(7), Some(("minecraft:overworld".to_owned(), [5, 64, 5], [1, 70, 9])));
    e.select(7, "minecraft:the_nether", [0, 0, 0], [3, 3, 3]);
    assert_eq!(e.selection_of(7), Some(("minecraft:the_nether".to_owned(), [0, 0, 0], [3, 3, 3])));
    assert_eq!(e.take_outline_due(), vec![7]);
    assert!(e.take_outline_due().is_empty());
    // The same engine behind the module-level handle the `[api]` package calls.
    crate::horizon_worldedit_core::with(|e| e.select(9, "minecraft:overworld", [1, 2, 3], [4, 5, 6]));
    assert_eq!(crate::horizon_worldedit_core::with(|e| e.selection_of(9)), Some(("minecraft:overworld".to_owned(), [1, 2, 3], [4, 5, 6])));
}

// ---- the utility commands ----

#[test]
fn fill_and_fillr_fill_holes() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    // Radius 1, depth 1 on open air: the 3 x 3 layer round the block you stand in.
    assert_eq!(run(&mut e, &mut w, &a, "//fill stone 1"), "9 blocks have been filled.");
    run(&mut e, &mut w, &a, "//undo");
    // A pit: a floor and a ring of wall, 3 x 3 inside.
    w.fill([-2, 60, -2], [2, 60, 2], "stone");
    for (x, z) in (-2i32..=2).flat_map(|x| (-2i32..=2).map(move |z| (x, z))).filter(|&(x, z)| x.abs() == 2 || z.abs() == 2) {
        w.fill([x, 61, z], [x, 62, z], "stone");
    }
    let mut a = actor(1);
    a.position = [0.5, 62.0, 0.5];
    // Depth 2 goes down two layers, never out through the wall.
    assert_eq!(run(&mut e, &mut w, &a, "//fill gold_block 6 2"), "18 blocks have been filled.");
    assert_eq!(w.count("gold_block"), 18);
    run(&mut e, &mut w, &a, "//undo");
    // Recursive: all the way down (no depth), and the radius keeps it in.
    assert_eq!(run(&mut e, &mut w, &a, "//fillr gold_block 6"), "18 blocks have been filled.");
    assert_eq!(w.name_at([3, 62, 0]), "minecraft:air");
    // Bad input.
    assert!(fails(&mut e, &mut w, &a, "//fillr gold_block").contains("Usage"));
    assert_eq!(fails(&mut e, &mut w, &a, "//fill stone x"), "Number expected; string \"x\" given.");
}

#[test]
fn vanilla_fill_is_left_alone() {
    // `//fill stone 5` reaches the hook as `fill stone 5`; vanilla's `/fill` has seven words or more.
    assert!(crate::horizon_worldedit_core::is_shadowed("fill stone 5"));
    assert!(crate::horizon_worldedit_core::is_shadowed("//fill stone 5 2"));
    assert!(!crate::horizon_worldedit_core::is_shadowed("fill 0 0 0 5 5 5 stone"));
    assert!(!crate::horizon_worldedit_core::is_shadowed("fill stone"));
    assert!(crate::horizon_worldedit_core::is_shadowed("help set") && crate::horizon_worldedit_core::is_shadowed("help -p 2") && crate::horizon_worldedit_core::is_shadowed("rotate 90"));
    assert!(!crate::horizon_worldedit_core::is_shadowed("help") && !crate::horizon_worldedit_core::is_shadowed("help tp"));
}

#[test]
fn drain_and_fix_liquids() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([-3, 60, -3], [3, 60, 3], "stone");
    w.fill([-2, 61, -2], [2, 62, 2], "water");
    a.position = [0.5, 62.0, 0.5];
    assert_eq!(run(&mut e, &mut w, &a, "//drain 10"), "50 blocks have been drained.");
    assert_eq!(w.count("water"), 0);
    run(&mut e, &mut w, &a, "//undo");
    // Radius 1: the pool is drained within reach of a sphere, not beyond.
    let n: usize = run(&mut e, &mut w, &a, "//drain 1").split(' ').next().unwrap().parse().unwrap();
    assert!(n > 0 && n < 50, "{n}");
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(run(&mut e, &mut w, &a, "//drain -w 10"), "50 blocks have been drained.");
    // A single water block spreads sideways over the floor, never up, never into stone.
    run(&mut e, &mut w, &a, "//undo");
    run(&mut e, &mut w, &a, "//drain 10");
    w.fill([0, 61, 0], [0, 61, 0], "water");
    a.position = [0.5, 61.0, 0.5];
    // Radius 2: the 21 columns of the flat circle of radius 2.5, minus the water that is already there.
    assert_eq!(run(&mut e, &mut w, &a, "//fixwater 2"), "20 blocks have been fixed.");
    assert_eq!(w.count("water"), 21);
    assert_eq!(run(&mut e, &mut w, &a, "//fixlava 2"), "0 blocks have been fixed.");
    assert_eq!(fails(&mut e, &mut w, &a, "//drain"), "Usage: //drain [-w] <radius>");
}

#[test]
fn snow_thaw_green_extinguish() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([-4, 60, -4], [4, 60, 4], "stone");
    a.position = [0.5, 61.0, 0.5];
    // The 21 columns of the circle of radius 2.5 get a layer on top of the stone.
    assert_eq!(run(&mut e, &mut w, &a, "//snow 2 5"), "21 surfaces have been covered.");
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:snow[layers=1]");
    assert_eq!(w.name_at([3, 61, 0]), "minecraft:air");
    // Again: the layer is no ground, so nothing new; with -s the layers stack.
    assert_eq!(run(&mut e, &mut w, &a, "//snow 2 5"), "0 surfaces have been covered.");
    assert_eq!(run(&mut e, &mut w, &a, "//snow -s 2 5"), "21 surfaces have been covered.");
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:snow[layers=2]");
    // Thaw takes the snow off the top block of each column.
    assert_eq!(run(&mut e, &mut w, &a, "//thaw 2 5"), "13 blocks have been thawed.");
    assert_eq!(w.count("snow_block"), 0);
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:air");
    // Ice on top of water becomes water.
    w.fill([0, 61, 0], [1, 61, 0], "ice");
    // (and the snow of the ring that radius 2 left)
    assert_eq!(run(&mut e, &mut w, &a, "//thaw 3"), "10 blocks have been thawed.");
    assert_eq!(w.name_at([1, 61, 0]), "minecraft:water[level=0]");
    // Still water freezes, the stone next to it gets a layer.
    assert_eq!(run(&mut e, &mut w, &a, "//snow 1 5"), "9 surfaces have been covered.");
    assert_eq!(w.count("ice"), 2);
    // Green: dirt in the open becomes grass, dirt under stone stays; coarse dirt needs -f.
    w.fill([2, 61, 2], [2, 61, 2], "dirt");
    w.fill([-2, 61, -2], [-2, 62, -2], "dirt");
    w.fill([-2, 63, -2], [-2, 63, -2], "stone");
    w.fill([2, 61, -2], [2, 61, -2], "coarse_dirt");
    assert_eq!(run(&mut e, &mut w, &a, "//green 4 5"), "1 blocks have been greened.");
    assert_eq!(run(&mut e, &mut w, &a, "//green -f 4 5"), "1 blocks have been greened.");
    assert_eq!(w.name_at([-2, 62, -2]), "minecraft:dirt");
    // Fire in the cube round you goes; further away stays.
    w.fill([1, 62, 1], [2, 62, 1], "fire");
    w.fill([30, 62, 1], [30, 62, 1], "fire");
    assert_eq!(run(&mut e, &mut w, &a, "//extinguish 5"), "2 fires have been extinguished.");
    assert_eq!(w.count("fire"), 1);
    assert_eq!(run(&mut e, &mut w, &a, "//ex"), "1 fires have been extinguished.");
    assert_eq!(w.count("fire"), 0);
}

#[test]
fn limit_gmask_and_toggleplace() {
    let mut e = Engine::new(Config { max_blocks: 100, max_blocks_maximum: 100, ..Config::default() });
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.permission = 2;
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 9,64,9");
    assert_eq!(run(&mut e, &mut w, &a, "//limit"), "Block change limit set to 100.");
    assert_eq!(run(&mut e, &mut w, &a, "//limit 50"), "Block change limit set to 50. (Use //limit to go back to the default.)");
    assert!(fails(&mut e, &mut w, &a, "//set stone").contains("(50)"));
    assert_eq!(fails(&mut e, &mut w, &a, "//limit 500"), "Your maximum allowable limit is 100.");
    // -1 passes WorldEdit's check, but the maximum still holds for the edits themselves.
    assert_eq!(run(&mut e, &mut w, &a, "//limit -1"), "Block change limit set to -1. (Use //limit to go back to the default.)");
    assert_eq!(run(&mut e, &mut w, &a, "//set stone"), "Operation completed (100 blocks affected)");
    run(&mut e, &mut w, &a, "//limit");
    assert_eq!(run(&mut e, &mut w, &a, "//set dirt"), "Operation completed (100 blocks affected)");
    // An operator of the node's level may lift it.
    let mut e = Engine::new(Config { max_blocks: 100, max_blocks_maximum: 100, node_levels: [("worldedit.limit.unrestricted".to_string(), 2u8)].into(), ..Config::default() });
    assert_eq!(run(&mut e, &mut w, &a, "//limit 5000"), "Block change limit set to 5000. (Use //limit to go back to the default.)");
    // A grant of the permission system works the same as the level.
    let mut e = Engine::new(Config { max_blocks: 100, max_blocks_maximum: 100, ..Config::default() });
    a.permission = 0;
    a.granted.insert("worldedit.limit".into());
    a.granted.insert("worldedit.limit.unrestricted".into());
    assert_eq!(run(&mut e, &mut w, &a, "//limit 5000"), "Block change limit set to 5000. (Use //limit to go back to the default.)");
    a.permission = 2;
    // Global mask: only stone is changed, by every edit.
    let mut e = Engine::default();
    w.fill([0, 64, 0], [9, 64, 9], "dirt");
    w.fill([0, 64, 0], [4, 64, 9], "stone");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 9,64,9");
    assert_eq!(run(&mut e, &mut w, &a, "//gmask stone"), "Global mask set.");
    assert_eq!(run(&mut e, &mut w, &a, "//set gold_block"), "Operation completed (50 blocks affected)");
    assert_eq!(w.count("dirt"), 50);
    assert_eq!(run(&mut e, &mut w, &a, "//gmask"), "Global mask disabled.");
    assert_eq!(run(&mut e, &mut w, &a, "//set gold_block"), "Operation completed (50 blocks affected)");
    assert_eq!(w.count("gold_block"), 100);
    assert!(fails(&mut e, &mut w, &a, "//gmask nonsense").contains("No match"));
    // Toggleplace: shapes are made at position 1.
    run(&mut e, &mut w, &a, "//pos1 20,70,20");
    assert_eq!(run(&mut e, &mut w, &a, "//toggleplace"), "Now placing at pos #1.");
    run(&mut e, &mut w, &a, "//pyramid sand 2");
    assert_eq!(w.name_at([20, 70, 20]), "minecraft:sand");
    assert_eq!(run(&mut e, &mut w, &a, "//toggleplace"), "Now placing at the block you stand in.");
    run(&mut e, &mut w, &a, "//pyramid dirt 1");
    assert_eq!(w.name_at([0, 64, 0]), "minecraft:dirt");
}

#[test]
fn navigation_wand_and_clipboard_distribution() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    let r = e.command(&mut w, &a, "wand -n", &env("none"));
    assert_eq!(r.give, vec!["minecraft:compass".to_string()]);
    assert_eq!(r.text(), "Left click: jump to location; Right click: pass through walls");
    let mut nobody = actor(2);
    nobody.permission = 0;
    nobody.granted.insert("worldedit.wand".into());
    assert_eq!(fails(&mut e, &mut w, &nobody, "wand -n"), "You are not permitted to do that. Are you in the right mode?");
    assert_eq!(fails(&mut e, &mut w, &a, "//distr -c"), "Your clipboard is empty. Use //copy first.");
    w.fill([0, 64, 0], [1, 64, 0], "stone");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 2,64,0");
    run(&mut e, &mut w, &a, "//copy");
    w.blocks.clear();
    let r = run(&mut e, &mut w, &a, "//distr -c");
    assert!(r.contains("Total Block Count: 3") && r.contains("Stone") && r.contains("Air"), "{r}");
}

#[test]
fn trim_chunkinfo_and_listchunks() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    w.fill([3, 65, 4], [5, 67, 4], "stone");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 9,70,9");
    assert_eq!(run(&mut e, &mut w, &a, "//trim"), "Region trimmed.");
    assert_eq!(e.selection_of(1), Some(("minecraft:overworld".to_owned(), [3, 65, 4], [5, 67, 4])));
    assert_eq!(fails(&mut e, &mut w, &a, "//trim gold_block"), "No blocks matched the trim mask.");
    a.position = [-17.5, 64.0, 40.5];
    assert_eq!(run(&mut e, &mut w, &a, "/chunkinfo"), "Chunk: -2, 2\nOld format: 1q/2/c.-2.2.dat\nMcRegion: region/r.-1.0.mca");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 17,64,16");
    let r = run(&mut e, &mut w, &a, "/listchunks");
    assert!(r.starts_with("Listing chunks for: builder1\n") && r.contains("Selected Chunks") && r.ends_with("(0, 0)\n(0, 1)\n(1, 0)\n(1, 1)"), "{r}");
}

#[test]
fn placement_types_and_offsets() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 20,70,20");
    run(&mut e, &mut w, &a, "//pos2 24,72,26");
    assert_eq!(run(&mut e, &mut w, &a, "/placement min"), "Now placing at the minimum of the current selection.");
    run(&mut e, &mut w, &a, "//pyramid sand 1");
    assert_eq!(w.name_at([20, 70, 20]), "minecraft:sand");
    assert_eq!(run(&mut e, &mut w, &a, "/placement max 2 up"), "Now placing at an offset of (0, 2, 0) from the maximum of the current selection.");
    run(&mut e, &mut w, &a, "//pyramid gravel 1");
    assert_eq!(w.name_at([24, 74, 26]), "minecraft:gravel");
    assert_eq!(run(&mut e, &mut w, &a, "/placement world 1 5,6,7"), "Now placing at (5, 6, 7).");
    run(&mut e, &mut w, &a, "//pyramid dirt 1");
    assert_eq!(w.name_at([5, 6, 7]), "minecraft:dirt");
    assert_eq!(run(&mut e, &mut w, &a, "/placement here"), "Now placing at (0, 64, 0).");
    assert_eq!(run(&mut e, &mut w, &a, "/placement pos1 1 1,0,0"), "Now placing at an offset of (1, 0, 0) from pos #1.");
    assert_eq!(run(&mut e, &mut w, &a, "//toggleplace"), "Now placing at the block you stand in.");
    assert_eq!(run(&mut e, &mut w, &a, "//toggleplace"), "Now placing at pos #1.");
}

#[test]
fn searchitem_and_calc() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(fails(&mut e, &mut w, &a, "//searchitem st"), "Enter a longer search string (len > 2).");
    assert_eq!(fails(&mut e, &mut w, &a, "//searchitem -b -i stone"), "You cannot use both the 'b' and 'i' flags simultaneously.");
    let r = run(&mut e, &mut w, &a, "//searchitem stair");
    assert!(r.starts_with("(Please wait... searching items.)\n") && r.contains("Search results for 'stair'") && r.contains("Oak Stairs (minecraft:oak_stairs)"), "{r}");
    assert_eq!(run(&mut e, &mut w, &a, "//search zzzz"), "(Please wait... searching items.)\nNo results found.");
    // -i is the items that are not blocks, -b the blocks.
    assert!(run(&mut e, &mut w, &a, "//searchitem -i stick").contains("Stick (minecraft:stick)"));
    assert_eq!(run(&mut e, &mut w, &a, "//searchitem -b stick"), "(Please wait... searching items.)\nNo results found.");
    assert_eq!(fails(&mut e, &mut w, &a, "//searchitem -p 9 stone"), "Invalid page number");
    // Two plus two, printed as WorldEdit does (the words as a list).
    assert_eq!(run(&mut e, &mut w, &a, "//calc 2+2"), "[2+2] = 4");
    assert_eq!(run(&mut e, &mut w, &a, "//calc 1000 * 1000 / 3"), "[1000, *, 1000, /, 3] = 333,333.33333");
    assert_eq!(run(&mut e, &mut w, &a, "//eval sqrt(16)"), "[sqrt(16)] = 4");
    assert!(fails(&mut e, &mut w, &a, "//calc 2 +").starts_with("'2 +' could not be parsed as a valid expression"));
    assert!(fails(&mut e, &mut w, &a, "//calc").contains("Usage"));
}

#[test]
fn help_and_worldedit_subcommands() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    // `/we help` lists the commands, eight a page, sorted; a command gets its description and usage.
    let page1 = run(&mut e, &mut w, &a, "/we help");
    assert!(page1.starts_with("---") && page1.contains("Help") && page1.contains("Page 1 of "), "{page1}");
    assert_eq!(page1.lines().count(), 1 + 8 + 1);
    assert!(run(&mut e, &mut w, &a, "/we help -p 2").contains("Page 2 of "));
    assert_eq!(fails(&mut e, &mut w, &a, "/we help -p 99"), "Invalid page number");
    let set = run(&mut e, &mut w, &a, "help set");
    assert!(set.contains("Help for //set") && set.contains("Sets all the blocks in the region") && set.contains("Usage: //set <pattern>"), "{set}");
    assert!(run(&mut e, &mut w, &a, "help -s schem").contains("load: Load a schematic into your clipboard"));
    assert!(fails(&mut e, &mut w, &a, "help nonsense").contains("The command 'nonsense' could not be found."));
    assert!(fails(&mut e, &mut w, &a, "help schem nonsense").contains("The sub-command 'nonsense' under '/schematic' could not be found."));
    // Sub-commands of /we.
    let v = run(&mut e, &mut w, &a, "/we version");
    assert!(v.starts_with("WorldEdit version ") && v.contains("Platforms") && v.contains("Capabilities"), "{v}");
    assert_eq!(run(&mut e, &mut w, &a, "/worldedit trace"), "Trace mode now active.");
    assert_eq!(fails(&mut e, &mut w, &a, "/worldedit trace active"), "Trace mode already active.");
    assert_eq!(run(&mut e, &mut w, &a, "/we trace inactive"), "Trace mode now inactive.");
    assert_eq!(run(&mut e, &mut w, &a, "/we cui"), "");
    assert_eq!(fails(&mut e, &mut w, &a, "/we selector"), "Invalid sub-command 'selector'. Options: help, version, trace, reload, cui, tz, report\nUsage: /we <help|version|trace|reload|cui|tz|report>");
    assert_eq!(fails(&mut e, &mut w, &a, "/we limit"), "Invalid sub-command 'limit'. Options: help, version, trace, reload, cui, tz, report\nUsage: /we <help|version|trace|reload|cui|tz|report>");
    let tz = run(&mut e, &mut w, &a, "/we tz +01:00");
    assert!(tz.starts_with("Timezone set for this session to: +01:00\nThe current time in that timezone is: 1970-01-01 01:00:00"), "{tz}");
    assert_eq!(fails(&mut e, &mut w, &a, "/we tz bogus"), "Invalid timezone");
    // reload reads the config file; report writes a file and names it without its folder path.
    let env = env("reload");
    std::fs::write(&env.config_file, "max_blocks = 77\n").unwrap();
    let r = e.command(&mut w, &a, "/we reload", &env);
    assert_eq!(r.text(), "Configuration reloaded!");
    assert_eq!(e.config.max_blocks, 77);
    std::fs::write(&env.config_file, "max_blocks = \"x\"").unwrap();
    assert!(e.command(&mut w, &a, "/we reload", &env).lines[0].error);
    assert_eq!(e.config.max_blocks, 77);
    let r = e.command(&mut w, &a, "/we report", &env).text();
    assert!(r.starts_with("WorldEdit report written to ") && r.ends_with("report.txt") && !r.contains("/tmp"), "{r}");
}

#[test]
fn every_help_entry_is_a_command_of_ours() {
    // The help lists only what this server answers: each entry's names register a usage.
    let usages = crate::horizon_worldedit_core::usages();
    for e in crate::horizon_worldedit_core::engine::help_entries() {
        let name = e.name.trim_start_matches('/');
        // `//fill`, `//help` and `//rotate` share their names with vanilla's: heard by `is_shadowed`.
        // `//`, `/.s` and `/cs` are heard before the game parses them (`is_command`), not registered.
        if matches!(name, "fill" | "help" | "rotate" | "" | ".s" | "cs" | "stack") {
            continue;
        }
        let root = |r: &str| usages.iter().any(|u| u.split(' ').next() == Some(r));
        assert!(root(&format!("/{name}")) || root(name), "`{}` has no usage", e.name);
    }
}

// ---- tools ----

#[test]
fn tools_bind_and_click() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.held = Some("minecraft:stick".into());
    assert_eq!(run(&mut e, &mut w, &a, "/tool selwand"), "Selection wand bound to Stick.\nRun /tool unbind while holding the item to unbind it.");
    // Left click is position 1, right click position 2, on any item.
    assert_eq!(e.tool_click(&mut w, &a, true, [1, 64, 1], 0).unwrap().text(), "First position set to (1, 64, 1).");
    assert_eq!(e.tool_click(&mut w, &a, false, [3, 64, 3], 1000).unwrap().text(), "Second position set to (3, 64, 3) (9).");
    assert_eq!(e.selection_of(1), Some(("minecraft:overworld".to_owned(), [1, 64, 1], [3, 64, 3])));
    assert_eq!(run(&mut e, &mut w, &a, "/tool none"), "Tool unbound from your current item.");
    assert!(e.tool_click(&mut w, &a, true, [1, 64, 1], 5000).is_none());
    assert_eq!(run(&mut e, &mut w, &a, "/tool none"), "Your current item is not bound.");
    // Info.
    w.fill([5, 64, 5], [5, 64, 5], "oak_stairs[facing=east,half=bottom]");
    run(&mut e, &mut w, &a, "/tool info");
    assert_eq!(e.tool_click(&mut w, &a, false, [5, 64, 5], 6000).unwrap().text(), "@(5, 64, 5): Oak Stairs (minecraft:oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false])  (0/0)");
    assert!(e.tool_click(&mut w, &a, true, [5, 64, 5], 7000).is_none(), "the left click digs");
    // Replacer: right click places, left click takes the block as the pattern.
    run(&mut e, &mut w, &a, "/tool repl gold_block");
    assert!(e.tool_click(&mut w, &a, false, [6, 64, 6], 8000).unwrap().lines.is_empty());
    assert_eq!(w.name_at([6, 64, 6]), "minecraft:gold_block");
    w.fill([7, 64, 7], [7, 64, 7], "dirt");
    assert_eq!(e.tool_click(&mut w, &a, true, [7, 64, 7], 9000).unwrap().text(), "Replacer tool switched to: Dirt");
    e.tool_click(&mut w, &a, false, [8, 64, 8], 10_000);
    assert_eq!(w.name_at([8, 64, 8]), "minecraft:dirt");
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.name_at([8, 64, 8]), "minecraft:air");
    // Cycler: left click picks the next property, right click the next value.
    run(&mut e, &mut w, &a, "/tool cycler");
    assert_eq!(e.tool_click(&mut w, &a, false, [5, 64, 5], 11_000).unwrap().text(), "Value of facing is now south.");
    assert!(w.name_at([5, 64, 5]).contains("facing=south"));
    assert_eq!(e.tool_click(&mut w, &a, true, [5, 64, 5], 12_000).unwrap().text(), "Now cycling half.");
    assert_eq!(e.tool_click(&mut w, &a, false, [5, 64, 5], 13_000).unwrap().text(), "Value of half is now top.");
    assert_eq!(e.tool_click(&mut w, &a, false, [20, 64, 20], 14_000).unwrap().text(), "That block's data cannot be cycled!");
    // Flood fill: the connected blocks of the type within the range.
    w.fill([0, 70, 0], [4, 70, 0], "stone");
    run(&mut e, &mut w, &a, "/tool floodfill gold_block 3");
    e.tool_click(&mut w, &a, false, [0, 70, 0], 15_000);
    assert_eq!(w.count("gold_block"), 1 + 4, "the one before and the four within distance 3 of the corner");
    assert_eq!(fails(&mut e, &mut w, &a, "/tool floodfill gold_block 6"), "Maximum range is 5.");
    // A tool and a brush never share an item.
    run(&mut e, &mut w, &a, "/brush sphere stone 2");
    assert!(e.tool_click(&mut w, &a, false, [0, 70, 0], 20_000).is_none());
    assert_eq!(fails(&mut e, &mut w, &a, "/tool bogus"), "Invalid sub-command 'bogus'. Options: stacker, repl, lrbuild, floodfill, tree, info, cycler, none, selwand, deltree, navwand, farwand\nUsage: /tool <stacker|repl|lrbuild|floodfill|tree|info|cycler|none|selwand|deltree|navwand|farwand>");
    a.held = None;
    assert_eq!(fails(&mut e, &mut w, &a, "/tool info"), "Can't bind tool to Air: Blocks can't be used.");
}

#[test]
fn only_operators_and_granted_nodes_get_worldedit() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(7);
    a.permission = 0;
    // No node: refused everything, the wand and the commands without a node included.
    assert!(fails(&mut e, &mut w, &a, "//pos1").contains("not permitted"));
    assert!(fails(&mut e, &mut w, &a, "wand").contains("not permitted"));
    // `/we version` is registered without a permission (WorldEditCommands.version).
    assert!(!e.command(&mut w, &a, "//version", &env("none")).denied);
    // The selection node gives the selection, and not a change of the region.
    a.granted.insert("worldedit.selection.pos".into());
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 1 64 1");
    assert!(fails(&mut e, &mut w, &a, "//set stone").contains("not permitted"));
    assert_eq!(w.count("stone"), 0);
    a.granted.insert("worldedit.region.set".into());
    assert_eq!(run(&mut e, &mut w, &a, "//set stone"), "Operation completed (4 blocks affected)");
    // Creative only still applies to a granted player.
    let mut e = Engine::new(Config { creative_only: true, ..Config::default() });
    a.game_mode = 0;
    assert!(fails(&mut e, &mut w, &a, "//pos1 0,64,0").contains("creative"));
}

#[test]
fn history_expires_after_its_minutes() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(8);
    let at = |ms: i64| Env { now_ms: ms, ..env("history") };
    let minute = 60_000;
    e.command(&mut w, &a, "//pos1 0,64,0", &at(0));
    e.command(&mut w, &a, "//pos2 0,64,0", &at(0));
    // Nine minutes after the edit it can still be undone (and redone).
    e.command(&mut w, &a, "//set stone", &at(minute));
    let r = e.command(&mut w, &a, "//undo", &at(10 * minute));
    assert!(r.lines.iter().all(|l| !l.error), "{}", r.text());
    assert_eq!(w.count("stone"), 0);
    // An edit at minute 20, undone at minute 31: forgotten (expiration 10 minutes).
    e.command(&mut w, &a, "//set dirt", &at(20 * minute));
    let r = e.command(&mut w, &a, "//undo", &at(31 * minute));
    assert!(r.text().contains("Nothing left to undo"), "{}", r.text());
    assert_eq!(w.count("dirt"), 1);
}

#[test]
fn navigation_wand_left_click_jumps_to_the_block_in_sight() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    w.fill([-2, 63, -2], [2, 63, 2], "stone");
    let mut a = actor(9);
    a.position = [0.5, 64.0, 0.5];
    a.pitch = 90.0;
    a.held = Some("minecraft:compass".into());
    let r = e.nav_left_click(&w, &a, false, 0).expect("the compass is the navigation wand");
    assert_eq!(r.teleport, Some([0.5, 64.0, 0.5]));
    // Another item is left to the game.
    a.held = Some("minecraft:stone".into());
    assert!(e.nav_left_click(&w, &a, false, 0).is_none());
    // Without the node, and not an operator: left to the game.
    a.held = Some("minecraft:compass".into());
    a.permission = 0;
    assert!(e.nav_left_click(&w, &a, false, 0).is_none());
    a.granted.insert("worldedit.navigation.jumpto.tool".into());
    assert_eq!(e.nav_left_click(&w, &a, false, 0).unwrap().teleport, Some([0.5, 64.0, 0.5]));
}

#[test]
fn players_with_server_cui_off_get_no_outline() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let (a, b) = (actor(1), actor(2));
    for p in [&a, &b] {
        run(&mut e, &mut w, p, "//pos1 0,64,0");
        run(&mut e, &mut w, p, "//pos2 1 64 1");
    }
    e.set_cui_off([1u128].into());
    assert!(e.outline_of(1).is_none());
    assert!(e.outline_of(2).is_some());
}


// ---- navigation ----

#[test]
fn up_floats_on_glass_and_unstuck_frees() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    w.fill([-2, 63, -2], [2, 63, 2], "stone");
    let a = actor(5);
    let r = e.command(&mut w, &a, "//up 10", &env("none"));
    assert_eq!(r.text(), "Woosh!");
    assert_eq!(r.teleport, Some([0.5, 74.0, 0.5]));
    assert_eq!(w.name_at([0, 73, 0]), "minecraft:glass");
    // Stuck in stone: the first free spot above.
    w.fill([0, 64, 0], [0, 65, 0], "stone");
    let r = e.command(&mut w, &a, "/unstuck", &env("none"));
    assert_eq!(r.text(), "There you go!");
    assert_eq!(r.teleport, Some([0.5, 66.0, 0.5]));
    assert_eq!(e.command(&mut w, &a, "!", &env("none")).text(), "There you go!");
}

#[test]
fn ascend_and_ceil_find_the_floor_and_the_ceiling() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    w.fill([-2, 63, -2], [2, 63, 2], "stone");
    w.fill([-2, 70, -2], [2, 70, 2], "stone");
    let a = actor(6);
    let r = e.command(&mut w, &a, "ceil", &env("none"));
    assert_eq!(r.text(), "Woosh!");
    assert_eq!(r.teleport, Some([0.5, 68.0, 0.5]));
    assert_eq!(fails(&mut e, &mut w, &a, "/descend"), "No free spot below you found.");
}

#[test]
fn a_command_runs_only_in_the_slash_form_it_is_defined_with() {
    use crate::horizon_worldedit_core::form_allows;
    // `//set`-style commands: two slashes only.
    assert!(form_allows("set stone", true) && !form_allows("set stone", false));
    assert!(form_allows("pos1", true) && !form_allows("pos1", false));
    assert!(form_allows("up 5", true) && !form_allows("up 5", false));
    assert!(form_allows("rotate 90", true) && !form_allows("rotate 90", false));
    // `/we`-style commands: one slash only.
    assert!(form_allows("we ver", false) && !form_allows("we ver", true));
    assert!(form_allows("tool none", false) && !form_allows("tool none", true));
    assert!(form_allows("!", false) && !form_allows("!", true));
    // Both forms.
    assert!(form_allows("brush none", false) && form_allows("brush none", true));
    assert!(form_allows("undo", false) && form_allows("undo", true));
}

#[test]
fn non_cuboid_selectors() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(7);
    assert_eq!(run(&mut e, &mut w, &a, "//sel sphere"), "Sphere selector: left click=center, right click to set radius");
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 0,64,0"), "Center position set to (0, 64, 0).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 3,64,0"), "Radius set to 3.0 (179).");
    assert_eq!(run(&mut e, &mut w, &a, "//set stone"), "Operation completed (179 blocks affected)");
    assert_eq!(w.count("stone"), 179);
    assert_eq!(w.name_at([3, 64, 0]), "minecraft:stone");
    assert_eq!(w.name_at([3, 66, 2]), "minecraft:air");
    assert_eq!(run(&mut e, &mut w, &a, "//count stone"), "Counted: 179");
    // Cylinder: radius from the farther click, height from both.
    assert_eq!(run(&mut e, &mut w, &a, "//sel cyl"), "Cylindrical selector: Left click=center, right click to extend");
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 20,70,20"), "Starting a new cylindrical selection at (20, 70, 20).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 22,72,20"), "Radius set to 2/0 blocks. (11)");
    // Polygon: a triangle, walls only on its sides.
    assert_eq!(run(&mut e, &mut w, &a, "//sel poly"), "2D polygon selector: Left/right click to add a point.\n20 points maximum.");
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 40,64,40"), "Starting a new polygon at (40, 64, 40).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 44,64,40"), "Added point #2 at (44, 64, 40).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 40,64,44"), "Added point #3 at (40, 64, 44).");
    assert_eq!(fails(&mut e, &mut w, &a, "//pos2 40,64,44"), "Position already set.");
    assert_eq!(run(&mut e, &mut w, &a, "//set gold_block"), "Operation completed (15 blocks affected)");
    assert_eq!(w.name_at([41, 64, 41]), "minecraft:gold_block");
    assert_eq!(w.name_at([44, 64, 44]), "minecraft:air");
    assert!(run(&mut e, &mut w, &a, "//size").starts_with("Type: Polygonal2DRegionSelector\n# points: 3"));
    assert_eq!(fails(&mut e, &mut w, &a, "//expand 2 east"), "Polygons can only be expanded vertically.");
    assert_eq!(run(&mut e, &mut w, &a, "//expand 2 up"), "Region expanded 30 blocks");
    // Convex hull.
    assert_eq!(run(&mut e, &mut w, &a, "//sel convex"), "Convex polyhedral selector: Left click=First vertex, right click to add more.\n20 points maximum.");
    assert_eq!(run(&mut e, &mut w, &a, "//pos1 60,64,60"), "Started new selection with vertex (60, 64, 60).");
    assert_eq!(run(&mut e, &mut w, &a, "//pos2 68,64,60"), "Added vertex (68, 64, 60) to the selection.");
    assert_eq!(fails(&mut e, &mut w, &a, "//expand 1 up"), "Cannot expand a convex polyhedral region.");
    // Back to a box.
    assert_eq!(run(&mut e, &mut w, &a, "//sel cuboid"), "Cuboid: left click for point 1, right click for point 2");
    assert!(run(&mut e, &mut w, &a, "//size").starts_with("Type: Cuboid"));
}

#[test]
fn generate_and_deform_with_expressions() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(8);
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    run(&mut e, &mut w, &a, "//pos2 8,72,8");
    // A ball of radius 1 in unit coordinates fills the middle of the box.
    let r = run(&mut e, &mut w, &a, "//generate stone x*x+y*y+z*z<1");
    assert!(r.ends_with("blocks have been created."), "{r}");
    assert_eq!(w.name_at([4, 68, 4]), "minecraft:stone");
    assert_eq!(w.name_at([0, 64, 0]), "minecraft:air");
    // Raw coordinates: the plane x == 2.
    run(&mut e, &mut w, &a, "//generate -r gold_block x==2");
    assert_eq!(w.name_at([2, 70, 5]), "minecraft:gold_block");
    assert_eq!(fails(&mut e, &mut w, &a, "//generate stone foo>1"), "Evaluation error at 1: Variable 'foo' is not bound");
    // Deform: shift every block's source one east (raw), so the gold plane moves west.
    run(&mut e, &mut w, &a, "//deform -r x += 1");
    assert_eq!(w.name_at([1, 70, 5]), "minecraft:gold_block");
}

#[test]
fn butcher_and_remove() {
    use crate::horizon_worldedit_core::EntityInfo;
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(9);
    let mob = |id: u64, kind: &str, x: f64, living: bool, named: bool| EntityInfo { id, kind: kind.into(), pos: [x, 64.0, 0.5], living, named, tamed: false };
    w.mobs = vec![
        mob(1, "minecraft:zombie", 2.0, true, false),
        mob(2, "minecraft:cow", 3.0, true, false),
        mob(3, "minecraft:zombie", 4.0, true, true),
        mob(4, "minecraft:item", 1.0, false, false),
        mob(5, "minecraft:zombie", 90.0, true, false),
        mob(6, "minecraft:villager", 3.0, true, false),
    ];
    assert_eq!(run(&mut e, &mut w, &a, "/butcher 10"), "1 mobs have been killed in a radius of 10.");
    assert_eq!(run(&mut e, &mut w, &a, "/butcher -a -n 10"), "2 mobs have been killed in a radius of 10.");
    assert_eq!(run(&mut e, &mut w, &a, "/remove items 10"), "1 entities have been marked for removal.");
    assert_eq!(run(&mut e, &mut w, &a, "/butcher 100"), "1 mobs have been killed in a radius of 100.");
    assert!(fails(&mut e, &mut w, &a, "/remove bogus 5").starts_with("Invalid value for <remover> (Acceptable types"));
}

#[test]
fn session_options_say_what_worldedit_says() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(7);
    assert_eq!(run(&mut e, &mut w, &a, "//timeout"), "Timeout time set to 100ms.");
    assert_eq!(run(&mut e, &mut w, &a, "//timeout 250"), "Timeout time set to 250ms. (Use //timeout to go back to the default.)");
    assert_eq!(
        run(&mut e, &mut w, &a, "//fast"),
        "Fast mode enabled. Lighting in the affected chunks may be wrong and/or you may need to rejoin to see changes."
    );
    assert_eq!(fails(&mut e, &mut w, &a, "//fast on"), "Fast mode already enabled.");
    assert_eq!(run(&mut e, &mut w, &a, "//fast off"), "Fast mode disabled.");
    assert_eq!(run(&mut e, &mut w, &a, "//perf lighting"), "Side effect \"Lighting\" is set to On");
    assert_eq!(run(&mut e, &mut w, &a, "//perf neighbors off"), "Side effect \"Neighbors\" set to Off");
    assert_eq!(fails(&mut e, &mut w, &a, "//perf neighbors off"), "Side effect \"Neighbors\" is already Off");
    assert!(run(&mut e, &mut w, &a, "//perf").contains("Entity AI: Off"));
    assert_eq!(run(&mut e, &mut w, &a, "//reorder"), "The reorder mode is multi");
    assert_eq!(run(&mut e, &mut w, &a, "//reorder fast"), "The reorder mode is now fast");
    assert_eq!(fails(&mut e, &mut w, &a, "//reorder sideways"), "Usage: //reorder [mode]");
    assert_eq!(fails(&mut e, &mut w, &a, "//watchdog"), "This platform has no watchdog hook.");
    assert_eq!(run(&mut e, &mut w, &a, "//drawsel off"), "Server CUI disabled.");
    assert_eq!(fails(&mut e, &mut w, &a, "//drawsel off"), "Server CUI already disabled.");
    assert!(run(&mut e, &mut w, &a, "//registry block zzzq").contains("No results found."));
    // The far wand is bound like the other tools; its binding takes the item in hand.
    a.held = Some("minecraft:stick".into());
    assert!(run(&mut e, &mut w, &a, "//tool farwand").starts_with("Far wand tool bound to"));
    a.held = None;
}

#[test]
fn brush_settings_range_size_tracemask() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.held = Some("minecraft:blaze_rod".into());
    for c in ["/range 5", "/size 2", "/tracemask stone", "/mask air", "/material stone"] {
        assert_eq!(fails(&mut e, &mut w, &a, c), "You have no brush bound to your current item. Try /brush sphere for a basic brush.");
    }
    run(&mut e, &mut w, &a, "/brush sphere dirt 1");
    assert_eq!(run(&mut e, &mut w, &a, "/range 5"), "Brush range set.");
    assert_eq!(run(&mut e, &mut w, &a, "/size 3"), "Brush size set.");
    assert_eq!(fails(&mut e, &mut w, &a, "/size 9"), "Maximum brush radius (in configuration): 5");
    assert_eq!(run(&mut e, &mut w, &a, "/tracemask stone"), "Trace mask set.");
    assert_eq!(run(&mut e, &mut w, &a, "/tracemask"), "Trace mask disabled.");
    assert_eq!(run(&mut e, &mut w, &a, "/material gold_block"), "Brush material set.");
    // The selection's `//size` still works beside `/size 3`.
    assert!(fails(&mut e, &mut w, &a, "//size").contains("selection"));
    // Size 3 replaces the radius 1: a sphere of 3 is bigger than one of 1.
    w.fill([-10, 60, -10], [10, 60, 10], "stone");
    a.position = [0.5, 61.0, 0.5];
    a.pitch = 90.0;
    e.brush_use(&mut w, &a, Some([0, 60, 0]), 0).unwrap();
    assert!(w.count("gold_block") > 7, "{}", w.count("gold_block"));
    // A trace along the view: straight down it hits the top of what the brush put there.
    let hit = crate::horizon_worldedit_core::engine::tools_target(&w, &a, 500);
    assert_eq!(hit, Some([0, 61, 0]));
}

#[test]
fn super_pickaxe_modes() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.held = Some("minecraft:iron_pickaxe".into());
    w.fill([0, 60, 0], [2, 62, 2], "stone");
    assert_eq!(run(&mut e, &mut w, &a, "//"), "Super pickaxe enabled.");
    assert_eq!(fails(&mut e, &mut w, &a, "/, on"), "Super pickaxe already enabled.");
    assert_eq!(run(&mut e, &mut w, &a, "/, off"), "Super pickaxe disabled.");
    assert_eq!(fails(&mut e, &mut w, &a, "/, off"), "Super pickaxe already disabled.");
    assert_eq!(fails(&mut e, &mut w, &a, "/, maybe"), "Not a boolean value: maybe");
    assert!(e.tool_click(&mut w, &a, true, [1, 61, 1], 0).is_none());
    assert_eq!(run(&mut e, &mut w, &a, "/sp single"), "Mode is now single. Left click with a pickaxe. // to disable.");
    assert!(e.tool_click(&mut w, &a, true, [1, 61, 1], 1000).is_some());
    assert_eq!(w.name_at([1, 61, 1]), "minecraft:air");
    assert_eq!(w.count("stone"), 26);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.count("stone"), 27);
    assert_eq!(fails(&mut e, &mut w, &a, "/sp area 6"), "Maximum range is 5.");
    assert_eq!(run(&mut e, &mut w, &a, "/sp area 1"), "Mode is now area. Left click with a pickaxe. // to disable.");
    e.tool_click(&mut w, &a, true, [1, 61, 1], 2000);
    assert_eq!(w.count("stone"), 0);
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(run(&mut e, &mut w, &a, "/pickaxe recur 1"), "Mode is now recursive. Left click with a pickaxe. // to disable.");
    e.tool_click(&mut w, &a, true, [1, 61, 1], 3000);
    // Within distance 1 of the clicked block: it and its six neighbours.
    assert_eq!(w.count("stone"), 27 - 7);
    // A pickaxe off the list does nothing; bedrock is left to the game.
    a.held = Some("minecraft:stick".into());
    assert!(e.tool_click(&mut w, &a, true, [0, 60, 0], 4000).is_none());
}

#[test]
fn tree_deltree_stacker_lrbuild() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    w.states.push(crate::horizon_worldedit_core::block::BlockState::new("minecraft:oak_leaves", &[]));
    let mut a = actor(1);
    a.held = Some("minecraft:stick".into());
    w.fill([-5, 60, -5], [5, 60, 5], "stone");
    assert_eq!(run(&mut e, &mut w, &a, "/tool tree"), "Tree tool bound to Stick.\nRun /tool unbind while holding the item to unbind it.");
    assert!(e.tool_click(&mut w, &a, false, [0, 60, 0], 0).unwrap().lines.is_empty());
    assert_eq!(w.planted, vec!["minecraft:oak".to_string()]);
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:oak_log[axis=y]");
    run(&mut e, &mut w, &a, "//undo");
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:air");
    assert_eq!(fails(&mut e, &mut w, &a, "/tool tree Bad!Type"), "Not a valid tree type: Bad!Type");
    run(&mut e, &mut w, &a, "/tool tree bigtree");
    e.tool_click(&mut w, &a, false, [3, 60, 3], 1000);
    assert_eq!(w.planted[1], "minecraft:fancy_oak");
    // deltree: a tree standing on the ground is not floating; a floating one goes.
    run(&mut e, &mut w, &a, "/tool deltree");
    assert_eq!(e.tool_click(&mut w, &a, false, [3, 61, 3], 2000).unwrap().text(), "That's not a floating tree.");
    assert_eq!(e.tool_click(&mut w, &a, false, [4, 60, 4], 2500).unwrap().text(), "That's not a tree.");
    let logs_before = w.count("oak_log[axis=y]");
    w.fill([20, 80, 20], [20, 82, 20], "oak_log[axis=y]");
    e.tool_click(&mut w, &a, false, [20, 81, 20], 3000);
    assert_eq!(w.count("oak_log[axis=y]"), logs_before, "the floating tree is removed");
    // stacker: the clicked block along the clicked face, until something is in the way.
    run(&mut e, &mut w, &a, "/tool stacker 3");
    w.fill([10, 61, 10], [10, 61, 10], "gold_block");
    e.tool_click_face(&mut w, &a, false, [10, 61, 10], Some([1, 0, 0]), 4000);
    assert_eq!(w.count("gold_block"), 4);
    assert!(e.tool_click(&mut w, &a, false, [10, 61, 10], 5000).is_none(), "no face, no stack");
    // lrbuild: right click places the first pattern on top of the block in sight.
    run(&mut e, &mut w, &a, "/tool lrbuild stone dirt");
    a.position = [0.5, 70.0, 0.5];
    a.pitch = 90.0;
    assert!(e.tool_click(&mut w, &a, false, [0, 0, 0], 6000).unwrap().lines.is_empty());
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:stone");
    e.tool_click(&mut w, &a, true, [0, 0, 0], 7000);
    assert_eq!(w.name_at([0, 61, 0]), "minecraft:stone", "left click: dirt goes above the stone it sees");
}

#[test]
fn size_reaches_every_brush_with_a_radius() {
    use crate::horizon_worldedit_core::session::BrushShape;
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.held = Some("minecraft:blaze_rod".into());
    run(&mut e, &mut w, &a, "/brush butcher 2");
    run(&mut e, &mut w, &a, "/size 4");
    let mut shape = BrushShape::Butcher { radius: 2.0, flags: 0 };
    e.apply_size(&a, "minecraft:blaze_rod", &mut shape);
    assert!(matches!(shape, BrushShape::Butcher { radius, .. } if radius == 4.0));
    let mut shape = BrushShape::Snow { shape: 0, radius: 1.0, stack: false };
    e.apply_size(&a, "minecraft:blaze_rod", &mut shape);
    assert!(matches!(shape, BrushShape::Snow { radius, .. } if radius == 4.0));
    let mut shape = BrushShape::Terrain { kind: 0, shape: 0, radius: 1.0, density: 1.0, arg: String::new(), column: false };
    e.apply_size(&a, "minecraft:blaze_rod", &mut shape);
    assert!(matches!(shape, BrushShape::Terrain { radius, .. } if radius == 4.0));
    let mut shape = BrushShape::Morph { radius: 1.0, min_erode: 0, erode_iter: 0, min_dilate: 0, dilate_iter: 0 };
    e.apply_size(&a, "minecraft:blaze_rod", &mut shape);
    assert!(matches!(shape, BrushShape::Morph { radius, .. } if radius == 4.0));
}

// ---- round 6 ----

#[test]
fn pos_sets_corners_and_the_selector() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(run(&mut e, &mut w, &a, "//pos 1,64,1 3,64,3"), "Position 1: (1, 64, 1)\nPosition 2: (3, 64, 3)\nPositions updated.");
    assert_eq!(e.selection_of(1), Some(("minecraft:overworld".to_owned(), [1, 64, 1], [3, 64, 3])));
    // Without coordinates both corners are where the player stands.
    assert_eq!(run(&mut e, &mut w, &a, "//pos"), "Position 1: (0, 64, 0)\nPosition 2: (0, 64, 0)\nPositions updated.");
    // `-s` chooses the selector first, and a polygon says how many points it takes.
    let text = run(&mut e, &mut w, &a, "//pos -s poly 1,64,1");
    assert!(text.starts_with("2D polygon selector: Left/right click to add a point.\n20 points maximum.\n# points: "), "{text}");
}

#[test]
fn toggleeditwand_reminds_that_the_wand_is_a_tool() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(
        run(&mut e, &mut w, &a, "/toggleeditwand"),
        "The selection wand is now a normal tool. You can disable it with /tool none and rebind it to any item with /tool selwand or get a new wand with //wand."
    );
}

#[test]
fn update_applies_the_side_effects_to_the_selection() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos 0,64,0 1,64,1");
    assert_eq!(run(&mut e, &mut w, &a, "//update"), "Applied side effects to the selection.");
    assert_eq!(w.side_effects.len(), 4);
    assert!(w.side_effects.iter().all(|s| (s.1, s.2, s.3) == (true, true, true)));
    w.side_effects.clear();
    run(&mut e, &mut w, &a, "//update lighting");
    assert!(w.side_effects.iter().all(|s| (s.1, s.2, s.3) == (true, false, false)));
    assert!(fails(&mut e, &mut w, &a, "//update nonsense").contains("Unknown side effect"));
}

#[test]
fn feature_and_structure_use_the_placement_position() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(run(&mut e, &mut w, &a, "//feature oak"), "Feature created.");
    assert_eq!(w.planted, vec!["minecraft:oak".to_owned()]);
    assert_eq!(run(&mut e, &mut w, &a, "//structure village_plains"), "Structure created.");
    assert_eq!(w.structures, vec!["minecraft:village_plains".to_owned()]);
    assert_eq!(fails(&mut e, &mut w, &a, "//structure nothing"), "Failed to generate structure. Is it a valid spot for it?");
}

#[test]
fn generatebiome_sets_the_biome_where_the_expression_holds() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos 0,64,0 7,64,7");
    // The right half of the box (x above the middle).
    assert_eq!(run(&mut e, &mut w, &a, "//generatebiome plains x>0"), "32 biomes affected.");
    assert_eq!(run(&mut e, &mut w, &a, "//gb minecraft:plains 1"), "64 biomes affected.");
    assert!(fails(&mut e, &mut w, &a, "//gb plains").contains("Usage"));
}

#[test]
fn forestgen_and_pumpkins_report_their_counts() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    w.fill([-12, 60, -12], [12, 63, 12], "minecraft:grass_block");
    let text = run(&mut e, &mut w, &a, "/forestgen 5 oak 100");
    assert!(text.ends_with(" trees created."), "{text}");
    assert!(!w.planted.is_empty());
    assert!(fails(&mut e, &mut w, &a, "/forestgen 5 oak 101").contains("Density must be between 0 and 100"));
    let text = run(&mut e, &mut w, &a, "/pumpkins 5");
    assert!(text.ends_with(" pumpkin patches created."), "{text}");
}

#[test]
fn apply_and_paint_brushes_bind_and_place() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(1);
    a.held = Some("minecraft:stick".into());
    assert_eq!(run(&mut e, &mut w, &a, "/brush apply sphere 2 set stone"), "Set brush to set replace blocks.\nRun /brush unbind while holding the item to unbind it.");
    assert!(e.brush_use(&mut w, &a, Some([0, 64, 0]), 0).is_some());
    assert!(w.count("stone") > 20);
    let text = run(&mut e, &mut w, &a, "/brush apply sphere 2 item minecraft:bone_meal");
    assert!(text.starts_with("WARNING: This brush simulates item usages."), "{text}");
    assert!(text.contains("Set brush to set application of the item minecraft:bone_meal."), "{text}");
    e.brush_use(&mut w, &a, Some([0, 64, 0]), 5000);
    assert!(w.used.iter().all(|(_, item)| item == "minecraft:bone_meal") && !w.used.is_empty());
    // A paint brush paints the ground of its (one block high) layer and skips columns that are buried (`LayerVisitor`:
    // "abort if we are underground"), so it needs open ground: a fresh world with stone up to the layer, air above.
    let mut ground = FakeWorld::new();
    ground.fill([-4, 60, -4], [4, 64, 4], "stone");
    run(&mut e, &mut ground, &a, "/brush paint cylinder 3 100 set glass");
    assert!(e.brush_use(&mut ground, &a, Some([0, 64, 0]), 9000).is_some());
    assert!(ground.count("glass") > 0);
    assert_eq!(run(&mut e, &mut w, &a, "/brush deform sphere 3 y-=1"), "Set brush to deformation of y-=1.\nRun /brush unbind while holding the item to unbind it.");
    assert!(fails(&mut e, &mut w, &a, "/brush apply sphere 2 nonsense stone").contains("could not be found"));
}

#[test]
fn the_expression_language_runs_loops_and_the_calc_follows_the_grammar() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(run(&mut e, &mut w, &a, "//calc 2^3^2"), "[2^3^2] = 64");
    assert_eq!(run(&mut e, &mut w, &a, "//calc s = 0; for (i = 1, 10) { s += i } s"), "[s, =, 0;, for, (i, =, 1,, 10), {, s, +=, i, }, s] = 55");
    assert!(fails(&mut e, &mut w, &a, "//calc 1 +").contains("could not be parsed"));
    run(&mut e, &mut w, &a, "//pos 0,64,0 7,64,7");
    let text = run(&mut e, &mut w, &a, "//generate stone x*x + y*y + z*z < 1 && z > -0.5");
    assert!(text.ends_with("blocks have been created."), "{text}");
    assert!(w.count("stone") > 0);
}

#[test]
fn masks_that_need_a_position() {
    use crate::horizon_worldedit_core::pattern::{set_ctx, Area, MaskCtx};
    let mut w = FakeWorld::new();
    w.fill([0, 60, 0], [2, 60, 2], "stone");
    let stone = w.id("stone");
    let air = w.id("air");
    let exposed = Mask::parse(&w, "#exposed", None).unwrap();
    assert!(exposed.hits_at(&w, [1, 60, 1], stone) && !exposed.hits_at(&w, [1, 61, 1], air));
    // `>stone`: the block below is stone; `<stone`: the block above; `~stone`: any neighbour.
    assert!(Mask::parse(&w, ">stone", None).unwrap().hits_at(&w, [1, 61, 1], air));
    assert!(!Mask::parse(&w, ">stone", None).unwrap().hits_at(&w, [1, 62, 1], air));
    assert!(Mask::parse(&w, "<stone", None).unwrap().hits_at(&w, [1, 59, 1], air));
    assert!(Mask::parse(&w, "~stone", None).unwrap().hits_at(&w, [3, 60, 1], air));
    assert!(Mask::parse(&w, "%100", None).unwrap().hits_at(&w, [1, 61, 1], air));
    assert!(!Mask::parse(&w, "%0", None).unwrap().hits_at(&w, [1, 61, 1], air));
    let expr = Mask::parse(&w, "=x>1", None).unwrap();
    assert!(expr.hits_at(&w, [2, 60, 0], stone) && !expr.hits_at(&w, [0, 60, 0], stone));
    // "=x >" is two parts in WorldEdit too (the expression and a lone ">", the block below exists), so it is no error.
    assert!(Mask::parse(&w, "=x >", None).is_ok());
    assert!(Mask::parse(&w, "=(x", None).is_err());
    assert!(Mask::parse(&w, "#region", None).is_err());
    set_ctx(MaskCtx { region: Some(Area::Box(crate::horizon_worldedit_core::region::Cuboid::new([0, 60, 0], [1, 60, 1]))), ..MaskCtx::default() });
    let region = Mask::parse(&w, "#region", None).unwrap();
    assert!(region.hits_at(&w, [1, 60, 1], stone) && !region.hits_at(&w, [2, 60, 2], stone));
    set_ctx(MaskCtx::default());
    assert!(Mask::parse(&w, "#fullcube", None).unwrap().hits(&w, stone));
}

#[test]
fn patterns_that_look_at_the_world() {
    let mut w = FakeWorld::new();
    w.blocks.insert([0, 64, 0], w.id("oak_stairs[facing=east,half=bottom]"));
    // `^[half=top]` turns the block that stands there.
    let flip = Pattern::parse(&w, "^[half=top]", None).unwrap();
    assert!(flip.is_dynamic());
    let turned = w.describe(flip.pick_with(&w, 0, [0, 64, 0]));
    assert_eq!((turned.prop("half"), turned.prop("facing")), (Some("top"), Some("east")));
    // `^stone_slab` makes the block a slab and keeps the properties that fit.
    let to_slab = Pattern::parse(&w, "^stone_slab", None).unwrap();
    assert_eq!(w.describe(to_slab.pick_with(&w, 0, [0, 64, 0])).name, "minecraft:stone_slab");
    // `*oak_stairs[facing=east]` is any of the four east states.
    let any = Pattern::parse(&w, "*oak_stairs[facing=east]", None).unwrap();
    for x in 0..20 {
        let s = w.describe(any.pick_with(&w, 5, [x, 64, 0]));
        assert_eq!((s.name.as_str(), s.prop("facing")), ("minecraft:oak_stairs", Some("east")));
    }
    assert_eq!(Pattern::parse(&w, "^[a=b,a=c]", None).unwrap_err(), "Duplicate property: a");
    assert_eq!(Pattern::parse(&w, "^[half]", None).unwrap_err(), "Missing '=' separator");
    assert!(Pattern::parse(&w, "#clipboard", None).is_err());
}

#[test]
fn polygon_and_polyhedron_points_are_limited() {
    let mut e = Engine::default();
    e.config.max_polygonal_max = 3;
    e.config.max_polygonal_default = -1;
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//sel poly");
    run(&mut e, &mut w, &a, "//pos1 0,64,0");
    for i in 1..=6 {
        let _ = e.command(&mut w, &a, &format!("//pos2 {i},64,{}", i * 2), &env("none"));
    }
    // The selector takes a point while it holds no more than the limit, so limit + 1 points at most.
    let size = run(&mut e, &mut w, &a, "//size");
    assert!(size.lines().any(|l| l == "# points: 4"), "{size}");
}

#[test]
fn a_timeout_above_the_maximum_is_refused() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(fails(&mut e, &mut w, &a, "//timeout 500"), "Your maximum allowable timeout is 300ms.");
    assert_eq!(run(&mut e, &mut w, &a, "//timeout 200"), "Timeout time set to 200ms. (Use //timeout to go back to the default.)");
    assert_eq!(run(&mut e, &mut w, &a, "//timeout"), "Timeout time set to 100ms.");
}

#[test]
fn block_strings_follow_the_block_parser() {
    use crate::horizon_worldedit_core::nbt::Tag;
    use crate::horizon_worldedit_core::pattern::take_pending_nbt;
    let w = FakeWorld::new();
    let name = |spec: &str| w.describe(Pattern::parse(&w, spec, None).unwrap().entries[0].1).name;
    // Legacy ids: `1` is stone, `3` dirt, `1:1` granite is not in this world.
    assert_eq!(name("1"), "minecraft:stone");
    assert_eq!(name("3:0"), "minecraft:dirt");
    // The block entity data goes with the block that was picked.
    let p = Pattern::parse(&w, "stone{Foo:1b}", None).unwrap();
    let _ = take_pending_nbt();
    p.pick(0, [1, 2, 3]);
    assert_eq!(take_pending_nbt().get(&[1, 2, 3]).and_then(|t| t.get("Foo")), Some(&Tag::Byte(1)));
    // A comma inside the braces does not split the list.
    assert_eq!(Pattern::parse(&w, "stone{a:1b,b:2b},dirt", None).unwrap().entries.len(), 2);
    for (spec, message) in [
        ("stone{a:1", "NBT is missing trailing '}'"),
        ("oak_stairs[facing=east", "State is missing trailing ']'"),
        ("stone{a:1}[x=y]", "Block state must come before NBT data, found '[x=y]'"),
        ("stone[x=y][z=w]", "Only one block state section is allowed, found '[z=w]'"),
        ("stone{a:1}{b:2}", "Only one NBT section is allowed, found '{b:2}'"),
        ("oak_stairs[facing=nowhere]", "Unknown value 'nowhere' for property 'facing'"),
        ("oak_stairs[facing]", "Bad state format in facing"),
        ("oak_stairs[facing=east,facing=west]", "Duplicate property: facing"),
        ("[facing=east]", "Missing block type in '[facing=east]'"),
        ("stone{a 1}|x", "Invalid NBT Data in input: 'stone{a 1}|x'. Error: Expected ':' at position 3 of '{a 1}'"),
        ("stone{a:1b}|x", "NBT data cannot be combined with '|' extra data, found 'x'"),
    ] {
        assert_eq!(Pattern::parse(&w, spec, None).unwrap_err(), message, "{spec}");
    }
}

/// A paste service that answers the sign request, then takes the PUT; it hands back what it was sent.
fn fake_paste() -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for i in 0..2 {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = vec![0u8; 1 << 16];
            let n = s.read(&mut buf).unwrap();
            seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
            let (status, body) = if i == 0 { ("200 OK", format!("{{\"viewUrl\":\"https://paste.test/abc\",\"uploadUrl\":\"http://127.0.0.1:{port}/up\",\"headers\":{{}}}}")) } else { ("204 No Content", String::new()) };
            write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        seen
    });
    (format!("http://127.0.0.1:{port}"), t)
}

#[test]
fn schem_share_uploads_the_clipboard_and_report_p_the_report() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(1);
    assert_eq!(fails(&mut e, &mut w, &a, "/schem share"), "Your clipboard is empty. Use //copy first.");
    run(&mut e, &mut w, &a, "//pos 0,64,0 1,64,1");
    run(&mut e, &mut w, &a, "//copy");
    let (base, t) = fake_paste();
    e.paste_base = base;
    assert_eq!(run(&mut e, &mut w, &a, "/schem share house"), "https://paste.test/abc.schem");
    let seen = t.join().unwrap();
    let low = seen[0].to_ascii_lowercase();
    assert!(low.contains("x-paste-meta-name: house") && low.contains("x-paste-meta-extension: schem") && low.contains("x-paste-meta-author: builder1"), "{}", seen[0]);
    assert!(seen[1].starts_with("PUT /up"));
    assert!(fails(&mut e, &mut w, &a, "/schem share house ehpaste litematic").contains("does not support the \"litematic\" format"));
    let (base, t) = fake_paste();
    e.paste_base = base;
    let text = run(&mut e, &mut w, &a, "/we report -p");
    assert!(text.ends_with("WorldEdit report: https://paste.test/abc.report"), "{text}");
    assert!(t.join().unwrap()[0].to_ascii_lowercase().contains("x-paste-meta-extension: report"));
}

// Piston's argument errors, the Paper strings of the b9c compare (single-slash names; lines are joined with newlines here,
// the compare joins them with " | ").
#[test]
fn paper_argument_errors() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(40);
    let mut f = |line: &str| fails(&mut e, &mut w, &a, line).replace('\n', " | ");
    assert_eq!(f("/fixlava"), "Missing argument for <radius>. | Usage: /fixlava <radius>");
    assert_eq!(f("/fixlava help"), "Invalid value for <radius> (For input string: \"help\"), acceptable values are any double | Usage: /fixlava <radius>");
    assert_eq!(f("/ex help"), "Invalid value for [radius] (For input string: \"help\"), acceptable values are any integer | Usage: /ex [radius]");
    assert_eq!(f("/asc help"), "Invalid value for [levels] (For input string: \"help\"), acceptable values are any integer | Usage: /asc [levels]");
    assert_eq!(f("/up"), "Missing argument for <distance>. | Usage: /up [-fg] <distance>");
    assert_eq!(f("/up help"), "Invalid value for <distance> (For input string: \"help\"), acceptable values are any integer | Usage: /up [-fg] <distance>");
    assert_eq!(f("/ceil help"), "Invalid value for [clearance] (For input string: \"help\"), acceptable values are any integer | Usage: /ceil [-fg] [clearance]");
    assert_eq!(f("/rem"), "Missing argument for <remover>. | Usage: /rem <remover> <radius>");
    assert_eq!(f("/replacenear"), "Missing argument for <radius>. | Usage: /replacenear <radius> [from] <to>");
    assert_eq!(f("/range"), "Missing argument for <range>. | Usage: /range <range>");
    assert_eq!(f("/size help"), "Invalid value for <size> (For input string: \"help\"), acceptable values are any integer | Usage: /size <size>");
    assert_eq!(f("/pumpkins help"), "Invalid value for [size] (For input string: \"help\"), acceptable values are any integer | Usage: /pumpkins [size]");
    assert_eq!(f("/snow help"), "Invalid value for [height] (For input string: \"help\"), acceptable values are Any integer | Usage: /snow [-s] [size] [height]");
    assert_eq!(f("/thaw help"), "Invalid value for [height] (For input string: \"help\"), acceptable values are Any integer | Usage: /thaw [size] [height]");
    assert_eq!(f("/forestgen 5 oak help"), "Invalid value for [density] (For input string: \"help\"), acceptable values are any double | Usage: /forestgen [size] [type] [density]");
    assert_eq!(f("/material"), "Missing argument for <pattern>. | Usage: /material <pattern>");
    assert_eq!(f("/material help"), "Invalid value for <pattern> (Block name 'help' was not recognized.), acceptable values are any pattern | Usage: /material <pattern>");
    assert_eq!(f("/flood"), "Missing argument for <pattern>. | Usage: /flood <pattern> <range>");
    assert_eq!(f("/lrbuild"), "Missing argument for <primary>. | Usage: /lrbuild <primary> <secondary>");
    assert_eq!(f("/gmask help"), "Invalid value for [mask] (No match for 'help'.), acceptable values are any mask | Usage: /gmask [mask]");
    assert_eq!(f("/mask help"), "Invalid value for [mask] (No match for 'help'.), acceptable values are any mask | Usage: /mask [mask]");
    assert_eq!(f("/searchitem"), "Missing argument for <query...>. | Usage: /searchitem [-bi] [-p <page>] <query...>");
    for c in ["chunkinfo", "toggleeditwand", "info", "navwand", "farwand", "cycler", "deltree", "selwand", "j", "jumpto", "thru", "unstuck", "toggleplace", "none"] {
        assert_eq!(f(&format!("/{c} help")), format!("Too many arguments. | Usage: /{c}"), "{c}");
    }
    assert_eq!(f("/listchunks help"), "Too many arguments. | Usage: /listchunks [-p <page>]");
    assert_eq!(f("/biomelist help"), "Too many arguments. | Usage: /biomelist [-p <page>]");
    assert_eq!(f("/butcher help"), "Invalid value for [radius] (For input string: \"help\"), acceptable values are any integer | Usage: /butcher [-abfgnprtw] [radius]");
}

#[test]
fn paper_group_commands() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(41);
    let mut f = |line: &str| fails(&mut e, &mut w, &a, line).replace('\n', " | ");
    assert_eq!(f("/tool"), "No sub-command provided. Options: stacker, repl, lrbuild, floodfill, tree, info, cycler, none, selwand, deltree, navwand, farwand | Usage: /tool <stacker|repl|lrbuild|floodfill|tree|info|cycler|none|selwand|deltree|navwand|farwand>");
    assert_eq!(f("/we"), "No sub-command provided. Options: help, version, trace, reload, cui, tz, report | Usage: /we <help|version|trace|reload|cui|tz|report>");
    assert_eq!(f("/schem"), "No sub-command provided. Options: list, formats, load, delete, save, share | Usage: /schem <list|formats|load|delete|save|share>");
    assert_eq!(f("/snap"), "No sub-command provided. Options: before, use, sel, after, list | Usage: /snap <before|use|sel|after|list>");
    assert_eq!(f("/sp help"), "Invalid sub-command 'help'. Options: single, area, recursive | Usage: /sp <single|area|recursive>");
    assert_eq!(f("/pickaxe"), "No sub-command provided. Options: single, area, recursive | Usage: /pickaxe <single|area|recursive>");
    assert!(f("/brush help").starts_with("Invalid sub-command 'help'. Options: forest, splatter, butcher, paint, none,"));
    // A tool named globally says so first.
    let mut a2 = actor(42);
    a2.held = None;
    assert_eq!(fails(&mut e, &mut w, &a2, "/navwand").replace('\n', " | "), "Global tool names cause conflicts and will be removed in WorldEdit 8. Please use /tool navwand instead. | Can't bind tool to Air: Blocks can't be used.");
    assert_eq!(run(&mut e, &mut w, &a2, "/none"), "Global tool names cause conflicts and will be removed in WorldEdit 8. Please use /tool none instead.\nYour current item is not bound.");
}

#[test]
fn players_without_the_permission_get_unknown_command() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let mut a = actor(43);
    a.permission = 0;
    for line in ["/fixlava 3", "/ex", "/schem list", "/up 1", "/rem all 5", "/snap list", "/sp single", "/desel"] {
        let r = e.command(&mut w, &a, line, &env("none"));
        assert!(r.denied, "{line}");
    }
    // Without any permission node: these still run.
    for line in ["/toggleplace", "/none", "/tool", "/we", "/brush", "/;"] {
        let r = e.command(&mut w, &a, line, &env("none"));
        assert!(!r.denied, "{line}: {}", r.text());
    }
}

#[test]
fn paper_remaining_errors() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    let a = actor(44);
    let mut f = |line: &str| fails(&mut e, &mut w, &a, line).replace('\n', " | ");
    assert_eq!(f("/tree"), "Global tool names cause conflicts and will be removed in WorldEdit 8. Please use /tool tree instead. | Invalid value for [type] (Not a valid tree type: tree), acceptable values are any tree type | Usage: /tree [type]");
    assert_eq!(f("/tree help"), "Invalid value for [type] (Not a valid tree type: help), acceptable values are any tree type | Usage: /tree [type]");
    assert_eq!(f("/forestgen"), "Invalid value for [type] (Not a valid tree type: tree), acceptable values are any tree type | Usage: /forestgen [size] [type] [density]");
    assert_eq!(f("/undo help"), "Unable to find session for help");
    assert_eq!(f("/redo help"), "Unable to find session for help");
    assert_eq!(f("/rem help"), "Invalid value for <remover> (Acceptable types: projectiles, items, paintings, itemframes, boats, minecarts, tnt, xp, or all), acceptable values are projectiles, items, paintings, itemframes, boats, minecarts, tnt, xp, or all | Usage: /rem <remover> <radius>");
    assert_eq!(f("/replacenear help"), "Invalid value for <radius> (For input string: \"help\"), acceptable values are any integer | Usage: /replacenear <radius> [from] <to>");
    assert_eq!(f("/biomeinfo help"), "Too many arguments. | Usage: /biomeinfo [-pt]");
    assert_eq!(f("/delchunks help"), "Too many arguments. | Usage: /delchunks [-o <beforeTime>]");
    assert_eq!(f("/cs"), "Missing argument for <filename>. | Usage: /cs <filename> [args...]");
    assert!(f("/cs help").starts_with("Script does not exist: ") && f("/cs help").ends_with("plugins/WorldEdit/craftscripts/help.js"));
    assert_eq!(f("/.s"), "Use /cs with a script name first.");
    assert_eq!(f("/.s help"), "Use /cs with a script name first.");
    assert_eq!(f("/butcher"), "Make a region selection first.");
    let r = run(&mut e, &mut w, &a, "/; help").replace('\n', " ");
    assert_eq!(r, "--------------- Selection modes --------------- Select one of the modes below: cuboid: Select two corners of a cuboid extend: Extending cuboid selection mode poly: Select a 2D polygon with height polyextend: Extending 2D polygonal selection mode ellipsoid: Select an ellipsoid sphere: Select a sphere cyl: Select a cylinder convex: Select a convex polyhedral");
    let help = run(&mut e, &mut w, &a, "/we help").replace('\n', " ");
    assert!(help.starts_with("-------------------- Help -------------------- ? //: Toggle the super pickaxe function ? /.s: Execute last CraftScript ? /ascend: Go up a floor ? /biomeinfo: Get the biome of the targeted block. ? /biomelist: Gets all biomes available. ? /brush: Brushing commands ? /butcher: Kill all or nearby mobs ? //calculate: Evaluate a mathematical expression -------------- Page 1 of 17 >>>"), "{help}");
}

#[test]
fn roots_owned_by_other_plugins_are_not_registered() {
    // Paper: `/stack` is WorldGuard's, `/l` the lobby command (CoreSMPEssentials).
    let usages = crate::horizon_worldedit_core::usages();
    for root in crate::horizon_worldedit_core::engine::NOT_OURS {
        assert!(!usages.iter().any(|u| matches!(u.split(' ').next(), Some(r) if r.trim_start_matches('/') == *root)), "{root} is registered");
        assert!(!crate::horizon_worldedit_core::is_command(&format!("{root} 2")), "{root} is heard");
        assert!(!crate::horizon_worldedit_core::is_command(&format!("/{root}")), "/{root} is heard");
    }
    assert!(crate::horizon_worldedit_core::is_command("searchitem stone"));
}

#[test]
fn butcher_and_remove_are_single_slash_commands() {
    // Paper registers `/butcher`, `/remove`, `/rem` and `/rement` with one slash only.
    for c in ["butcher", "remove", "rem", "rement"] {
        assert!(crate::horizon_worldedit_core::engine::form_allows(&format!("/{c} 5"), false), "{c}");
        assert!(!crate::horizon_worldedit_core::engine::form_allows(&format!("/{c} 5"), true), "{c}");
    }
}

/// Runs the engine's ticks until the big edits are done; the chat lines they said.
fn finish_big(e: &mut Engine, w: &mut FakeWorld) -> Vec<String> {
    finish_until(e, w, "Operation completed")
}

fn finish_until(e: &mut Engine, w: &mut FakeWorld, start: &str) -> Vec<String> {
    let mut said = Vec::new();
    for _ in 0..100_000 {
        e.tick(w, "minecraft:overworld");
        said.extend(e.take_messages().into_iter().map(|(_, t)| t));
        if said.iter().any(|t| t.starts_with(start)) {
            break;
        }
    }
    said
}

#[test]
fn a_selection_over_the_one_go_limit_is_worked_off_in_tiles() {
    for native in [false, true] {
        let mut e = Engine::new(Config::default());
        e.one_go = 100;
        let mut w = FakeWorld::new();
        w.native = native;
        let a = actor(1);
        // 200 x 10 x 200 blocks: 2 x 2 tiles of 8 chunks (the tiles are aligned to 128 blocks).
        run(&mut e, &mut w, &a, "//pos1 0,0,0");
        run(&mut e, &mut w, &a, "//pos2 199,9,199");
        let started = run(&mut e, &mut w, &a, "//set stone");
        assert!(started.contains("Big edit started: 400000 blocks in 4 tiles"), "{started}");
        assert_eq!(w.count("stone"), 0);
        assert!(fails(&mut e, &mut w, &a, "//set dirt").contains("still running"));
        w.not_ready = 3;
        let said = finish_big(&mut e, &mut w);
        assert!(said.last().unwrap().starts_with("Operation completed (400000 blocks affected)"), "{said:?}");
        assert_eq!(w.count("stone"), 400_000);
        assert!(w.held.is_empty(), "chunks still held: {:?}", w.held);
        assert!(w.held_ever >= 13 * 13);
        assert!((0..13).all(|x| (0..13).all(|z| w.relit.contains(&[x, z]))), "light was not asked for every chunk");
        assert_eq!(w.fill_calls > 0, native);
        run(&mut e, &mut w, &a, "//replace stone dirt");
        finish_big(&mut e, &mut w);
        assert_eq!((w.count("stone"), w.count("dirt")), (0, 400_000));
        run(&mut e, &mut w, &a, "//walls glass");
        finish_big(&mut e, &mut w);
        assert_eq!(w.count("glass"), 400_000 - 198 * 198 * 10);
        run(&mut e, &mut w, &a, "//faces sand");
        finish_big(&mut e, &mut w);
        assert_eq!((w.count("sand"), w.count("glass"), w.count("dirt")), (400_000 - 198 * 198 * 8, 0, 198 * 198 * 8));
        assert!(w.held.is_empty());
        // //undo takes the big edits back, newest first, tile by tile.
        let undo = |e: &mut Engine, w: &mut FakeWorld| {
            assert!(run(e, w, &a, "//undo").contains("Big undo started"));
            assert!(fails(e, w, &a, "//set dirt").contains("still running"));
            let said = finish_until(e, w, "Undid the big edit");
            assert!(said.last().unwrap().starts_with("Undid the big edit (") , "{said:?}");
            assert!(w.held.is_empty(), "chunks still held: {:?}", w.held);
        };
        undo(&mut e, &mut w);
        assert_eq!((w.count("sand"), w.count("glass"), w.count("dirt")), (0, 400_000 - 198 * 198 * 10, 198 * 198 * 10));
        undo(&mut e, &mut w);
        assert_eq!((w.count("glass"), w.count("dirt")), (0, 400_000));
        undo(&mut e, &mut w);
        assert_eq!((w.count("dirt"), w.count("stone")), (0, 400_000));
        undo(&mut e, &mut w);
        assert_eq!(w.count("stone"), 0);
        assert!(fails(&mut e, &mut w, &a, "//undo").contains("Nothing"));
        // //undo while an edit runs stops it; the next one takes back what it wrote.
        w.stall_after = Some(1);
        run(&mut e, &mut w, &a, "//set stone");
        for _ in 0..3 {
            e.tick(&mut w, "minecraft:overworld");
        }
        assert!(!w.held.is_empty());
        assert!(w.count("stone") > 0 && w.count("stone") < 400_000, "{}", w.count("stone"));
        let stopped = run(&mut e, &mut w, &a, "//undo");
        assert!(stopped.starts_with("Stopped the big edit"), "{stopped}");
        assert!(w.held.is_empty());
        w.stall_after = None;
        undo(&mut e, &mut w);
        assert_eq!(w.count("stone"), 0);
        assert!(fails(&mut e, &mut w, &a, "//undo").contains("Nothing"));
    }
}

#[test]
fn a_big_edit_loads_the_chunks_it_needs() {
    let mut e = Engine::new(Config::default());
    e.one_go = 100;
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,0,0");
    run(&mut e, &mut w, &a, "//pos2 63,9,63");
    // Chunk (3, 3) is not loaded: the edit asks for it and fills it too.
    w.unloaded.push((3, 3));
    // The game's light queue is full for a while: the light is asked for again on the next ticks.
    w.relight_refuse = 5;
    run(&mut e, &mut w, &a, "//set stone");
    finish_big(&mut e, &mut w);
    assert_eq!(w.count("stone"), 64 * 64 * 10);
    assert!((0..4).all(|x| (0..4).all(|z| w.relit.contains(&[x, z]))));
    assert!(w.held.is_empty(), "chunks still held: {:?}", w.held);
}

// Leo 2026-12-06: a //set or //replace reaching past the player's view distance left the unloaded part as it was.
#[test]
fn a_small_edit_into_unloaded_chunks_loads_them_instead_of_skipping() {
    let mut e = Engine::new(Config::default());
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,0,0");
    run(&mut e, &mut w, &a, "//pos2 47,1,15");
    // Well under the one-go limit, but chunk (2, 0) is out of view.
    w.unloaded.push((2, 0));
    run(&mut e, &mut w, &a, "//set stone");
    finish_big(&mut e, &mut w);
    assert_eq!(w.count("stone"), 48 * 2 * 16);
    run(&mut e, &mut w, &a, "//replace stone dirt");
    finish_big(&mut e, &mut w);
    assert_eq!(w.count("dirt"), 48 * 2 * 16);
    assert!(w.held.is_empty(), "chunks still held: {:?}", w.held);
}

#[test]
fn the_section_cap_is_a_billion_and_shapes_keep_the_one_go_limit() {
    let mut e = Engine::new(Config::default());
    let mut w = FakeWorld::new();
    let a = actor(1);
    run(&mut e, &mut w, &a, "//pos1 0,0,0");
    run(&mut e, &mut w, &a, "//pos2 3000,200,3000");
    // 1.8 billion blocks: over the cap.
    assert!(fails(&mut e, &mut w, &a, "//set stone").contains("at most 1000000000"));
    // Other commands still stop at the one-go limit.
    run(&mut e, &mut w, &a, "//pos2 999,99,999");
    assert!(fails(&mut e, &mut w, &a, "//hollow").contains("at most 10000000"));
}

// The hooks that hear every swing and click of every player (thousands of bots at a clash) ask the engine first and
// build an actor only for the few that hold something of WorldEdit's.
#[test]
fn swing_checks_make_no_session_and_find_the_tools() {
    let mut e = Engine::default();
    let mut w = FakeWorld::new();
    // A player who never used WorldEdit: nothing held counts, and asking creates nothing.
    for uuid in 1000..1100u128 {
        assert!(!e.holds_nav(uuid, Some("minecraft:stone")));
        assert!(!e.holds_nav(uuid, None));
        assert!(!e.holds_trace_tool(uuid, Some("minecraft:stone")));
        assert!(!e.holds_trace_tool(uuid, None));
        assert!(!e.air_click_wanted(uuid, "minecraft:stone"));
    }
    assert_eq!(e.session_count(), 0);
    // The configured navigation wand counts without any session, and still makes none.
    assert!(e.holds_nav(1000, Some("minecraft:compass")));
    assert!(e.air_click_wanted(1000, "minecraft:compass"));
    assert_eq!(e.session_count(), 0);
    // Tools and brushes bound with the commands are found for their owner only.
    let mut a = actor(7);
    a.held = Some("minecraft:stick".into());
    run(&mut e, &mut w, &a, "/tool navwand");
    a.held = Some("minecraft:blaze_rod".into());
    run(&mut e, &mut w, &a, "/tool farwand");
    a.held = Some("minecraft:feather".into());
    run(&mut e, &mut w, &a, "/brush sphere stone 3");
    assert_eq!(e.session_count(), 1);
    assert!(e.holds_nav(7, Some("minecraft:stick")));
    assert!(e.holds_trace_tool(7, Some("minecraft:blaze_rod")));
    assert!(!e.holds_nav(7, Some("minecraft:blaze_rod")));
    assert!(!e.holds_trace_tool(7, Some("minecraft:stick")));
    assert!(e.air_click_wanted(7, "minecraft:stick"));
    assert!(e.air_click_wanted(7, "minecraft:blaze_rod"));
    assert!(e.air_click_wanted(7, "minecraft:feather"));
    assert!(!e.air_click_wanted(7, "minecraft:stone"));
    assert!(!e.holds_nav(8, Some("minecraft:stick")));
    assert!(!e.holds_trace_tool(8, Some("minecraft:blaze_rod")));
    assert!(!e.air_click_wanted(8, "minecraft:feather"));
    assert_eq!(e.session_count(), 1);
}

#[test]
fn outline_candidates_are_only_players_with_a_selection() {
    let mut e = Engine::default();
    let w = FakeWorld::new();
    assert!(e.outline_candidates().is_empty());
    let mut a = actor(5);
    a.held = Some("minecraft:wooden_axe".into());
    assert!(e.wand_click(&w, &a, true, [0, 64, 0], 0).is_some());
    // A session without a corner (a bound tool only) is no candidate.
    let mut b = actor(6);
    b.held = Some("minecraft:stick".into());
    let mut w2 = FakeWorld::new();
    run(&mut e, &mut w2, &b, "/tool navwand");
    assert_eq!(e.session_count(), 2);
    assert_eq!(e.outline_candidates(), vec![5]);
}
