//! Reusable test/demo scenes (pure world setup, no game logic).
use crate::material::*;
use crate::world::World;

/// Stone box (walls 2px) with interior [x0,x1]x[y0,y1] left empty.
pub fn stone_box(w: &mut World, x0: i32, y0: i32, x1: i32, y1: i32) {
    w.fill_rect(x0 - 2, y0 - 2, x1 + 2, y1 + 2, STONE);
    w.fill_rect(x0, y0, x1, y1, EMPTY);
}

/// 100 oil pixels in a basin and a single fire pixel above them.
pub fn oil_fire(w: &mut World) -> (i32, i32) {
    // basin exactly 10 px wide so the oil column cannot spread out
    stone_box(w, 115, 60, 124, 120);
    // 10 rows x 10 cols of oil resting on the floor
    w.fill_rect(115, 111, 124, 120, OIL);
    w.set(119, 110, FIRE);
    (115, 111)
}

pub fn lava_water(w: &mut World) {
    stone_box(w, 100, 40, 160, 120);
    w.fill_rect(100, 96, 160, 120, WATER);
    w.fill_rect(124, 50, 136, 60, LAVA);
}

pub fn acid_rock(w: &mut World) -> usize {
    // a closed basin made of insoluble obsidian? No: walls of bedrock so only the rock block is measured
    w.fill_rect(98, 38, 162, 122, BEDROCK);
    w.fill_rect(100, 40, 160, 120, EMPTY);
    w.fill_rect(120, 101, 139, 120, STONE);
    w.fill_rect(104, 60, 156, 75, ACID);
    20 * 20
}
