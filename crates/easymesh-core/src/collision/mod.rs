//! What a box hits when it moves through the map.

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
