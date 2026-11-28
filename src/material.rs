//! Material property table.
//!
//! Every behaviour in the simulation is derived from the numbers in this
//! table. The cell update code never compares two material ids against each
//! other (no `if a == OIL && b == FIRE`); it only reads properties such as
//! `flammability`, `ignite_temp`, `solubility`, `melt_point`, ... and the
//! *product* fields (`burn_into`, `melt_into`, ...) which name the material a
//! cell turns into when a property-driven transition fires.

/// Aggregate state, drives the movement rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Phase {
    /// Air / vacuum. Never updated by itself, only carries temperature.
    Empty = 0,
    /// Static, blocks movement.
    Solid = 1,
    /// Falls, piles up (angle of repose from `viscosity` = friction).
    Powder = 2,
    /// Falls and spreads sideways (`viscosity` limits spreading).
    Liquid = 3,
    /// Buoyant, drifts; `volatility` makes it dissipate.
    Gas = 4,
}

pub type MatId = u8;

#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub name: &'static str,
    pub phase: Phase,
    /// kg/m^3 (air = 1). Heavier fluids sink below lighter ones.
    pub density: u16,

    // ---- combustion --------------------------------------------------
    /// 0..255, probability/tick of igniting when `temp >= ignite_temp`;
    /// also the probability/tick a burning cell emits a flame.
    pub flammability: u8,
    pub ignite_temp: i16,
    /// Heat generated per tick while burning ...
    pub burn_heat: i16,
    /// ... up to this temperature.
    pub burn_temp: i16,
    /// Fuel units (life) when ignited.
    pub fuel: u8,
    /// 0..255 probability/tick that one fuel unit is consumed.
    pub burn_rate: u8,
    /// What the cell becomes when fuel runs out ...
    pub burn_into: MatId,
    /// ... or, with probability `residue_chance`/255, this residue (ash).
    pub residue: MatId,
    pub residue_chance: u8,
    /// What a burning cell emits into neighbouring empty space.
    pub flame: MatId,
    /// Explosion radius released when fuel runs out (0 = none).
    pub explosive: u8,

    // ---- electricity --------------------------------------------------
    /// 0..255 electrical conductivity. 0 = insulator.
    pub conductivity: u8,
    /// Constant charge emitted (power source).
    pub charge_emit: u8,

    // ---- chemistry ---------------------------------------------------
    /// 0..255, how easily a corrosive neighbour dissolves this material.
    pub solubility: u8,
    /// 0..255, strength as a solvent.
    pub corrosiveness: u8,
    pub dissolve_into: MatId,

    // ---- thermodynamics ------------------------------------------------
    /// Upper phase transition (melting / boiling) temperature.
    pub melt_point: i16,
    pub melt_into: MatId,
    /// Lower phase transition (freezing / condensing) temperature.
    pub freeze_point: i16,
    pub freeze_into: MatId,
    /// If the cell loses more than `quench_rate` degrees in one tick while
    /// freezing, it becomes `quench_into` (rapid cooling -> glassy obsidian).
    pub quench_rate: i16,
    pub quench_into: MatId,
    /// Thermal conductance coefficient 0..255 (heat diffusion).
    pub thermal_k: u8,
    /// Relaxation towards ambient temperature, 0..255 (radiative loss).
    pub ambient_loss: u8,
    /// Temperature of freshly created cells.
    pub spawn_temp: i16,

    // ---- mechanics ---------------------------------------------------
    /// 0..255. Liquids: resistance to flow/spread. Powders: friction.
    pub viscosity: u8,
    /// 0..255. Liquids: evaporation chance; gases: dissipation chance;
    /// also lowers the chance of condensing (volatile gases linger).
    pub volatility: u8,
    /// Lifetime range for transient matter (0,0 = permanent).
    pub life_min: u8,
    pub life_max: u8,
    pub decay_into: MatId,
    /// Resistance to digging and explosions. 255 = indestructible.
    pub hardness: u8,

    // ---- look ----------------------------------------------------------
    pub color: u32,
    pub color_var: u8,
}

pub const NONE: MatId = 255;

pub const EMPTY: MatId = 0;
pub const BEDROCK: MatId = 1;
pub const STONE: MatId = 2;
pub const DIRT: MatId = 3;
pub const SAND: MatId = 4;
pub const WATER: MatId = 5;
pub const OIL: MatId = 6;
pub const LAVA: MatId = 7;
pub const FIRE: MatId = 8;
pub const STEAM: MatId = 9;
pub const SMOKE: MatId = 10;
pub const WOOD: MatId = 11;
pub const METAL: MatId = 12;
pub const ACID: MatId = 13;
pub const OBSIDIAN: MatId = 14;
pub const ICE: MatId = 15;
pub const ASH: MatId = 16;
pub const TORCH: MatId = 17;
pub const BATTERY: MatId = 18;
pub const GUNPOWDER: MatId = 19;
pub const BASALT: MatId = 20;
pub const COUNT: usize = 21;

pub const AMBIENT: i16 = 20;
pub const AIR_DENSITY: u16 = 1;

const fn base(name: &'static str, phase: Phase, density: u16, color: u32) -> Material {
    Material {
        name,
        phase,
        density,
        flammability: 0,
        ignite_temp: i16::MAX,
        burn_heat: 0,
        burn_temp: 0,
        fuel: 0,
        burn_rate: 0,
        burn_into: NONE,
        residue: NONE,
        residue_chance: 0,
        flame: FIRE,
        explosive: 0,
        conductivity: 0,
        charge_emit: 0,
        solubility: 0,
        corrosiveness: 0,
        dissolve_into: EMPTY,
        melt_point: i16::MAX,
        melt_into: NONE,
        freeze_point: i16::MIN,
        freeze_into: NONE,
        quench_rate: i16::MAX,
        quench_into: NONE,
        thermal_k: 40,
        ambient_loss: 0,
        spawn_temp: AMBIENT,
        viscosity: 0,
        volatility: 0,
        life_min: 0,
        life_max: 0,
        decay_into: EMPTY,
        hardness: 50,
        color,
        color_var: 12,
    }
}

pub static MATERIALS: [Material; COUNT] = [
    // 0 EMPTY (air). Low conductance, fast relaxation to ambient: air is
    // the heat sink that slowly cools everything exposed to it.
    Material { thermal_k: 6, ambient_loss: 120, hardness: 0, color_var: 0, ..base("Air", Phase::Empty, AIR_DENSITY, 0x0b0a12) },
    // 1 BEDROCK
    Material { hardness: 255, thermal_k: 30, color_var: 6, ..base("Bedrock", Phase::Solid, 3000, 0x2a2730) },
    // 2 STONE
    Material {
        solubility: 150, melt_point: 1500, melt_into: LAVA, thermal_k: 40, hardness: 90,
        ..base("Stone", Phase::Solid, 2600, 0x4d4952)
    },
    // 3 DIRT
    Material {
        solubility: 200, melt_point: 1400, melt_into: LAVA, thermal_k: 25, hardness: 20,
        ..base("Dirt", Phase::Solid, 1300, 0x3e2c22)
    },
    // 4 SAND
    Material {
        solubility: 120, melt_point: 1600, melt_into: LAVA, thermal_k: 30, viscosity: 90, hardness: 10,
        ..base("Sand", Phase::Powder, 1600, 0xc9b06b)
    },
    // 5 WATER
    Material {
        conductivity: 110, melt_point: 100, melt_into: STEAM, freeze_point: -1, freeze_into: ICE,
        thermal_k: 255, ambient_loss: 2, viscosity: 0, volatility: 1, hardness: 0,
        ..base("Water", Phase::Liquid, 1000, 0x2a5fd0)
    },
    // 6 OIL
    Material {
        flammability: 230, ignite_temp: 180, burn_heat: 60, burn_temp: 900, fuel: 30, burn_rate: 110,
        burn_into: SMOKE, thermal_k: 140, viscosity: 60, volatility: 0,
        hardness: 0, ..base("Oil", Phase::Liquid, 800, 0x3d2a1a)
    },
    // 7 LAVA. Hot liquid; freezes to stone, quenches to obsidian.
    Material {
        freeze_point: 850, freeze_into: STONE, quench_rate: 45, quench_into: OBSIDIAN, thermal_k: 110,
        spawn_temp: 1400, viscosity: 200, hardness: 0, color_var: 30, conductivity: 40,
        ..base("Lava", Phase::Liquid, 2600, 0xff5a10)
    },
    // 8 FIRE (flame plasma). Short-lived very hot buoyant gas. When cooled
    // below its freeze point (e.g. by water stealing its heat) it becomes smoke.
    Material {
        freeze_point: 260, freeze_into: SMOKE, thermal_k: 255, ambient_loss: 4, spawn_temp: 950,
        volatility: 0, life_min: 8, life_max: 26, decay_into: EMPTY, hardness: 0, color_var: 40,
        ..base("Fire", Phase::Gas, 0, 0xffa020)
    },
    // 9 STEAM. Rises, cools, condenses back to water (slowly - volatile).
    Material {
        freeze_point: 70, freeze_into: WATER, thermal_k: 50, ambient_loss: 28, spawn_temp: 140,
        volatility: 215, hardness: 0, color_var: 20,
        ..base("Steam", Phase::Gas, 0, 0xc8d2e0)
    },
    // 10 SMOKE
    Material {
        thermal_k: 20, ambient_loss: 30, volatility: 6, life_min: 90, life_max: 220, decay_into: EMPTY,
        hardness: 0, color_var: 14, ..base("Smoke", Phase::Gas, 0, 0x3a3638)
    },
    // 11 WOOD
    Material {
        flammability: 70, ignite_temp: 260, burn_heat: 40, burn_temp: 800, fuel: 60, burn_rate: 70,
        burn_into: SMOKE, residue: ASH, residue_chance: 70, solubility: 90, thermal_k: 70, hardness: 40,
        ..base("Wood", Phase::Solid, 600, 0x7a5230)
    },
    // 12 METAL
    Material {
        conductivity: 255, solubility: 70, melt_point: 1450, melt_into: LAVA, thermal_k: 200, hardness: 160,
        color_var: 8, ..base("Metal", Phase::Solid, 7800, 0x8f98a8)
    },
    // 13 ACID
    Material {
        corrosiveness: 70, conductivity: 140, melt_point: 220, melt_into: SMOKE, thermal_k: 120, viscosity: 20,
        volatility: 0, fuel: 4, hardness: 0, color_var: 25,
        ..base("Acid", Phase::Liquid, 1100, 0x7cff2a)
    },
    // 14 OBSIDIAN: volcanic glass formed by quenching lava. Dense grains
    // that sink through water and pile steeply (high friction).
    Material {
        solubility: 6, melt_point: 1700, melt_into: LAVA, thermal_k: 35, hardness: 120, color_var: 18,
        viscosity: 200, ..base("Obsidian", Phase::Powder, 2400, 0x3a2258)
    },
    // 15 ICE
    Material {
        melt_point: 1, melt_into: WATER, thermal_k: 120, ambient_loss: 0, spawn_temp: -30, solubility: 30,
        hardness: 30, color_var: 8, ..base("Ice", Phase::Solid, 900, 0xa8dcf0)
    },
    // 16 ASH
    Material {
        flammability: 0, thermal_k: 20, ambient_loss: 10, viscosity: 40, solubility: 220, hardness: 5, color_var: 10,
        ..base("Ash", Phase::Powder, 500, 0x8a8580)
    },
    // 17 TORCH. Insulating, very flammable, burns for a long time.
    Material {
        // weakly conductive "filament": electric current heats it (Joule heating)
        flammability: 255, ignite_temp: 110, burn_heat: 30, burn_temp: 650, fuel: 255, burn_rate: 3,
        burn_into: ASH, thermal_k: 20, solubility: 60, hardness: 40, conductivity: 12,
        ..base("Torch", Phase::Solid, 700, 0xc07a35)
    },
    // 18 BATTERY. Conductive power source.
    Material {
        conductivity: 255, charge_emit: 255, solubility: 20, thermal_k: 60, hardness: 180, color_var: 4,
        ..base("Battery", Phase::Solid, 5000, 0x2fb5a0)
    },
    // 19 GUNPOWDER
    Material {
        flammability: 255, ignite_temp: 150, burn_heat: 80, burn_temp: 1000, fuel: 3, burn_rate: 255,
        burn_into: SMOKE, explosive: 7, thermal_k: 60, viscosity: 60, solubility: 160, hardness: 5,
        ..base("Gunpowder", Phase::Powder, 1200, 0x34343a)
    },
    // 20 BASALT: dark, very acid resistant cave rock (deep layers, linings)
    Material {
        solubility: 8, melt_point: 1600, melt_into: LAVA, thermal_k: 35, hardness: 200, color_var: 10,
        ..base("Basalt", Phase::Solid, 2900, 0x221c2c)
    },
];

#[inline(always)]
pub fn props(m: MatId) -> &'static Material {
    // SAFETY-free: index is bounds checked in debug; ids are always < COUNT.
    &MATERIALS[m as usize]
}

/// Can a cell of material `a`, moving in a direction where it is pushed by
/// buoyancy, displace the cell `b`? Purely density + phase based.
#[inline(always)]
pub fn can_displace(a: &Material, b: &Material) -> bool {
    match b.phase {
        Phase::Empty | Phase::Gas | Phase::Liquid => {
            if a.density > AIR_DENSITY {
                a.density > b.density
            } else {
                // buoyant matter (gas) rises through denser fluids (bubbles)
                a.density < b.density
            }
        }
        _ => false,
    }
}

/// Lookup tables used by the SIMD heat kernel (pshufb needs <= 32 entries).
pub fn thermal_k_table() -> [u8; 32] {
    let mut t = [0u8; 32];
    for (i, m) in MATERIALS.iter().enumerate() {
        t[i] = m.thermal_k;
    }
    t
}

pub fn ambient_loss_table() -> [u8; 32] {
    let mut t = [0u8; 32];
    for (i, m) in MATERIALS.iter().enumerate() {
        t[i] = m.ambient_loss;
    }
    t
}

const _: () = assert!(COUNT <= 32);
