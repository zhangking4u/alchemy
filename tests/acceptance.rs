//! Acceptance tests. Run all of them with `./run_tests.sh` (release mode).
//!
//!   test_perf            512x512 full grid + >=5000 active pixels + 20 enemies, 1000 frames, p99 < 8 ms
//!   test_determinism     same seed + input stream => identical per-frame hashes (also across
//!                        thread counts, SIMD vs scalar, and replay seek)
//!   test_reactions_*     oil+fire, lava+water, acid+rock and the other required emergent behaviours
//!   test_dungeon         5 layers, identical per seed, connected (tile BFS + pixel BFS)

use alchemy::bot::Bot;
use alchemy::dungeon::{self, EnemyKind, LAYERS};
use alchemy::game::*;
use alchemy::heat::FORCE_SCALAR;
use alchemy::material::*;
use alchemy::replay::{Recording, ReplayPlayer};
use alchemy::rng::Rng;
use alchemy::scenes;
use alchemy::world::World;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

// ---------------------------------------------------------------------------
// test_perf
// ---------------------------------------------------------------------------

/// Every cell of the 512x512 grid is populated: a cave system of mixed
/// terrain (stone, dirt, sand, metal, wood, obsidian, water pools) with air
/// pockets spread over all 256 chunks. Active particles are kept >= 5000 by
/// spawning fresh sand / water / oil / fire / steam / smoke into the caves.
fn perf_scene(seed: u64) -> Game {
    perf_scene_sized(seed, 512)
}

fn perf_scene_sized(seed: u64, size: i32) -> Game {
    let mut g = Game::empty(seed, size as usize, size as usize);
    let w = &mut g.world;
    let mut rng = Rng::new(seed);
    for y in 0..size {
        for x in 0..size {
            let n = ((x as f32 * 0.045).sin() * (y as f32 * 0.05).cos() + (x as f32 * 0.013 + y as f32 * 0.021).sin() * 0.6) * 0.5 + 0.5;
            let m = if x < 2 || y < 2 || x > size - 3 || y > size - 3 {
                BEDROCK
            } else if n > 0.52 {
                match (x / 37 + y / 29) % 6 {
                    0 => STONE,
                    1 => DIRT,
                    2 => SAND,
                    3 => METAL,
                    4 => WOOD,
                    _ => BASALT,
                }
            } else if n > 0.47 && rng.chance(0.5) {
                WATER
            } else {
                EMPTY
            };
            w.fill_raw(x, y, m);
        }
    }
    w.wake_all();
    // 20 enemies + player in caves
    let mut placed = 0;
    while placed < 20 {
        let (x, y) = (rng.range(20, size - 22), rng.range(20, size - 22));
        if (0..12).all(|dy| (0..10).all(|dx| g.world.get(x + dx, y + dy) == EMPTY)) {
            let k = [EnemyKind::Bat, EnemyKind::Slime, EnemyKind::Mage, EnemyKind::Golem][placed % 4];
            g.spawn_enemy(k, x as f32, y as f32);
            placed += 1;
        }
    }
    loop {
        let (x, y) = (rng.range(20, size - 22), rng.range(20, size - 22));
        if (0..12).all(|dy| (0..6).all(|dx| g.world.get(x + dx, y + dy) == EMPTY)) {
            g.player.body.x = x as f32;
            g.player.body.y = y as f32;
            break;
        }
    }
    // let the initial scene settle a little
    for _ in 0..120 {
        g.step(&Input::default());
    }
    g
}

fn top_up(g: &mut Game, rng: &mut Rng, target: u32) -> u32 {
    let active = g.world.stats.active_cells;
    if active >= target {
        return 0;
    }
    let need = (target - active) as usize;
    let mats = [SAND, WATER, STEAM, SMOKE, FIRE, OIL, ACID, SAND];
    let mut n = 0;
    let mut tries = 0;
    while n < need && tries < need * 20 {
        tries += 1;
        let s = g.world.w as i32;
        let (x, y) = (rng.range(4, s - 5), rng.range(4, s - 5));
        if g.world.get(x, y) == EMPTY {
            g.world.set(x, y, mats[n % mats.len()]);
            n += 1;
        }
    }
    n as u32
}

#[test]
fn test_perf() {
    let mut g = perf_scene(7);
    let mut rng = Rng::new(99);
    let mut times = Vec::new();
    let (mut sum_active, mut min_active, mut sum_chunks, mut sum_scan) = (0u64, u32::MAX, 0u64, 0u64);
    let frames = 1000;
    // warm-up so the active set reaches the target
    for _ in 0..30 {
        top_up(&mut g, &mut rng, 6000);
        g.step(&Input::default());
    }
    for f in 0..frames {
        top_up(&mut g, &mut rng, 6000);
        let inp = Input { keys: if f % 40 < 20 { K_LEFT } else { K_RIGHT }, mx: 256, my: 256 };
        let t0 = Instant::now();
        g.step(&inp);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        let s = g.world.stats;
        sum_active += s.active_cells as u64;
        min_active = min_active.min(s.active_cells);
        sum_chunks += s.awake_chunks as u64;
        sum_scan += s.scanned_cells;
        // keep 20 enemies alive for the whole run
        while g.enemies.len() < 20 {
            g.spawn_enemy(EnemyKind::Bat, 256.0, 256.0);
        }
    }
    let filled = g.world.mat.iter().filter(|&&m| m != EMPTY).count();
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    let p50 = pct(&mut times.clone(), 0.5);
    let p99 = pct(&mut times.clone(), 0.99);
    let max = pct(&mut times, 1.0);
    println!(
        "test_perf: grid=512x512 non-air={:.1}% enemies=20 frames={frames} active_pixels avg={} min={} awake_chunks avg={:.0}/256 scanned avg={} cells/frame kernel={} threads={}",
        filled as f64 * 100.0 / (512.0 * 512.0),
        sum_active / frames as u64,
        min_active,
        sum_chunks as f64 / frames as f64,
        sum_scan / frames as u64,
        g.world.kernel_name,
        rayon::current_num_threads()
    );
    println!("test_perf: frame ms avg={avg:.3} p50={p50:.3} p99={p99:.3} max={max:.3}  (budget p99 < 8 ms)");
    // informational: the same workload on a single thread
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let mut st = Vec::new();
    pool.install(|| {
        for _ in 0..200 {
            top_up(&mut g, &mut rng, 6000);
            let t0 = Instant::now();
            g.step(&Input::default());
            st.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
    });
    println!("test_perf: (info) same scene on 1 thread: p50={:.3} p99={:.3} ms", pct(&mut st.clone(), 0.5), pct(&mut st, 0.99));
    assert!(sum_active / frames as u64 >= 5000, "active pixel average below 5000");
    if cfg!(debug_assertions) {
        println!("test_perf: debug build - timing not asserted, run with --release");
    } else {
        assert!(p99 < 8.0, "p99 {p99:.3} ms >= 8 ms");
    }
}

/// Worst case: every chunk forced awake every frame (full 262144-cell update).
#[test]
fn test_perf_worst_case_all_chunks_awake() {
    let mut g = perf_scene(11);
    let mut rng = Rng::new(5);
    let mut times = Vec::new();
    for _ in 0..300 {
        top_up(&mut g, &mut rng, 6000);
        g.world.wake_all();
        let t0 = Instant::now();
        g.step(&Input::default());
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let p99 = pct(&mut times.clone(), 0.99);
    let p50 = pct(&mut times, 0.5);
    println!("test_perf_worst_case: all 256 chunks awake, 300 frames: p50={p50:.3} ms p99={p99:.3} ms");
    if !cfg!(debug_assertions) {
        assert!(p99 < 8.0, "worst-case p99 {p99:.3} ms");
    }
}

/// Optional large map: 1024x1024 with 20000 active pixels + 20 enemies.
#[test]
fn test_perf_1024() {
    let mut g = perf_scene_sized(13, 1024);
    let mut rng = Rng::new(17);
    for _ in 0..30 {
        top_up(&mut g, &mut rng, 20000);
        g.step(&Input::default());
    }
    let mut times = Vec::new();
    let mut act = 0u64;
    for _ in 0..500 {
        top_up(&mut g, &mut rng, 20000);
        let t0 = Instant::now();
        g.step(&Input::default());
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        act += g.world.stats.active_cells as u64;
    }
    let p99 = pct(&mut times.clone(), 0.99);
    let p50 = pct(&mut times, 0.5);
    println!("test_perf_1024: 1024x1024, avg active {} px, 500 frames: p50={p50:.3} ms p99={p99:.3} ms", act / 500);
    if !cfg!(debug_assertions) {
        assert!(p99 < 8.0, "1024 p99 {p99:.3} ms");
    }
}

// ---------------------------------------------------------------------------
// test_determinism
// ---------------------------------------------------------------------------

/// Plays `ticks` with the bot, returning the input stream and per-frame hashes.
fn record_run(seed: u64, ticks: usize) -> (Recording, Vec<u64>) {
    let mut g = Game::new(seed);
    let mut bot = Bot::new();
    let mut rec = Recording::new(seed);
    let mut hashes = Vec::new();
    for t in 0..ticks {
        let mut inp = bot.input(&g);
        // add scripted spell variety + digging so every system is exercised
        if t % 50 < 25 {
            inp.keys |= K_CAST;
        }
        if t % 200 == 100 {
            inp.keys |= [K_SPELL1, K_SPELL2, K_SPELL3, K_SPELL4][(t / 200) % 4];
        }
        if t % 300 > 280 {
            inp.keys |= K_DIG;
        }
        rec.push(inp);
        g.step(&inp);
        hashes.push(g.hash());
    }
    (rec, hashes)
}

fn replay_hashes(rec: &Recording) -> Vec<u64> {
    let mut g = Game::new(rec.seed);
    rec.inputs
        .iter()
        .map(|i| {
            g.step(i);
            g.hash()
        })
        .collect()
}

fn first_mismatch(a: &[u64], b: &[u64]) -> Option<usize> {
    a.iter().zip(b.iter()).position(|(x, y)| x != y)
}

#[test]
fn test_determinism() {
    let seed = 424242;
    let ticks = 900;
    let (rec, h1) = record_run(seed, ticks);
    // 1) same seed + same input stream, same process
    let h2 = replay_hashes(&rec);
    assert_eq!(first_mismatch(&h1, &h2), None, "run 2 diverged");
    // 2) through the binary replay format
    let rec2 = Recording::from_bytes(&rec.to_bytes()).unwrap();
    assert_eq!(rec, rec2);
    let h3 = replay_hashes(&rec2);
    assert_eq!(first_mismatch(&h1, &h3), None, "replay file diverged");
    // 3) single-threaded pool: thread count must not matter
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let h4 = pool.install(|| replay_hashes(&rec));
    assert_eq!(first_mismatch(&h1, &h4), None, "1-thread run diverged");
    let pool3 = rayon::ThreadPoolBuilder::new().num_threads(3).build().unwrap();
    let h5 = pool3.install(|| replay_hashes(&rec));
    assert_eq!(first_mismatch(&h1, &h5), None, "3-thread run diverged");
    // 4) scalar heat kernel must equal the AVX2 kernel bit for bit
    FORCE_SCALAR.store(true, Ordering::Relaxed);
    let h6 = replay_hashes(&rec);
    FORCE_SCALAR.store(false, Ordering::Relaxed);
    assert_eq!(first_mismatch(&h1, &h6), None, "scalar kernel diverged");
    // 5) seek to arbitrary ticks (forward and backward)
    let mut rp = ReplayPlayer::new(rec.clone());
    rp.keyframe_interval = 120;
    for &t in &[777u64, 123, 899, 1, 450, 451, 300, 900] {
        rp.seek(t);
        assert_eq!(rp.tick(), t);
        assert_eq!(rp.game.hash(), h1[t as usize - 1], "seek to {t} mismatched");
    }
    // a different seed must give a different run
    let (_, other) = record_run(seed + 1, 60);
    assert_ne!(other[59], h1[59]);
    println!(
        "test_determinism: {ticks} frames x 6 runs (repeat, file roundtrip, 1 thread, 3 threads, scalar kernel) identical; seek ok; final hash {:016x}",
        h1[ticks - 1]
    );
}

/// Pure physics determinism under heavy chaos (all materials + reactions).
#[test]
fn test_determinism_chaos_sandbox() {
    let run = || {
        let mut w = World::new(256, 256, 31337);
        scenes::stone_box(&mut w, 4, 4, 251, 251);
        let mut r = Rng::new(1);
        let mut hs = Vec::new();
        for t in 0..600u32 {
            if t % 3 == 0 {
                let m = r.range(2, COUNT as i32 - 1) as u8;
                let (x, y) = (r.range(10, 245), r.range(10, 120));
                w.paint_circle(x, y, r.range(1, 4), m, true);
            }
            if t % 97 == 0 {
                w.explode(r.range(20, 230), r.range(20, 230), 6);
            }
            if t % 50 == 0 {
                w.charge_circle(r.range(20, 230), r.range(20, 230), 8, 255);
            }
            w.step();
            hs.push(w.hash());
        }
        hs
    };
    let a = run();
    let b = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap().install(run);
    assert_eq!(first_mismatch(&a, &b), None);
    println!("test_determinism_chaos_sandbox: 600 frames identical, final {:016x}", a[599]);
}

// ---------------------------------------------------------------------------
// test_reactions
// ---------------------------------------------------------------------------

#[test]
fn test_reactions_oil_fire() {
    let mut w = World::new(256, 256, 1);
    scenes::oil_fire(&mut w);
    assert_eq!(w.count(OIL), 100);
    assert_eq!(w.count(FIRE), 1);
    let n = 120;
    let mut peak = (0, 0);
    for f in 1..=n {
        w.step();
        let c = w.count_fire();
        if c > peak.0 {
            peak = (c, f);
        }
    }
    let burned = 100 - w.count(OIL) + w.count_burning();
    println!("test_reactions_oil_fire: peak fire coverage {} px at frame {} (N={n}); oil consumed/burning {burned}/100", peak.0, peak.1);
    assert!(peak.0 > 80, "fire coverage {} <= 80", peak.0);
}

#[test]
fn test_reactions_lava_water() {
    let mut w = World::new(256, 256, 2);
    scenes::lava_water(&mut w);
    let n = 300;
    let mut steam_peak = 0;
    let mut first = None;
    for f in 1..=n {
        w.step();
        steam_peak = steam_peak.max(w.count(STEAM));
        if first.is_none() && w.count(OBSIDIAN) > 0 {
            first = Some(f);
        }
    }
    let obs = w.count(OBSIDIAN);
    println!("test_reactions_lava_water: obsidian {obs} px (first at frame {:?}), steam peak {steam_peak}, lava left {}", first, w.count(LAVA));
    assert!(obs > 0, "no obsidian after {n} frames");
    assert!(steam_peak > 0, "no steam produced");
}

#[test]
fn test_reactions_acid_rock() {
    let mut w = World::new(256, 256, 3);
    let initial = scenes::acid_rock(&mut w);
    assert_eq!(w.count(STONE), initial);
    let acid0 = w.count(ACID);
    let n = 600;
    let mut at = None;
    for f in 1..=n {
        w.step();
        if at.is_none() && w.count(STONE) * 2 <= initial {
            at = Some(f);
        }
    }
    let left = w.count(STONE);
    println!(
        "test_reactions_acid_rock: stone {initial} -> {left} ({:.0}% dissolved, 50% reached at frame {:?}); acid {acid0} -> {}",
        (initial - left) as f64 * 100.0 / initial as f64,
        at,
        w.count(ACID)
    );
    assert!(left * 2 <= initial, "only {left}/{initial} dissolved");
}

#[test]
fn test_reactions_sand_piles_and_liquid_fills() {
    // sand poured from one point forms a pile (angle of repose), nothing floats
    let mut w = World::new(256, 256, 4);
    scenes::stone_box(&mut w, 20, 20, 235, 200);
    for t in 0..900 {
        if t < 500 {
            w.set(128, 22, SAND);
        }
        w.step();
    }
    let mut minx = i32::MAX;
    let mut maxx = 0;
    let mut top = 200;
    let mut floating = 0;
    for y in 20..=200 {
        for x in 20..=235 {
            if w.get(x, y) == SAND {
                minx = minx.min(x);
                maxx = maxx.max(x);
                top = top.min(y);
                if props(w.get(x, y + 1)).phase == Phase::Empty {
                    floating += 1;
                }
            }
        }
    }
    let (width, height) = (maxx - minx + 1, 200 - top + 1);
    println!("test_reactions_sand: 500 grains -> pile width {width} height {height}, floating {floating}");
    assert!(width > height * 2 && height >= 5, "not a pile");
    assert_eq!(floating, 0);

    // water poured into a basin spreads and fills it flat
    let mut w = World::new(256, 256, 5);
    scenes::stone_box(&mut w, 40, 100, 200, 200);
    for t in 0..900 {
        if t < 400 {
            for k in 0..4 {
                w.set(60 + k, 102, WATER);
            }
        }
        w.step();
    }
    let heights: Vec<i32> = (40..=200).map(|x| (100..=200).filter(|&y| w.get(x, y) == WATER).count() as i32).collect();
    let (hmin, hmax) = (*heights.iter().min().unwrap(), *heights.iter().max().unwrap());
    println!("test_reactions_water_fill: water {} px, column heights {hmin}..{hmax}", w.count(WATER));
    assert!(hmin >= 1 && hmax - hmin <= 2, "water did not level out: {hmin}..{hmax}");
}

#[test]
fn test_reactions_fire_water_steam_condense() {
    // burning wood is extinguished by water, which boils into steam
    let mut w = World::new(256, 256, 6);
    scenes::stone_box(&mut w, 100, 20, 156, 200);
    w.fill_rect(100, 170, 156, 200, WOOD);
    w.fill_rect(100, 168, 156, 169, OIL);
    w.set(128, 167, FIRE);
    for _ in 0..90 {
        w.step();
    }
    let burning_before = w.count_burning();
    let mut steam_peak = 0;
    for t in 0..500 {
        if t < 160 {
            for k in 0..40 {
                w.set(108 + k, 30, WATER);
            }
        }
        w.step();
        steam_peak = steam_peak.max(w.count(STEAM));
    }
    let burning_after = w.count_burning();
    println!("test_reactions_extinguish: burning {burning_before} -> {burning_after}, steam peak {steam_peak}");
    assert!(burning_before > 50, "wood did not catch fire");
    assert_eq!(burning_after, 0, "fire not extinguished");
    assert!(steam_peak > 20, "no steam");

    // steam rises then condenses back into water
    let mut w = World::new(256, 256, 7);
    scenes::stone_box(&mut w, 80, 20, 176, 220);
    w.fill_rect(100, 200, 156, 220, STEAM);
    let steam0 = w.count(STEAM);
    let cy = |w: &World| {
        let (mut s, mut n) = (0i64, 0i64);
        for y in 20..=220 {
            for x in 80..=176 {
                if w.get(x, y) == STEAM {
                    s += y as i64;
                    n += 1;
                }
            }
        }
        if n > 0 { s / n } else { 0 }
    };
    let y0 = cy(&w);
    for _ in 0..60 {
        w.step();
    }
    let y1 = cy(&w);
    for _ in 0..900 {
        w.step();
    }
    println!("test_reactions_steam: centroid y {y0} -> {y1} after 60 frames; steam {steam0} -> {} ; water {}", w.count(STEAM), w.count(WATER));
    assert!(y1 < y0 - 20, "steam did not rise");
    assert!(w.count(WATER) > steam0 / 2, "steam did not condense");
}

#[test]
fn test_reactions_lava_cools_to_rock() {
    let mut w = World::new(256, 256, 8);
    scenes::stone_box(&mut w, 60, 60, 196, 200);
    let stone0 = w.count(STONE);
    w.fill_rect(110, 180, 146, 200, LAVA);
    let lava0 = w.count(LAVA);
    for _ in 0..3000 {
        w.step();
    }
    let gained = w.count(STONE) as i64 - stone0 as i64;
    println!("test_reactions_lava_cools: lava {lava0} -> {}, stone +{gained}, obsidian {}", w.count(LAVA), w.count(OBSIDIAN));
    assert_eq!(w.count(LAVA), 0);
    assert!(gained as usize > lava0 * 8 / 10, "lava should mostly cool into rock");
}

#[test]
fn test_reactions_electricity_lights_torch() {
    let build = |battery: bool| {
        let mut w = World::new(256, 256, 9);
        scenes::stone_box(&mut w, 20, 20, 235, 120);
        // 120 px metal wire with a corner, torch at the far end
        for x in 40..=160 {
            w.set(x, 100, METAL);
        }
        for y in 60..100 {
            w.set(160, y, METAL);
        }
        w.set(161, 60, TORCH);
        w.set(162, 60, TORCH);
        if battery {
            w.fill_rect(36, 98, 39, 102, BATTERY);
        }
        w
    };
    let mut lit_at = None;
    let mut w = build(true);
    for f in 1..=600 {
        w.step();
        if lit_at.is_none() && (w.is_burning(161, 60) || w.is_burning(162, 60) || w.count(ASH) > 0) {
            lit_at = Some(f);
        }
    }
    let far = w.charge[w.idx(160, 61)];
    let mut ctrl = build(false);
    for _ in 0..600 {
        ctrl.step();
    }
    println!("test_reactions_electricity: charge at wire end {far}, torch lit at frame {:?}; without battery lit={}", lit_at, ctrl.count_burning() > 0);
    assert!(far > 0, "no charge reached the end of the wire");
    assert!(lit_at.is_some(), "torch not lit by electricity");
    assert_eq!(ctrl.count_burning(), 0);
}

/// Reactions must be derived from properties: the simulation step may not
/// mention any specific material (other than EMPTY = air).
#[test]
fn test_reactions_are_property_derived() {
    let src = include_str!("../src/world.rs");
    let a = src.find("BEGIN-REACTION-CODE").unwrap();
    let b = src.find("\n// END-REACTION-CODE").unwrap();
    let region = &src[a..b];
    let ids = [
        "BEDROCK", "STONE", "DIRT", "SAND", "WATER", "OIL", "LAVA", "FIRE", "STEAM", "SMOKE", "WOOD", "METAL", "ACID", "OBSIDIAN", "ICE",
        "ASH", "TORCH", "BATTERY", "GUNPOWDER", "BASALT",
    ];
    for id in ids {
        let hits: Vec<_> = region
            .match_indices(id)
            .filter(|(i, _)| {
                let before = region[..*i].chars().last().unwrap_or(' ');
                let after = region[*i + id.len()..].chars().next().unwrap_or(' ');
                !(before.is_alphanumeric() || before == '_' || after.is_alphanumeric() || after == '_')
            })
            .collect();
        assert!(hits.is_empty(), "reaction code references material {id}");
    }
    println!("test_reactions_are_property_derived: {} lines of simulation code reference no material ids", region.lines().count());
}

// ---------------------------------------------------------------------------
// test_dungeon
// ---------------------------------------------------------------------------

#[test]
fn test_dungeon() {
    for seed in [1u64, 42, 20261128, 0xDEADBEEF] {
        let mut layouts = Vec::new();
        for layer in 1..=LAYERS {
            let a = dungeon::generate(seed, layer, 512, 512);
            let b = dungeon::generate(seed, layer, 512, 512);
            assert_eq!(a, b, "layout differs for seed {seed} layer {layer}");
            let mut wa = World::new(512, 512, seed);
            let mut wb = World::new(512, 512, seed);
            dungeon::rasterize(&a, &mut wa, seed);
            dungeon::rasterize(&b, &mut wb, seed);
            assert!(wa.mat == wb.mat, "pixels differ for seed {seed} layer {layer}");
            assert_eq!(wa.hash(), wb.hash());
            // connectivity: tile BFS covers every floor tile
            assert!(a.is_connected(), "tile graph not connected (seed {seed} layer {layer})");
            // pixel BFS from the player start reaches portal, chests, enemies
            let targets = a.targets();
            let reach = dungeon::pixel_reachable(&wa, a.player_start, &targets);
            let bad: Vec<_> = targets.iter().zip(reach.iter()).filter(|(_, &ok)| !ok).collect();
            assert!(bad.is_empty(), "unreachable targets seed {seed} layer {layer}: {bad:?}");
            assert!(a.rooms.len() >= 6 && !a.chests.is_empty() && a.enemies.len() >= 3);
            if layer == LAYERS {
                assert!(a.enemies.iter().any(|e| e.0 == EnemyKind::Boss), "no boss on the last layer");
            }
            layouts.push(a);
        }
        println!(
            "test_dungeon: seed {seed}: 5 layers identical & connected; rooms per layer {:?}, enemies {:?}",
            layouts.iter().map(|l| l.rooms.len()).collect::<Vec<_>>(),
            layouts.iter().map(|l| l.enemies.len()).collect::<Vec<_>>()
        );
    }
    let a = dungeon::generate(1, 1, 512, 512);
    let b = dungeon::generate(2, 1, 512, 512);
    assert_ne!(a.tiles, b.tiles, "different seeds should differ");
}

/// The full game boots every layer from the seed and the bot can move/fight.
#[test]
fn test_game_layers_boot() {
    let mut g = Game::new(5);
    for layer in 1..=LAYERS {
        g.load_layer(layer);
        let mut bot = Bot::new();
        for _ in 0..120 {
            let i = bot.input(&g);
            g.step(&i);
        }
        assert_eq!(g.layer, layer);
        if layer == LAYERS {
            assert!(g.boss_alive);
        }
    }
}

/// Win path: the boss can be damaged and killed by spells, which opens the
/// portal; entering it on layer 5 wins the game. Also checks enemy AI states.
#[test]
fn test_boss_fight_and_victory() {
    let mut g = Game::new(77);
    g.load_layer(LAYERS);
    assert!(g.boss_alive && g.portal.is_some());
    let bi = g.enemies.iter().position(|e| e.kind == EnemyKind::Boss).unwrap();
    // put the player next to the boss and fire at it
    let (bx, by) = (g.enemies[bi].body.cx(), g.enemies[bi].body.cy());
    g.player.body.x = bx - 40.0;
    g.player.body.y = by;
    g.player.max_hp = 10_000.0;
    g.player.hp = 10_000.0;
    let hp0 = g.enemies[bi].hp;
    let mut saw = std::collections::BTreeSet::new();
    for t in 0..3000 {
        let Some(b) = g.enemies.iter().find(|e| e.kind == EnemyKind::Boss) else { break };
        saw.insert(format!("{:?}", b.state));
        let inp = Input { keys: K_CAST | if t % 400 == 0 { K_SPELL1 } else { 0 }, mx: b.body.cx() as i16, my: b.body.cy() as i16 };
        g.player.mana = g.player.max_mana;
        g.step(&inp);
    }
    let boss = g.enemies.iter().find(|e| e.kind == EnemyKind::Boss).map(|b| b.hp);
    println!("test_boss: boss hp {hp0} -> {:?}; boss states seen {:?}; kills {}", boss, saw, g.kills);
    assert!(boss.is_none(), "boss survived");
    assert!(!g.boss_alive);
    assert!(saw.contains("Chase") || saw.contains("Attack"));
    // walk into the portal
    let (qx, qy) = g.portal.unwrap();
    g.player.body.x = qx - 2.0;
    g.player.body.y = qy - 5.0;
    g.step(&Input::default());
    assert_eq!(g.state, GameState::Won);
}

/// Regular enemies chase, attack, and flee when their HP is low.
#[test]
fn test_enemy_ai_states() {
    let mut g = Game::empty(3, 256, 256);
    scenes::stone_box(&mut g.world, 4, 4, 251, 240);
    g.player.body.x = 60.0;
    g.player.body.y = 228.0;
    g.player.max_hp = 10_000.0;
    g.player.hp = 10_000.0;
    g.spawn_enemy(EnemyKind::Slime, 150.0, 230.0);
    let mut seen = std::collections::BTreeSet::new();
    let mut hp_before_hit = 0.0;
    for t in 0..900 {
        if t == 400 {
            hp_before_hit = g.player.hp;
            g.enemies[0].hp = 3.0; // badly hurt -> should flee
        }
        g.step(&Input::default());
        if let Some(e) = g.enemies.first() {
            seen.insert(format!("{:?}", e.state));
        }
    }
    println!("test_enemy_ai: states seen {:?}; player hp lost to melee before t=400: {}", seen, 10_000.0 - hp_before_hit);
    assert!(seen.contains("Chase") && seen.contains("Attack") && seen.contains("Flee"));
    assert!(hp_before_hit < 10_000.0, "enemy never attacked");
}
