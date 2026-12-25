//! Puts props among the brushes of the world.

use std::collections::BTreeMap;

use crate::content::{ContentError, ContentPath, SearchPath};
use crate::props::{
    box_to_brush, piece_to_brush, read_collision, read_model_header, ConvexPiece, Hull,
    ModelHeader, Placement, PropSolid, SkipReason,
};

use super::brush::Brush;
use super::{Owner, SolidBrush, CONTENTS_SOLID};

/// How much the props of a map may take, together. A small damaged file can ask
/// for any amount of each: many props can share a model, and a packed file can
/// be much larger than what it is packed into. Nothing here depends on time, so
/// the same map always gets the same props.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// Leaves room for tens of thousands of solid props with dozens of pieces.
    pub brushes: usize,
    /// A side takes 24 bytes, so this is 384 MB. With their bevels, pieces have
    /// about 10 sides if the prop is only turned about the vertical axis, and
    /// about 30 if it is tilted.
    pub sides: usize,
    /// In steps as in `conversion_work`, so that no map keeps this busy for much
    /// more than half a minute. A real piece counts for some twenty thousand, so
    /// real props run into the limit on brushes first.
    pub work: u64,
    /// Memory for the shapes of all the different models. Those of common props
    /// take some ten kilobytes each.
    pub shape_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            brushes: 1_000_000,
            sides: 16_000_000,
            work: 60_000_000_000,
            shape_bytes: 256 << 20,
        }
    }
}

/// The work of looking for a file in every source, some of which are folders.
const LOOKUP_WORK: u64 = 100_000;
/// The work of reading a byte of a file, which may be compressed.
const BYTE_WORK: u64 = 16;

/// Takes `amount` from `left`. If that is too little, the props stop there.
fn take<T: Copy + PartialOrd + std::ops::SubAssign>(
    left: &mut T,
    amount: T,
    what: &'static str,
) -> Result<(), Refusal> {
    if amount > *left {
        return Err(Refusal::Stop(what));
    }
    *left -= amount;
    Ok(())
}

/// Why a prop is not placed.
enum Refusal {
    Skip(SkipReason),
    /// Nor is any after it: the map needs more of this than is allowed.
    Stop(&'static str),
}

impl From<SkipReason> for Refusal {
    fn from(reason: SkipReason) -> Self {
        Refusal::Skip(reason)
    }
}

struct Model {
    path: ContentPath,
    header: Result<ModelHeader, SkipReason>,
    /// The pieces of its collision shape, once a prop has needed them.
    pieces: Option<Result<Vec<ConvexPiece>, SkipReason>>,
}

/// What a model looks like in one place, for props that repeat it exactly.
#[derive(Clone)]
struct Placed {
    /// Its first brush in the world, and how many there are.
    first: usize,
    count: usize,
    boxed: usize,
}

/// Model, whether it is a box, and the bits of origin, angles and scale.
type PlacedKey = (usize, bool, [u32; 7]);

pub(super) struct PropLoader<'a> {
    content: &'a SearchPath,
    /// What is left of them.
    limits: Limits,
    models: Vec<Model>,
    /// Position in `models`.
    numbers: BTreeMap<ContentPath, usize>,
    placed: BTreeMap<PlacedKey, Result<Placed, SkipReason>>,
    skipped: BTreeMap<(String, SkipReason), usize>,
    /// How many pieces were replaced by a box, counted for every prop.
    boxed_pieces: usize,
    /// What there was too much of, and how many props that leaves out.
    stopped: Option<(&'static str, usize)>,
}

/// What became of the props, but for how many were placed.
pub(super) struct Outcome {
    pub skipped: Vec<(String, SkipReason, usize)>,
    pub boxed_pieces: usize,
    pub warning: Option<String>,
}

impl<'a> PropLoader<'a> {
    pub fn new(content: &'a SearchPath, limits: Limits) -> PropLoader<'a> {
        PropLoader {
            content,
            limits,
            models: Vec::new(),
            numbers: BTreeMap::new(),
            placed: BTreeMap::new(),
            skipped: BTreeMap::new(),
            boxed_pieces: 0,
            stopped: None,
        }
    }

    /// Adds the brushes of a prop to `brushes`, or none if it cannot be placed.
    /// Returns whether it was. `brushes` must be the same list every time, and
    /// must keep what is added to it.
    pub fn place(
        &mut self,
        model: &str,
        solid: PropSolid,
        at: &Placement,
        owner: Option<Owner>,
        brushes: &mut Vec<SolidBrush>,
    ) -> bool {
        if let Some((_, left_out)) = &mut self.stopped {
            *left_out += 1;
            return false;
        }
        let first = brushes.len();
        let path = ContentPath::new(model);
        let refusal = match self.try_place(path.as_ref(), solid, at, owner, brushes) {
            Ok(boxed) => {
                self.boxed_pieces += boxed;
                return true;
            }
            Err(refusal) => refusal,
        };
        brushes.truncate(first);
        match refusal {
            Refusal::Skip(reason) => {
                let name = match &path {
                    Some(path) => path.as_str(),
                    None if model.is_empty() => "(no model given)",
                    None => model,
                };
                *self.skipped.entry((name.to_owned(), reason)).or_default() += 1;
            }
            Refusal::Stop(what) => self.stopped = Some((what, 1)),
        }
        false
    }

    pub fn finish(self) -> Outcome {
        let skipped = self.skipped.into_iter();
        Outcome {
            skipped: skipped.map(|((m, reason), n)| (m, reason, n)).collect(),
            boxed_pieces: self.boxed_pieces,
            warning: self.stopped.map(|(what, count)| {
                let props = if count == 1 { "prop was" } else { "props were" };
                format!(
                    "{count} {props} left out, because the props of this map need more {what} \
                     than is allowed"
                )
            }),
        }
    }

    /// Returns how many pieces became boxes.
    fn try_place(
        &mut self,
        path: Option<&ContentPath>,
        solid: PropSolid,
        at: &Placement,
        owner: Option<Owner>,
        brushes: &mut Vec<SolidBrush>,
    ) -> Result<usize, Refusal> {
        let path = path.ok_or(SkipReason::ModelNotFound)?;
        if !at.is_usable() {
            return Err(SkipReason::BadPlacement.into());
        }
        let model = self.model(path)?;
        let [x, y, z] = at.origin.to_array();
        let [pitch, yaw, roll] = at.angles.to_array();
        let bits = [x, y, z, pitch, yaw, roll, at.scale].map(f32::to_bits);
        let key = (model, solid == PropSolid::BoundingBox, bits);
        if let Some(known) = self.placed.get(&key) {
            let Placed {
                first,
                count,
                boxed,
            } = known.clone()?;
            for i in first..first + count {
                let brush = &brushes[i].brush;
                take_brush(&mut self.limits, brush)?;
                let brush = brush.clone();
                brushes.push(SolidBrush { brush, owner });
            }
            return Ok(boxed);
        }

        let first = brushes.len();
        let result = self.convert(model, solid, at, |brush| {
            brushes.push(SolidBrush { brush, owner });
        });
        let result = match result {
            Err(Refusal::Stop(what)) => return Err(Refusal::Stop(what)),
            Err(Refusal::Skip(reason)) => Err(reason),
            Ok(_) if brushes.len() == first => Err(SkipReason::NoUsablePieces),
            Ok(boxed) => Ok(Placed {
                first,
                count: brushes.len() - first,
                boxed,
            }),
        };
        self.placed.insert(key, result.clone());
        Ok(result?.boxed)
    }

    /// Hands over the brushes of a model and returns how many are only boxes
    /// around pieces.
    fn convert(
        &mut self,
        model: usize,
        solid: PropSolid,
        at: &Placement,
        mut add: impl FnMut(Brush),
    ) -> Result<usize, Refusal> {
        if solid == PropSolid::BoundingBox {
            let header = self.models[model].header.as_ref().map_err(Clone::clone)?;
            if let Some(brush) = box_to_brush(header.hull_min, header.hull_max, at, CONTENTS_SOLID)
            {
                take_brush(&mut self.limits, &brush)?;
                add(brush);
            }
            return Ok(0);
        }

        self.load_pieces(model)?;
        let pieces = match &self.models[model].pieces {
            Some(Ok(pieces)) => pieces,
            Some(Err(reason)) => return Err(reason.clone().into()),
            None => return Ok(0),
        };
        let mut boxed = 0;
        for piece in pieces {
            take(&mut self.limits.work, conversion_work(piece), "work")?;
            let Some(hull) = piece_to_brush(piece, at, CONTENTS_SOLID) else {
                continue;
            };
            boxed += usize::from(matches!(hull, Hull::Boxed(_)));
            let brush = hull.into_brush();
            take_brush(&mut self.limits, &brush)?;
            add(brush);
        }
        Ok(boxed)
    }

    /// The position of a model in `models`, whether or not it could be read.
    fn model(&mut self, path: &ContentPath) -> Result<usize, Refusal> {
        if let Some(&known) = self.numbers.get(path) {
            return Ok(known);
        }
        let header = match self.read(path, SkipReason::ModelNotFound) {
            Ok(bytes) => read_model_header(&bytes).map_err(SkipReason::ModelUnreadable),
            Err(Refusal::Skip(reason)) => Err(reason),
            Err(stop) => return Err(stop),
        };
        let number = self.models.len();
        self.models.push(Model {
            path: path.clone(),
            header,
            pieces: None,
        });
        self.numbers.insert(path.clone(), number);
        Ok(number)
    }

    /// Makes sure that `pieces` of a model is set.
    fn load_pieces(&mut self, model: usize) -> Result<(), Refusal> {
        if self.models[model].pieces.is_some() {
            return Ok(());
        }
        let pieces = match self.read_pieces(model) {
            Ok(pieces) => Ok(pieces),
            Err(Refusal::Skip(reason)) => Err(reason),
            Err(stop) => return Err(stop),
        };
        self.models[model].pieces = Some(pieces);
        Ok(())
    }

    fn read_pieces(&mut self, model: usize) -> Result<Vec<ConvexPiece>, Refusal> {
        let Model { path, header, .. } = &self.models[model];
        let checksum = header.as_ref().map_err(Clone::clone)?.checksum;
        let path = path.with_extension("phy");
        let bytes = self.read(&path, SkipReason::CollisionNotFound)?;
        let collision = read_collision(&bytes).map_err(SkipReason::CollisionUnreadable)?;
        if collision.checksum != checksum {
            return Err(SkipReason::ChecksumMismatch.into());
        }
        // The other solids belong to moving parts.
        let pieces = collision.solids.into_iter().next().unwrap_or_default();
        if pieces.is_empty() {
            return Err(SkipReason::NoUsablePieces.into());
        }
        let size = |p: &ConvexPiece| size_of_val(&p.points[..]) + size_of_val(&p.triangles[..]);
        let size = pieces.iter().map(size).sum();
        take(&mut self.limits.shape_bytes, size, "memory")?;
        Ok(pieces)
    }

    fn read(&mut self, path: &ContentPath, missing: SkipReason) -> Result<Vec<u8>, Refusal> {
        take(&mut self.limits.work, LOOKUP_WORK, "work")?;
        let unreadable = |error: ContentError| {
            SkipReason::ContentUnreadable(format!("{}: {error}", path.as_str()))
        };
        let (bytes, _) = self
            .content
            .read(path)
            .map_err(unreadable)?
            .ok_or(missing)?;
        take(
            &mut self.limits.work,
            bytes.len() as u64 * BYTE_WORK,
            "work",
        )?;
        Ok(bytes)
    }
}

fn take_brush(limits: &mut Limits, brush: &Brush) -> Result<(), Refusal> {
    take(&mut limits.brushes, 1, "collision brushes")?;
    take(&mut limits.sides, brush.sides.len(), "brush sides")
}

/// An upper limit of the steps that it takes to make a brush of a piece. A step
/// takes up to a third of a nanosecond, and real pieces need far fewer of them.
fn conversion_work(piece: &ConvexPiece) -> u64 {
    let points = piece.points.len() as u64;
    let triangles = piece.triangles.len() as u64;
    let faces = triangles.min(512);
    let edges = (3 * triangles).min(2_000);
    let sides = (7 * triangles).min(512);
    // To place the points, to find the faces among the triangles, to check that
    // those enclose the piece, and for the bevels of the edges.
    20 * points
        + triangles * faces
        + faces * points
        + faces * faces * faces / 6
        + 6 * edges * (sides + points)
}

#[cfg(test)]
mod tests {
    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{SolidOptions, World};
    use crate::content::map_search_path;
    use crate::props::{write_mdl, write_phy, LoadReport};
    use crate::testmaps::box_piece;

    const POST: &str = "models/post.mdl";

    /// Two pieces, so that limits can be hit in the middle of a prop.
    fn pieces() -> Vec<ConvexPiece> {
        let low = box_piece(vec3(-8., -8., 0.), vec3(8., 8., 32.));
        let high = box_piece(vec3(-8., -8., 32.), vec3(8., 8., 64.));
        vec![low, high]
    }

    /// `count` posts in a row, then the first one again as an entity.
    fn posts(count: usize) -> Bsp {
        let mut map = MapBuilder::new()
            .packed_file(POST, &write_mdl(Vec3::ZERO, Vec3::ONE, 5))
            .packed_file("models/post.phy", &write_phy(5, &[pieces()]));
        for i in 0..count {
            let origin = vec3(100.0 * i as f32, 0., 0.);
            map = map.static_prop(POST, origin, Vec3::ZERO, 6);
        }
        let again = [
            ("classname", "prop_dynamic"),
            ("model", POST),
            ("solid", "6"),
        ];
        Bsp::parse(&map.entity(&again).build()).unwrap()
    }

    fn load(bsp: &Bsp, limits: Limits) -> (World, LoadReport) {
        let (content, warning) = map_search_path(bsp, SearchPath::default());
        assert_eq!(warning, None);
        let options = SolidOptions {
            dynamic_props: true,
            ..SolidOptions::default()
        };
        World::with_limits(bsp, &content, &options, limits)
    }

    fn placed(report: &LoadReport) -> (usize, usize) {
        (report.static_props, report.dynamic_props)
    }

    #[test]
    fn props_stop_at_every_limit() {
        let bsp = posts(3);
        let all = Limits::default();
        let (world, report) = load(&bsp, all);
        assert_eq!((placed(&report), world.brushes.len()), ((3, 1), 8));
        assert!(report.warnings.is_empty() && report.skipped.is_empty());
        assert!(world.brushes.iter().all(|b| b.brush.sides.len() == 6));

        // Each allows one prop and a part of the next.
        let model = write_mdl(Vec3::ZERO, Vec3::ONE, 5).len() + write_phy(5, &[pieces()]).len();
        let loading = 2 * LOOKUP_WORK + model as u64 * BYTE_WORK;
        let piece = conversion_work(&pieces()[0]);
        let work = loading + 3 * piece;
        for (limits, what) in [
            (Limits { brushes: 3, ..all }, "collision brushes"),
            (Limits { sides: 23, ..all }, "brush sides"),
            (Limits { work, ..all }, "work"),
        ] {
            let (world, report) = load(&bsp, limits);
            assert_eq!((placed(&report), world.brushes.len()), ((1, 0), 2));
            assert!(report.skipped.is_empty(), "{what}");
            let expected = format!(
                "3 props were left out, because the props of this map need more {what} than is \
                 allowed"
            );
            assert_eq!(report.warnings, [expected]);
        }

        // These stop before the first one.
        let memory = 2 * (8 * 12 + 12 * 6);
        for limits in [
            Limits {
                shape_bytes: memory - 1,
                ..all
            },
            Limits { work: 0, ..all },
            Limits {
                work: 2 * LOOKUP_WORK,
                ..all
            },
        ] {
            let (world, report) = load(&bsp, limits);
            assert_eq!((placed(&report), world.brushes.len()), ((0, 0), 0));
            assert!(report.warnings[0].starts_with("4 props were left out"));
        }
        let enough = Limits {
            shape_bytes: memory,
            ..all
        };
        assert_eq!(placed(&load(&bsp, enough).1), (3, 1));
    }

    #[test]
    fn exactly_the_limit_is_allowed() {
        let bsp = posts(3);
        let limits = Limits {
            brushes: 8,
            sides: 48,
            ..Limits::default()
        };
        let (_, report) = load(&bsp, limits);
        assert_eq!((placed(&report), report.warnings), ((3, 1), vec![]));
    }

    /// The entity repeats the first static prop, which takes no work.
    #[test]
    fn a_repeated_prop_is_converted_once() {
        let bsp = posts(1);
        let model = write_mdl(Vec3::ZERO, Vec3::ONE, 5).len() + write_phy(5, &[pieces()]).len();
        let conversion: u64 = pieces().iter().map(conversion_work).sum();
        let limits = Limits {
            work: 2 * LOOKUP_WORK + model as u64 * BYTE_WORK + conversion,
            ..Limits::default()
        };
        let (world, report) = load(&bsp, limits);
        assert_eq!((placed(&report), report.warnings), ((1, 1), vec![]));
        let owners: Vec<_> = world
            .brushes
            .iter()
            .map(|b| b.owner.map(|o| o.entity))
            .collect();
        assert_eq!(owners, [None, None, Some(1), Some(1)]);
        let bounds = |i: usize| (world.brushes[i].brush.mins, world.brushes[i].brush.maxs);
        assert_eq!((bounds(0), bounds(1)), (bounds(2), bounds(3)));
    }
}
