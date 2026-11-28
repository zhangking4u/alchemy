//! Headless demo recorder. Writes:
//!   docs/demo.gif      - physics showcase: fire spreading through oil and a
//!                        wooden house, then water putting it out (steam);
//!                        acid dissolving stone/metal/obsidian; lava pouring
//!                        into water (obsidian + steam that condenses on the
//!                        ceiling); battery -> metal wire -> torch -> gunpowder
//!   docs/gameplay.gif  - the bot playing a dungeon layer (spells, enemies)
//!   docs/layers.gif    - overview of the 5 generated layers (1 frame each)
//!
//! Usage: demo [--out DIR] [--only demo|gameplay|layers]

use alchemy::bot::Bot;
use alchemy::dungeon;
use alchemy::game::*;
use alchemy::material::*;
use alchemy::render::{render_game, render_world, text_width, Camera, Canvas, HudInfo};
use alchemy::rng::Rng;
use alchemy::world::World;
use std::fs::File;

struct GifOut {
    enc: gif::Encoder<File>,
    w: u16,
    h: u16,
    frames: u32,
}

impl GifOut {
    fn new(path: &str, w: usize, h: usize) -> GifOut {
        let f = File::create(path).expect("create gif");
        let mut enc = gif::Encoder::new(f, w as u16, h as u16, &[]).unwrap();
        enc.set_repeat(gif::Repeat::Infinite).unwrap();
        GifOut { enc, w: w as u16, h: h as u16, frames: 0 }
    }
    fn frame(&mut self, buf: &[u32], delay_cs: u16) {
        let mut rgba: Vec<u8> = Vec::with_capacity(buf.len() * 4);
        for &c in buf {
            rgba.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
        }
        let mut fr = gif::Frame::from_rgba_speed(self.w, self.h, &mut rgba, 10);
        fr.delay = delay_cs;
        self.enc.write_frame(&fr).unwrap();
        self.frames += 1;
    }
}

fn label(buf: &mut [u32], w: usize, h: usize, x: i32, y: i32, s: &str, c: u32) {
    let mut cv = Canvas { buf, w, h, ox: 0, oy: 0 };
    cv.rect_blend(x - 2, y - 2, text_width(s) + 3, 9, 0x000000, 160);
    cv.text_shadow(x, y, s, c);
}

/// Scale a buffer by an integer factor (nearest neighbour).
fn upscale(src: &[u32], w: usize, h: usize, k: usize) -> Vec<u32> {
    let mut out = vec![0u32; w * h * k * k];
    for y in 0..h * k {
        for x in 0..w * k {
            out[y * w * k + x] = src[(y / k) * w + x / k];
        }
    }
    out
}

fn showcase_world() -> World {
    let (ww, wh) = (512usize, 288usize);
    let mut w = World::new(ww, wh, 2026);
    let b = |w: &mut World, x0, y0, x1, y1, m| w.fill_rect(x0, y0, x1, y1, m);
    // frame & panel separators
    b(&mut w, 0, 0, 511, 3, BEDROCK);
    b(&mut w, 0, 280, 511, 287, BEDROCK);
    b(&mut w, 0, 0, 3, 287, BEDROCK);
    b(&mut w, 508, 0, 511, 287, BEDROCK);
    for x in [126, 254, 382] {
        b(&mut w, x, 0, x + 3, 287, BEDROCK);
    }
    // ---- panel A: oil pool under a wooden house ------------------------------
    b(&mut w, 4, 262, 125, 279, STONE);
    b(&mut w, 12, 228, 17, 262, STONE);
    b(&mut w, 112, 228, 117, 262, STONE);
    b(&mut w, 18, 244, 111, 261, OIL);
    b(&mut w, 24, 196, 106, 199, WOOD); // floor of the house
    for x in [28, 60, 100] {
        b(&mut w, x, 200, x + 2, 250, WOOD); // stilts into the oil
    }
    b(&mut w, 26, 150, 28, 195, WOOD); // walls
    b(&mut w, 102, 150, 104, 195, WOOD);
    for k in 0..30 {
        b(&mut w, 22 + k, 150 - k, 108 - k, 150 - k + 1, WOOD); // roof
    }
    b(&mut w, 40, 180, 56, 195, WOOD); // crates
    b(&mut w, 74, 186, 90, 195, WOOD);
    // ---- panel B: acid vs stone / metal / obsidian -----------------------------
    b(&mut w, 130, 262, 253, 279, STONE);
    b(&mut w, 140, 212, 176, 261, STONE);
    b(&mut w, 184, 222, 214, 261, METAL);
    b(&mut w, 222, 232, 246, 261, BASALT);
    // ---- panel C: water basin, lava from above, stone ceiling shelf ------------
    b(&mut w, 258, 262, 381, 279, STONE);
    b(&mut w, 262, 214, 266, 262, STONE);
    b(&mut w, 373, 214, 377, 262, STONE);
    b(&mut w, 267, 222, 372, 261, WATER);
    b(&mut w, 258, 36, 381, 41, STONE);
    // ---- panel D: wire from a (not yet placed) battery to torches + gunpowder --
    b(&mut w, 386, 262, 507, 279, STONE);
    b(&mut w, 398, 244, 420, 244, METAL);
    b(&mut w, 420, 170, 420, 244, METAL);
    b(&mut w, 420, 170, 460, 170, METAL); // branch 1 -> torch next to gunpowder
    for (x, y) in [(461, 170), (462, 170), (461, 171), (462, 171)] {
        w.set(x, y, TORCH);
    }
    b(&mut w, 456, 176, 506, 179, STONE); // shelf with gunpowder
    b(&mut w, 463, 166, 500, 175, GUNPOWDER);
    b(&mut w, 420, 110, 420, 169, METAL); // branch 2 -> torch on top
    w.set(421, 110, TORCH);
    w.set(421, 109, TORCH);
    b(&mut w, 400, 252, 470, 261, WATER); // puddle (conducts too)
    b(&mut w, 398, 245, 398, 251, METAL);
    w.wake_all();
    w
}

fn demo_gif(out: &str) {
    let mut w = showcase_world();
    let (ww, wh) = (w.w, w.h);
    let mut gif = GifOut::new(&format!("{out}/demo.gif"), ww, wh);
    let mut buf = vec![0u32; ww * wh];
    let cam = Camera { x: 0, y: 0, w: ww, h: wh };
    let mut rng = Rng::new(3);
    let total = 840;
    for t in 0..total {
        // scripted events
        if t == 15 {
            for x in [30, 64, 96] {
                w.set_temp(x, 243, FIRE, 950);
            }
        }
        if (330..470).contains(&t) {
            for k in 0..10 {
                w.set(30 + k * 8 + (t % 8) as i32, 12, WATER);
            }
        }
        if (20..330).contains(&t) {
            for _ in 0..4 {
                w.set(rng.range(134, 250), 12, ACID);
            }
        }
        if (20..300).contains(&t) {
            for x in 296..302 {
                w.set(x, 44, LAVA);
            }
        }
        if t == 90 {
            w.fill_rect(392, 238, 397, 250, BATTERY);
        }
        w.step();
        if t % 3 == 0 {
            render_world(&w, &cam, &mut buf, w.tick, None);
            let c = 0xffe8c0;
            label(&mut buf, ww, wh, 10, 8, "FIRE: OIL + WOOD", c);
            if t >= 330 {
                label(&mut buf, ww, wh, 10, 18, "WATER -> STEAM", 0x9fd0ff);
            }
            label(&mut buf, ww, wh, 134, 8, "ACID: STONE METAL BASALT", c);
            label(&mut buf, ww, wh, 262, 50, "LAVA + WATER", c);
            label(&mut buf, ww, wh, 262, 8, "STEAM CONDENSES ON CEILING", 0xc0d8ff);
            label(&mut buf, ww, wh, 390, 8, "ELECTRICITY -> TORCH", c);
            if t >= 90 {
                label(&mut buf, ww, wh, 390, 228, "BATTERY ON", 0x60ffd0);
            }
            let tl = format!("TICK {t}");
            label(&mut buf, ww, wh, 512 - text_width(&tl) - 8, 268, &tl, 0xa0a0a0);
            gif.frame(&buf, 5);
        }
    }
    println!(
        "demo.gif: {} frames {}x{}  (stone left {}, obsidian {}, ash {}, steam {})",
        gif.frames,
        ww,
        wh,
        w.count(STONE),
        w.count(OBSIDIAN),
        w.count(ASH),
        w.count(STEAM)
    );
}

fn gameplay_gif(out: &str) {
    let (vw, vh) = (480usize, 320usize);
    let mut g = Game::new(20261128);
    g.load_layer(3);
    let mut bot = Bot::new();
    let mut gif = GifOut::new(&format!("{out}/gameplay.gif"), vw, vh);
    let mut buf = vec![0u32; vw * vh];
    for t in 0..1100u32 {
        let mut inp = bot.input(&g);
        if t % 240 == 0 {
            inp.keys |= [K_SPELL1, K_SPELL3, K_SPELL2, K_SPELL4][(t / 240) as usize % 4];
        }
        g.step(&inp);
        if t >= 380 && t % 4 == 0 {
            let cam = Camera::follow(&g.world, g.player.body.cx(), g.player.body.cy(), vw, vh);
            let hud = HudInfo { fps: 60.0, sim_ms: 0.5, mouse: (inp.mx as i32, inp.my as i32), recording: false, banner: None };
            render_game(&g, &cam, &mut buf, Some(&hud));
            gif.frame(&buf, 6);
        }
    }
    println!("gameplay.gif: {} frames, layer {}, kills {}", gif.frames, g.layer, g.kills);
}

fn layers_gif(out: &str) {
    let seed = 20261128;
    let mut gif = GifOut::new(&format!("{out}/layers.gif"), 512, 512);
    let mut buf = vec![0u32; 512 * 512];
    for layer in 1..=dungeon::LAYERS {
        let lay = dungeon::generate(seed, layer, 512, 512);
        let mut w = World::new(512, 512, seed);
        dungeon::rasterize(&lay, &mut w, seed);
        render_world(&w, &Camera { x: 0, y: 0, w: 512, h: 512 }, &mut buf, 0, None);
        let mut cv = Canvas { buf: &mut buf, w: 512, h: 512, ox: 0, oy: 0 };
        let (px, py) = lay.player_start;
        cv.rect(px, py, 5, 10, 0x8060ff);
        let (qx, qy) = lay.portal;
        cv.rect(qx - 3, qy - 5, 7, 11, 0xc060ff);
        for &(x, y) in &lay.chests {
            cv.rect(x, y, 8, 6, 0xe0b030);
        }
        for &(k, x, y) in &lay.enemies {
            let s = stats(k);
            cv.rect(x, y, s.w, s.h, 0xff3030);
        }
        let t = format!("SEED {seed}  LAYER {layer}/5  ROOMS {}  ENEMIES {}", lay.rooms.len(), lay.enemies.len());
        label(&mut buf, 512, 512, 10, 8, &t, 0xffffff);
        let big = upscale(&buf, 512, 512, 1);
        gif.frame(&big, 150);
    }
    println!("layers.gif: {} frames", gif.frames);
}

/// Markdown table of the material properties (pasted into README.md).
fn print_material_table() {
    let t = |v: i16| if v == i16::MAX || v == i16::MIN { "-".to_string() } else { v.to_string() };
    let m = |id: MatId| if id == NONE { "-".to_string() } else { MATERIALS[id as usize].name.to_string() };
    let f = |v: u8| if v == 0 { "-".to_string() } else { format!("{:.2}", v as f32 / 255.0) };
    println!("| # | material | phase | density | flammability | ignite °C | conductivity | solubility | corrosive | melt °C → | freeze °C → | viscosity | volatility | thermal k | hardness |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (i, p) in MATERIALS.iter().enumerate() {
        let melt = if p.melt_into == NONE { "-".into() } else { format!("{} → {}", t(p.melt_point), m(p.melt_into)) };
        let mut frz = if p.freeze_into == NONE { "-".into() } else { format!("{} → {}", t(p.freeze_point), m(p.freeze_into)) };
        if p.quench_into != NONE {
            frz += &format!(" (quench >{}°/tick → {})", p.quench_rate, m(p.quench_into));
        }
        println!(
            "| {i} | {} | {:?} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            p.name, p.phase, p.density, f(p.flammability), t(p.ignite_temp), f(p.conductivity), f(p.solubility), f(p.corrosiveness),
            melt, frz, f(p.viscosity), f(p.volatility), p.thermal_k, p.hardness
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1).cloned()).unwrap_or_else(|| "docs".into());
    let only = args.iter().position(|a| a == "--only").and_then(|i| args.get(i + 1).cloned());
    if args.iter().any(|a| a == "--materials") {
        print_material_table();
        return;
    }
    std::fs::create_dir_all(&out).unwrap();
    let want = |n: &str| only.as_deref().map_or(true, |o| o == n);
    if want("demo") {
        demo_gif(&out);
    }
    if want("gameplay") {
        gameplay_gif(&out);
    }
    if want("layers") {
        layers_gif(&out);
    }
}
