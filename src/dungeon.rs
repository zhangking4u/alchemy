//! Procedural dungeon: rooms + corridors on a tile grid, rasterised into
//! pixels with material themes per layer. Fully determined by (seed, layer).
//!
//! Connectivity is guaranteed by construction (rooms are joined along a
//! minimum spanning tree, plus a few extra loop edges) and verified by BFS
//! both on the tile grid and on the final pixel grid.

use crate::material::*;
use crate::rng::{cell_hash, Rng};
use crate::world::World;
use std::collections::VecDeque;

pub const TILE: i32 = 8;
pub const LAYERS: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyKind {
    Slime,
    Bat,
    Mage,
    Golem,
    Boss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    None,
    WaterPool,
    OilPool,
    LavaPool,
    AcidPool,
    SandPile,
    Scaffold,
    WireShrine,
    Gunpowder,
    Ice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub feature: Feature,
}

impl Room {
    pub fn cx(&self) -> i32 {
        self.x + self.w / 2
    }
    pub fn cy(&self) -> i32 {
        self.y + self.h / 2
    }
    /// pixel y of the floor (first solid row below the room)
    pub fn floor_px(&self) -> i32 {
        (self.y + self.h) * TILE
    }
    fn overlaps(&self, o: &Room, margin: i32) -> bool {
        self.x - margin < o.x + o.w && o.x - margin < self.x + self.w && self.y - margin < o.y + o.h && o.y - margin < self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub layer: u32,
    pub tw: i32,
    pub th: i32,
    /// 0 = wall, 1 = room floor, 2 = corridor
    pub tiles: Vec<u8>,
    pub rooms: Vec<Room>,
    pub edges: Vec<(usize, usize)>,
    pub start: usize,
    pub exit: usize,
    pub player_start: (i32, i32),
    pub portal: (i32, i32),
    pub chests: Vec<(i32, i32)>,
    pub enemies: Vec<(EnemyKind, i32, i32)>,
}

impl Layout {
    pub fn tile(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.tw || y >= self.th {
            0
        } else {
            self.tiles[(y * self.tw + x) as usize]
        }
    }
    fn set(&mut self, x: i32, y: i32, v: u8) {
        if x > 0 && y > 0 && x < self.tw - 1 && y < self.th - 1 {
            let i = (y * self.tw + x) as usize;
            if self.tiles[i] == 0 {
                self.tiles[i] = v;
            }
        }
    }

    /// BFS on the tile grid from the start room; returns distance map.
    pub fn bfs(&self) -> Vec<i32> {
        let mut dist = vec![-1; (self.tw * self.th) as usize];
        let s = &self.rooms[self.start];
        let mut q = VecDeque::new();
        let si = (s.cy() * self.tw + s.cx()) as usize;
        dist[si] = 0;
        q.push_back((s.cx(), s.cy()));
        while let Some((x, y)) = q.pop_front() {
            let d = dist[(y * self.tw + x) as usize];
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if self.tile(nx, ny) != 0 {
                    let ni = (ny * self.tw + nx) as usize;
                    if dist[ni] < 0 {
                        dist[ni] = d + 1;
                        q.push_back((nx, ny));
                    }
                }
            }
        }
        dist
    }

    /// Everything that must be reachable from the player start.
    pub fn targets(&self) -> Vec<(i32, i32)> {
        let mut t = vec![self.portal];
        t.extend(self.chests.iter().copied());
        t.extend(self.enemies.iter().map(|&(_, x, y)| (x, y)));
        t.extend(self.rooms.iter().map(|r| (r.cx() * TILE, r.cy() * TILE)));
        t
    }

    /// True if every floor tile is reachable from the start room.
    pub fn is_connected(&self) -> bool {
        let d = self.bfs();
        self.tiles.iter().zip(d.iter()).all(|(&t, &dd)| t == 0 || dd >= 0)
    }
}

pub fn generate(seed: u64, layer: u32, wpx: usize, hpx: usize) -> Layout {
    let mut rng = Rng::new(seed ^ (layer as u64 + 1).wrapping_mul(0xA24BAED4963EE407));
    let tw = wpx as i32 / TILE;
    let th = hpx as i32 / TILE;
    let mut lay = Layout {
        layer,
        tw,
        th,
        tiles: vec![0; (tw * th) as usize],
        rooms: Vec::new(),
        edges: Vec::new(),
        start: 0,
        exit: 0,
        player_start: (0, 0),
        portal: (0, 0),
        chests: Vec::new(),
        enemies: Vec::new(),
    };
    let is_boss = layer == LAYERS;
    if is_boss {
        let bw = 26.min(tw - 8);
        let bh = 14.min(th / 3);
        lay.rooms.push(Room { x: (tw - bw) / 2, y: th - bh - 4, w: bw, h: bh, feature: Feature::None });
    }
    let target = if is_boss { 8 } else { 10 + rng.range(0, 3) };
    let mut attempts = 0;
    while (lay.rooms.len() as i32) < target && attempts < 2000 {
        attempts += 1;
        let w = rng.range(7, 14);
        let h = rng.range(6, 9);
        let x = rng.range(3, tw - w - 4);
        let y = rng.range(3, th - h - 4);
        let r = Room { x, y, w, h, feature: Feature::None };
        if lay.rooms.iter().all(|o| !r.overlaps(o, 3)) {
            lay.rooms.push(r);
        }
    }
    let n = lay.rooms.len();

    // --- minimum spanning tree (Prim) over room centres -----------------
    let d2 = |a: &Room, b: &Room| {
        let dx = a.cx() - b.cx();
        let dy = a.cy() - b.cy();
        dx * dx + dy * dy
    };
    let mut in_tree = vec![false; n];
    in_tree[0] = true;
    for _ in 1..n {
        let mut best = (i32::MAX, 0, 0);
        for a in 0..n {
            if !in_tree[a] {
                continue;
            }
            for b in 0..n {
                if in_tree[b] {
                    continue;
                }
                let d = d2(&lay.rooms[a], &lay.rooms[b]);
                if d < best.0 {
                    best = (d, a, b);
                }
            }
        }
        in_tree[best.2] = true;
        lay.edges.push((best.1, best.2));
    }
    // a few loops
    for a in 0..n {
        if rng.chance(0.3) {
            let mut best = (i32::MAX, a);
            for b in 0..n {
                if b != a && !lay.edges.contains(&(a, b)) && !lay.edges.contains(&(b, a)) {
                    let d = d2(&lay.rooms[a], &lay.rooms[b]);
                    if d < best.0 {
                        best = (d, b);
                    }
                }
            }
            if best.1 != a {
                lay.edges.push((a, best.1));
            }
        }
    }

    // --- carve rooms and corridors -----------------------------------------
    for r in lay.rooms.clone() {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                lay.set(x, y, 1);
            }
        }
    }
    for &(a, b) in lay.edges.clone().iter() {
        let (ra, rb) = (lay.rooms[a], lay.rooms[b]);
        let (x0, y0, x1, y1) = (ra.cx(), ra.cy(), rb.cx(), rb.cy());
        let hfirst = rng.chance(0.5);
        let carve_h = |lay: &mut Layout, xa: i32, xb: i32, y: i32| {
            for x in xa.min(xb)..=xa.max(xb) + 1 {
                for k in -1..=1 {
                    lay.set(x, y + k, 2);
                }
            }
        };
        let carve_v = |lay: &mut Layout, ya: i32, yb: i32, x: i32| {
            for y in ya.min(yb) - 1..=ya.max(yb) + 1 {
                for k in -1..=1 {
                    lay.set(x + k, y, 2);
                }
            }
        };
        if hfirst {
            carve_h(&mut lay, x0, x1, y0);
            carve_v(&mut lay, y0, y1, x1);
        } else {
            carve_v(&mut lay, y0, y1, x0);
            carve_h(&mut lay, x0, x1, y1);
        }
    }

    // --- start / exit ---------------------------------------------------
    if is_boss {
        lay.exit = 0;
        // start = room farthest from the boss arena
        let mut best = (-1, 1);
        for i in 1..n {
            let d = d2(&lay.rooms[0], &lay.rooms[i]);
            if d > best.0 {
                best = (d, i);
            }
        }
        lay.start = best.1;
    } else {
        lay.start = (0..n).min_by_key(|&i| (lay.rooms[i].y, lay.rooms[i].x)).unwrap();
        let dist = lay.bfs();
        lay.exit = (0..n)
            .filter(|&i| i != lay.start)
            .max_by_key(|&i| (dist[(lay.rooms[i].cy() * tw + lay.rooms[i].cx()) as usize], -(i as i32)))
            .unwrap();
    }

    // --- room features ---------------------------------------------------
    for i in 0..n {
        if i == lay.start || (is_boss && i == lay.exit) {
            continue;
        }
        let mut opts = vec![Feature::SandPile, Feature::Scaffold, Feature::WireShrine, Feature::WaterPool, Feature::OilPool];
        match layer {
            2 => opts.extend([Feature::Ice, Feature::WaterPool, Feature::Gunpowder]),
            3 => opts.extend([Feature::LavaPool, Feature::OilPool, Feature::Gunpowder]),
            4 => opts.extend([Feature::LavaPool, Feature::LavaPool, Feature::AcidPool]),
            5 => opts.extend([Feature::AcidPool, Feature::LavaPool]),
            _ => {}
        }
        lay.rooms[i].feature = opts[rng.range(0, opts.len() as i32 - 1) as usize];
    }

    // --- entities ----------------------------------------------------------
    let s = lay.rooms[lay.start];
    lay.player_start = (s.cx() * TILE, s.floor_px() - 14);
    let e = lay.rooms[lay.exit];
    lay.portal = (e.cx() * TILE, e.floor_px() - 12);
    let others: Vec<usize> = (0..n).filter(|&i| i != lay.start && i != lay.exit).collect();
    for _ in 0..2 {
        let r = lay.rooms[others[rng.range(0, others.len() as i32 - 1) as usize]];
        let x = rng.range(r.x + 1, r.x + r.w - 2) * TILE;
        lay.chests.push((x, r.y * TILE + 4));
    }
    let n_enemies = if is_boss { 6 } else { 3 + 2 * layer as i32 };
    for k in 0..n_enemies {
        let r = lay.rooms[others[(k as usize + rng.range(0, 99) as usize) % others.len()]];
        let kind = match (layer, rng.range(0, 9)) {
            (_, 0..=3) => EnemyKind::Bat,
            (1, _) => EnemyKind::Slime,
            (_, 4..=5) => EnemyKind::Slime,
            (2, _) => EnemyKind::Mage,
            (_, 6..=7) => EnemyKind::Mage,
            _ => EnemyKind::Golem,
        };
        let x = rng.range(r.x + 1, r.x + r.w - 2) * TILE;
        lay.enemies.push((kind, x, r.y * TILE + 6));
    }
    if is_boss {
        let b = lay.rooms[0];
        lay.enemies.push((EnemyKind::Boss, b.cx() * TILE, b.cy() * TILE - 10));
    }

    // --- generate & verify: room decorations (ice blocks, scaffolds, pool
    // linings ...) must never seal a corridor. Rasterise, BFS over pixels,
    // and strip decorations (most obstructive first) until everything is
    // reachable. Deterministic, and terminates because an undecorated layout
    // is connected by construction.
    let targets = lay.targets();
    let mut order: Vec<usize> = (0..n).filter(|&i| lay.rooms[i].feature != Feature::None).collect();
    order.sort_by_key(|&i| (feature_obstruction(lay.rooms[i].feature), i));
    loop {
        let mut w = World::new(wpx, hpx, seed);
        rasterize(&lay, &mut w, seed);
        if pixel_reachable(&w, lay.player_start, &targets).iter().all(|&ok| ok) {
            break;
        }
        match order.pop() {
            Some(i) => lay.rooms[i].feature = Feature::None,
            None => break,
        }
    }
    lay
}

/// Higher = more likely to block a passage (stripped first).
fn feature_obstruction(f: Feature) -> u8 {
    match f {
        Feature::Scaffold => 6,
        Feature::Ice => 5,
        Feature::WireShrine => 4,
        Feature::LavaPool | Feature::AcidPool => 3,
        Feature::WaterPool | Feature::OilPool => 2,
        _ => 1,
    }
}

fn value_noise(seed: u64, x: i32, y: i32, scale: i32) -> i32 {
    let gx = x.div_euclid(scale);
    let gy = y.div_euclid(scale);
    let fx = x.rem_euclid(scale);
    let fy = y.rem_euclid(scale);
    let v = |a: i32, b: i32| (cell_hash(seed, 0, a as usize, b as usize, 5) & 255) as i32;
    let top = v(gx, gy) * (scale - fx) + v(gx + 1, gy) * fx;
    let bot = v(gx, gy + 1) * (scale - fx) + v(gx + 1, gy + 1) * fx;
    (top * (scale - fy) + bot * fy) / (scale * scale)
}

/// Write the layout into the world's pixels.
pub fn rasterize(lay: &Layout, w: &mut World, seed: u64) {
    let (wpx, hpx) = (w.w as i32, w.h as i32);
    let nseed = seed ^ (lay.layer as u64) << 40;
    let wall_base = match lay.layer {
        1 => [STONE, DIRT, STONE],
        2 => [STONE, STONE, ICE],
        3 => [STONE, DIRT, STONE],
        4 => [STONE, BASALT, STONE],
        _ => [BASALT, STONE, BASALT],
    };
    for y in 0..hpx {
        for x in 0..wpx {
            let t = lay.tile(x / TILE, y / TILE);
            let border = x < 4 || y < 4 || x >= wpx - 4 || y >= hpx - 4;
            let m = if border {
                BEDROCK
            } else if t != 0 {
                EMPTY
            } else {
                // organic erosion next to open tiles: only removes wall
                let near_open = (-1..=1).any(|dy| (-1..=1).any(|dx| lay.tile(x / TILE + dx, y / TILE + dy) != 0));
                let n1 = value_noise(nseed, x, y, 6);
                let dx = {
                    let lx = x.rem_euclid(TILE);
                    let ly = y.rem_euclid(TILE);
                    // distance into the wall tile from open neighbours
                    let mut d = TILE;
                    for (ox, oy, dd) in [(-1, 0, lx), (1, 0, TILE - 1 - lx), (0, -1, ly), (0, 1, TILE - 1 - ly)] {
                        if lay.tile(x / TILE + ox, y / TILE + oy) != 0 {
                            d = d.min(dd);
                        }
                    }
                    d
                };
                if near_open && dx < 4 && n1 > 110 + dx * 30 {
                    EMPTY
                } else {
                    let n2 = value_noise(nseed ^ 99, x, y, 16);
                    let n3 = value_noise(nseed ^ 7, x, y, 5);
                    if n3 > 222 {
                        METAL
                    } else {
                        wall_base[(n2 * 3 / 256) as usize]
                    }
                }
            };
            w.fill_raw(x, y, m);
        }
    }
    let mut rng = Rng::new(seed ^ 0xF00D ^ lay.layer as u64);
    for (ri, r) in lay.rooms.iter().enumerate() {
        let (x0, y0) = (r.x * TILE, r.y * TILE);
        let (x1, y1) = ((r.x + r.w) * TILE - 1, (r.y + r.h) * TILE - 1);
        let rw = x1 - x0 + 1;
        let rh = y1 - y0 + 1;
        // a solid floor under every room so pools stay put
        for x in x0 - 2..=x1 + 2 {
            for y in y1 + 1..=y1 + 3 {
                if w.get(x, y) == EMPTY && lay.tile(x / TILE, y / TILE) == 0 {
                    w.fill_raw(x, y, STONE);
                }
            }
        }
        match r.feature {
            Feature::WaterPool | Feature::OilPool | Feature::LavaPool | Feature::AcidPool => {
                let (m, frac) = match r.feature {
                    Feature::WaterPool => (WATER, 3),
                    Feature::OilPool => (OIL, 4),
                    Feature::LavaPool => (LAVA, 5),
                    _ => (ACID, 5),
                };
                let depth = rh / frac;
                let lining = if m == ACID || m == LAVA { BASALT } else { STONE };
                let (px0, px1) = (x0 + rw / 6, x1 - rw / 6);
                for x in px0 - 2..=px1 + 2 {
                    for y in y1 - depth - 1..=y1 + 3 {
                        let inside = x >= px0 && x <= px1 && y > y1 - depth && y <= y1;
                        let cur = w.get(x, y);
                        if inside {
                            w.fill_raw(x, y, m);
                        } else if (cur != EMPTY || y > y1 - depth + 1) && cur != BEDROCK {
                            // never put lining into a corridor below the room
                            let in_room = x >= x0 && x <= x1 && y <= y1;
                            if in_room || lay.tile(x / TILE, y / TILE) == 0 {
                                w.fill_raw(x, y, lining);
                            }
                        }
                    }
                }
            }
            Feature::SandPile => {
                let cx = x0 + rw / 3 + rng.range(0, rw / 3);
                let hgt = rh / 4;
                for dy in 0..hgt {
                    let half = (hgt - dy) * 2;
                    for x in cx - half..=cx + half {
                        if w.get(x, y1 - dy) == EMPTY {
                            w.fill_raw(x, y1 - dy, SAND);
                        }
                    }
                }
            }
            Feature::Gunpowder => {
                let cx = x0 + rw / 2;
                for dy in 0..4 {
                    for x in cx - 6 + dy..=cx + 6 - dy {
                        if w.get(x, y1 - dy) == EMPTY {
                            w.fill_raw(x, y1 - dy, GUNPOWDER);
                        }
                    }
                }
            }
            Feature::Ice => {
                for _ in 0..3 {
                    let cx = rng.range(x0 + 4, x1 - 4);
                    let s = rng.range(3, 6);
                    for y in y1 - s..=y1 {
                        for x in cx - s..=cx + s {
                            if w.get(x, y) == EMPTY {
                                w.fill_raw(x, y, ICE);
                            }
                        }
                    }
                }
            }
            Feature::Scaffold => {
                // wooden shelves (never spanning the whole room) + pillars
                let ly = y0 + rh / 2 + 4;
                let (sx0, sx1) = (x0 + rw / 5, x1 - rw / 5);
                for x in sx0..=sx1 {
                    w.fill_raw(x, ly, WOOD);
                    w.fill_raw(x, ly + 1, WOOD);
                }
                for x in [sx0, sx1] {
                    for y in ly..=y1 {
                        w.fill_raw(x, y, WOOD);
                        w.fill_raw(x + 1, y, WOOD);
                    }
                }
                for x in sx0 + 4..sx1 - 4 {
                    if rng.chance(0.25) {
                        w.fill_raw(x, ly - 1, OIL);
                    }
                }
            }
            Feature::WireShrine => {
                // battery-less metal conduit along the ceiling ending in two torches;
                // a spark spell on the metal lights them.
                let wy = y0 + 2;
                for x in x0 + 3..=x1 - 3 {
                    w.fill_raw(x, wy, METAL);
                }
                for x in [x0 + 2, x1 - 2] {
                    w.fill_raw(x, wy, TORCH);
                    w.fill_raw(x, wy + 1, TORCH);
                }
                // a hanging metal chain the player can hit with a spark
                let mx = x0 + rw / 2;
                let bottom = y0 + rh / 2 - 6;
                for y in wy..=bottom {
                    w.fill_raw(mx, y, METAL);
                }
                for dx in -2..=2 {
                    w.fill_raw(mx + dx, bottom, METAL);
                }
            }
            Feature::None => {}
        }
        // a lit wall torch in most rooms for atmosphere
        if ri % 2 == 0 || ri == lay.start {
            let tx = x0 + 1;
            let ty = y0 + rh / 3;
            w.fill_raw(tx, ty, TORCH);
            w.fill_raw(tx, ty + 1, TORCH);
            let i = w.idx(tx, ty);
            w.temp[i] = 400;
        }
    }
    w.wake_all();
}

/// Pixel-level connectivity: BFS over non-solid pixels (empty, gas, liquid
/// and powder - the player can swim and dig through powders) from `from`.
pub fn pixel_reachable(w: &World, from: (i32, i32), targets: &[(i32, i32)]) -> Vec<bool> {
    let passable = |x: i32, y: i32| {
        let p = props(w.get(x, y));
        !matches!(p.phase, Phase::Solid)
    };
    let mut seen = vec![false; w.w * w.h];
    let mut q = VecDeque::new();
    // snap the start to the nearest passable pixel
    let mut s = from;
    'find: for r in 0..12 {
        for dy in -r..=r {
            for dx in -r..=r {
                if passable(from.0 + dx, from.1 + dy) {
                    s = (from.0 + dx, from.1 + dy);
                    break 'find;
                }
            }
        }
    }
    seen[w.idx(s.0, s.1)] = true;
    q.push_back(s);
    while let Some((x, y)) = q.pop_front() {
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (x + dx, y + dy);
            if w.in_bounds(nx, ny) && passable(nx, ny) {
                let i = w.idx(nx, ny);
                if !seen[i] {
                    seen[i] = true;
                    q.push_back((nx, ny));
                }
            }
        }
    }
    targets
        .iter()
        .map(|&(tx, ty)| {
            (-6..=6).any(|dy| (-6..=6).any(|dx| w.in_bounds(tx + dx, ty + dy) && seen[w.idx(tx + dx, ty + dy)]))
        })
        .collect()
}
