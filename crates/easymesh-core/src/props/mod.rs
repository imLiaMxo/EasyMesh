//! The props of a map: models that stand in it.

mod hull;
mod lump;
mod mdl;
mod phy;

use glam::Vec3;

pub use hull::{angle_matrix, box_to_brush, piece_to_brush, Hull, Placement};
pub(crate) use hull::{MAX_EDGES, MAX_SIDES};
pub(crate) use lump::{read_static_props, unreadable_static_props};
#[cfg(any(test, feature = "test-support"))]
pub use mdl::write_mdl;
pub use mdl::{read_model_header, ModelHeader};
#[cfg(any(test, feature = "test-support"))]
pub use phy::write_phy;
pub use phy::{read_collision, Collision, ConvexPiece};

/// Why a model or its collision shape could not be read.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropError {
    #[error("not a model file")]
    NotAModel,
    #[error("unsupported model version {0}")]
    UnsupportedModelVersion(i32),
    /// A corner of one of the model's boxes is not a finite number.
    #[error("the model's bounds are not finite")]
    BadBounds,
    #[error("the file is cut short or refers past its end")]
    Truncated,
    #[error("not a collision file")]
    NotCollision,
    /// Holds what is wrong with it.
    #[error("unsupported collision data: {0}")]
    UnsupportedCollision(&'static str),
    /// Holds what there is too much of.
    #[error("more {0} than any model needs")]
    TooMany(&'static str),
}

/// Why a prop is not in the collision world although it should be.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkipReason {
    #[error("the model was not found")]
    ModelNotFound,
    #[error("the model could not be read: {0}")]
    ModelUnreadable(PropError),
    #[error("the model has no collision file")]
    CollisionNotFound,
    #[error("the collision file could not be read: {0}")]
    CollisionUnreadable(PropError),
    #[error("the collision file belongs to another version of the model")]
    ChecksumMismatch,
    #[error("no usable collision pieces")]
    NoUsablePieces,
    /// The model or collision file is there, but the folder or archive that has
    /// it could not deliver it, or failed so often before that it was not asked.
    /// Holds which file and why.
    #[error("{0}")]
    ContentUnreadable(String),
    #[error("its position, angles or scale are not usable")]
    BadPlacement,
}

/// The kind of a prop, which decides the option that it takes to collide with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropKind {
    Static,
    /// Fixed props that are entities, and doors.
    Dynamic,
    Loose,
}

/// What became of the props that show one model, are of one kind and ended up
/// the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOutcome {
    /// As in `LoadReport::skipped`.
    pub model: String,
    pub kind: PropKind,
    /// How many props this is about.
    pub placements: usize,
    pub result: ModelResult,
    /// The source that the model file was read from; `None` if it was not read.
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelResult {
    /// The props are in the world.
    Loaded {
        /// The collision brushes of a prop. If props differ in this or in
        /// `boxed`, the largest number is given.
        pieces: usize,
        /// How many of those are only the box around their piece.
        boxed: usize,
        /// Parts of the collision file could not be read.
        damaged: bool,
        /// They collide with the box around the model, so their collision file
        /// was not read.
        bounding_box: bool,
    },
    Skipped(SkipReason),
    /// A limit was reached, which a warning explains.
    LeftOut,
}

/// What became of the props when a map's collision world was made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadReport {
    /// How many props are in the world, by kind. Nothing counts the solid props
    /// of a kind that the options leave out, since nothing is wrong with them.
    pub static_props: usize,
    /// Fixed props that are entities, and doors.
    pub dynamic_props: usize,
    pub loose_props: usize,
    /// Models, why props with them are not in the world, and how many there are.
    /// In order of model, then reason. Props that were not asked for or are not
    /// solid are not in here, nor are those in `left_out`.
    pub skipped: Vec<(String, SkipReason, usize)>,
    /// How many more props are not in the world because a limit was reached,
    /// which a warning explains.
    pub left_out: usize,
    /// How many collision pieces in the world are only the box around the piece.
    pub boxed_pieces: usize,
    /// How many of the models in use have a collision file of which parts could
    /// not be read or are not solid shapes. Their props are in the world, with
    /// what is left.
    pub damaged_models: usize,
    /// Things that concern the props as a whole, for the user to read.
    pub warnings: Vec<String>,
    /// Every prop that was to be in the world, placed or not. In order of model,
    /// then kind.
    pub models: Vec<ModelOutcome>,
}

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
    /// The version of their format, or 0 if the map has none or it could not be
    /// read.
    pub version: u16,
    pub props: Vec<StaticProp>,
    /// Why the props of the map could not be read, in which case there are no
    /// `props`: they are damaged, or in a format that is not supported. The map
    /// is used without them, so this has to be shown to the user.
    pub unsupported: Option<String>,
}
