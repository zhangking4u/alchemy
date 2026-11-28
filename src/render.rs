//! CPU renderer (software, rayon-parallel over rows) + 3x5 bitmap font.

use crate::dungeon::EnemyKind;
use crate::game::{AiState, Game, GameState, Owner, Spell, SPELLS};
use crate::material::*;
use crate::rng::cell_hash;
use crate::world::{World, F_BURNING};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
}

impl Camera {
    pub fn follow(world: &World, cx: f32, cy: f32, w: usize, h: usize) -> Camera {
        let x = (cx as i32 - w as i32 / 2).clamp(0, world.w as i32 - w as i32);
        let y = (cy as i32 - h as i32 / 2).clamp(0, world.h as i32 - h as i32);
        Camera { x, y, w, h }
    }
}

#[inline]
fn rgb(r: i32, g: i32, b: i32) -> u32 {
    ((r.clamp(0, 255) as u32) << 16) | ((g.clamp(0, 255) as u32) << 8) | b.clamp(0, 255) as u32
}
#[inline]
fn split(c: u32) -> (i32, i32, i32) {
    (((c >> 16) & 255) as i32, ((c >> 8) & 255) as i32, (c & 255) as i32)
}
#[inline]
fn lerp(a: u32, b: u32, t: i32) -> u32 {
    // t in 0..=256
    let (ar, ag, ab) = split(a);
    let (br, bg, bb) = split(b);
    rgb(ar + ((br - ar) * t >> 8), ag + ((bg - ag) * t >> 8), ab + ((bb - ab) * t >> 8))
}

fn background(x: i32, y: i32) -> u32 {
    let h = cell_hash(0xBACC, 0, (x >> 2) as usize, (y >> 2) as usize, 3);
    let v = (h & 7) as i32;
    rgb(10 + v, 9 + v, 16 + v)
}

/// Incandescence colour ramp for hot matter.
fn heat_color(t: i32) -> u32 {
    if t < 700 {
        lerp(0x401000, 0xd02000, ((t - 350).max(0) * 256 / 350).min(256))
    } else if t < 1100 {
        lerp(0xd02000, 0xff9020, ((t - 700) * 256 / 400).min(256))
    } else {
        lerp(0xff9020, 0xfff0c0, ((t - 1100) * 256 / 600).min(256))
    }
}

pub fn cell_color(w: &World, x: i32, y: i32, tick: u64) -> u32 {
    let i = w.idx(x, y);
    let m = w.mat[i];
    let bg = background(x, y);
    if m == EMPTY {
        let c = w.charge[i];
        return if c > 0 { lerp(bg, 0x80c0ff, c as i32 / 2) } else { bg };
    }
    let p = props(m);
    let s = w.shade[i] as i32 - 128;
    let (r, g, b) = split(p.color);
    let f = 256 + s * p.color_var as i32 / 128;
    let mut col = rgb(r * f >> 8, g * f >> 8, b * f >> 8);
    let t = w.temp[i] as i32;
    match m {
        FIRE => {
            let l = w.life[i] as i32;
            let flick = (cell_hash(9, tick, x as usize, y as usize, 1) & 63) as i32;
            col = if l > 18 {
                lerp(0xfff4a0, 0xffc040, flick * 2)
            } else if l > 8 {
                lerp(0xffb030, 0xff6010, flick * 3)
            } else {
                lerp(0xe04010, 0x802008, flick * 3)
            };
            return lerp(bg, col, 220);
        }
        STEAM => return lerp(bg, col, 120 + s / 4),
        SMOKE => return lerp(bg, col, 150 + s / 4),
        LAVA => {
            let sh = (cell_hash(3, tick / 6, (x >> 1) as usize, (y >> 1) as usize, 2) & 63) as i32;
            col = lerp(0xff4010, 0xffb030, sh * 3);
        }
        _ => {}
    }
    if w.flags[i] & F_BURNING != 0 {
        let flick = (cell_hash(5, tick, x as usize, y as usize, 4) & 127) as i32;
        col = lerp(col, if flick > 64 { 0xffd040 } else { 0xff5010 }, 150 + flick / 2);
    } else if t > 350 && m != LAVA {
        col = lerp(col, heat_color(t), ((t - 350) * 256 / 600).min(230));
    } else if t < -5 {
        col = lerp(col, 0xd0f0ff, ((-t) * 3).min(120));
    }
    let c = w.charge[i];
    if c > 0 {
        let fl = (cell_hash(11, tick, x as usize, y as usize, 6) & 63) as i32;
        col = lerp(col, 0xa0e0ff, (c as i32 * 200 / 255 + fl).min(256));
    }
    col
}

/// Emissive cells ignore the darkness.
fn emissive(w: &World, i: usize) -> bool {
    let m = w.mat[i];
    m == FIRE || m == LAVA || w.flags[i] & F_BURNING != 0 || w.temp[i] > 400 || w.charge[i] > 0
}

/// Render the world into `buf` (cam.w x cam.h). `light` = optional light
/// centre in world coords (the player's lantern).
pub fn render_world(w: &World, cam: &Camera, buf: &mut [u32], tick: u64, light: Option<(f32, f32)>) {
    buf.par_chunks_mut(cam.w).enumerate().for_each(|(sy, row)| {
        let y = cam.y + sy as i32;
        for (sx, px) in row.iter_mut().enumerate() {
            let x = cam.x + sx as i32;
            if !w.in_bounds(x, y) {
                *px = 0;
                continue;
            }
            let mut c = cell_color(w, x, y, tick);
            if let Some((lx, ly)) = light {
                let i = w.idx(x, y);
                if !emissive(w, i) {
                    let d2 = (x as f32 - lx).powi(2) + (y as f32 - ly).powi(2);
                    let l = (256.0 - d2 / 220.0).clamp(150.0, 256.0) as i32;
                    let (r, g, b) = split(c);
                    c = rgb(r * l >> 8, g * l >> 8, b * l >> 8);
                }
            }
            *px = c;
        }
    });
}

// ---------------------------------------------------------------------------
// Drawing primitives
// ---------------------------------------------------------------------------

pub struct Canvas<'a> {
    pub buf: &'a mut [u32],
    pub w: usize,
    pub h: usize,
    pub ox: i32,
    pub oy: i32,
}

impl<'a> Canvas<'a> {
    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: u32) {
        let (sx, sy) = (x - self.ox, y - self.oy);
        if sx >= 0 && sy >= 0 && (sx as usize) < self.w && (sy as usize) < self.h {
            self.buf[sy as usize * self.w + sx as usize] = c;
        }
    }
    pub fn blend(&mut self, x: i32, y: i32, c: u32, a: i32) {
        let (sx, sy) = (x - self.ox, y - self.oy);
        if sx >= 0 && sy >= 0 && (sx as usize) < self.w && (sy as usize) < self.h {
            let i = sy as usize * self.w + sx as usize;
            self.buf[i] = lerp(self.buf[i], c, a);
        }
    }
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, c);
            }
        }
    }
    pub fn rect_blend(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32, a: i32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.blend(xx, yy, c, a);
            }
        }
    }
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32) {
        let mut cx = x;
        for ch in s.chars() {
            let g = glyph(ch);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        self.put(cx + col, y + row as i32, c);
                    }
                }
            }
            cx += 4;
        }
    }
    pub fn text_shadow(&mut self, x: i32, y: i32, s: &str, c: u32) {
        self.text(x + 1, y + 1, s, 0x000000);
        self.text(x, y, s, c);
    }
    pub fn bar(&mut self, x: i32, y: i32, w: i32, v: f32, max: f32, c: u32) {
        self.rect(x - 1, y - 1, w + 2, 5, 0x000000);
        self.rect(x, y, w, 3, 0x302830);
        let f = ((v / max).clamp(0.0, 1.0) * w as f32) as i32;
        self.rect(x, y, f, 3, c);
    }
}

pub fn text_width(s: &str) -> i32 {
    s.chars().count() as i32 * 4
}

/// 3x5 glyphs, each row 3 bits (MSB = left).
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [6, 1, 2, 4, 7],
        '3' => [6, 1, 2, 1, 6],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 6, 1, 6],
        '6' => [3, 4, 7, 5, 7],
        '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 6],
        ':' => [0, 2, 0, 2, 0],
        '.' => [0, 0, 0, 0, 2],
        ',' => [0, 0, 0, 2, 4],
        '-' => [0, 0, 7, 0, 0],
        '+' => [0, 2, 7, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        '!' => [2, 2, 2, 0, 2],
        '?' => [6, 1, 2, 0, 2],
        '%' => [5, 1, 2, 4, 5],
        '(' => [1, 2, 2, 2, 1],
        ')' => [4, 2, 2, 2, 4],
        '=' => [0, 7, 0, 7, 0],
        '>' => [4, 2, 1, 2, 4],
        '<' => [1, 2, 4, 2, 1],
        '[' => [3, 2, 2, 2, 3],
        ']' => [6, 2, 2, 2, 6],
        '#' => [5, 7, 5, 7, 5],
        _ => [0, 0, 0, 0, 0],
    }
}

fn spell_color(s: Spell) -> u32 {
    match s {
        Spell::Fireball => 0xff8020,
        Spell::WaterBolt => 0x40a0ff,
        Spell::Acid => 0x90ff30,
        Spell::Spark => 0xc0f0ff,
    }
}

// ---------------------------------------------------------------------------
// Game rendering
// ---------------------------------------------------------------------------

pub struct HudInfo {
    pub fps: f32,
    pub sim_ms: f32,
    pub mouse: (i32, i32),
    pub recording: bool,
    pub banner: Option<String>,
}

pub fn render_game(g: &Game, cam: &Camera, buf: &mut [u32], hud: Option<&HudInfo>) {
    let lp = (g.player.body.cx(), g.player.body.cy());
    render_world(&g.world, cam, buf, g.tick, Some(lp));
    let t = g.tick as i32;
    let mut cv = Canvas { buf, w: cam.w, h: cam.h, ox: cam.x, oy: cam.y };

    // portal
    if let Some((px, py)) = g.portal {
        let open = !g.boss_alive;
        for k in 0..28 {
            let a = k as f32 / 28.0 * std::f32::consts::TAU + t as f32 * 0.05;
            let r = 7.0 + ((t + k * 3) % 10) as f32 * 0.15;
            let c = if open { if k % 2 == 0 { 0xc060ff } else { 0x60e0ff } } else { 0x504060 };
            cv.put((px + a.cos() * r) as i32, (py + a.sin() * r * 1.3) as i32, c);
        }
        if open {
            cv.rect_blend(px as i32 - 3, py as i32 - 5, 7, 11, 0x8040c0, 90);
        }
    }
    // chests
    for c in &g.chests {
        let (x, y) = (c.x as i32, c.y as i32);
        if c.opened {
            cv.rect(x, y + 2, 8, 4, 0x3a2614);
        } else {
            cv.rect(x, y, 8, 6, 0x7a4a1c);
            cv.rect(x, y + 2, 8, 1, 0xe0b030);
            cv.put(x + 3, y + 3, 0xfff080);
            cv.put(x + 4, y + 3, 0xfff080);
            if (t / 20) % 2 == 0 {
                cv.put(x + 7, y - 1, 0xfff6c0);
            }
        }
    }
    // enemies
    for e in &g.enemies {
        let (x, y, w, h) = (e.body.x as i32, e.body.y as i32, e.body.w, e.body.h);
        let flash = e.hurt_flash > 0;
        let (body, eye) = match e.kind {
            EnemyKind::Slime => (0x40c040, 0x103010),
            EnemyKind::Bat => (0x704070, 0xff4040),
            EnemyKind::Mage => (0xa03040, 0xffe060),
            EnemyKind::Golem => (0x808070, 0x60ffff),
            EnemyKind::Boss => (0x602020, 0xffc000),
        };
        let body = if flash { 0xffffff } else { body };
        match e.kind {
            EnemyKind::Slime => {
                cv.rect(x + 1, y, w - 2, 1, body);
                cv.rect(x, y + 1, w, h - 1, body);
                cv.put(x + 2, y + 2, eye);
                cv.put(x + w - 3, y + 2, eye);
            }
            EnemyKind::Bat => {
                let flap = (t / 4 + x) % 2 == 0;
                cv.rect(x + 2, y + 1, 2, 3, body);
                if flap {
                    cv.rect(x, y, 2, 2, body);
                    cv.rect(x + 4, y, 2, 2, body);
                } else {
                    cv.rect(x, y + 2, 2, 2, body);
                    cv.rect(x + 4, y + 2, 2, 2, body);
                }
                cv.put(x + 2, y + 1, eye);
                cv.put(x + 3, y + 1, eye);
            }
            EnemyKind::Mage => {
                cv.rect(x + 2, y, 2, 2, body);
                cv.rect(x + 1, y + 2, 4, 2, 0xe0c0a0);
                cv.rect(x, y + 4, w, h - 4, body);
                cv.put(x + 2, y + 3, 0x000000);
                cv.put(x + 3, y + 3, 0x000000);
                if e.cooldown < 20 {
                    cv.put(x + w, y + 3, eye);
                }
            }
            EnemyKind::Golem => {
                cv.rect(x + 2, y, w - 4, 4, body);
                cv.rect(x, y + 4, w, h - 8, body);
                cv.rect(x + 1, y + h - 4, 3, 4, body);
                cv.rect(x + w - 4, y + h - 4, 3, 4, body);
                cv.put(x + 4, y + 2, eye);
                cv.put(x + w - 5, y + 2, eye);
            }
            EnemyKind::Boss => {
                let (cx, cy) = (x + w / 2, y + h / 2);
                for yy in 0..h {
                    for xx in 0..w {
                        let (dx, dy) = (xx - w / 2, yy - h / 2);
                        let d2 = dx * dx + dy * dy;
                        if d2 <= (w / 2) * (w / 2) {
                            let ring = d2 > (w / 2 - 2) * (w / 2 - 2);
                            cv.put(x + xx, y + yy, if ring { 0x301010 } else { body });
                        }
                    }
                }
                let pulse = 3 + ((t / 5) % 3);
                cv.rect(cx - pulse, cy - pulse, pulse * 2, pulse * 2, if flash { 0xffffff } else { 0xff7010 });
                cv.rect(cx - 1, cy - 1, 2, 2, eye);
            }
        }
        if e.state == AiState::Flee && (t / 8) % 2 == 0 {
            cv.text(x + w / 2 - 1, y - 7, "!", 0xffff60);
        }
        if e.hp < e.max_hp && e.kind != EnemyKind::Boss {
            let bw = w.max(8);
            cv.rect(x + w / 2 - bw / 2, y - 3, bw, 1, 0x400000);
            cv.rect(x + w / 2 - bw / 2, y - 3, (bw as f32 * e.hp / e.max_hp) as i32, 1, 0xff3030);
        }
    }
    // player
    if g.state != GameState::Dead {
        let b = &g.player.body;
        let (x, y) = (b.x as i32, b.y as i32);
        if g.player.invuln <= 0 || (t / 3) % 2 == 0 {
            let robe = 0x6040c0;
            cv.rect(x + 1, y, 3, 1, 0x402080);
            cv.rect(x, y + 1, 5, 2, 0x402080);
            cv.rect(x + 1, y + 3, 3, 2, 0xf0c8a0);
            cv.put(x + if g.player.facing > 0 { 3 } else { 1 }, y + 3, 0x101010);
            cv.rect(x, y + 5, 5, 5, robe);
            cv.rect(x + 1, y + 9, 1, 1, 0x302060);
            cv.rect(x + 3, y + 9, 1, 1, 0x302060);
            // wand tip glows with the current spell colour
            let wx = x + if g.player.facing > 0 { 5 } else { -1 };
            cv.put(wx, y + 5, 0x9a6a3a);
            cv.put(wx, y + 4, spell_color(g.player.spell));
        }
    }
    // projectiles
    for p in &g.projectiles {
        let c = spell_color(p.spell);
        let (x, y) = (p.x as i32, p.y as i32);
        cv.rect_blend(x - 1, y - 1, 3, 3, c, 140);
        cv.put(x, y, if p.owner == Owner::Enemy { 0xffffff } else { 0xfff8e0 });
        cv.blend((p.x - p.vx) as i32, (p.y - p.vy) as i32, c, 120);
    }

    let Some(h) = hud else { return };
    // HUD in screen space
    cv.ox = 0;
    cv.oy = 0;
    let (mx, my) = (h.mouse.0 - cam.x, h.mouse.1 - cam.y);
    for d in 2..5 {
        cv.put(mx + d, my, 0xffffff);
        cv.put(mx - d, my, 0xffffff);
        cv.put(mx, my + d, 0xffffff);
        cv.put(mx, my - d, 0xffffff);
    }
    let p = &g.player;
    cv.rect_blend(2, 2, 112, 36, 0x000000, 120);
    cv.text_shadow(5, 5, "HP", 0xff8080);
    cv.bar(18, 6, 92, p.hp, p.max_hp, 0xe03030);
    cv.text_shadow(5, 12, "MP", 0x80a0ff);
    cv.bar(18, 13, 92, p.mana, p.max_mana, 0x3060e0);
    cv.text_shadow(5, 19, "LV", 0xffe080);
    cv.bar(18, 20, 92, p.lev, 60.0, 0xe0c040);
    let mut sx = 5;
    for (k, s) in SPELLS.iter().enumerate() {
        let label = format!("{}{}", k + 1, &s.name()[..1]);
        let sel = *s == p.spell;
        if sel {
            cv.rect(sx - 2, 26, text_width(&label) + 3, 9, spell_color(*s));
        }
        cv.text(sx, 28, &label, if sel { 0x000000 } else { spell_color(*s) });
        sx += text_width(&label) + 6;
    }
    let right = format!("LAYER {}/5  FPS {:.0}  SIM {:.1}MS", g.layer.max(1), h.fps, h.sim_ms);
    cv.rect_blend(cam.w as i32 - text_width(&right) - 6, 2, text_width(&right) + 4, 9, 0x000000, 120);
    cv.text_shadow(cam.w as i32 - text_width(&right) - 4, 4, &right, 0xe0e0e0);
    let info = format!(
        "ENEMIES {}  KILLS {}  ACTIVE {}  CHUNKS {}",
        g.enemies.len(),
        g.kills,
        g.world.stats.active_cells,
        g.world.stats.awake_chunks
    );
    cv.text_shadow(cam.w as i32 - text_width(&info) - 4, 12, &info, 0xa0a0b0);
    if h.recording {
        let r = format!("REC {}", g.tick);
        if (g.tick / 30) % 2 == 0 {
            cv.rect(cam.w as i32 - text_width(&r) - 12, 21, 4, 4, 0xff2020);
        }
        cv.text_shadow(cam.w as i32 - text_width(&r) - 4, 20, &r, 0xff8080);
    }
    if let Some(b) = g.enemies.iter().find(|e| e.kind == EnemyKind::Boss) {
        let bw = cam.w as i32 - 80;
        cv.text_shadow(40, cam.h as i32 - 26, "THE CRUCIBLE", 0xffa040);
        cv.bar(40, cam.h as i32 - 19, bw, b.hp, b.max_hp, 0xff5010);
    }
    for (k, (m, ttl)) in g.messages.iter().enumerate() {
        let a = (*ttl * 8).min(256);
        let c = lerp(0x000000, 0xfff0c0, a);
        let x = cam.w as i32 / 2 - text_width(m) / 2;
        cv.text_shadow(x, 44 + k as i32 * 8, m, c);
    }
    if let Some(b) = &h.banner {
        let x = cam.w as i32 / 2 - text_width(b) / 2;
        cv.rect_blend(x - 4, cam.h as i32 / 2 - 6, text_width(b) + 8, 13, 0x000000, 170);
        cv.text_shadow(x, cam.h as i32 / 2 - 2, b, 0xffffff);
    }
    let help = "WASD MOVE/FLY  LMB CAST  RMB DIG  1-4 SPELL  F5 SAVE REPLAY  ESC QUIT";
    cv.text(4, cam.h as i32 - 7, help, 0x707080);
}
