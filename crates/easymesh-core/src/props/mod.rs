//! The props of a map: models that stand in it.

mod lump;

use glam::Vec3;

pub(crate) use lump::read_static_props;

/// How a prop collides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropSolid {
    None,
    /// With the box around its model.
    BoundingBox,
    /// With its model's own collision shape.
    Collision,
}

/// A prop that is part of the map and can never move.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticProp {
    /// The path of its model, in lower case and with `/` separators.
    pub model: String,
    /// As stored, so not finite if the file is damaged. So are the angles.
    pub origin: Vec3,
    /// Pitch, yaw and roll in degrees.
    pub angles: Vec3,
    pub solid: PropSolid,
    /// 1.0 unless the map gives one.
    pub scale: f32,
}

/// The static props of a map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StaticProps {
    /// The version of their format, or 0 if the map has none.
    pub version: u16,
    pub props: Vec<StaticProp>,
    /// Why there are no `props` although the map has some, if their format is
    /// one that cannot be read.
    pub unsupported: Option<String>,
}
