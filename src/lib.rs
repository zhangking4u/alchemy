//! Alchemy: a deterministic pixel-physics roguelite sandbox.
//!
//! No physics or game engine is used: the cellular simulation (`world`),
//! heat diffusion (`heat`, AVX2), electricity, entities, dungeon generation,
//! rendering and replay are all implemented here.
pub mod bot;
pub mod dungeon;
pub mod game;
pub mod heat;
pub mod material;
pub mod render;
pub mod replay;
pub mod rng;
pub mod scenes;
pub mod world;
