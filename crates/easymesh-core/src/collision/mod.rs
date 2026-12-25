//! What a box hits when it moves through the map.

use glam::Vec3;

pub mod brush;
pub mod disp;

pub const CONTENTS_SOLID: u32 = 0x1;
pub const CONTENTS_WINDOW: u32 = 0x2;
pub const CONTENTS_GRATE: u32 = 0x8;
pub const CONTENTS_MOVEABLE: u32 = 0x4000;
pub const CONTENTS_PLAYERCLIP: u32 = 0x1_0000;
pub const CONTENTS_MONSTERCLIP: u32 = 0x2_0000;
pub const CONTENTS_MONSTER: u32 = 0x200_0000;
pub const CONTENTS_LADDER: u32 = 0x2000_0000;

pub const MASK_NPCSOLID_BRUSHONLY: u32 =
    CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_WINDOW | CONTENTS_MONSTERCLIP | CONTENTS_GRATE;
pub const MASK_NPCSOLID: u32 = MASK_NPCSOLID_BRUSHONLY | CONTENTS_MONSTER;
pub const MASK_PLAYERSOLID_BRUSHONLY: u32 =
    CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_WINDOW | CONTENTS_PLAYERCLIP | CONTENTS_GRATE;
pub const MASK_PLAYERSOLID: u32 = MASK_PLAYERSOLID_BRUSHONLY | CONTENTS_MONSTER;

pub const SURF_SKY2D: u32 = 0x2;
pub const SURF_SKY: u32 = 0x4;

/// How far short of a surface a trace stops.
pub const DIST_EPSILON: f32 = 0.03125;

/// How far a box got, and what stopped it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    /// The part of the sweep that was free, from 0 to 1. 1 means nothing was hit.
    pub fraction: f32,
    pub endpos: Vec3,
    /// Points out of the surface that was hit; zero if there is none.
    pub normal: Vec3,
    /// The sweep began inside something.
    pub start_solid: bool,
    /// The sweep never left what it began inside.
    pub all_solid: bool,
    pub contents: u32,
    pub surface_flags: u32,
    pub on_displacement: bool,
    /// Index of the entity that was hit; `None` for the world.
    pub entity: Option<u32>,
}

impl Trace {
    /// A sweep that reached `end` without touching anything.
    pub fn miss(end: Vec3) -> Trace {
        Trace {
            fraction: 1.0,
            endpos: end,
            normal: Vec3::ZERO,
            start_solid: false,
            all_solid: false,
            contents: 0,
            surface_flags: 0,
            on_displacement: false,
            entity: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_match_the_engine() {
        assert_eq!(MASK_NPCSOLID_BRUSHONLY, 0x0002_400b);
        assert_eq!(MASK_NPCSOLID, 0x0202_400b);
        assert_eq!(MASK_PLAYERSOLID_BRUSHONLY, 0x0001_400b);
        assert_eq!(MASK_PLAYERSOLID, 0x0201_400b);
    }
}
