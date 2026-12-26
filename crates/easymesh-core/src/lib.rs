//! Turns Source engine `.bsp` maps into Garry's Mod `.nav` files.

pub mod bsp;
mod bytes;
pub mod collision;
pub mod content;
pub mod gen;
pub mod load;
mod lzma;
pub mod maps;
pub mod nav;
pub mod props;
pub mod save;
pub mod steam;

#[cfg(any(test, feature = "test-support"))]
pub mod testmaps;

pub use bsp::{Bsp, BspError, VisData};
pub use collision::{SolidOptions, World};
pub use content::{map_search_path, SearchPath};
pub use gen::{
    generate, AnalysisOptions, GenControl, GenError, GenOptions, GenOutput, HullOptions, NoControl,
    Phase, Progress, Stats,
};
pub use load::{Cancelled, LoadControl, LoadStep, NoLoadControl};
pub use nav::{read_nav, write_nav, Dir, NavArea, NavAttr, NavError, NavLadder, NavMesh};
pub use props::{LoadReport, ModelOutcome, ModelResult, PropError, PropKind, SkipReason};
