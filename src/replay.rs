//! Recording & replay: a run is fully described by `seed + input stream`.
//!
//! `ReplayPlayer` can seek to any tick. It keeps periodic snapshots
//! (keyframes) of the full game state, so seeking backwards only re-simulates
//! from the nearest earlier keyframe instead of from tick 0.

use crate::game::{Game, Input};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"ALR1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub seed: u64,
    pub inputs: Vec<Input>,
}

impl Recording {
    pub fn new(seed: u64) -> Self {
        Recording { seed, inputs: Vec::new() }
    }
    pub fn push(&mut self, i: Input) {
        self.inputs.push(i);
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(16 + self.inputs.len() * 6);
        v.extend_from_slice(MAGIC);
        v.extend_from_slice(&self.seed.to_le_bytes());
        v.extend_from_slice(&(self.inputs.len() as u32).to_le_bytes());
        for i in &self.inputs {
            v.extend_from_slice(&i.keys.to_le_bytes());
            v.extend_from_slice(&i.mx.to_le_bytes());
            v.extend_from_slice(&i.my.to_le_bytes());
        }
        v
    }
    pub fn from_bytes(b: &[u8]) -> io::Result<Recording> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad replay file");
        if b.len() < 16 || &b[0..4] != MAGIC {
            return Err(bad());
        }
        let seed = u64::from_le_bytes(b[4..12].try_into().unwrap());
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        if b.len() < 16 + n * 6 {
            return Err(bad());
        }
        let mut inputs = Vec::with_capacity(n);
        for k in 0..n {
            let o = 16 + k * 6;
            inputs.push(Input {
                keys: u16::from_le_bytes([b[o], b[o + 1]]),
                mx: i16::from_le_bytes([b[o + 2], b[o + 3]]),
                my: i16::from_le_bytes([b[o + 4], b[o + 5]]),
            });
        }
        Ok(Recording { seed, inputs })
    }
    pub fn save(&self, path: &str) -> io::Result<()> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::File::create(path)?.write_all(&self.to_bytes())
    }
    pub fn load(path: &str) -> io::Result<Recording> {
        let mut b = Vec::new();
        std::fs::File::open(path)?.read_to_end(&mut b)?;
        Recording::from_bytes(&b)
    }
}

pub struct ReplayPlayer {
    pub rec: Recording,
    pub game: Game,
    pub keyframe_interval: u64,
    keyframes: BTreeMap<u64, Game>,
    make: fn(u64) -> Game,
}

impl ReplayPlayer {
    pub fn new(rec: Recording) -> Self {
        Self::with_factory(rec, Game::new)
    }
    /// `make` builds the initial game from the seed (defaults to `Game::new`).
    pub fn with_factory(rec: Recording, make: fn(u64) -> Game) -> Self {
        let game = make(rec.seed);
        let mut keyframes = BTreeMap::new();
        keyframes.insert(0, game.clone());
        ReplayPlayer { rec, game, keyframe_interval: 300, keyframes, make }
    }
    pub fn tick(&self) -> u64 {
        self.game.tick
    }
    pub fn len(&self) -> u64 {
        self.rec.inputs.len() as u64
    }
    pub fn is_empty(&self) -> bool {
        self.rec.inputs.is_empty()
    }
    /// Advance one tick. Returns false at the end of the recording.
    pub fn step(&mut self) -> bool {
        let t = self.game.tick as usize;
        if t >= self.rec.inputs.len() {
            return false;
        }
        let inp = self.rec.inputs[t];
        self.game.step(&inp);
        let nt = self.game.tick;
        if nt % self.keyframe_interval == 0 && !self.keyframes.contains_key(&nt) {
            self.keyframes.insert(nt, self.game.clone());
            // bound memory: keep at most 64 keyframes (drop every other one)
            if self.keyframes.len() > 64 {
                self.keyframe_interval *= 2;
                let iv = self.keyframe_interval;
                self.keyframes.retain(|k, _| k % iv == 0);
            }
        }
        true
    }
    /// Jump to an arbitrary tick (clamped to the recording length).
    pub fn seek(&mut self, target: u64) {
        let target = target.min(self.len());
        if target < self.game.tick || target - self.game.tick > self.keyframe_interval {
            let (&k, g) = self.keyframes.range(..=target).next_back().expect("keyframe 0 exists");
            if k > self.game.tick || target < self.game.tick {
                self.game = g.clone();
            }
        }
        while self.game.tick < target {
            if !self.step() {
                break;
            }
        }
    }
    pub fn restart(&mut self) {
        self.game = (self.make)(self.rec.seed);
    }
}
