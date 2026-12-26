//! Puts props among the brushes of the world.

use std::collections::BTreeMap;

use crate::content::{ContentPath, SearchPath};
use crate::props::{
    box_to_brush, piece_to_brush, read_collision, read_model_header, ConvexPiece, Hull,
    ModelHeader, ModelOutcome, ModelResult, Placement, PropKind, PropSolid, SkipReason,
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
    /// In steps as in `conversion_work`, for converting pieces and for files that
    /// can be read. All of it takes about half a minute. What a file costs that
    /// turns out unreadable cannot be known, so that is not in here: see
    /// `MAX_FAILED_READS`, which can add about a minute. A real piece counts for
    /// some twenty thousand, so real props run into the limit on brushes first.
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

/// How often a source may fail to deliver a file that it has. After that, no
/// source is asked for any more files.
///
/// A small damaged archive can have thousands of files that each unpack to
/// `MAX_CONTENT_FILE` before the damage shows, which takes about a second, and a
/// source does not tell how far it got. So this alone limits the time for them,
/// to that of 64 such files. Archives that are in order never fail, and one that
/// fails this often has little to offer.
const MAX_FAILED_READS: usize = 64;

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
    /// Its files were not looked for, after `MAX_FAILED_READS`.
    Unresolved,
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
    /// The source of the model file, if it was read.
    source: Option<String>,
    /// Whether parts of `pieces` are missing.
    damaged: bool,
}

/// How a prop ended up, as far as it tells entries of the report apart.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Fate {
    Loaded { bounding_box: bool },
    Skipped(SkipReason),
    LeftOut,
}

/// The props with one model, kind and fate.
#[derive(Default)]
struct Tally {
    placements: usize,
    /// The most of any of them.
    pieces: usize,
    boxed: usize,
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
    tallies: BTreeMap<(String, PropKind, Fate), Tally>,
    /// How many pieces were replaced by a box, counted for every prop.
    boxed_pieces: usize,
    /// What there was too much of, and how many props that leaves out.
    stopped: Option<(&'static str, usize)>,
    /// How often a source has failed, at most `MAX_FAILED_READS`.
    failed_reads: usize,
    /// How many props are left out because of that.
    unresolved: usize,
    /// How many models are used although parts of their shape are missing.
    damaged_models: usize,
}

/// What became of the props, but for how many were placed.
pub(super) struct Outcome {
    pub skipped: Vec<(String, SkipReason, usize)>,
    pub left_out: usize,
    pub boxed_pieces: usize,
    pub damaged_models: usize,
    pub warnings: Vec<String>,
    pub models: Vec<ModelOutcome>,
}

impl<'a> PropLoader<'a> {
    pub fn new(content: &'a SearchPath, limits: Limits) -> PropLoader<'a> {
        PropLoader {
            content,
            limits,
            models: Vec::new(),
            numbers: BTreeMap::new(),
            placed: BTreeMap::new(),
            tallies: BTreeMap::new(),
            boxed_pieces: 0,
            stopped: None,
            failed_reads: 0,
            unresolved: 0,
            damaged_models: 0,
        }
    }

    /// Adds the brushes of a prop to `brushes`, or none if it cannot be placed.
    /// Returns whether it was. `brushes` must be the same list every time, and
    /// must keep what is added to it.
    pub fn place(
        &mut self,
        model: &str,
        kind: PropKind,
        solid: PropSolid,
        at: &Placement,
        owner: Option<Owner>,
        brushes: &mut Vec<SolidBrush>,
    ) -> bool {
        let first = brushes.len();
        let path = ContentPath::new(model);
        let name = match &path {
            Some(path) => path.as_str(),
            None if model.is_empty() => "(no model given)",
            None => model,
        };
        if let Some((_, left_out)) = &mut self.stopped {
            *left_out += 1;
            self.tally(name, kind, Fate::LeftOut);
            return false;
        }
        let refusal = match self.try_place(path.as_ref(), solid, at, owner, brushes) {
            Ok(boxed) => {
                self.boxed_pieces += boxed;
                let bounding_box = solid == PropSolid::BoundingBox;
                let tally = self.tally(name, kind, Fate::Loaded { bounding_box });
                tally.pieces = tally.pieces.max(brushes.len() - first);
                tally.boxed = tally.boxed.max(boxed);
                return true;
            }
            Err(refusal) => refusal,
        };
        brushes.truncate(first);
        let fate = match refusal {
            Refusal::Skip(reason) => Fate::Skipped(reason),
            Refusal::Stop(what) => {
                self.stopped = Some((what, 1));
                Fate::LeftOut
            }
            Refusal::Unresolved => {
                self.unresolved += 1;
                Fate::LeftOut
            }
        };
        self.tally(name, kind, fate);
        false
    }

    /// Counts a prop.
    fn tally(&mut self, name: &str, kind: PropKind, fate: Fate) -> &mut Tally {
        let tally = self.tallies.entry((name.to_owned(), kind, fate));
        let tally = tally.or_default();
        tally.placements += 1;
        tally
    }

    pub fn finish(self) -> Outcome {
        let mut warnings = Vec::new();
        if self.damaged_models > 0 {
            warnings.push(match self.damaged_models {
                1 => "parts of the collision shape of 1 model are missing or damaged".to_owned(),
                n => format!("parts of the collision shapes of {n} models are missing or damaged"),
            });
        }
        let props_were = |count| match count {
            1 => "1 prop was".to_owned(),
            n => format!("{n} props were"),
        };
        if self.unresolved > 0 {
            warnings.push(format!(
                "{} left out, because {MAX_FAILED_READS} files with models could not be read \
                 and no more were tried",
                props_were(self.unresolved)
            ));
        }
        if let Some((what, count)) = self.stopped {
            warnings.push(format!(
                "{} left out, because the props of this map need more {what} than is allowed",
                props_were(count)
            ));
        }
        let mut skipped: BTreeMap<(String, SkipReason), usize> = BTreeMap::new();
        let mut models = Vec::new();
        for ((name, kind, fate), tally) in self.tallies {
            let known = ContentPath::new(&name)
                .and_then(|path| self.numbers.get(&path))
                .map(|&number| &self.models[number]);
            let result = match fate {
                Fate::Loaded { bounding_box } => ModelResult::Loaded {
                    pieces: tally.pieces,
                    boxed: tally.boxed,
                    damaged: !bounding_box && known.is_some_and(|m| m.damaged),
                    bounding_box,
                },
                Fate::Skipped(reason) => {
                    let key = (name.clone(), reason.clone());
                    *skipped.entry(key).or_default() += tally.placements;
                    ModelResult::Skipped(reason)
                }
                Fate::LeftOut => ModelResult::LeftOut,
            };
            models.push(ModelOutcome {
                source: known.and_then(|m| m.source.clone()),
                model: name,
                kind,
                placements: tally.placements,
                result,
            });
        }
        let skipped = skipped.into_iter();
        Outcome {
            skipped: skipped.map(|((m, reason), n)| (m, reason, n)).collect(),
            models,
            left_out: self.unresolved + self.stopped.map_or(0, |(_, count)| count),
            boxed_pieces: self.boxed_pieces,
            damaged_models: self.damaged_models,
            warnings,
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
            Err(Refusal::Skip(reason)) => Err(reason),
            Err(other) => return Err(other),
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
        let mut source = None;
        let header = match self.read(path, SkipReason::ModelNotFound) {
            Ok((bytes, name)) => {
                source = Some(name.to_owned());
                read_model_header(&bytes).map_err(SkipReason::ModelUnreadable)
            }
            Err(Refusal::Skip(reason)) => Err(reason),
            Err(other) => return Err(other),
        };
        let number = self.models.len();
        self.models.push(Model {
            path: path.clone(),
            header,
            pieces: None,
            source,
            damaged: false,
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
            Err(other) => return Err(other),
        };
        self.models[model].pieces = Some(pieces);
        Ok(())
    }

    fn read_pieces(&mut self, model: usize) -> Result<Vec<ConvexPiece>, Refusal> {
        let Model { path, header, .. } = &self.models[model];
        let checksum = header.as_ref().map_err(Clone::clone)?.checksum;
        let path = path.with_extension("phy");
        let (bytes, _) = self.read(&path, SkipReason::CollisionNotFound)?;
        let collision = read_collision(&bytes).map_err(SkipReason::CollisionUnreadable)?;
        if collision.checksum != checksum {
            return Err(SkipReason::ChecksumMismatch.into());
        }
        let is_damaged = collision.partly_read_solids > 0 || collision.dropped_pieces > 0;
        // Only solid 0 is used. The others belong to moving parts: a prop_dynamic
        // whose model has several collides in the engine with a separate entity
        // for each, which follows a bone. That is not done here. It concerns only
        // props that are off by default.
        let pieces = collision.solids.into_iter().next().unwrap_or_default();
        if pieces.is_empty() {
            return Err(SkipReason::NoUsablePieces.into());
        }
        let size = |p: &ConvexPiece| size_of_val(&p.points[..]) + size_of_val(&p.triangles[..]);
        let size = pieces.iter().map(size).sum();
        take(&mut self.limits.shape_bytes, size, "memory")?;
        self.damaged_models += usize::from(is_damaged);
        self.models[model].damaged = is_damaged;
        Ok(pieces)
    }

    /// Like `SearchPath::read`, but counts every source that fails, even if a
    /// later one has the file. Returns the name of the source too.
    fn read(
        &mut self,
        path: &ContentPath,
        missing: SkipReason,
    ) -> Result<(Vec<u8>, &'a str), Refusal> {
        take(&mut self.limits.work, LOOKUP_WORK, "work")?;
        let mut first_error = None;
        for source in self.content.sources() {
            if self.failed_reads == MAX_FAILED_READS {
                return Err(Refusal::Unresolved);
            }
            match source.read(path) {
                Ok(Some(bytes)) => {
                    let work = bytes.len() as u64 * BYTE_WORK;
                    take(&mut self.limits.work, work, "work")?;
                    return Ok((bytes, source.name()));
                }
                Ok(None) => {}
                Err(error) => {
                    self.failed_reads += 1;
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(Refusal::Skip(match first_error {
            Some(error) => SkipReason::ContentUnreadable(format!("{}: {error}", path.as_str())),
            None => missing,
        }))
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{SolidOptions, World};
    use crate::content::{map_search_path, ContentError, Source};
    use crate::props::{write_mdl, write_phy, LoadReport, ModelResult};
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
        let (content, warning) = map_search_path(bsp, &SearchPath::default());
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
            assert_eq!(report.left_out, 3);
            let listed = |wanted: fn(&ModelResult) -> bool| -> usize {
                let models = report.models.iter().filter(|m| wanted(&m.result));
                models.map(|m| m.placements).sum()
            };
            assert_eq!(listed(|r| *r == ModelResult::LeftOut), 3);
            assert_eq!(listed(|r| matches!(r, ModelResult::Loaded { .. })), 1);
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

    /// Fails for models whose name has `broken`, and lacks all others.
    struct Damaged(Arc<AtomicUsize>);

    impl Source for Damaged {
        fn name(&self) -> &str {
            "damaged"
        }

        fn contains(&self, path: &ContentPath) -> bool {
            path.as_str().contains("broken")
        }

        fn read_limited(
            &self,
            path: &ContentPath,
            _: u64,
        ) -> Result<Option<Vec<u8>>, ContentError> {
            if !self.contains(path) {
                return Ok(None);
            }
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(ContentError::Corrupt {
                source_name: "damaged".to_owned(),
                what: "bad entry",
            })
        }

        fn list(&self, _: &str, _: &str) -> Vec<ContentPath> {
            Vec::new()
        }
    }

    /// Has every file: a post for every model.
    struct Complete;

    impl Source for Complete {
        fn name(&self) -> &str {
            "complete"
        }

        fn contains(&self, _: &ContentPath) -> bool {
            true
        }

        fn read_limited(
            &self,
            path: &ContentPath,
            _: u64,
        ) -> Result<Option<Vec<u8>>, ContentError> {
            Ok(Some(if path.as_str().ends_with(".phy") {
                write_phy(5, &[pieces()])
            } else {
                write_mdl(Vec3::ZERO, Vec3::ONE, 5)
            }))
        }

        fn list(&self, _: &str, _: &str) -> Vec<ContentPath> {
            Vec::new()
        }
    }

    /// A good model, then `count` different broken ones, then the good one again
    /// and one that was not used before. Returns how often a read failed too.
    fn with_broken(count: usize, complete: bool) -> (LoadReport, usize) {
        let mut map = MapBuilder::new()
            .packed_file(POST, &write_mdl(Vec3::ZERO, Vec3::ONE, 5))
            .packed_file("models/post.phy", &write_phy(5, &[pieces()]))
            .static_prop(POST, Vec3::ZERO, Vec3::ZERO, 6);
        for i in 0..count {
            let name = format!("models/broken{i}.mdl");
            map = map.static_prop(&name, Vec3::ZERO, Vec3::ZERO, 6);
        }
        map = map.static_prop(POST, Vec3::ONE, Vec3::ZERO, 6).static_prop(
            "models/new.mdl",
            Vec3::ONE,
            Vec3::ZERO,
            6,
        );
        let bsp = Bsp::parse(&map.build()).unwrap();

        let failures = Arc::new(AtomicUsize::new(0));
        let mut rest = SearchPath::default();
        rest.push(Arc::new(Damaged(failures.clone())) as Arc<dyn Source>);
        if complete {
            rest.push(Arc::new(Complete) as Arc<dyn Source>);
        }
        let (content, _) = map_search_path(&bsp, &rest);
        let (_, report) = World::from_bsp_with_content(&bsp, &content, &SolidOptions::default());
        (report, failures.load(Ordering::Relaxed))
    }

    fn skipped(report: &LoadReport) -> usize {
        report.skipped.iter().map(|(.., n)| n).sum()
    }

    #[test]
    fn models_are_no_longer_tried_after_too_many_failed_reads() {
        let (report, failures) = with_broken(300, false);
        assert_eq!(failures, MAX_FAILED_READS);
        // The good model was there already, so it can still be used.
        assert_eq!(report.static_props, 2);
        assert_eq!(skipped(&report), MAX_FAILED_READS);
        let unreadable = |r: &SkipReason| matches!(r, SkipReason::ContentUnreadable(_));
        assert!(report.skipped.iter().all(|(_, r, _)| unreadable(r)));
        assert_eq!(report.left_out, 300 - MAX_FAILED_READS + 1);
        assert_eq!(
            report.warnings,
            [
                "237 props were left out, because 64 files with models could not be read and no \
                 more were tried"
            ]
        );
    }

    #[test]
    fn a_few_failed_reads_leave_nothing_out() {
        let (report, failures) = with_broken(MAX_FAILED_READS - 1, false);
        assert_eq!(failures, MAX_FAILED_READS - 1);
        // The new model is missing.
        assert_eq!(skipped(&report), MAX_FAILED_READS);
        assert_eq!((report.static_props, report.left_out), (2, 0));
        assert!(report.warnings.is_empty());
    }

    /// Each broken model takes two failed reads, one for each of its files. The
    /// last one allowed is final: no other source is asked for that file.
    #[test]
    fn failures_count_even_if_another_source_has_the_file() {
        let (report, failures) = with_broken(300, true);
        assert_eq!(failures, MAX_FAILED_READS);
        assert!(report.skipped.is_empty());
        assert_eq!(report.static_props, 2 + MAX_FAILED_READS / 2 - 1);
        assert_eq!(report.left_out, 300 - MAX_FAILED_READS / 2 + 2);
        assert_eq!(report.warnings.len(), 1);

        let (report, _) = with_broken(MAX_FAILED_READS / 2 - 1, true);
        assert_eq!((report.left_out, skipped(&report)), (0, 0));
        assert!(report.warnings.is_empty());
    }
}
