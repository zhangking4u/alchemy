//! Game layer: player, enemies (AI), projectiles/spells, chests, portal and
//! the deterministic per-tick update that drives the world.
//!
//! Everything here is sequential and only depends on (seed, inputs), so a
//! recording of the input stream reproduces a run exactly.

use crate::dungeon::{self, EnemyKind, Layout, LAYERS};
use crate::material::*;
use crate::rng::Rng;
use crate::world::{Hasher64, World};
use std::collections::VecDeque;

pub const WORLD_W: usize = 512;
pub const WORLD_H: usize = 512;

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

pub const K_LEFT: u16 = 1;
pub const K_RIGHT: u16 = 2;
pub const K_UP: u16 = 4;
pub const K_DOWN: u16 = 8;
pub const K_CAST: u16 = 16;
pub const K_DIG: u16 = 32;
pub const K_SPELL1: u16 = 64;
pub const K_SPELL2: u16 = 128;
pub const K_SPELL3: u16 = 256;
pub const K_SPELL4: u16 = 512;
pub const K_RESTART: u16 = 1024;

/// One tick of input. Mouse position is in world pixel coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub keys: u16,
    pub mx: i16,
    pub my: i16,
}

impl Input {
    pub fn has(&self, k: u16) -> bool {
        self.keys & k != 0
    }
}

// ---------------------------------------------------------------------------
// Bodies & collision
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub w: i32,
    pub h: i32,
    pub on_ground: bool,
    pub in_liquid: bool,
    pub blocked_x: bool,
}

impl Body {
    pub fn new(x: f32, y: f32, w: i32, h: i32) -> Body {
        Body { x, y, vx: 0.0, vy: 0.0, w, h, on_ground: false, in_liquid: false, blocked_x: false }
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w as f32 * 0.5
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h as f32 * 0.5
    }
    pub fn overlaps(&self, o: &Body) -> bool {
        self.x < o.x + o.w as f32 && o.x < self.x + self.w as f32 && self.y < o.y + o.h as f32 && o.y < self.y + self.h as f32
    }
    pub fn contains(&self, px: f32, py: f32, pad: f32) -> bool {
        px >= self.x - pad && px <= self.x + self.w as f32 + pad && py >= self.y - pad && py <= self.y + self.h as f32 + pad
    }
}

#[inline]
pub fn solid_at(w: &World, x: i32, y: i32) -> bool {
    matches!(props(w.get(x, y)).phase, Phase::Solid | Phase::Powder)
}

fn collides(w: &World, x: i32, y: i32, bw: i32, bh: i32) -> bool {
    for yy in y..y + bh {
        for xx in x..x + bw {
            if solid_at(w, xx, yy) {
                return true;
            }
        }
    }
    false
}

/// Integrate one body against the pixel grid (axis separated, step-up).
pub fn move_body(w: &World, b: &mut Body, gravity: bool) {
    let cxp = b.cx() as i32;
    let cyp = b.cy() as i32;
    b.in_liquid = props(w.get(cxp, cyp)).phase == Phase::Liquid;
    if gravity {
        b.vy += if b.in_liquid { 0.08 } else { 0.25 };
    }
    if b.in_liquid {
        b.vx *= 0.85;
        b.vy *= 0.88;
    }
    b.vy = b.vy.clamp(-6.0, 6.0);
    b.vx = b.vx.clamp(-6.0, 6.0);
    // horizontal
    b.blocked_x = false;
    let mut remaining = b.vx;
    while remaining.abs() > 1e-4 {
        let step = remaining.clamp(-1.0, 1.0);
        let nx = b.x + step;
        let (ix, iy) = (nx.floor() as i32, b.y.floor() as i32);
        if !collides(w, ix, iy, b.w, b.h) {
            b.x = nx;
        } else {
            let mut climbed = false;
            if b.on_ground || !gravity {
                for s in 1..=3 {
                    if !collides(w, ix, iy - s, b.w, b.h) {
                        b.x = nx;
                        b.y -= s as f32;
                        climbed = true;
                        break;
                    }
                }
            }
            if !climbed {
                b.vx = 0.0;
                b.blocked_x = true;
                break;
            }
        }
        remaining -= step;
    }
    // vertical
    let mut remaining = b.vy;
    b.on_ground = false;
    while remaining.abs() > 1e-4 {
        let step = remaining.clamp(-1.0, 1.0);
        let ny = b.y + step;
        if !collides(w, b.x.floor() as i32, ny.floor() as i32, b.w, b.h) {
            b.y = ny;
        } else {
            if step > 0.0 {
                b.on_ground = true;
            }
            b.vy = 0.0;
            break;
        }
        remaining -= step;
    }
    if !b.on_ground && b.vy >= 0.0 && collides(w, b.x.floor() as i32, b.y.floor() as i32 + 1, b.w, b.h) {
        b.on_ground = true;
    }
    b.x = b.x.clamp(1.0, (w.w as i32 - b.w - 1) as f32);
    b.y = b.y.clamp(1.0, (w.h as i32 - b.h - 1) as f32);
}

/// Damage per tick from the cells a body overlaps. Purely property based:
/// heat above body temperature, corrosiveness, electric charge, flames.
pub fn environment_damage(w: &World, b: &Body) -> f32 {
    let mut d = 0.0;
    let mut n = 0.0;
    let (x0, y0) = (b.x as i32, b.y as i32);
    for y in (y0..y0 + b.h).step_by(2) {
        for x in (x0..x0 + b.w).step_by(2) {
            if !w.in_bounds(x, y) {
                continue;
            }
            n += 1.0;
            let i = w.idx(x, y);
            let p = props(w.mat[i]);
            let t = w.temp[i] as f32;
            if t > 80.0 {
                d += ((t - 80.0) / 250.0).min(4.0);
            }
            d += p.corrosiveness as f32 / 90.0;
            d += w.charge[i] as f32 / 160.0;
        }
    }
    if n > 0.0 {
        d / n * 2.0
    } else {
        0.0
    }
}

pub fn line_of_sight(w: &World, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y, mut err) = (x0, y0, dx + dy);
    let mut steps = 0;
    loop {
        if props(w.get(x, y)).phase == Phase::Solid {
            return false;
        }
        if x == x1 && y == y1 || steps > 600 {
            return true;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
        steps += 1;
    }
}

// ---------------------------------------------------------------------------
// Spells
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spell {
    Fireball = 0,
    WaterBolt = 1,
    Acid = 2,
    Spark = 3,
}

pub const SPELLS: [Spell; 4] = [Spell::Fireball, Spell::WaterBolt, Spell::Acid, Spell::Spark];

impl Spell {
    pub fn name(self) -> &'static str {
        match self {
            Spell::Fireball => "FIREBALL",
            Spell::WaterBolt => "WATER",
            Spell::Acid => "ACID",
            Spell::Spark => "SPARK",
        }
    }
    pub fn cost(self) -> f32 {
        match self {
            Spell::Fireball => 16.0,
            Spell::WaterBolt => 7.0,
            Spell::Acid => 18.0,
            Spell::Spark => 10.0,
        }
    }
    fn speed(self) -> f32 {
        match self {
            Spell::Fireball => 4.5,
            Spell::WaterBolt => 4.0,
            Spell::Acid => 3.6,
            Spell::Spark => 6.5,
        }
    }
    fn gravity(self) -> f32 {
        match self {
            Spell::WaterBolt => 0.07,
            Spell::Acid => 0.09,
            _ => 0.0,
        }
    }
    fn damage(self) -> f32 {
        match self {
            Spell::Fireball => 26.0,
            Spell::WaterBolt => 6.0,
            Spell::Acid => 14.0,
            Spell::Spark => 16.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Player,
    Enemy,
}

#[derive(Clone, Copy, Debug)]
pub struct Projectile {
    pub spell: Spell,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub owner: Owner,
    pub life: u16,
    pub alive: bool,
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiState {
    Idle,
    Chase,
    Attack,
    Flee,
}

#[derive(Clone, Copy, Debug)]
pub struct EnemyStats {
    pub w: i32,
    pub h: i32,
    pub hp: f32,
    pub speed: f32,
    pub flying: bool,
    pub sight: f32,
    pub range: f32,
    pub melee: f32,
    pub ranged: bool,
    pub flee_frac: f32,
    pub heat_resist: f32,
}

pub fn stats(k: EnemyKind) -> EnemyStats {
    match k {
        EnemyKind::Slime => EnemyStats { w: 7, h: 6, hp: 30.0, speed: 0.7, flying: false, sight: 150.0, range: 9.0, melee: 8.0, ranged: false, flee_frac: 0.25, heat_resist: 1.0 },
        EnemyKind::Bat => EnemyStats { w: 6, h: 5, hp: 14.0, speed: 1.25, flying: true, sight: 170.0, range: 7.0, melee: 5.0, ranged: false, flee_frac: 0.4, heat_resist: 1.0 },
        EnemyKind::Mage => EnemyStats { w: 6, h: 11, hp: 28.0, speed: 0.75, flying: false, sight: 190.0, range: 120.0, melee: 0.0, ranged: true, flee_frac: 0.4, heat_resist: 0.5 },
        EnemyKind::Golem => EnemyStats { w: 10, h: 14, hp: 90.0, speed: 0.5, flying: false, sight: 140.0, range: 11.0, melee: 16.0, ranged: false, flee_frac: 0.2, heat_resist: 0.3 },
        EnemyKind::Boss => EnemyStats { w: 22, h: 22, hp: 700.0, speed: 0.9, flying: true, sight: 420.0, range: 220.0, melee: 20.0, ranged: true, flee_frac: 0.22, heat_resist: 0.25 },
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Enemy {
    pub kind: EnemyKind,
    pub body: Body,
    pub hp: f32,
    pub max_hp: f32,
    pub state: AiState,
    pub cooldown: i32,
    pub lost_ticks: i32,
    pub los: bool,
    pub alive: bool,
    pub hurt_flash: i32,
    pub wander_dir: f32,
    pub phase_timer: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Player {
    pub body: Body,
    pub hp: f32,
    pub max_hp: f32,
    pub mana: f32,
    pub max_mana: f32,
    pub lev: f32,
    pub spell: Spell,
    pub cooldown: i32,
    pub dig_cd: i32,
    pub invuln: i32,
    pub facing: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Chest {
    pub x: f32,
    pub y: f32,
    pub opened: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameState {
    Playing,
    Dead,
    Won,
}

/// BFS distance field on an 8px coarse grid, from the player.
#[derive(Clone)]
pub struct FlowField {
    pub cw: i32,
    pub ch: i32,
    pub dist: Vec<u16>,
    pub valid: bool,
}

pub const FLOW_CELL: i32 = 8;
const FLOW_MAX: u16 = u16::MAX;

impl FlowField {
    fn new(w: usize, h: usize) -> FlowField {
        let cw = w as i32 / FLOW_CELL;
        let ch = h as i32 / FLOW_CELL;
        FlowField { cw, ch, dist: vec![FLOW_MAX; (cw * ch) as usize], valid: false }
    }
    fn passable(w: &World, cx: i32, cy: i32) -> bool {
        let (px, py) = (cx * FLOW_CELL + FLOW_CELL / 2, cy * FLOW_CELL + FLOW_CELL / 2);
        let mut open = 0;
        for (dx, dy) in [(0, 0), (-3, -3), (3, -3), (-3, 3), (3, 3)] {
            if !solid_at(w, px + dx, py + dy) {
                open += 1;
            }
        }
        open >= 4
    }
    fn compute(&mut self, w: &World, from_x: f32, from_y: f32, radius: u16) {
        for d in self.dist.iter_mut() {
            *d = FLOW_MAX;
        }
        let sx = (from_x as i32 / FLOW_CELL).clamp(0, self.cw - 1);
        let sy = (from_y as i32 / FLOW_CELL).clamp(0, self.ch - 1);
        let mut q = VecDeque::new();
        self.dist[(sy * self.cw + sx) as usize] = 0;
        q.push_back((sx, sy));
        while let Some((x, y)) = q.pop_front() {
            let d = self.dist[(y * self.cw + x) as usize];
            if d >= radius {
                continue;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= self.cw || ny >= self.ch {
                    continue;
                }
                let ni = (ny * self.cw + nx) as usize;
                if self.dist[ni] == FLOW_MAX && Self::passable(w, nx, ny) {
                    self.dist[ni] = d + 1;
                    q.push_back((nx, ny));
                }
            }
        }
        self.valid = true;
    }
    fn at(&self, x: i32, y: i32) -> u16 {
        if x < 0 || y < 0 || x >= self.cw || y >= self.ch {
            FLOW_MAX
        } else {
            self.dist[(y * self.cw + x) as usize]
        }
    }
    /// Direction to the neighbouring coarse cell that is closer to (or, when
    /// fleeing, farther from) the player.
    fn dir(&self, w: &World, px: f32, py: f32, away: bool) -> Option<(f32, f32)> {
        let cx = px as i32 / FLOW_CELL;
        let cy = py as i32 / FLOW_CELL;
        let here = self.at(cx, cy);
        if here == FLOW_MAX && !away {
            return None;
        }
        let mut best: Option<(i32, i32, i32)> = None;
        for (dx, dy) in [(0, -1), (1, 0), (0, 1), (-1, 0), (1, -1), (1, 1), (-1, 1), (-1, -1)] {
            let (nx, ny) = (cx + dx, cy + dy);
            let mut d = self.at(nx, ny);
            if d == FLOW_MAX {
                if !away || !Self::passable(w, nx, ny) {
                    continue;
                }
                d = 2000;
            }
            if dx != 0 && dy != 0 && (self.at(cx + dx, cy) == FLOW_MAX || self.at(cx, cy + dy) == FLOW_MAX) && !away {
                continue;
            }
            let score = if away { -(d as i32) } else { d as i32 };
            if best.map_or(true, |b| score < b.0) {
                best = Some((score, nx, ny));
            }
        }
        best.map(|(_, nx, ny)| {
            let tx = (nx * FLOW_CELL + FLOW_CELL / 2) as f32;
            let ty = (ny * FLOW_CELL + FLOW_CELL / 2) as f32;
            let (dx, dy) = (tx - px, ty - py);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            (dx / l, dy / l)
        })
    }
}

// ---------------------------------------------------------------------------
// Game
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Game {
    pub seed: u64,
    pub world: World,
    pub layer: u32,
    pub layout: Option<Layout>,
    pub player: Player,
    pub enemies: Vec<Enemy>,
    pub projectiles: Vec<Projectile>,
    pub chests: Vec<Chest>,
    pub portal: Option<(f32, f32)>,
    pub tick: u64,
    pub state: GameState,
    pub messages: Vec<(String, i32)>,
    pub flow: FlowField,
    pub rng: Rng,
    pub kills: u32,
    pub boss_alive: bool,
    prev_keys: u16,
}

fn new_player(x: f32, y: f32) -> Player {
    Player {
        body: Body::new(x, y, 5, 10),
        hp: 100.0,
        max_hp: 100.0,
        mana: 100.0,
        max_mana: 100.0,
        lev: 60.0,
        spell: Spell::Fireball,
        cooldown: 0,
        dig_cd: 0,
        invuln: 0,
        facing: 1,
    }
}

impl Game {
    /// New dungeon run starting at layer 1.
    pub fn new(seed: u64) -> Game {
        let mut g = Game::empty(seed, WORLD_W, WORLD_H);
        g.load_layer(1);
        g
    }

    /// A game with an empty world (sandbox / tests / benchmarks).
    pub fn empty(seed: u64, w: usize, h: usize) -> Game {
        Game {
            seed,
            world: World::new(w, h, seed),
            layer: 0,
            layout: None,
            player: new_player(w as f32 / 2.0, 20.0),
            enemies: Vec::new(),
            projectiles: Vec::new(),
            chests: Vec::new(),
            portal: None,
            tick: 0,
            state: GameState::Playing,
            messages: Vec::new(),
            flow: FlowField::new(w, h),
            rng: Rng::new(seed ^ 0xC0FFEE),
            kills: 0,
            boss_alive: false,
            prev_keys: 0,
        }
    }

    pub fn load_layer(&mut self, layer: u32) {
        let (w, h) = (self.world.w, self.world.h);
        let lseed = self.seed.wrapping_add(layer as u64 * 7919);
        let lay = dungeon::generate(self.seed, layer, w, h);
        let mut world = World::new(w, h, lseed);
        dungeon::rasterize(&lay, &mut world, self.seed);
        self.world = world;
        self.layer = layer;
        let keep = self.player;
        self.player = new_player(lay.player_start.0 as f32, lay.player_start.1 as f32);
        if layer > 1 {
            self.player.max_hp = keep.max_hp;
            self.player.max_mana = keep.max_mana;
            self.player.hp = keep.hp.max(keep.max_hp * 0.5);
            self.player.spell = keep.spell;
        }
        self.enemies.clear();
        for &(k, x, y) in &lay.enemies {
            self.spawn_enemy(k, x as f32, y as f32);
        }
        self.boss_alive = self.enemies.iter().any(|e| e.kind == EnemyKind::Boss);
        self.projectiles.clear();
        self.chests = lay.chests.iter().map(|&(x, y)| Chest { x: x as f32, y: y as f32, opened: false }).collect();
        self.portal = Some((lay.portal.0 as f32, lay.portal.1 as f32));
        self.layout = Some(lay);
        self.flow = FlowField::new(w, h);
        self.state = GameState::Playing;
        let msg = if layer == LAYERS { "LAYER 5: THE CRUCIBLE".to_string() } else { format!("LAYER {}", layer) };
        self.msg(&msg);
    }

    pub fn spawn_enemy(&mut self, kind: EnemyKind, x: f32, y: f32) {
        let s = stats(kind);
        let wd = (self.rng.f32() - 0.5) * 2.0;
        self.enemies.push(Enemy {
            kind,
            body: Body::new(x, y, s.w, s.h),
            hp: s.hp,
            max_hp: s.hp,
            state: AiState::Idle,
            cooldown: 30,
            lost_ticks: 0,
            los: false,
            alive: true,
            hurt_flash: 0,
            wander_dir: wd,
            phase_timer: 0,
        });
    }

    pub fn msg(&mut self, s: &str) {
        self.messages.push((s.to_string(), 180));
        if self.messages.len() > 4 {
            self.messages.remove(0);
        }
    }

    pub fn step(&mut self, inp: &Input) {
        self.tick += 1;
        let pressed = inp.keys & !self.prev_keys;
        self.prev_keys = inp.keys;
        for m in self.messages.iter_mut() {
            m.1 -= 1;
        }
        self.messages.retain(|m| m.1 > 0);

        match self.state {
            GameState::Playing => self.update_player(inp, pressed),
            _ => {
                if pressed & K_RESTART != 0 {
                    let l = self.layer.max(1);
                    if self.layout.is_some() {
                        self.player.hp = self.player.max_hp;
                        self.load_layer(if self.state == GameState::Won { 1 } else { l });
                    } else {
                        self.state = GameState::Playing;
                        self.player.hp = self.player.max_hp;
                    }
                }
            }
        }
        self.update_projectiles();
        self.update_enemies();
        self.world.step();
        self.apply_explosions();
        self.update_interactions();
    }

    fn update_player(&mut self, inp: &Input, pressed: u16) {
        let p = &mut self.player;
        for (k, s) in [(K_SPELL1, 0), (K_SPELL2, 1), (K_SPELL3, 2), (K_SPELL4, 3)] {
            if pressed & k != 0 {
                p.spell = SPELLS[s];
            }
        }
        let speed = 1.5;
        let mut ax = 0.0;
        if inp.has(K_LEFT) {
            ax -= 1.0;
            p.facing = -1;
        }
        if inp.has(K_RIGHT) {
            ax += 1.0;
            p.facing = 1;
        }
        p.body.vx += (ax * speed - p.body.vx) * if p.body.on_ground { 0.4 } else { 0.2 };
        if inp.has(K_UP) && p.lev > 0.0 {
            p.body.vy = (p.body.vy - 0.55).max(-2.4);
            p.lev -= 1.0;
        } else if p.body.on_ground {
            p.lev = (p.lev + 1.5).min(60.0);
        }
        if inp.has(K_DOWN) {
            p.body.vy += 0.3;
        }
        move_body(&self.world, &mut p.body, true);

        p.mana = (p.mana + 0.35).min(p.max_mana);
        p.cooldown -= 1;
        p.dig_cd -= 1;
        p.invuln -= 1;
        let (pcx, pcy) = (p.body.cx(), p.body.cy() - 2.0);
        let (dx, dy) = (inp.mx as f32 - pcx, inp.my as f32 - pcy);
        let l = (dx * dx + dy * dy).sqrt().max(1e-3);
        if inp.has(K_CAST) && p.cooldown <= 0 && p.mana >= p.spell.cost() {
            p.mana -= p.spell.cost();
            p.cooldown = 12;
            let s = p.spell;
            let sp = s.speed();
            self.projectiles.push(Projectile {
                spell: s,
                x: pcx + dx / l * 5.0,
                y: pcy + dy / l * 5.0,
                vx: dx / l * sp,
                vy: dy / l * sp,
                owner: Owner::Player,
                life: 150,
                alive: true,
            });
        }
        if inp.has(K_DIG) && p.dig_cd <= 0 {
            p.dig_cd = 3;
            let reach = 48.0;
            let (tx, ty) = if l > reach { (pcx + dx / l * reach, pcy + dy / l * reach) } else { (inp.mx as f32, inp.my as f32) };
            self.world.dig_circle(tx as i32, ty as i32, 4, 100);
        }
        // environment
        let d = environment_damage(&self.world, &self.player.body);
        self.player.hp -= d;
        if self.player.hp <= 0.0 {
            self.player.hp = 0.0;
            self.state = GameState::Dead;
            self.msg("YOU DIED - PRESS R");
        }
    }

    fn damage_enemy(&mut self, i: usize, dmg: f32, kx: f32, ky: f32) {
        let e = &mut self.enemies[i];
        if !e.alive {
            return;
        }
        e.hp -= dmg;
        e.hurt_flash = 6;
        e.body.vx += kx;
        e.body.vy += ky;
        if e.state == AiState::Idle {
            e.state = AiState::Chase;
        }
    }

    fn damage_player(&mut self, dmg: f32, kx: f32, ky: f32) {
        if self.state != GameState::Playing || self.player.invuln > 0 {
            return;
        }
        self.player.hp -= dmg;
        self.player.invuln = 20;
        self.player.body.vx += kx;
        self.player.body.vy += ky;
        if self.player.hp <= 0.0 {
            self.player.hp = 0.0;
            self.state = GameState::Dead;
            self.msg("YOU DIED - PRESS R");
        }
    }

    fn impact(&mut self, pr: Projectile) {
        let (x, y) = (pr.x as i32, pr.y as i32);
        let radius = match pr.spell {
            Spell::Fireball => {
                self.world.explode(x, y, 5);
                self.world.paint_circle(x, y, 3, FIRE, true);
                12.0
            }
            Spell::WaterBolt => {
                self.world.paint_circle(x, y, 4, WATER, true);
                6.0
            }
            Spell::Acid => {
                self.world.paint_circle(x, y, 3, ACID, true);
                6.0
            }
            Spell::Spark => {
                self.world.charge_circle(x, y, 6, 255);
                self.world.heat_circle(x, y, 1, 150);
                9.0
            }
        };
        let dmg = pr.spell.damage();
        match pr.owner {
            Owner::Player => {
                for i in 0..self.enemies.len() {
                    let e = self.enemies[i];
                    if !e.alive {
                        continue;
                    }
                    let (dx, dy) = (e.body.cx() - pr.x, e.body.cy() - pr.y);
                    let d = (dx * dx + dy * dy).sqrt();
                    let reach = radius + e.body.w.max(e.body.h) as f32 * 0.5;
                    if d < reach {
                        let f = 1.0 - (d / reach) * 0.5;
                        self.damage_enemy(i, dmg * f, dx.signum() * 1.5, -1.0);
                    }
                }
            }
            Owner::Enemy => {
                let b = self.player.body;
                let (dx, dy) = (b.cx() - pr.x, b.cy() - pr.y);
                let d = (dx * dx + dy * dy).sqrt();
                if d < radius + 5.0 {
                    self.damage_player(dmg * 0.6, dx.signum() * 2.0, -1.5);
                }
            }
        }
    }

    fn update_projectiles(&mut self) {
        let mut hits = Vec::new();
        for k in 0..self.projectiles.len() {
            let mut pr = self.projectiles[k];
            pr.vy += pr.spell.gravity();
            let sp = (pr.vx * pr.vx + pr.vy * pr.vy).sqrt();
            let n = sp.ceil().max(1.0) as i32;
            let mut hit = false;
            for _ in 0..n {
                pr.x += pr.vx / n as f32;
                pr.y += pr.vy / n as f32;
                let (ix, iy) = (pr.x as i32, pr.y as i32);
                let ph = props(self.world.get(ix, iy)).phase;
                if matches!(ph, Phase::Solid | Phase::Powder) || (ph == Phase::Liquid && pr.spell != Spell::WaterBolt && pr.spell != Spell::Acid) {
                    hit = true;
                    break;
                }
                match pr.owner {
                    Owner::Player => {
                        if self.enemies.iter().any(|e| e.alive && e.body.contains(pr.x, pr.y, 1.0)) {
                            hit = true;
                        }
                    }
                    Owner::Enemy => {
                        if self.player.body.contains(pr.x, pr.y, 1.0) {
                            hit = true;
                        }
                    }
                }
                if hit {
                    break;
                }
            }
            if pr.spell == Spell::Fireball && self.tick % 2 == 0 {
                let (ix, iy) = ((pr.x - pr.vx) as i32, (pr.y - pr.vy) as i32);
                if self.world.get(ix, iy) == EMPTY {
                    self.world.set(ix, iy, FIRE);
                }
            }
            pr.life = pr.life.saturating_sub(1);
            if hit || pr.life == 0 {
                pr.alive = false;
                hits.push(pr);
            }
            self.projectiles[k] = pr;
        }
        self.projectiles.retain(|p| p.alive);
        for pr in hits {
            self.impact(pr);
        }
    }

    fn apply_explosions(&mut self) {
        let ex = std::mem::take(&mut self.world.explosions);
        for e in ex.iter() {
            let r = e.radius as f32 + 8.0;
            for i in 0..self.enemies.len() {
                let b = self.enemies[i].body;
                let (dx, dy) = (b.cx() - e.x as f32, b.cy() - e.y as f32);
                if (dx * dx + dy * dy).sqrt() < r {
                    self.damage_enemy(i, 10.0, dx.signum() * 2.0, -2.0);
                }
            }
            let b = self.player.body;
            let (dx, dy) = (b.cx() - e.x as f32, b.cy() - e.y as f32);
            if (dx * dx + dy * dy).sqrt() < r {
                self.damage_player(8.0, dx.signum() * 2.5, -2.5);
            }
        }
    }

    fn update_enemies(&mut self) {
        let (px, py) = (self.player.body.cx(), self.player.body.cy());
        let player_alive = self.state == GameState::Playing;
        // recompute the flow field when anything is hunting or fleeing
        let need = self.enemies.iter().any(|e| e.alive && e.state != AiState::Idle);
        if need && (self.tick % 8 == 0 || !self.flow.valid) {
            self.flow.compute(&self.world, px, py, 70);
        }
        let mut spawned = Vec::new();
        let mut shots = Vec::new();
        let mut player_hits = Vec::new();
        for i in 0..self.enemies.len() {
            let mut e = self.enemies[i];
            if !e.alive {
                continue;
            }
            let s = stats(e.kind);
            let (ex, ey) = (e.body.cx(), e.body.cy());
            let (dx, dy) = (px - ex, py - ey);
            let dist = (dx * dx + dy * dy).sqrt();
            if (self.tick + i as u64) % 6 == 0 {
                e.los = dist < s.sight && line_of_sight(&self.world, ex as i32, ey as i32, px as i32, py as i32);
            }
            e.cooldown -= 1;
            e.hurt_flash -= 1;
            e.phase_timer += 1;
            let low = e.hp < e.max_hp * s.flee_frac;
            // --- state transitions ---
            e.state = match e.state {
                AiState::Idle => {
                    if player_alive && e.los {
                        AiState::Chase
                    } else {
                        AiState::Idle
                    }
                }
                AiState::Chase | AiState::Attack => {
                    if low {
                        AiState::Flee
                    } else if !player_alive {
                        AiState::Idle
                    } else {
                        if e.los {
                            e.lost_ticks = 0;
                        } else {
                            e.lost_ticks += 1;
                        }
                        if e.lost_ticks > 300 {
                            AiState::Idle
                        } else if dist <= s.range && (e.los || !s.ranged) {
                            AiState::Attack
                        } else if e.state == AiState::Attack && dist <= s.range * 1.3 && e.los {
                            AiState::Attack
                        } else {
                            AiState::Chase
                        }
                    }
                }
                AiState::Flee => {
                    if e.hp > e.max_hp * 0.6 {
                        AiState::Chase
                    } else {
                        AiState::Flee
                    }
                }
            };
            // --- behaviour ---
            let mut want: (f32, f32);
            match e.state {
                AiState::Idle => {
                    if self.tick % 90 == (i as u64 * 13) % 90 {
                        e.wander_dir = self.rng.f32() * 2.0 - 1.0;
                    }
                    want = (e.wander_dir * 0.4, if s.flying { (self.rng.f32() - 0.5) * 0.4 } else { 0.0 });
                }
                AiState::Chase => {
                    want = match self.flow.dir(&self.world, ex, ey, false) {
                        Some(d) if !e.los || dist > 40.0 => d,
                        _ => (dx / dist.max(1e-3), dy / dist.max(1e-3)),
                    };
                    if s.ranged && e.los && dist < s.range * 0.6 {
                        // ranged units keep their distance
                        want = (-want.0 * 0.5, -want.1 * 0.5);
                    }
                }
                AiState::Attack => {
                    if s.ranged {
                        want = (0.0, 0.0);
                        if e.cooldown <= 0 && e.los {
                            if e.kind == EnemyKind::Boss {
                                e.cooldown = if e.hp < e.max_hp * 0.5 { 45 } else { 70 };
                                let base = dy.atan2(dx);
                                let pattern = (e.phase_timer / 200) % 3;
                                match pattern {
                                    0 => {
                                        for k in -2..=2 {
                                            let a = base + k as f32 * 0.22;
                                            shots.push((Spell::Fireball, ex, ey, a.cos() * 3.2, a.sin() * 3.2));
                                        }
                                    }
                                    1 => {
                                        for k in 0..6 {
                                            let ox = px - 30.0 + k as f32 * 12.0;
                                            shots.push((Spell::Acid, ox, (py - 60.0).max(8.0), 0.0, 0.5));
                                        }
                                    }
                                    _ => shots.push((Spell::Spark, ex, ey, dx / dist * 5.0, dy / dist * 5.0)),
                                }
                            } else {
                                e.cooldown = 90;
                                shots.push((Spell::Fireball, ex, ey - 3.0, dx / dist * 3.0, dy / dist * 3.0));
                            }
                        }
                        if e.kind == EnemyKind::Boss {
                            // hover around the player
                            let a = e.phase_timer as f32 * 0.02;
                            let (tx, ty) = (px + a.cos() * 90.0, py - 50.0 + a.sin() * 20.0);
                            let (wx, wy) = (tx - ex, ty - ey);
                            let l = (wx * wx + wy * wy).sqrt().max(1.0);
                            want = (wx / l, wy / l);
                        }
                    } else {
                        want = (dx / dist.max(1e-3), dy / dist.max(1e-3));
                        let mut reach = e.body;
                        reach.x -= 2.0;
                        reach.y -= 2.0;
                        reach.w += 4;
                        reach.h += 4;
                        if e.cooldown <= 0 && reach.overlaps(&self.player.body) {
                            e.cooldown = 45;
                            player_hits.push((s.melee, dx.signum() * 2.0, -1.5));
                        }
                    }
                }
                AiState::Flee => {
                    want = self.flow.dir(&self.world, ex, ey, true).unwrap_or((-dx / dist.max(1e-3), -dy / dist.max(1e-3)));
                    e.hp = (e.hp + if e.kind == EnemyKind::Boss { 0.5 } else { 0.06 }).min(e.max_hp);
                    if e.kind == EnemyKind::Boss && e.phase_timer % 120 == 0 {
                        let bats = self.enemies.iter().filter(|o| o.alive && o.kind == EnemyKind::Bat).count();
                        if bats < 5 {
                            spawned.push((EnemyKind::Bat, ex, ey));
                        }
                    }
                }
            }
            let sp = s.speed * if e.state == AiState::Flee { 1.2 } else { 1.0 };
            if s.flying {
                e.body.vx += (want.0 * sp - e.body.vx) * 0.2;
                e.body.vy += (want.1 * sp - e.body.vy) * 0.2;
                move_body(&self.world, &mut e.body, false);
            } else {
                e.body.vx += (want.0.signum() * sp * (want.0.abs() > 0.05) as i32 as f32 - e.body.vx) * 0.3;
                if e.body.on_ground && (want.1 < -0.6 || (e.body.blocked_x && want.0.abs() > 0.1)) && e.state != AiState::Idle {
                    e.body.vy = -3.3;
                }
                move_body(&self.world, &mut e.body, true);
            }
            let env = environment_damage(&self.world, &e.body) * s.heat_resist;
            e.hp -= env;
            self.enemies[i] = e;
        }
        for (dmg, kx, ky) in player_hits {
            self.damage_player(dmg, kx, ky);
        }
        for (spell, x, y, vx, vy) in shots {
            self.projectiles.push(Projectile { spell, x, y, vx, vy, owner: Owner::Enemy, life: 160, alive: true });
        }
        for (k, x, y) in spawned {
            self.spawn_enemy(k, x, y);
            if let Some(e) = self.enemies.last_mut() {
                e.state = AiState::Chase;
            }
        }
        // deaths
        for i in 0..self.enemies.len() {
            let e = self.enemies[i];
            if e.alive && e.hp <= 0.0 {
                self.enemies[i].alive = false;
                self.kills += 1;
                let (x, y) = (e.body.cx() as i32, e.body.cy() as i32);
                match e.kind {
                    EnemyKind::Slime => {
                        self.world.paint_circle(x, y, 3, ACID, true);
                    }
                    EnemyKind::Mage => {
                        self.world.paint_circle(x, y, 3, OIL, true);
                    }
                    EnemyKind::Golem => {
                        self.world.paint_circle(x, y, 5, SAND, true);
                    }
                    EnemyKind::Bat => {}
                    EnemyKind::Boss => {
                        self.world.paint_circle(x, y, 9, LAVA, true);
                        self.boss_alive = false;
                        self.msg("THE CRUCIBLE IS DEFEATED! PORTAL OPEN");
                    }
                }
            }
        }
        self.enemies.retain(|e| e.alive);
    }

    fn update_interactions(&mut self) {
        if self.state != GameState::Playing {
            return;
        }
        let b = self.player.body;
        let mut msgs = Vec::new();
        for c in self.chests.iter_mut() {
            if !c.opened && b.contains(c.x + 4.0, c.y + 3.0, 4.0) {
                c.opened = true;
                match self.rng.range(0, 2) {
                    0 => {
                        self.player.max_hp += 25.0;
                        self.player.hp = self.player.max_hp;
                        msgs.push("CHEST: +25 MAX HP");
                    }
                    1 => {
                        self.player.max_mana += 30.0;
                        self.player.mana = self.player.max_mana;
                        msgs.push("CHEST: +30 MAX MANA");
                    }
                    _ => {
                        self.player.hp = self.player.max_hp;
                        msgs.push("CHEST: FULL HEAL");
                    }
                }
            }
        }
        for m in msgs {
            self.msg(m);
        }
        if let Some((qx, qy)) = self.portal {
            if !self.boss_alive && b.contains(qx, qy, 5.0) && self.layout.is_some() {
                if self.layer >= LAYERS {
                    self.state = GameState::Won;
                    self.msg("VICTORY! PRESS R TO PLAY AGAIN");
                } else {
                    let l = self.layer + 1;
                    self.load_layer(l);
                }
            }
        }
    }

    /// Hash of the complete simulation state (world pixels + entities).
    pub fn hash(&self) -> u64 {
        let mut h = Hasher64::new();
        h.u64(self.world.hash());
        h.u64(self.tick);
        h.u64(self.layer as u64);
        let b = &self.player.body;
        for v in [b.x, b.y, b.vx, b.vy, self.player.hp, self.player.mana, self.player.lev] {
            h.f32(v);
        }
        for e in &self.enemies {
            for v in [e.body.x, e.body.y, e.body.vx, e.body.vy, e.hp] {
                h.f32(v);
            }
            h.u64(e.state as u64);
        }
        for p in &self.projectiles {
            h.f32(p.x);
            h.f32(p.y);
        }
        h.finish()
    }
}
