//! A deterministic scripted "player" that produces `Input`s from the game
//! state. Used by the windowed autotest (test_playable), the gameplay demo
//! and the determinism tests - it exercises WASD, aiming, casting all
//! spells and digging through exactly the same input path as a human.

use crate::game::*;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default)]
pub struct Bot {
    last_pos: (f32, f32),
    stuck: u32,
    path: Vec<(i32, i32)>,
    spell_ix: usize,
}

impl Bot {
    pub fn new() -> Bot {
        Bot::default()
    }

    fn plan(&mut self, g: &Game) {
        self.path.clear();
        let Some(lay) = &g.layout else { return };
        let Some((qx, qy)) = g.portal else { return };
        let t = crate::dungeon::TILE;
        let start = ((g.player.body.cx() as i32 / t).clamp(0, lay.tw - 1), (g.player.body.cy() as i32 / t).clamp(0, lay.th - 1));
        let goal = (qx as i32 / t, qy as i32 / t);
        let mut prev = vec![-1i32; (lay.tw * lay.th) as usize];
        let id = |x: i32, y: i32| (y * lay.tw + x) as usize;
        let mut q = VecDeque::new();
        prev[id(start.0, start.1)] = id(start.0, start.1) as i32;
        q.push_back(start);
        while let Some((x, y)) = q.pop_front() {
            if (x, y) == goal {
                break;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if lay.tile(nx, ny) != 0 && prev[id(nx, ny)] < 0 {
                    prev[id(nx, ny)] = id(x, y) as i32;
                    q.push_back((nx, ny));
                }
            }
        }
        if prev[id(goal.0, goal.1)] < 0 {
            return;
        }
        let mut cur = id(goal.0, goal.1);
        while cur != id(start.0, start.1) {
            self.path.push(((cur as i32 % lay.tw) * t + t / 2, (cur as i32 / lay.tw) * t + t / 2));
            cur = prev[cur] as usize;
        }
        self.path.reverse();
    }

    pub fn input(&mut self, g: &Game) -> Input {
        let mut keys = 0u16;
        if g.state != GameState::Playing {
            return Input { keys: if g.tick % 60 == 0 { K_RESTART } else { 0 }, mx: 0, my: 0 };
        }
        let p = &g.player;
        let (px, py) = (p.body.cx(), p.body.cy());
        if g.tick % 30 == 1 || self.path.is_empty() {
            self.plan(g);
        }
        // drop waypoints we have reached
        while let Some(&(wx, wy)) = self.path.first() {
            if (wx as f32 - px).abs() < 6.0 && (wy as f32 - py).abs() < 8.0 {
                self.path.remove(0);
            } else {
                break;
            }
        }
        let (tx, ty) = self.path.get(2).or(self.path.last()).map(|&(x, y)| (x as f32, y as f32)).unwrap_or((px, py));
        if tx < px - 2.0 {
            keys |= K_LEFT;
        } else if tx > px + 2.0 {
            keys |= K_RIGHT;
        }
        if ty < py - 3.0 || (p.body.blocked_x && p.lev > 5.0) || (self.stuck > 20 && p.lev > 5.0) {
            keys |= K_UP;
        }
        if p.body.in_liquid {
            keys |= K_UP;
        }
        // aim: nearest visible enemy, else along the path
        let mut aim = (tx, ty);
        let mut best = f32::MAX;
        for e in &g.enemies {
            let (ex, ey) = (e.body.cx(), e.body.cy());
            let d = ((ex - px).powi(2) + (ey - py).powi(2)).sqrt();
            if d < 150.0 && d < best && line_of_sight(&g.world, px as i32, py as i32, ex as i32, ey as i32) {
                best = d;
                aim = (ex, ey);
            }
        }
        if best < f32::MAX {
            if g.tick % 90 == 0 {
                self.spell_ix = (self.spell_ix + 1) % 4;
                keys |= [K_SPELL1, K_SPELL2, K_SPELL3, K_SPELL4][self.spell_ix];
            }
            if best > 14.0 {
                keys |= K_CAST;
            }
        }
        // stuck detection -> dig towards the next waypoint
        let moved = (self.last_pos.0 - px).abs() + (self.last_pos.1 - py).abs();
        self.stuck = if moved < 0.3 { self.stuck + 1 } else { 0 };
        self.last_pos = (px, py);
        if self.stuck > 30 {
            // dig right next to the player, towards the next waypoint
            keys |= K_DIG;
            let (dx, dy) = (tx - px, ty - py);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            aim = (px + dx / l * 7.0, py + dy / l * 9.0);
        }
        Input { keys, mx: aim.0 as i16, my: aim.1 as i16 }
    }
}
