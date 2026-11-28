//! Alchemy - windowed game.
//!
//!   alchemy [--seed N]                 play (records the input stream)
//!   alchemy --replay FILE [--seek T]   watch a recording (seekable)
//!   alchemy --autotest SECONDS         test_playable: window + bot-driven
//!                                      WASD/mouse input, checks FPS > 55
//!   alchemy --verify-replay FILE       headless: print final hash

use alchemy::bot::Bot;
use alchemy::game::*;
use alchemy::render::{render_game, Camera, HudInfo};
use alchemy::replay::{Recording, ReplayPlayer};
use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Scale, Window, WindowOptions};
use std::time::{Duration, Instant};

const VW: usize = 480;
const VH: usize = 320;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn open_window(title: &str) -> Window {
    let mut w = Window::new(title, VW, VH, WindowOptions { scale: Scale::X2, ..WindowOptions::default() })
        .unwrap_or_else(|e| {
            eprintln!("cannot open window: {e}");
            std::process::exit(2)
        });
    w.set_target_fps(0); // we pace frames ourselves
    w.set_cursor_visibility(false);
    w
}

fn human_input(win: &Window, cam: &Camera) -> Input {
    let mut keys = 0u16;
    let map = [
        (Key::A, K_LEFT),
        (Key::Left, K_LEFT),
        (Key::D, K_RIGHT),
        (Key::Right, K_RIGHT),
        (Key::W, K_UP),
        (Key::Space, K_UP),
        (Key::Up, K_UP),
        (Key::S, K_DOWN),
        (Key::Down, K_DOWN),
        (Key::Key1, K_SPELL1),
        (Key::Key2, K_SPELL2),
        (Key::Key3, K_SPELL3),
        (Key::Key4, K_SPELL4),
        (Key::R, K_RESTART),
    ];
    for (k, b) in map {
        if win.is_key_down(k) {
            keys |= b;
        }
    }
    if win.get_mouse_down(MouseButton::Left) {
        keys |= K_CAST;
    }
    if win.get_mouse_down(MouseButton::Right) || win.is_key_down(Key::E) {
        keys |= K_DIG;
    }
    let (mx, my) = win.get_mouse_pos(MouseMode::Clamp).unwrap_or((0.0, 0.0));
    Input { keys, mx: (mx as i32 + cam.x) as i16, my: (my as i32 + cam.y) as i16 }
}

/// Autotest driver: a scripted opening that presses every control (WASD,
/// all four spells aimed with a sweeping mouse, digging), then the bot.
fn autotest_input(g: &Game, bot: &mut Bot) -> Input {
    let t = g.tick;
    let (px, py) = (g.player.body.cx(), g.player.body.cy());
    let sweep = |a: f32| ((px + a.cos() * 60.0) as i16, (py + a.sin() * 40.0) as i16);
    let (mx, my) = sweep(t as f32 * 0.05);
    let seg = t / 25;
    let keys = match seg {
        0 => K_RIGHT,
        1 => K_LEFT,
        2 => K_UP,
        3 => K_DOWN,
        4 => K_SPELL1 * (t % 25 == 0) as u16 | K_CAST,
        5 => K_SPELL2 * (t % 25 == 0) as u16 | K_CAST,
        6 => K_SPELL3 * (t % 25 == 0) as u16 | K_CAST,
        7 => K_SPELL4 * (t % 25 == 0) as u16 | K_CAST,
        8 => K_SPELL1 * (t % 25 == 0) as u16 | K_DIG,
        _ => return bot.input(g),
    };
    let (mx, my) = if seg == 8 { ((px + 10.0) as i16, (py + 8.0) as i16) } else { (mx, my) };
    Input { keys, mx, my }
}

struct Pacer {
    next: Instant,
}
impl Pacer {
    fn new() -> Self {
        Pacer { next: Instant::now() }
    }
    /// Sleep until the next 60 Hz frame boundary.
    fn wait(&mut self) {
        let frame = Duration::from_micros(16_667);
        self.next += frame;
        let now = Instant::now();
        if self.next > now {
            let d = self.next - now;
            if d > Duration::from_micros(1500) {
                std::thread::sleep(d - Duration::from_micros(1000));
            }
            while Instant::now() < self.next {
                std::hint::spin_loop();
            }
        } else if now - self.next > frame * 4 {
            self.next = now; // fell far behind, resync
        }
    }
}

fn play(seed: u64, autotest: Option<f64>) {
    let mut win = open_window(&format!("Alchemy  (seed {seed})"));
    let mut game = Game::new(seed);
    let mut rec = Recording::new(seed);
    let mut bot = Bot::new();
    let mut buf = vec![0u32; VW * VH];
    let mut pacer = Pacer::new();
    let started = Instant::now();
    let mut last = Instant::now();
    let mut fps = 60.0f32;
    let mut sim_ms = 0.0f32;
    let mut frame_times: Vec<f64> = Vec::new();
    let mut sim_times: Vec<f64> = Vec::new();
    let mut frames = 0u64;
    let mut banner: Option<(String, u32)> = None;
    let mut used_keys = 0u16;
    let debug_input = std::env::var_os("ALCHEMY_DEBUG_INPUT").is_some();
    let mut last_dbg = String::new();
    while win.is_open() && !win.is_key_down(Key::Escape) {
        let cam = Camera::follow(&game.world, game.player.body.cx(), game.player.body.cy(), VW, VH);
        let inp = if autotest.is_some() { autotest_input(&game, &mut bot) } else { human_input(&win, &cam) };
        if debug_input {
            let s = format!(
                "active={} keys={:?} lmb={} rmb={} mouse={:?} input_bits=0x{:04x}",
                win.is_active(),
                win.get_keys(),
                win.get_mouse_down(MouseButton::Left),
                win.get_mouse_down(MouseButton::Right),
                win.get_mouse_pos(MouseMode::Discard).map(|(x, y)| (x as i32, y as i32)),
                inp.keys
            );
            // mouse position changes constantly; only log when something else changes
            let key = s.split(" mouse=").next().unwrap_or("").to_string();
            if key != last_dbg {
                eprintln!("[input t={}] {s}", game.tick);
                last_dbg = key;
            }
        }
        used_keys |= inp.keys;
        rec.push(inp);
        let t0 = Instant::now();
        game.step(&inp);
        let st = t0.elapsed().as_secs_f64() * 1000.0;
        sim_times.push(st);
        sim_ms = sim_ms * 0.9 + st as f32 * 0.1;
        if win.is_key_pressed(Key::F5, KeyRepeat::No) {
            let path = format!("replays/seed{}-t{}.alr", seed, game.tick);
            match rec.save(&path) {
                Ok(()) => banner = Some((format!("SAVED {}", path.to_uppercase()), 120)),
                Err(e) => banner = Some((format!("SAVE FAILED {e}"), 120)),
            }
        }
        let cam = Camera::follow(&game.world, game.player.body.cx(), game.player.body.cy(), VW, VH);
        let hud = HudInfo {
            fps,
            sim_ms,
            mouse: (inp.mx as i32, inp.my as i32),
            recording: true,
            banner: banner.as_ref().map(|b| b.0.clone()).or_else(|| autotest.map(|_| "AUTOTEST: BOT PLAYING".into())),
        };
        if let Some(b) = banner.as_mut() {
            b.1 -= 1;
            if b.1 == 0 {
                banner = None;
            }
        }
        render_game(&game, &cam, &mut buf, Some(&hud));
        win.update_with_buffer(&buf, VW, VH).expect("present");
        pacer.wait();
        let now = Instant::now();
        let dt = (now - last).as_secs_f64();
        last = now;
        frame_times.push(dt * 1000.0);
        fps = fps * 0.95 + (1.0 / dt.max(1e-6)) as f32 * 0.05;
        frames += 1;
        if let Some(secs) = autotest {
            if started.elapsed().as_secs_f64() >= secs {
                break;
            }
        }
    }
    let _ = rec.save("replays/last.alr");
    if autotest.is_some() {
        let total = started.elapsed().as_secs_f64();
        let avg_fps = frames as f64 / total;
        // ignore the first second (window mapping / warm-up)
        let skip = 60.min(frame_times.len());
        let mut ft: Vec<f64> = frame_times[skip..].to_vec();
        ft.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let steady_fps = if ft.is_empty() { 0.0 } else { 1000.0 * ft.len() as f64 / ft.iter().sum::<f64>() };
        let p99 = ft.get(ft.len() * 99 / 100).copied().unwrap_or(0.0);
        let mut st = sim_times.clone();
        st.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let sp99 = st.get(st.len() * 99 / 100).copied().unwrap_or(0.0);
        let need = K_LEFT | K_RIGHT | K_UP | K_DOWN | K_CAST | K_DIG | K_SPELL1 | K_SPELL2 | K_SPELL3 | K_SPELL4;
        println!("test_playable: frames={frames} seconds={total:.2} avg_fps={avg_fps:.1} steady_fps={steady_fps:.1} frame_p99={p99:.2}ms sim_p99={sp99:.2}ms layer={} kills={} keys_used=0x{used_keys:04x}", game.layer, game.kills);
        println!("test_playable: ticks={} final_hash={:016x} replay=replays/last.alr", game.tick, game.hash());
        let ok = steady_fps > 55.0 && used_keys & need == need;
        println!("test_playable: {}", if ok { "PASS" } else { "FAIL" });
        std::process::exit(if ok { 0 } else { 1 });
    }
}

fn replay(path: &str, seek: Option<u64>) {
    let rec = Recording::load(path).unwrap_or_else(|e| {
        eprintln!("cannot load {path}: {e}");
        std::process::exit(2)
    });
    let mut rp = ReplayPlayer::new(rec);
    if let Some(t) = seek {
        rp.seek(t);
    }
    let mut win = open_window(&format!("Alchemy replay  {path}"));
    let mut buf = vec![0u32; VW * VH];
    let mut pacer = Pacer::new();
    let mut paused = false;
    while win.is_open() && !win.is_key_down(Key::Escape) {
        if win.is_key_pressed(Key::Space, KeyRepeat::No) {
            paused = !paused;
        }
        let t = rp.tick();
        let jump = |k: Key, d: i64| if win.is_key_pressed(k, KeyRepeat::Yes) { Some(d) } else { None };
        if let Some(d) = jump(Key::Right, 60).or(jump(Key::Left, -60)).or(jump(Key::Up, 600)).or(jump(Key::Down, -600)) {
            rp.seek((t as i64 + d).max(0) as u64);
        }
        if win.is_key_pressed(Key::Home, KeyRepeat::No) {
            rp.seek(0);
        }
        if !paused {
            rp.step();
        }
        let g = &rp.game;
        let cam = Camera::follow(&g.world, g.player.body.cx(), g.player.body.cy(), VW, VH);
        let last = rp.rec.inputs.get(g.tick.saturating_sub(1) as usize).copied().unwrap_or_default();
        let hud = HudInfo {
            fps: 60.0,
            sim_ms: 0.0,
            mouse: (last.mx as i32, last.my as i32),
            recording: false,
            banner: Some(format!(
                "REPLAY {}/{} {}  SPACE PAUSE  LEFT/RIGHT 1S  UP/DOWN 10S  HOME",
                g.tick,
                rp.len(),
                if paused { "PAUSED" } else { "" }
            )),
        };
        render_game(g, &cam, &mut buf, Some(&hud));
        win.update_with_buffer(&buf, VW, VH).expect("present");
        pacer.wait();
    }
}

fn main() {
    // minifb routes X11 key events through XFilterEvent; with an input
    // method such as ibus/fcitx attached (XMODIFIERS=@im=...) the IM can
    // swallow every keypress. A game needs raw keys, so opt out of XIM.
    // Done first, while the process is still single-threaded.
    std::env::set_var("XMODIFIERS", "@im=none");
    let args: Vec<String> = std::env::args().collect();
    let seed = arg(&args, "--seed").and_then(|s| s.parse().ok()).unwrap_or(20261128u64);
    if let Some(p) = arg(&args, "--verify-replay") {
        let rec = Recording::load(&p).expect("load replay");
        let n = rec.inputs.len() as u64;
        let mut rp = ReplayPlayer::new(rec);
        rp.seek(n);
        println!("ticks={} hash={:016x}", rp.tick(), rp.game.hash());
        return;
    }
    if let Some(p) = arg(&args, "--replay") {
        let seek = arg(&args, "--seek").and_then(|s| s.parse().ok());
        replay(&p, seek);
        return;
    }
    let autotest = arg(&args, "--autotest").and_then(|s| s.parse::<f64>().ok());
    play(seed, autotest);
}
