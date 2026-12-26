//! In-memory navigation mesh.

mod file;

use file::MAX_SPOTS;
pub use file::{read_nav, write_nav};

use std::collections::HashSet;

use bitflags::bitflags;
use glam::Vec3;
use thiserror::Error;

pub const NAV_MAGIC: u32 = 0xFEED_FACE;
pub const NAV_VERSION: u32 = 16;
pub const NAV_SUBVERSION: u32 = 0;

/// Compass direction. North is -Y, east is +X.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    North = 0,
    East = 1,
    South = 2,
    West = 3,
}

impl Dir {
    pub const ALL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

    pub fn opposite(self) -> Dir {
        self.turn(2)
    }

    pub fn left(self) -> Dir {
        self.turn(3)
    }

    pub fn right(self) -> Dir {
        self.turn(1)
    }

    fn turn(self, clockwise_quarters: usize) -> Dir {
        Dir::ALL[(self as usize + clockwise_quarters) % 4]
    }
}

/// Corner of an area, clockwise from the north-west.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    NorthWest = 0,
    NorthEast = 1,
    SouthEast = 2,
    SouthWest = 3,
}

bitflags! {
    /// Area attribute flags, as stored in the file.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    pub struct NavAttr: u32 {
        const CROUCH = 0x1;
        const JUMP = 0x2;
        const PRECISE = 0x4;
        const NO_JUMP = 0x8;
        const STOP = 0x10;
        const RUN = 0x20;
        const WALK = 0x40;
        const AVOID = 0x80;
        const TRANSIENT = 0x100;
        const DONT_HIDE = 0x200;
        const STAND = 0x400;
        const NO_HOSTAGES = 0x800;
        const STAIRS = 0x1000;
        const NO_MERGE = 0x2000;
        const OBSTACLE_TOP = 0x4000;
        const CLIFF = 0x8000;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HidingSpot {
    pub id: u32,
    pub pos: Vec3,
    pub flags: u8,
}

impl HidingSpot {
    /// Flag of a spot with at least one long line of sight.
    pub(crate) const GOOD_SNIPER_SPOT: u8 = 0x02;
    /// Flag of a spot that looks out over a long distance or a large area.
    pub(crate) const IDEAL_SNIPER_SPOT: u8 = 0x04;

    /// Whether the spot was found to suit a sniper.
    pub fn suits_sniper(&self) -> bool {
        self.flags & (Self::GOOD_SNIPER_SPOT | Self::IDEAL_SNIPER_SPOT) != 0
    }
}

/// A hiding spot seen along an encounter path, at parametric distance `t / 255`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpotOrder {
    pub spot_id: u32,
    pub t: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpotEncounter {
    pub from_area: u32,
    pub from_dir: u8,
    pub to_area: u32,
    pub to_dir: u8,
    pub spots: Vec<SpotOrder>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavArea {
    pub id: u32,
    pub attributes: NavAttr,
    pub nw: Vec3,
    pub se: Vec3,
    pub ne_z: f32,
    pub sw_z: f32,
    /// Ids of connected areas, indexed by [`Dir`].
    pub connections: [Vec<u32>; 4],
    pub hiding_spots: Vec<HidingSpot>,
    pub encounters: Vec<SpotEncounter>,
    /// 1-based index into [`NavMesh::places`]; 0 is unnamed.
    pub place: u16,
    pub ladders_up: Vec<u32>,
    pub ladders_down: Vec<u32>,
    /// How soon each team can be here. Only Counter-Strike works this out: any
    /// other game, GMod too, writes 0.
    pub earliest_occupy: [f32; 2],
    pub light: [f32; 4],
    pub visible: Vec<(u32, u8)>,
    pub inherit_visibility_from: u32,
}

impl NavArea {
    pub fn new(id: u32, nw: Vec3, se: Vec3, ne_z: f32, sw_z: f32) -> Self {
        NavArea {
            id,
            attributes: NavAttr::empty(),
            nw,
            se,
            ne_z,
            sw_z,
            connections: Default::default(),
            hiding_spots: Vec::new(),
            encounters: Vec::new(),
            place: 0,
            ladders_up: Vec::new(),
            ladders_down: Vec::new(),
            earliest_occupy: [0.0; 2],
            light: [1.0; 4],
            visible: Vec::new(),
            inherit_visibility_from: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavLadder {
    pub id: u32,
    pub width: f32,
    pub top: Vec3,
    pub bottom: Vec3,
    pub length: f32,
    pub dir: Dir,
    /// Connected area ids; 0 is none.
    pub top_forward: u32,
    pub top_left: u32,
    pub top_right: u32,
    pub top_behind: u32,
    pub bottom_area: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavMesh {
    pub bsp_size: u32,
    pub analyzed: bool,
    pub places: Vec<String>,
    pub areas: Vec<NavArea>,
    pub ladders: Vec<NavLadder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NavError {
    #[error("not a nav file")]
    BadMagic,
    #[error("unsupported nav version or sub-version (version {0})")]
    UnsupportedVersion(u32),
    #[error("nav file is truncated")]
    Truncated,
    #[error("ladder direction {0} is out of range")]
    BadLadderDir(u32),
    #[error("duplicate area id {0}")]
    DuplicateAreaId(u32),
    #[error("duplicate ladder id {0}")]
    DuplicateLadderId(u32),
    #[error("{from} refers to missing area {to}")]
    DanglingArea { from: u32, to: u32 },
    #[error("area {area} refers to missing ladder {ladder}")]
    DanglingLadder { area: u32, ladder: u32 },
    #[error("area or ladder has id 0")]
    ZeroId,
    #[error("area {0} has a coordinate that is not finite")]
    NonFiniteArea(u32),
    #[error("area {0} has no width or length")]
    EmptyArea(u32),
    #[error("ladder {0} has a measurement that is not finite")]
    NonFiniteLadder(u32),
    #[error("a hiding spot in area {0} has id 0")]
    ZeroSpotId(u32),
    #[error("duplicate hiding spot id {0}")]
    DuplicateSpotId(u32),
    #[error("area {area} refers to missing hiding spot {spot}")]
    DanglingSpot { area: u32, spot: u32 },
    #[error("area {0} has more than {MAX_SPOTS} hiding spots")]
    TooManyHidingSpots(u32),
    #[error("an encounter in area {0} has more than {MAX_SPOTS} spots")]
    TooManyEncounterSpots(u32),
    #[error("area {0} inherits visibility from itself")]
    InheritsFromItself(u32),
}

impl NavMesh {
    /// Checks that every id is usable, every reference resolves, every area and
    /// ladder is somewhere and has a size, and every list of spots fits the file.
    pub fn validate(&self) -> Result<(), NavError> {
        let mut area_ids = HashSet::new();
        for area in &self.areas {
            if area.id == 0 {
                return Err(NavError::ZeroId);
            }
            if !area_ids.insert(area.id) {
                return Err(NavError::DuplicateAreaId(area.id));
            }
            let heights = [area.ne_z, area.sw_z];
            let is_finite = area.nw.is_finite() && area.se.is_finite();
            if !(is_finite && heights.iter().all(|z| z.is_finite())) {
                return Err(NavError::NonFiniteArea(area.id));
            }
            if area.se.x <= area.nw.x || area.se.y <= area.nw.y {
                return Err(NavError::EmptyArea(area.id));
            }
        }
        let mut spot_ids = HashSet::new();
        for area in &self.areas {
            if area.hiding_spots.len() > MAX_SPOTS {
                return Err(NavError::TooManyHidingSpots(area.id));
            }
            for spot in &area.hiding_spots {
                if spot.id == 0 {
                    return Err(NavError::ZeroSpotId(area.id));
                }
                if !spot_ids.insert(spot.id) {
                    return Err(NavError::DuplicateSpotId(spot.id));
                }
            }
        }
        let mut ladder_ids = HashSet::new();
        for ladder in &self.ladders {
            if ladder.id == 0 {
                return Err(NavError::ZeroId);
            }
            if !ladder_ids.insert(ladder.id) {
                return Err(NavError::DuplicateLadderId(ladder.id));
            }
            let is_finite = ladder.top.is_finite() && ladder.bottom.is_finite();
            if !(is_finite && ladder.width.is_finite() && ladder.length.is_finite()) {
                return Err(NavError::NonFiniteLadder(ladder.id));
            }
        }

        let require = |from: u32, to: u32| {
            if area_ids.contains(&to) {
                Ok(())
            } else {
                Err(NavError::DanglingArea { from, to })
            }
        };
        // For fields where 0 means "none".
        let require_if_set = |from: u32, to: u32| match to {
            0 => Ok(()),
            _ => require(from, to),
        };

        for area in &self.areas {
            for &to in area.connections.iter().flatten() {
                require(area.id, to)?;
            }
            for &(to, _) in &area.visible {
                require(area.id, to)?;
            }
            require_if_set(area.id, area.inherit_visibility_from)?;
            if area.inherit_visibility_from == area.id {
                return Err(NavError::InheritsFromItself(area.id));
            }
            for encounter in &area.encounters {
                require(area.id, encounter.from_area)?;
                require(area.id, encounter.to_area)?;
                if encounter.spots.len() > MAX_SPOTS {
                    return Err(NavError::TooManyEncounterSpots(area.id));
                }
                for &SpotOrder { spot_id: spot, .. } in &encounter.spots {
                    if !spot_ids.contains(&spot) {
                        return Err(NavError::DanglingSpot {
                            area: area.id,
                            spot,
                        });
                    }
                }
            }
            for &ladder in area.ladders_up.iter().chain(&area.ladders_down) {
                if !ladder_ids.contains(&ladder) {
                    return Err(NavError::DanglingLadder {
                        area: area.id,
                        ladder,
                    });
                }
            }
        }
        for ladder in &self.ladders {
            for to in [
                ladder.top_forward,
                ladder.top_left,
                ladder.top_right,
                ladder.top_behind,
                ladder.bottom_area,
            ] {
                require_if_set(ladder.id, to)?;
            }
        }
        Ok(())
    }
}
