//! The pixel world: storage, active-chunk tracking and the deterministic
//! multithreaded falling-sand step.
//!
//! Layout: structure-of-arrays, one byte/short per cell per field.
//! Space is split into 32x32 chunks. Each chunk keeps a *dirty rectangle*
//! (the cells that must be looked at this tick). Only dirty rectangles of
//! awake chunks are ever iterated - there is never a full-grid scan in the
//! simulation step.
//!
//! Threading model (deterministic):
//!   * heat + electricity: Jacobi steps (read front buffer, write back
//!     buffer, then commit) -> order independent, parallel over chunks.
//!   * cell update: 4 checkerboard passes. In a pass, all chunks with the same
//!     (cx&1, cy&1) are updated in parallel. A cell can move at most
//!     `MAX_MOVE` (<16) pixels, so two chunks of the same pass never touch
//!     the same pixel -> no races, and the result is independent of thread
//!     scheduling.
//!   * randomness is a stateless hash of (seed, tick, x, y).
//!   * each chunk job returns its wake-ups and events; they are merged
//!     sequentially in chunk order.

use crate::heat::{self, HeatTables, SpanFn};
use crate::material::*;
use crate::rng::cell_hash;
use rayon::prelude::*;

pub const CHUNK: usize = 32;
pub const CSHIFT: usize = 5;
/// Max distance any cell can travel or read in one tick (< CHUNK/2).
pub const MAX_MOVE: i32 = 14;
pub const MAX_FALL: u8 = 10;

pub const F_BURNING: u8 = 1;
pub const F_DIR: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const EMPTY: Rect = Rect { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN };
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.x0 > self.x1 || self.y0 > self.y1
    }
    #[inline]
    pub fn add(&mut self, o: &Rect) {
        self.x0 = self.x0.min(o.x0);
        self.y0 = self.y0.min(o.y0);
        self.x1 = self.x1.max(o.x1);
        self.y1 = self.y1.max(o.y1);
    }
    #[inline]
    pub fn clip(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }
    pub fn area(&self) -> i64 {
        if self.is_empty() {
            0
        } else {
            (self.x1 - self.x0 + 1) as i64 * (self.y1 - self.y0 + 1) as i64
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Explosion {
    pub x: i32,
    pub y: i32,
    pub radius: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// cells that moved or changed state this tick
    pub active_cells: u32,
    pub awake_chunks: u32,
    pub heat_chunks: u32,
    pub elec_chunks: u32,
    pub scanned_cells: u64,
}

#[derive(Clone)]
pub struct World {
    pub w: usize,
    pub h: usize,
    pub cw: usize,
    pub ch: usize,
    pub seed: u64,
    pub tick: u64,
    pub mat: Vec<u8>,
    pub temp: Vec<i16>,
    temp_back: Vec<i16>,
    /// degrees lost during this tick's heat step (for quench detection)
    cool: Vec<u8>,
    heat_done: Vec<bool>,
    pub life: Vec<u8>,
    pub flags: Vec<u8>,
    pub shade: Vec<u8>,
    vel: Vec<u8>,
    clock: Vec<u8>,
    pub charge: Vec<u8>,
    charge_back: Vec<u8>,
    cur: Vec<Rect>,
    next: Vec<Rect>,
    heat_next: Vec<bool>,
    elec_next: Vec<bool>,
    pub stats: Stats,
    /// explosions that happened during the last step (for entity damage)
    pub explosions: Vec<Explosion>,
    tables: HeatTables,
    kernel: SpanFn,
    pub kernel_name: &'static str,
}

/// Raw view used inside parallel jobs.
#[derive(Clone, Copy)]
struct G {
    w: usize,
    h: usize,
    mat: *mut u8,
    temp: *mut i16,
    cool: *const u8,
    heat_done: *const bool,
    cw: usize,
    life: *mut u8,
    flags: *mut u8,
    shade: *mut u8,
    vel: *mut u8,
    clock: *mut u8,
}
unsafe impl Send for G {}
unsafe impl Sync for G {}

#[derive(Clone, Copy)]
struct HeatPtr {
    w: usize,
    h: usize,
    mat: *const u8,
    temp: *mut i16,
    back: *mut i16,
    cool: *mut u8,
    charge: *mut u8,
    charge_back: *mut u8,
}
unsafe impl Send for HeatPtr {}
unsafe impl Sync for HeatPtr {}

struct ChunkOut {
    wakes: [Rect; 9],
    active: u32,
    scanned: u64,
    events: Vec<Explosion>,
}

impl World {
    pub fn new(w: usize, h: usize, seed: u64) -> World {
        assert!(w % CHUNK == 0 && h % CHUNK == 0);
        let n = w * h;
        let (cw, ch) = (w / CHUNK, h / CHUNK);
        let (kernel, kernel_name) = heat::select_kernel(std::env::var("ALCHEMY_SCALAR").is_ok());
        World {
            w,
            h,
            cw,
            ch,
            seed,
            tick: 0,
            mat: vec![EMPTY; n],
            temp: vec![AMBIENT; n],
            temp_back: vec![AMBIENT; n],
            cool: vec![0; n],
            heat_done: vec![false; cw * ch],
            life: vec![0; n],
            flags: vec![0; n],
            shade: vec![0; n],
            vel: vec![0; n],
            clock: vec![0; n],
            charge: vec![0; n],
            charge_back: vec![0; n],
            cur: vec![Rect::EMPTY; cw * ch],
            next: vec![Rect::EMPTY; cw * ch],
            heat_next: vec![false; cw * ch],
            elec_next: vec![false; cw * ch],
            stats: Stats::default(),
            explosions: Vec::new(),
            tables: HeatTables { k: thermal_k_table(), loss: ambient_loss_table() },
            kernel,
            kernel_name,
        }
    }

    pub fn force_scalar_kernel(&mut self, scalar: bool) {
        let (k, n) = heat::select_kernel(scalar);
        self.kernel = k;
        self.kernel_name = n;
    }

    #[inline]
    pub fn idx(&self, x: i32, y: i32) -> usize {
        y as usize * self.w + x as usize
    }
    #[inline]
    pub fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h
    }
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> MatId {
        if self.in_bounds(x, y) {
            self.mat[self.idx(x, y)]
        } else {
            BEDROCK
        }
    }
    pub fn is_burning(&self, x: i32, y: i32) -> bool {
        self.in_bounds(x, y) && self.flags[self.idx(x, y)] & F_BURNING != 0
    }

    fn chunk_rect(&self, c: usize) -> Rect {
        let cx = (c % self.cw) as i32 * CHUNK as i32;
        let cy = (c / self.cw) as i32 * CHUNK as i32;
        Rect { x0: cx, y0: cy, x1: cx + CHUNK as i32 - 1, y1: cy + CHUNK as i32 - 1 }
    }

    // ------------------------------------------------------------------
    // Editing API (sequential, outside of step)
    // ------------------------------------------------------------------

    /// Wake a rectangle (inclusive) for next tick: cell, heat and charge passes.
    pub fn wake_rect(&mut self, r: Rect) {
        let r = r.clip(&Rect { x0: 0, y0: 0, x1: self.w as i32 - 1, y1: self.h as i32 - 1 });
        if r.is_empty() {
            return;
        }
        for cy in (r.y0 as usize >> CSHIFT)..=(r.y1 as usize >> CSHIFT) {
            for cx in (r.x0 as usize >> CSHIFT)..=(r.x1 as usize >> CSHIFT) {
                let c = cy * self.cw + cx;
                let cr = r.clip(&self.chunk_rect(c));
                self.next[c].add(&cr);
                self.heat_next[c] = true;
                self.elec_next[c] = true;
            }
        }
    }

    pub fn wake_all(&mut self) {
        self.wake_rect(Rect { x0: 0, y0: 0, x1: self.w as i32 - 1, y1: self.h as i32 - 1 });
    }

    fn init_cell(&mut self, i: usize, m: MatId, temp: Option<i16>) {
        let p = props(m);
        self.mat[i] = m;
        self.temp[i] = temp.unwrap_or(p.spawn_temp);
        self.flags[i] = 0;
        self.vel[i] = 0;
        let x = i % self.w;
        let y = i / self.w;
        let r = cell_hash(self.seed, self.tick, x, y, 77);
        self.shade[i] = r as u8;
        self.life[i] = if p.life_max > 0 { p.life_min + ((r >> 8) as u8 % (p.life_max - p.life_min + 1)) } else { 0 };
    }

    /// Set a cell to a fresh material at its spawn temperature.
    pub fn set(&mut self, x: i32, y: i32, m: MatId) {
        if !self.in_bounds(x, y) {
            return;
        }
        let i = self.idx(x, y);
        self.init_cell(i, m, None);
        self.wake_rect(Rect { x0: x - 1, y0: y - 1, x1: x + 1, y1: y + 1 });
    }

    pub fn set_temp(&mut self, x: i32, y: i32, m: MatId, t: i16) {
        if !self.in_bounds(x, y) {
            return;
        }
        let i = self.idx(x, y);
        self.init_cell(i, m, Some(t));
        self.wake_rect(Rect { x0: x - 1, y0: y - 1, x1: x + 1, y1: y + 1 });
    }

    /// Bulk fill without waking (level generation). Call `wake_all` after.
    pub fn fill_raw(&mut self, x: i32, y: i32, m: MatId) {
        if self.in_bounds(x, y) {
            let i = self.idx(x, y);
            self.init_cell(i, m, None);
        }
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, m: MatId) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                if self.in_bounds(x, y) {
                    let i = self.idx(x, y);
                    self.init_cell(i, m, None);
                }
            }
        }
        self.wake_rect(Rect { x0: x0 - 1, y0: y0 - 1, x1: x1 + 1, y1: y1 + 1 });
    }

    /// Paint a disc. `only_into` restricts painting to cells whose phase
    /// allows it (e.g. spells only fill empty/gas space).
    pub fn paint_circle(&mut self, cx: i32, cy: i32, r: i32, m: MatId, only_free: bool) -> u32 {
        let mut n = 0;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) > r * r || !self.in_bounds(x, y) {
                    continue;
                }
                let i = self.idx(x, y);
                let ph = props(self.mat[i]).phase;
                if only_free && !(ph == Phase::Empty || ph == Phase::Gas) {
                    continue;
                }
                self.init_cell(i, m, None);
                n += 1;
            }
        }
        self.wake_rect(Rect { x0: cx - r - 1, y0: cy - r - 1, x1: cx + r + 1, y1: cy + r + 1 });
        n
    }

    pub fn heat_circle(&mut self, cx: i32, cy: i32, r: i32, dt: i16) {
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) > r * r || !self.in_bounds(x, y) {
                    continue;
                }
                let i = self.idx(x, y);
                self.temp[i] = (self.temp[i] as i32 + dt as i32).clamp(heat::T_MIN, heat::T_MAX) as i16;
            }
        }
        self.wake_rect(Rect { x0: cx - r - 1, y0: cy - r - 1, x1: cx + r + 1, y1: cy + r + 1 });
    }

    /// Inject electric charge into conductive cells of a disc.
    pub fn charge_circle(&mut self, cx: i32, cy: i32, r: i32, c: u8) {
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) > r * r || !self.in_bounds(x, y) {
                    continue;
                }
                let i = self.idx(x, y);
                if props(self.mat[i]).conductivity > 0 {
                    self.charge[i] = self.charge[i].max(c);
                }
            }
        }
        self.wake_rect(Rect { x0: cx - r - 1, y0: cy - r - 1, x1: cx + r + 1, y1: cy + r + 1 });
    }

    /// Remove diggable cells (hardness <= power) in a disc. Returns count.
    pub fn dig_circle(&mut self, cx: i32, cy: i32, r: i32, power: u8) -> u32 {
        let mut n = 0;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) > r * r || !self.in_bounds(x, y) {
                    continue;
                }
                let i = self.idx(x, y);
                let p = props(self.mat[i]);
                if p.phase != Phase::Empty && p.hardness <= power && p.phase != Phase::Gas {
                    let t = self.temp[i];
                    self.init_cell(i, EMPTY, Some(t));
                    n += 1;
                }
            }
        }
        self.wake_rect(Rect { x0: cx - r - 1, y0: cy - r - 1, x1: cx + r + 1, y1: cy + r + 1 });
        n
    }

    /// Explosion: destroys cells softer than the blast, leaves fire and heat.
    pub fn explode(&mut self, cx: i32, cy: i32, r: i32) {
        let power = (60 + r * 8).min(254) as u8;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let d2 = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                if d2 > r * r || !self.in_bounds(x, y) {
                    continue;
                }
                let i = self.idx(x, y);
                let p = props(self.mat[i]);
                let hsh = cell_hash(self.seed, self.tick, x as usize, y as usize, 991);
                if p.hardness < power && p.phase != Phase::Empty {
                    let into = if hsh % 3 == 0 { p.flame } else { EMPTY };
                    self.init_cell(i, into, None);
                } else if p.phase == Phase::Empty && hsh % 4 == 0 {
                    self.init_cell(i, p.flame, None);
                }
                let add = (700 - d2 * 400 / (r * r).max(1)) as i32;
                self.temp[i] = (self.temp[i] as i32 + add.max(50)).clamp(heat::T_MIN, heat::T_MAX) as i16;
            }
        }
        self.explosions.push(Explosion { x: cx, y: cy, radius: r });
        self.wake_rect(Rect { x0: cx - r - 2, y0: cy - r - 2, x1: cx + r + 2, y1: cy + r + 2 });
    }

    // ------------------------------------------------------------------
    // Queries
    // ------------------------------------------------------------------

    pub fn count(&self, m: MatId) -> usize {
        self.mat.iter().filter(|&&c| c == m).count()
    }
    /// Cells that are on fire: flames + burning fuel.
    pub fn count_fire(&self) -> usize {
        let mut n = 0;
        for i in 0..self.mat.len() {
            if self.mat[i] == FIRE || self.flags[i] & F_BURNING != 0 {
                n += 1;
            }
        }
        n
    }
    pub fn count_burning(&self) -> usize {
        self.flags.iter().filter(|&&f| f & F_BURNING != 0).count()
    }

    /// 64-bit hash of the full physical state.
    pub fn hash(&self) -> u64 {
        let mut h = Hasher64::new();
        h.bytes(&self.mat);
        h.i16s(&self.temp);
        h.bytes(&self.life);
        h.bytes(&self.flags);
        h.bytes(&self.charge);
        h.bytes(&self.vel);
        h.u64(self.tick);
        h.finish()
    }

    pub fn awake_chunks(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.next.iter().enumerate().filter(|(_, r)| !r.is_empty()).map(|(i, r)| (i, *r))
    }

    // ------------------------------------------------------------------
    // Step
    // ------------------------------------------------------------------

    // BEGIN-REACTION-CODE: from here to END-REACTION-CODE every behaviour is
    // derived from material properties; a test asserts that no specific
    // material id (other than EMPTY = air) is referenced in this region.
    pub fn step(&mut self) {
        self.tick += 1;
        self.explosions.clear();
        let nchunks = self.cw * self.ch;
        std::mem::swap(&mut self.cur, &mut self.next);
        for r in self.next.iter_mut() {
            *r = Rect::EMPTY;
        }
        let mut stats = Stats::default();

        // ---------------- heat ----------------
        let heat_list: Vec<usize> =
            (0..nchunks).filter(|&c| self.heat_next[c] || !self.cur[c].is_empty()).collect();
        for c in 0..nchunks {
            self.heat_next[c] = false;
            self.heat_done[c] = false;
        }
        for &c in &heat_list {
            self.heat_done[c] = true;
        }
        stats.heat_chunks = heat_list.len() as u32;
        let hp = HeatPtr {
            w: self.w,
            h: self.h,
            mat: self.mat.as_ptr(),
            temp: self.temp.as_mut_ptr(),
            back: self.temp_back.as_mut_ptr(),
            cool: self.cool.as_mut_ptr(),
            charge: self.charge.as_mut_ptr(),
            charge_back: self.charge_back.as_mut_ptr(),
        };
        let kernel = self.kernel;
        let tables = self.tables;
        let cw = self.cw;
        heat_list.par_iter().for_each(|&c| {
            let hp = hp;
            let x0 = (c % cw) * CHUNK;
            let y0 = (c / cw) * CHUNK;
            for y in y0..y0 + CHUNK {
                unsafe { kernel(hp.mat, hp.temp, hp.back, hp.w, hp.h, y, x0, x0 + CHUNK, &tables) };
            }
        });
        let changed: Vec<Rect> = heat_list
            .par_iter()
            .map(|&c| {
                let hp = hp;
                let x0 = (c % cw) * CHUNK;
                let y0 = (c / cw) * CHUNK;
                let mut r = Rect::EMPTY;
                for y in y0..y0 + CHUNK {
                    let mut row_min = usize::MAX;
                    let mut row_max = 0usize;
                    for x in x0..x0 + CHUNK {
                        let i = y * hp.w + x;
                        unsafe {
                            let old = *hp.temp.add(i);
                            let new = *hp.back.add(i);
                            *hp.cool.add(i) = (old as i32 - new as i32).clamp(0, 255) as u8;
                            if old != new {
                                *hp.temp.add(i) = new;
                                row_min = row_min.min(x);
                                row_max = x;
                            }
                        }
                    }
                    if row_min != usize::MAX {
                        r.add(&Rect { x0: row_min as i32, y0: y as i32, x1: row_max as i32, y1: y as i32 });
                    }
                }
                r
            })
            .collect();
        for (k, &c) in heat_list.iter().enumerate() {
            let r = changed[k];
            if !r.is_empty() {
                self.mark_changed(c, r);
            }
        }

        // ---------------- electricity ----------------
        let elec_list: Vec<usize> = (0..nchunks).filter(|&c| self.elec_next[c]).collect();
        for c in 0..nchunks {
            self.elec_next[c] = false;
        }
        stats.elec_chunks = elec_list.len() as u32;
        let eout: Vec<(bool, Rect)> = elec_list
            .par_iter()
            .map(|&c| {
                let hp = hp;
                let x0 = (c % cw) * CHUNK;
                let y0 = (c / cw) * CHUNK;
                let mut any = false;
                let mut heated = Rect::EMPTY;
                for y in y0..y0 + CHUNK {
                    for x in x0..x0 + CHUNK {
                        let i = y * hp.w + x;
                        unsafe {
                            let p = props(*hp.mat.add(i));
                            if p.conductivity == 0 {
                                *hp.charge_back.add(i) = 0;
                                continue;
                            }
                            let mut best = 0u8;
                            if x > 0 {
                                best = best.max(*hp.charge.add(i - 1));
                            }
                            if x + 1 < hp.w {
                                best = best.max(*hp.charge.add(i + 1));
                            }
                            if y > 0 {
                                best = best.max(*hp.charge.add(i - hp.w));
                            }
                            if y + 1 < hp.h {
                                best = best.max(*hp.charge.add(i + hp.w));
                            }
                            // resistance -> voltage drop per pixel
                            let loss = 1 + (255 - p.conductivity as u32) / 8;
                            let mut q = (best as u32).saturating_sub(loss) as u8;
                            q = q.max(p.charge_emit);
                            *hp.charge_back.add(i) = q;
                            if q > 0 {
                                any = true;
                                // Joule heating: current * resistance
                                let jh = (q as i32 * (255 - p.conductivity as i32)) >> 11;
                                if jh > 0 {
                                    let t = hp.temp.add(i);
                                    *t = (*t as i32 + jh).min(heat::T_MAX) as i16;
                                    heated.add(&Rect { x0: x as i32, y0: y as i32, x1: x as i32, y1: y as i32 });
                                }
                            }
                        }
                    }
                }
                (any, heated)
            })
            .collect();
        elec_list.par_iter().for_each(|&c| {
            let hp = hp;
            let x0 = (c % cw) * CHUNK;
            let y0 = (c / cw) * CHUNK;
            for y in y0..y0 + CHUNK {
                let i = y * hp.w + x0;
                unsafe { std::ptr::copy_nonoverlapping(hp.charge_back.add(i), hp.charge.add(i), CHUNK) };
            }
        });
        for (k, &c) in elec_list.iter().enumerate() {
            let (any, heated) = eout[k];
            if any {
                let (cx, cy) = (c % cw, c / cw);
                self.elec_next[c] = true;
                if cx > 0 {
                    self.elec_next[c - 1] = true;
                }
                if cx + 1 < cw {
                    self.elec_next[c + 1] = true;
                }
                if cy > 0 {
                    self.elec_next[c - cw] = true;
                }
                if cy + 1 < self.ch {
                    self.elec_next[c + cw] = true;
                }
            }
            if !heated.is_empty() {
                self.mark_changed(c, heated);
            }
        }

        // ---------------- cells: 4 checkerboard passes ----------------
        let g = G {
            w: self.w,
            h: self.h,
            mat: self.mat.as_mut_ptr(),
            temp: self.temp.as_mut_ptr(),
            cool: self.cool.as_ptr(),
            heat_done: self.heat_done.as_ptr(),
            cw: self.cw,
            life: self.life.as_mut_ptr(),
            flags: self.flags.as_mut_ptr(),
            shade: self.shade.as_mut_ptr(),
            vel: self.vel.as_mut_ptr(),
            clock: self.clock.as_mut_ptr(),
        };
        let (seed, tick) = (self.seed, self.tick);
        let mut events = Vec::new();
        for pass in 0..4 {
            let (px, py) = (pass & 1, pass >> 1);
            let list: Vec<usize> = (0..nchunks)
                .filter(|&c| (c % cw) & 1 == px && (c / cw) & 1 == py && !self.cur[c].is_empty())
                .collect();
            stats.awake_chunks += list.len() as u32;
            let cur = &self.cur;
            let outs: Vec<ChunkOut> = list.par_iter().map(|&c| update_chunk(g, seed, tick, c, cur[c])).collect();
            for (k, &c) in list.iter().enumerate() {
                let o = &outs[k];
                stats.active_cells += o.active;
                stats.scanned_cells += o.scanned;
                let (cx, cy) = ((c % cw) as i32, (c / cw) as i32);
                for s in 0..9 {
                    let r = o.wakes[s];
                    if r.is_empty() {
                        continue;
                    }
                    let nx = cx + (s % 3) as i32 - 1;
                    let ny = cy + (s / 3) as i32 - 1;
                    if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= self.ch as i32 {
                        continue;
                    }
                    let nc = ny as usize * cw + nx as usize;
                    let rr = r.clip(&self.chunk_rect(nc));
                    if !rr.is_empty() {
                        self.next[nc].add(&rr);
                        self.heat_next[nc] = true;
                    }
                }
                events.extend_from_slice(&o.events);
            }
        }
        for e in events {
            self.explode(e.x, e.y, e.radius);
        }
        self.stats = stats;
    }

    /// A rect of cells inside chunk `c` changed temperature/charge:
    /// wake them (+1 border) and keep heat flowing to neighbours.
    fn mark_changed(&mut self, c: usize, r: Rect) {
        let rr = Rect { x0: r.x0 - 1, y0: r.y0 - 1, x1: r.x1 + 1, y1: r.y1 + 1 };
        let b = Rect { x0: 0, y0: 0, x1: self.w as i32 - 1, y1: self.h as i32 - 1 };
        let rr = rr.clip(&b);
        let cr = self.chunk_rect(c);
        self.next[c].add(&rr.clip(&cr));
        self.heat_next[c] = true;
        let cw = self.cw;
        let (cx, cy) = (c % cw, c / cw);
        // spill-over into neighbouring chunks when the change touches a border
        let spill = |nc: usize, s: &mut Self| {
            let x = rr.clip(&s.chunk_rect(nc));
            if !x.is_empty() {
                s.next[nc].add(&x);
            }
            s.heat_next[nc] = true;
        };
        if r.x0 <= cr.x0 && cx > 0 {
            spill(c - 1, self);
        }
        if r.x1 >= cr.x1 && cx + 1 < cw {
            spill(c + 1, self);
        }
        if r.y0 <= cr.y0 && cy > 0 {
            spill(c - cw, self);
        }
        if r.y1 >= cr.y1 && cy + 1 < self.ch {
            spill(c + cw, self);
        }
    }
}

// ----------------------------------------------------------------------
// Per-chunk cell update
// ----------------------------------------------------------------------

struct Ctx {
    g: G,
    seed: u64,
    tick: u64,
    t8: u8,
    ccx: i32,
    ccy: i32,
    wakes: [Rect; 9],
    active: u32,
    events: Vec<Explosion>,
    min_ignite: i16,
}

const DIRS4: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

impl Ctx {
    #[inline(always)]
    fn ok(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.g.w && (y as usize) < self.g.h
    }
    #[inline(always)]
    fn i(&self, x: i32, y: i32) -> usize {
        y as usize * self.g.w + x as usize
    }
    #[inline(always)]
    unsafe fn m(&self, i: usize) -> u8 {
        *self.g.mat.add(i)
    }

    /// Mark (x,y) and its 8 neighbours for processing next tick.
    #[inline]
    fn wake(&mut self, x: i32, y: i32) {
        let r = Rect { x0: x - 1, y0: y - 1, x1: x + 1, y1: y + 1 };
        let cx0 = (x - 1).max(0) >> CSHIFT;
        let cx1 = (x + 1).min(self.g.w as i32 - 1) >> CSHIFT;
        let cy0 = (y - 1).max(0) >> CSHIFT;
        let cy1 = (y + 1).min(self.g.h as i32 - 1) >> CSHIFT;
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let dx = cx - self.ccx + 1;
                let dy = cy - self.ccy + 1;
                debug_assert!((0..3).contains(&dx) && (0..3).contains(&dy));
                self.wakes[(dy * 3 + dx) as usize].add(&r);
            }
        }
    }

    /// Can matter `p` move into (x,y)?
    #[inline(always)]
    unsafe fn free(&self, p: &Material, x: i32, y: i32) -> bool {
        self.ok(x, y) && can_displace(p, props(self.m(self.i(x, y))))
    }

    #[inline(always)]
    unsafe fn swap(&mut self, a: usize, b: usize) {
        let g = self.g;
        std::ptr::swap(g.mat.add(a), g.mat.add(b));
        std::ptr::swap(g.temp.add(a), g.temp.add(b));
        std::ptr::swap(g.life.add(a), g.life.add(b));
        std::ptr::swap(g.flags.add(a), g.flags.add(b));
        std::ptr::swap(g.shade.add(a), g.shade.add(b));
        std::ptr::swap(g.vel.add(a), g.vel.add(b));
        *g.clock.add(a) = self.t8;
        *g.clock.add(b) = self.t8;
    }

    /// Turn cell `i` into material `m` (keeps its temperature).
    #[inline]
    unsafe fn transform(&mut self, i: usize, m: MatId, x: i32, y: i32, temp: Option<i16>) {
        let g = self.g;
        let p = props(m);
        *g.mat.add(i) = m;
        *g.flags.add(i) = 0;
        *g.vel.add(i) = 0;
        *g.clock.add(i) = self.t8;
        let r = cell_hash(self.seed, self.tick, x as usize, y as usize, 1234);
        *g.shade.add(i) = r as u8;
        *g.life.add(i) = if p.life_max > 0 { p.life_min + ((r >> 8) as u8 % (p.life_max - p.life_min + 1)) } else { 0 };
        if let Some(t) = temp {
            *g.temp.add(i) = t;
        }
        self.wake(x, y);
        self.active += 1;
    }

    unsafe fn update(&mut self, x: i32, y: i32) {
        let i = self.i(x, y);
        let m = self.m(i);
        if m == EMPTY || *self.g.clock.add(i) == self.t8 {
            return;
        }
        let p = props(m);
        if p.phase == Phase::Solid && p.flammability == 0 && p.melt_into == NONE && p.charge_emit == 0 {
            // inert solid (e.g. bedrock) - nothing can happen to it by itself
            return;
        }
        *self.g.clock.add(i) = self.t8;
        let r = cell_hash(self.seed, self.tick, x as usize, y as usize, 0);
        let rb = |k: u32| (r >> (k * 8)) as u8;
        let mut keep = false;

        // (a) transient matter ages
        if p.life_max > 0 {
            keep = true;
            let l = *self.g.life.add(i);
            if l <= 1 {
                self.transform(i, p.decay_into, x, y, None);
                return;
            }
            *self.g.life.add(i) = l - 1;
        }

        // (b) phase transitions from temperature
        let t = *self.g.temp.add(i);
        if p.melt_into != NONE && t >= p.melt_point {
            self.transform(i, p.melt_into, x, y, None);
            return;
        }
        if p.freeze_into != NONE && t <= p.freeze_point {
            keep = true;
            if rb(1) >= p.volatility {
                let c = (x as usize >> CSHIFT) + (y as usize >> CSHIFT) * self.g.cw;
                let cooled = if *self.g.heat_done.add(c) { *self.g.cool.add(i) as i16 } else { 0 };
                let into = if p.quench_into != NONE && cooled >= p.quench_rate { p.quench_into } else { p.freeze_into };
                self.transform(i, into, x, y, None);
                return;
            }
        }

        // (b2) contact ignition: a cell hotter than a flammable neighbour's
        // ignition threshold sets it alight with probability = flammability.
        if t >= self.min_ignite {
            for (k, &(dx, dy)) in DIRS4.iter().enumerate() {
                let (nx, ny) = (x + dx, y + dy);
                if !self.ok(nx, ny) {
                    continue;
                }
                let j = self.i(nx, ny);
                let q = props(self.m(j));
                let fj = *self.g.flags.add(j);
                if q.flammability > 0 && fj & F_BURNING == 0 && t >= q.ignite_temp && rb(k as u32 + 4) < q.flammability {
                    *self.g.flags.add(j) = fj | F_BURNING;
                    *self.g.life.add(j) = q.fuel.max(1);
                    let tj = self.g.temp.add(j);
                    *tj = (*tj).max(q.ignite_temp);
                    self.wake(nx, ny);
                    self.active += 1;
                }
            }
        }

        // (c) combustion
        let fl = *self.g.flags.add(i);
        if fl & F_BURNING != 0 {
            keep = true;
            if t < p.ignite_temp - 40 {
                // heat was taken away (e.g. by water) -> extinguished
                *self.g.flags.add(i) = fl & !F_BURNING;
                self.wake(x, y);
            } else {
                let nt = (t as i32 + p.burn_heat as i32).min(p.burn_temp.max(t) as i32);
                *self.g.temp.add(i) = nt as i16;
                if rb(2) < p.burn_rate {
                    let l = *self.g.life.add(i);
                    if l <= 1 {
                        if p.explosive > 0 {
                            self.events.push(Explosion { x, y, radius: p.explosive as i32 });
                        }
                        let into = if p.residue != NONE && rb(6) < p.residue_chance { p.residue } else { p.burn_into };
                        self.transform(i, into, x, y, None);
                        return;
                    }
                    *self.g.life.add(i) = l - 1;
                }
                if rb(3) < p.flammability {
                    // emit a flame into free space, upwards preferred
                    let (dx, dy) = if rb(4) < 160 { (0, -1) } else { DIRS4[(rb(5) & 3) as usize] };
                    let (fx, fy) = (x + dx, y + dy);
                    if self.ok(fx, fy) {
                        let j = self.i(fx, fy);
                        if props(self.m(j)).phase == Phase::Empty {
                            self.transform(j, p.flame, fx, fy, Some(props(p.flame).spawn_temp));
                        }
                    }
                }
            }
        } else if p.flammability > 0 && t >= p.ignite_temp {
            keep = true;
            if rb(2) < p.flammability {
                *self.g.flags.add(i) = fl | F_BURNING;
                *self.g.life.add(i) = p.fuel.max(1);
                self.wake(x, y);
                self.active += 1;
            }
        }

        // (d) corrosion: a solvent attacks soluble neighbours
        if p.corrosiveness > 0 {
            let start = (rb(6) & 3) as usize;
            for k in 0..4 {
                let (dx, dy) = DIRS4[(start + k) & 3];
                let (nx, ny) = (x + dx, y + dy);
                if !self.ok(nx, ny) {
                    continue;
                }
                let j = self.i(nx, ny);
                let q = props(self.m(j));
                if q.solubility == 0 || q.corrosiveness > 0 {
                    continue;
                }
                keep = true;
                if ((p.corrosiveness as u32 * q.solubility as u32) >> 8) as u8 > rb(7) {
                    let tj = *self.g.temp.add(j);
                    self.transform(j, q.dissolve_into, nx, ny, Some(tj));
                    let used = *self.g.life.add(i) + 1;
                    if used >= p.fuel {
                        self.transform(i, p.decay_into, x, y, None);
                        return;
                    }
                    *self.g.life.add(i) = used;
                }
                break;
            }
        }

        // (e) volatility: non-condensable gases dissipate
        if p.phase == Phase::Gas && p.volatility > 0 && p.freeze_into == NONE {
            let r16 = (r >> 48) as u16;
            if (r16 >> 6) < p.volatility as u16 {
                self.transform(i, EMPTY, x, y, None);
                return;
            }
        }

        // (f) movement
        let moved = match p.phase {
            Phase::Powder => self.move_powder(x, y, i, p, r, &mut keep),
            Phase::Liquid => self.move_liquid(x, y, i, p, r, &mut keep),
            Phase::Gas => self.move_gas(x, y, i, p, r, &mut keep),
            _ => false,
        };
        if moved {
            self.active += 1;
        } else if keep {
            self.wake(x, y);
        }
    }

    /// Fall up to `vel` cells. Returns new y if moved.
    #[inline]
    unsafe fn fall(&mut self, x: i32, y: i32, i: usize, p: &Material) -> bool {
        let v = (*self.g.vel.add(i)).saturating_add(1).min(MAX_FALL) as i32;
        let mut ny = y;
        while ny - y < v && self.free(p, x, ny + 1) {
            ny += 1;
        }
        if ny != y {
            let j = self.i(x, ny);
            self.swap(i, j);
            *self.g.vel.add(j) = v as u8;
            self.wake(x, y);
            self.wake(x, ny);
            return true;
        }
        *self.g.vel.add(i) = 0;
        false
    }

    unsafe fn move_powder(&mut self, x: i32, y: i32, i: usize, p: &Material, r: u64, keep: &mut bool) -> bool {
        if self.fall(x, y, i, p) {
            return true;
        }
        let d = if r & (1 << 40) != 0 { 1 } else { -1 };
        let a = self.free(p, x + d, y + 1);
        let b = self.free(p, x - d, y + 1);
        if !(a || b) {
            return false;
        }
        // friction (viscosity) gives the angle of repose
        if ((r >> 41) as u8) < p.viscosity / 2 {
            *keep = true;
            return false;
        }
        let nx = if a { x + d } else { x - d };
        let j = self.i(nx, y + 1);
        self.swap(i, j);
        self.wake(x, y);
        self.wake(nx, y + 1);
        true
    }

    unsafe fn move_liquid(&mut self, x: i32, y: i32, i: usize, p: &Material, r: u64, keep: &mut bool) -> bool {
        // free fall is not affected by viscosity
        if self.fall(x, y, i, p) {
            return true;
        }
        // viscous liquids flow sideways less often
        if ((r >> 32) as u8) < p.viscosity.saturating_sub(40) {
            // stay awake only if there is somewhere to flow
            *keep |= self.free(p, x - 1, y) || self.free(p, x + 1, y) || self.free(p, x - 1, y + 1) || self.free(p, x + 1, y + 1);
            return false;
        }
        let fl = *self.g.flags.add(i);
        let mut d = if fl & F_DIR != 0 { 1 } else { -1 };
        if (r >> 44) & 15 == 0 {
            d = -d;
        }
        // diagonal down
        for dd in [d, -d] {
            if self.free(p, x + dd, y + 1) && self.free(p, x + dd, y) {
                let j = self.i(x + dd, y + 1);
                self.swap(i, j);
                self.wake(x, y);
                self.wake(x + dd, y + 1);
                return true;
            }
        }
        // spread sideways, distance from viscosity
        let spread = (1 + (255 - p.viscosity as i32) / 36).min(MAX_MOVE);
        for dd in [d, -d] {
            let mut nx = x;
            while (nx - x).abs() < spread && self.free(p, nx + dd, y) {
                nx += dd;
                if self.free(p, nx, y + 1) {
                    break;
                }
            }
            if nx != x {
                let j = self.i(nx, y);
                self.swap(i, j);
                let f = self.g.flags.add(j);
                *f = if dd > 0 { *f | F_DIR } else { *f & !F_DIR };
                self.wake(x, y);
                self.wake(nx, y);
                return true;
            }
        }
        let _ = keep;
        false
    }

    unsafe fn move_gas(&mut self, x: i32, y: i32, i: usize, p: &Material, r: u64, keep: &mut bool) -> bool {
        *keep = true;
        let dx = ((r >> 36) % 3) as i32 - 1;
        let cands = [(dx, -1), (0, -1), (-dx, -1), (if dx == 0 { 1 } else { dx }, 0), (if dx == 0 { -1 } else { -dx }, 0)];
        // gases drift: sometimes skip the upward preference
        let start = if (r >> 50) & 3 == 0 { 3 } else { 0 };
        for k in 0..cands.len() {
            let (ddx, ddy) = cands[(start + k) % cands.len()];
            let (nx, ny) = (x + ddx, y + ddy);
            if self.free(p, nx, ny) {
                let j = self.i(nx, ny);
                self.swap(i, j);
                self.wake(x, y);
                self.wake(nx, ny);
                return true;
            }
        }
        false
    }
}

/// Lowest ignition temperature in the material table (derived, not hardcoded).
pub fn min_ignite_temp() -> i16 {
    MATERIALS.iter().filter(|m| m.flammability > 0).map(|m| m.ignite_temp).min().unwrap_or(i16::MAX)
}

fn update_chunk(g: G, seed: u64, tick: u64, c: usize, rect: Rect) -> ChunkOut {
    let ccx = (c % g.cw) as i32;
    let ccy = (c / g.cw) as i32;
    let mut ctx = Ctx {
        g,
        seed,
        tick,
        t8: tick as u8,
        ccx,
        ccy,
        wakes: [Rect::EMPTY; 9],
        active: 0,
        events: Vec::new(),
        min_ignite: min_ignite_temp(),
    };
    let mut scanned = 0u64;
    for y in (rect.y0..=rect.y1).rev() {
        scanned += (rect.x1 - rect.x0 + 1) as u64;
        if (tick as i32 + y) & 1 == 0 {
            for x in rect.x0..=rect.x1 {
                unsafe { ctx.update(x, y) };
            }
        } else {
            for x in (rect.x0..=rect.x1).rev() {
                unsafe { ctx.update(x, y) };
            }
        }
    }
    ChunkOut { wakes: ctx.wakes, active: ctx.active, scanned, events: ctx.events }
}

// END-REACTION-CODE

/// Simple fast 64-bit hash (FNV-1a over 8-byte words + final mix).
pub struct Hasher64 {
    h: u64,
}
impl Hasher64 {
    pub fn new() -> Self {
        Hasher64 { h: 0xcbf29ce484222325 }
    }
    #[inline]
    pub fn u64(&mut self, v: u64) {
        self.h = (self.h ^ v).wrapping_mul(0x100000001b3).rotate_left(23);
    }
    pub fn bytes(&mut self, b: &[u8]) {
        let mut ch = b.chunks_exact(8);
        for c in &mut ch {
            self.u64(u64::from_le_bytes(c.try_into().unwrap()));
        }
        for &x in ch.remainder() {
            self.u64(x as u64);
        }
        self.u64(b.len() as u64);
    }
    pub fn i16s(&mut self, v: &[i16]) {
        let mut ch = v.chunks_exact(4);
        for c in &mut ch {
            let w = (c[0] as u16 as u64) | (c[1] as u16 as u64) << 16 | (c[2] as u16 as u64) << 32 | (c[3] as u16 as u64) << 48;
            self.u64(w);
        }
        for &x in ch.remainder() {
            self.u64(x as u16 as u64);
        }
    }
    pub fn f32(&mut self, v: f32) {
        self.u64(v.to_bits() as u64);
    }
    pub fn finish(&self) -> u64 {
        crate::rng::mix64(self.h)
    }
}

impl Default for Hasher64 {
    fn default() -> Self {
        Self::new()
    }
}
