//! What a box hits when it moves through the map.

use glam::Vec3;

use crate::bsp::{Bsp, BspBrushSide, Entity};
use crate::content::SearchPath;
use crate::load::{self, Cancelled, LoadControl, LoadStep, NoLoadControl};
use crate::props::{LoadReport, Placement, PropKind, PropSolid, StaticProp};

use brush::{Brush, BrushSide};
use disp::DispMesh;
use entities::{classify, classify_prop, is_see_through, EntitySolidity, PropRole};
use index::{Candidates, Index, Sweep};
use props::{Limits, PropLoader};

pub mod brush;
pub mod disp;
mod entities;
mod index;
mod props;
#[cfg(test)]
mod sweep_tests;

pub use entities::WalkClass;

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
    /// Index of the entity that was hit; `None` for the world and static props.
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

pub const WALK_THRU_PROP_DOORS: u8 = 0x01;
pub const WALK_THRU_FUNC_DOORS: u8 = 0x02;
pub const WALK_THRU_BREAKABLES: u8 = 0x04;
pub const WALK_THRU_TOGGLE_BRUSHES: u8 = 0x08;
pub const WALK_THRU_EVERYTHING: u8 = 0x0f;

/// Which solid entities a trace passes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceFilter {
    None,
    /// Skips the entities whose class is among these `WALK_THRU_` flags.
    WalkThru(u8),
    /// Skips everything `WalkThru(WALK_THRU_EVERYTHING)` does, and every
    /// `func_breakable`, even one that cannot be broken.
    Ground,
}

/// What counts as solid when a map is loaded.
#[derive(Clone, Debug)]
pub struct SolidOptions {
    /// Doors, moving platforms and other brushes that belong to entities.
    pub brush_entities: bool,
    /// Props that are part of the map itself.
    pub static_props: bool,
    /// Props that are entities but stay where they are, and doors made of props.
    /// Off by default: Valve's generator explores a map as if props that are
    /// entities were not there, so this goes beyond what the game does.
    pub dynamic_props: bool,
    /// Props that can be pushed around. Off by default, and beyond what the game
    /// does, like `dynamic_props`.
    pub loose_props: bool,
}

impl Default for SolidOptions {
    fn default() -> Self {
        SolidOptions {
            brush_entities: true,
            static_props: true,
            dynamic_props: false,
            loose_props: false,
        }
    }
}

/// The entity a brush belongs to.
#[derive(Clone, Copy, Debug)]
struct Owner {
    entity: u32,
    /// The `WALK_THRU_` flag that lets traces through; 0 if none does.
    walk_thru: u8,
    /// Is a `func_breakable`.
    breakable: bool,
    /// Is not drawn as solid. Only traces that stop at windows stop at it.
    see_through: bool,
}

#[derive(Clone, Debug)]
struct SolidBrush {
    brush: Brush,
    /// `None` for the world and static props.
    owner: Option<Owner>,
}

#[derive(Clone, Copy, Debug)]
struct DispTriangle {
    mesh: u32,
    triangle: u32,
}

/// What a number in the index stands for.
enum Primitive<'a> {
    Brush(&'a SolidBrush),
    Triangle(DispTriangle),
}

/// The box around the brushes of an entity, be it a prop or made of brushes.
#[derive(Clone, Copy, Debug)]
struct EntityBounds {
    entity: u32,
    mins: Vec3,
    maxs: Vec3,
}

/// Everything solid in a map.
///
/// Brushes and displacement triangles share one numbering: world brushes, then
/// triangles, then static props, then entities, be they props or made of
/// brushes, each in file order. Traces test them in that order, so the lower
/// number wins when two are hit at the same moment. The engine too traces the
/// world, displacements included, before the entities.
#[derive(Clone, Debug)]
pub struct World {
    /// The world's, then those of static props, then those of entities.
    brushes: Vec<SolidBrush>,
    /// How many of `brushes`, from the front, are the world's.
    world_brushes: usize,
    meshes: Vec<DispMesh>,
    triangles: Vec<DispTriangle>,
    entity_bounds: Vec<EntityBounds>,
    /// The box around everything; zero if there is nothing.
    bounds: (Vec3, Vec3),
    index: Index,
}

/// How much larger the boxes in the index are than what they hold. The bounds
/// of a brush come from its corners, which on a shallow slope can be rounded to
/// a place a little inside its planes. Traces go by the planes, so without this
/// they would never get to try a brush that they just touch.
const INDEX_PADDING: f32 = 0.0625;

/// Brush models name brushes, and brushes name sides, so a small file can
/// repeat the same sides without end. This many may be repeated, which is as
/// many as the engine allows a map in total; brushes after that are left out.
const MAX_SHARED_SIDES: usize = 655_360;

impl World {
    /// Has no props: those need models, which are not in the map file. Brushes
    /// that are broken, meaning that their sides enclose nothing, are left out.
    pub fn from_bsp(bsp: &Bsp, options: &SolidOptions) -> World {
        load::uncancelled(World::build(bsp, options, None, &mut NoLoadControl)).0
    }

    /// Like `from_bsp`, but with the props whose models are in `content`. See
    /// [`map_search_path`](crate::content::map_search_path) for the models that
    /// come with the map. A prop that cannot be placed is only reported.
    pub fn from_bsp_with_content(
        bsp: &Bsp,
        content: &SearchPath,
        options: &SolidOptions,
    ) -> (World, LoadReport) {
        load::uncancelled(World::from_bsp_with_content_ctl(
            bsp,
            content,
            options,
            &mut NoLoadControl,
        ))
    }

    /// [`World::from_bsp_with_content`], which tells `ctl` how many of the props
    /// are done and can be cancelled by it between them.
    pub fn from_bsp_with_content_ctl(
        bsp: &Bsp,
        content: &SearchPath,
        options: &SolidOptions,
        ctl: &mut dyn LoadControl,
    ) -> Result<(World, LoadReport), Cancelled> {
        World::with_limits(bsp, content, options, Limits::default(), ctl)
    }

    fn with_limits(
        bsp: &Bsp,
        content: &SearchPath,
        options: &SolidOptions,
        limits: Limits,
        ctl: &mut dyn LoadControl,
    ) -> Result<(World, LoadReport), Cancelled> {
        World::build(bsp, options, Some(PropLoader::new(content, limits)), ctl)
    }

    fn build(
        bsp: &Bsp,
        options: &SolidOptions,
        props: Option<PropLoader>,
        ctl: &mut dyn LoadControl,
    ) -> Result<(World, LoadReport), Cancelled> {
        let total = match &props {
            Some(_) => count_props(bsp, options),
            None => 0,
        };
        let mut loader = BrushLoader {
            bsp,
            sides_left: bsp.brush_sides.len() + MAX_SHARED_SIDES,
            brushes: Vec::new(),
            entity_bounds: Vec::new(),
            props,
            report: LoadReport::default(),
            progress: PropProgress {
                ctl,
                done: 0,
                total,
            },
        };
        loader.progress.report()?;
        loader.add_model(0, Vec3::ZERO, None);
        let world_brushes = loader.brushes.len();
        if options.static_props {
            loader.add_static_props()?;
        }
        loader.add_entities(options)?;
        let BrushLoader {
            brushes,
            entity_bounds,
            props,
            mut report,
            ..
        } = loader;
        if let Some(outcome) = props.map(PropLoader::finish) {
            report.skipped = outcome.skipped;
            report.left_out = outcome.left_out;
            report.boxed_pieces = outcome.boxed_pieces;
            report.damaged_models = outcome.damaged_models;
            report.warnings.extend(outcome.warnings);
            report.models = outcome.models;
        }

        let meshes: Vec<_> = bsp
            .displacements
            .iter()
            .filter_map(DispMesh::from_bsp)
            .collect();
        let mut triangles = Vec::new();
        let box_of = |b: &SolidBrush| (b.brush.mins, b.brush.maxs);
        let mut boxes: Vec<_> = brushes[..world_brushes].iter().map(box_of).collect();
        for (mesh, disp) in meshes.iter().enumerate() {
            for (triangle, &[a, b, c]) in disp.triangles().iter().enumerate() {
                triangles.push(DispTriangle {
                    mesh: mesh as u32,
                    triangle: triangle as u32,
                });
                boxes.push((a.min(b).min(c), a.max(b).max(c)));
            }
        }
        boxes.extend(brushes[world_brushes..].iter().map(box_of));
        let bounds = box_around(boxes.iter().copied()).unwrap_or_default();
        for (mins, maxs) in &mut boxes {
            *mins -= INDEX_PADDING;
            *maxs += INDEX_PADDING;
        }
        let mut world = World {
            brushes,
            world_brushes,
            meshes,
            triangles,
            entity_bounds,
            bounds,
            index: Index::new(&[], |_| true),
        };
        world.index = Index::new(&boxes, |id| match world.primitive(id as usize) {
            Primitive::Brush(b) => {
                let (mins, maxs) = boxes[id as usize];
                b.brush.has_sides_within(mins, maxs)
            }
            // Its test always covers the axes.
            Primitive::Triangle(_) => true,
        });
        Ok((world, report))
    }

    /// Moves the box `mins..maxs` from `start` to `end` until it touches
    /// something whose contents are in `mask`. If `start` equals `end`, this
    /// tests whether the box fits there.
    pub fn trace_hull(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        filter: TraceFilter,
    ) -> Trace {
        let (low, high) = box_around_sweep(start, end, mins, maxs);
        let wanted = |id| self.blocks(id as usize, mask, filter);
        let candidates = match Sweep::new(start, end, mins, maxs) {
            Some(sweep) => self.index.candidates_along(&sweep, low, high, wanted),
            None => self.index.candidates(low, high, wanted),
        };
        self.trace_candidates(&candidates, start, end, mins, maxs)
    }

    /// What the box does among `candidates`, which have to include everything
    /// that it can hit or start in.
    fn trace_candidates(
        &self,
        candidates: &Candidates,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
    ) -> Trace {
        let mut trace = Trace::miss(end);
        for &id in candidates.as_slice() {
            self.sweep_against(id as usize, start, end, mins, maxs, &mut trace);
        }
        trace
    }

    /// Records in `trace` what the box does at `id`, which must come from the
    /// index.
    fn sweep_against(
        &self,
        id: usize,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        trace: &mut Trace,
    ) {
        match self.primitive(id) {
            Primitive::Brush(SolidBrush { brush, owner }) => {
                let before = trace.fraction;
                brush.sweep(start, end, mins, maxs, trace);
                if trace.fraction < before {
                    trace.entity = owner.map(|o| o.entity);
                }
            }
            Primitive::Triangle(DispTriangle { mesh, triangle }) => {
                let mesh = &self.meshes[mesh as usize];
                mesh.sweep(triangle as usize, start, end, mins, maxs, trace);
            }
        }
    }

    /// Like `trace_hull` for a single point.
    pub fn trace_line(&self, start: Vec3, end: Vec3, mask: u32, filter: TraceFilter) -> Trace {
        self.trace_hull(start, end, Vec3::ZERO, Vec3::ZERO, mask, filter)
    }

    /// Whether `trace_line` would hit something, that is, whether its `fraction`
    /// is less than 1. This is faster, as it stops at the first solid that does.
    ///
    /// Like there, starting inside a solid and leaving it is not a hit.
    pub fn line_hits(&self, start: Vec3, end: Vec3, mask: u32, filter: TraceFilter) -> bool {
        self.hull_hits(start, end, Vec3::ZERO, Vec3::ZERO, mask, filter)
    }

    /// `line_hits` for a box: whether the `fraction` of `trace_hull` would be less
    /// than 1.
    pub(crate) fn hull_hits(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        filter: TraceFilter,
    ) -> bool {
        self.any_on_way(start, end, (mins, maxs), mask, filter, |t| t.fraction < 1.0)
    }

    /// Like `line_hits`, but also true if the line starts inside something.
    pub fn line_blocked(&self, start: Vec3, end: Vec3, mask: u32, filter: TraceFilter) -> bool {
        let point = (Vec3::ZERO, Vec3::ZERO);
        self.any_on_way(start, end, point, mask, filter, |t| {
            t.fraction < 1.0 || t.start_solid
        })
    }

    /// Whether `test` is true for a trace against any one solid. That is the same
    /// as for a trace against all of them if `test` only looks at `start_solid`,
    /// which is set if any of them sets it, and at whether `fraction` is less than
    /// 1, as it is the smallest of theirs.
    fn any_on_way(
        &self,
        start: Vec3,
        end: Vec3,
        (mins, maxs): (Vec3, Vec3),
        mask: u32,
        filter: TraceFilter,
        test: impl Fn(&Trace) -> bool,
    ) -> bool {
        let (low, high) = box_around_sweep(start, end, mins, maxs);
        let sweep = Sweep::new(start, end, mins, maxs);
        self.index.any(sweep.as_ref(), low, high, |id| {
            let id = id as usize;
            if !self.blocks(id, mask, filter) {
                return false;
            }
            let mut trace = Trace::miss(end);
            self.sweep_against(id, start, end, mins, maxs, &mut trace);
            test(&trace)
        })
    }

    /// A brush near the line from `start` to `end` for which `test` is true, if
    /// there is one. Which one it is means nothing if there are several.
    pub(crate) fn find_brush_along(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        filter: TraceFilter,
        test: impl Fn(&Brush) -> bool,
    ) -> Option<&Brush> {
        let point = Vec3::ZERO;
        let (low, high) = box_around_sweep(start, end, point, point);
        let sweep = Sweep::new(start, end, point, point);
        let mut found = None;
        self.index.any(sweep.as_ref(), low, high, |id| {
            if let Primitive::Brush(SolidBrush { brush, .. }) = self.primitive(id as usize) {
                if self.blocks(id as usize, mask, filter) && test(brush) {
                    found = Some(brush);
                }
            }
            found.is_some()
        });
        found
    }

    /// The world's own brushes, not those of props or entities, that have any of
    /// `contents`.
    pub fn brushes_with_contents(&self, contents: u32) -> impl Iterator<Item = &Brush> {
        self.brushes[..self.world_brushes]
            .iter()
            .map(|b| &b.brush)
            .filter(move |b| b.contents & contents != 0)
    }

    /// The displacements that block boxes and have any of `contents`.
    pub(crate) fn displacements_with_contents(
        &self,
        contents: u32,
    ) -> impl Iterator<Item = &DispMesh> {
        let meshes = self.meshes.iter();
        meshes.filter(move |mesh| mesh.contents & contents != 0)
    }

    /// The box around the brushes of an entity, by its index in the map. `None`
    /// if the world has none of them, as for entities that are not solid: their
    /// brushes are never loaded. A `func_simpleladder` has a box although it
    /// blocks nothing.
    pub fn entity_bounds(&self, entity: usize) -> Option<(Vec3, Vec3)> {
        // In entity order.
        let all = &self.entity_bounds;
        let found = all.binary_search_by_key(&entity, |b| b.entity as usize);
        found.ok().map(|i| (all[i].mins, all[i].maxs))
    }

    /// The box around everything solid; zero if there is nothing.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.bounds
    }

    /// What `id`, which must come from the index, stands for.
    fn primitive(&self, id: usize) -> Primitive<'_> {
        let Some(after_world) = id.checked_sub(self.world_brushes) else {
            return Primitive::Brush(&self.brushes[id]);
        };
        match self.triangles.get(after_world) {
            Some(&triangle) => Primitive::Triangle(triangle),
            None => Primitive::Brush(&self.brushes[id - self.triangles.len()]),
        }
    }

    /// Whether a trace with this mask and filter takes notice of `id`.
    ///
    /// Whatever the filter, the engine skips entities that are see-through if the
    /// mask has no windows in it. The world and static props are no entities.
    ///
    /// It also skips props that are entities if the mask has no
    /// [`CONTENTS_MONSTER`], and that is left out here on purpose. Hardly any trace
    /// of the generator has it in its mask, so with it `dynamic_props` and
    /// `loose_props` would have next to no effect, although whoever turns them on
    /// wants those props to be solid. That goes for the line of a sniper's shot too:
    /// it stops at them, as walking and looking do, where the engine's does not.
    ///
    /// Without these two options, which is the default, the reverse is left: the
    /// engine's looks for visibility have `CONTENTS_MONSTER` in their mask and stop
    /// at entity props, which are not loaded here. On maps with such props more areas
    /// can come out as visible than in the game.
    fn blocks(&self, id: usize, mask: u32, filter: TraceFilter) -> bool {
        match self.primitive(id) {
            Primitive::Brush(SolidBrush { brush, owner }) => {
                let passes = match (filter, owner) {
                    (TraceFilter::WalkThru(flags), Some(owner)) => owner.walk_thru & flags != 0,
                    (TraceFilter::Ground, Some(owner)) => owner.breakable || owner.walk_thru != 0,
                    _ => false,
                };
                let sees_through =
                    mask & CONTENTS_WINDOW == 0 && owner.is_some_and(|owner| owner.see_through);
                brush.contents & mask != 0 && !passes && !sees_through
            }
            Primitive::Triangle(DispTriangle { mesh, .. }) => {
                self.meshes[mesh as usize].contents & mask != 0
            }
        }
    }
}

/// The box around all that the box `mins..maxs` can touch on its way.
fn box_around_sweep(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> (Vec3, Vec3) {
    // Something this close already stops the box.
    let margin = Vec3::splat(DIST_EPSILON);
    (
        start.min(end) + mins - margin,
        start.max(end) + maxs + margin,
    )
}

/// The box around `boxes`, or `None` if there are none.
fn box_around(boxes: impl Iterator<Item = (Vec3, Vec3)>) -> Option<(Vec3, Vec3)> {
    boxes.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// How many props are dealt with between two reports. A model that is new has to
/// be read from disk, so this is kept low.
const PROPS_PER_STEP: usize = 16;

/// Tells a control how many props are done.
struct PropProgress<'a> {
    ctl: &'a mut dyn LoadControl,
    done: usize,
    total: usize,
}

impl PropProgress<'_> {
    fn report(&mut self) -> Result<(), Cancelled> {
        let &mut PropProgress { done, total, .. } = self;
        if total > 0 {
            self.ctl.step(LoadStep::LoadingProps { done, total });
        }
        load::check(self.ctl)
    }

    /// Counts a prop as done.
    fn advance(&mut self) -> Result<(), Cancelled> {
        self.done += 1;
        if self.done.is_multiple_of(PROPS_PER_STEP) || self.done == self.total {
            self.report()?;
        }
        Ok(())
    }
}

/// How many props the options ask for.
fn count_props(bsp: &Bsp, options: &SolidOptions) -> usize {
    let entities = bsp.entities.iter();
    let entities = entities.filter(|e| wanted_prop(e, options).is_some());
    let mut count = entities.count();
    if options.static_props {
        count += solid_static_props(bsp).count();
    }
    count
}

fn solid_static_props(bsp: &Bsp) -> impl Iterator<Item = &StaticProp> {
    let all = bsp.static_props.props.iter();
    all.filter(|p| p.solid != PropSolid::None)
}

/// What an entity does as a prop, if it is one that the options ask for.
fn wanted_prop(entity: &Entity, options: &SolidOptions) -> Option<(PropRole, PropSolid)> {
    if entity.brush_model().is_some() {
        return None;
    }
    let (role, solid) = classify_prop(entity)?;
    let wanted = match role {
        PropRole::Fixed | PropRole::Door => options.dynamic_props,
        PropRole::Loose => options.loose_props,
    };
    wanted.then_some((role, solid))
}

/// Collects the solid brushes of a map.
struct BrushLoader<'a> {
    bsp: &'a Bsp,
    /// How many more sides may be read.
    sides_left: usize,
    brushes: Vec<SolidBrush>,
    /// In entity order, for entities with brushes that could be read.
    entity_bounds: Vec<EntityBounds>,
    /// `None` if there is no content to take models from.
    props: Option<PropLoader<'a>>,
    report: LoadReport,
    progress: PropProgress<'a>,
}

impl BrushLoader<'_> {
    fn add_static_props(&mut self) -> Result<(), Cancelled> {
        let Some(loader) = &mut self.props else {
            return Ok(());
        };
        let unsupported = &self.bsp.static_props.unsupported;
        self.report.warnings.extend(unsupported.clone());
        for prop in solid_static_props(self.bsp) {
            let at = Placement {
                origin: prop.origin,
                angles: solid_angles(prop.solid, prop.angles),
                scale: prop.scale,
            };
            let kind = PropKind::Static;
            let brushes = &mut self.brushes;
            let placed = loader.place(&prop.model, kind, prop.solid, &at, None, brushes);
            self.report.static_props += usize::from(placed);
            self.progress.advance()?;
        }
        Ok(())
    }

    fn add_entities(&mut self, options: &SolidOptions) -> Result<(), Cancelled> {
        for (i, entity) in self.bsp.entities.iter().enumerate() {
            let first = self.brushes.len();
            let blocks = if entity.brush_model().is_none() {
                self.add_entity_prop(i as u32, entity, options)?;
                true
            } else {
                options.brush_entities && self.add_brush_entity(i as u32, entity)
            };
            let added = self.brushes[first..].iter();
            if let Some((mins, maxs)) = box_around(added.map(|b| (b.brush.mins, b.brush.maxs))) {
                self.entity_bounds.push(EntityBounds {
                    entity: i as u32,
                    mins,
                    maxs,
                });
            }
            if !blocks {
                self.brushes.truncate(first);
            }
        }
        Ok(())
    }

    /// Returns whether its brushes block anything. If not, only the place that
    /// they take up matters.
    fn add_brush_entity(&mut self, index: u32, entity: &Entity) -> bool {
        let solidity = classify(entity);
        let walk_thru = match solidity {
            EntitySolidity::NotSolid => return false,
            EntitySolidity::Solid | EntitySolidity::BoundsOnly => 0,
            EntitySolidity::WalkThru(class) => class.flag(),
        };
        // Model 0 is the world, which is there already.
        if let Some(model) = entity.brush_model().filter(|&m| m != 0) {
            let owner = Owner {
                entity: index,
                walk_thru,
                breakable: entity.classname().eq_ignore_ascii_case("func_breakable"),
                see_through: is_see_through(entity),
            };
            let origin = entity.vec3("origin").unwrap_or_default();
            self.add_model(model, origin, Some(owner));
        }
        solidity != EntitySolidity::BoundsOnly
    }

    fn add_entity_prop(
        &mut self,
        index: u32,
        entity: &Entity,
        options: &SolidOptions,
    ) -> Result<(), Cancelled> {
        let Some(loader) = &mut self.props else {
            return Ok(());
        };
        let Some((role, solid)) = wanted_prop(entity, options) else {
            return Ok(());
        };
        let (kind, count) = match role {
            PropRole::Fixed | PropRole::Door => (PropKind::Dynamic, &mut self.report.dynamic_props),
            PropRole::Loose => (PropKind::Loose, &mut self.report.loose_props),
        };
        let owner = Owner {
            entity: index,
            walk_thru: match role {
                PropRole::Door => WalkClass::PropDoor.flag(),
                PropRole::Fixed | PropRole::Loose => 0,
            },
            breakable: false,
            see_through: is_see_through(entity),
        };
        let model = entity.get("model").unwrap_or("");
        let at = prop_placement(entity, solid);
        let brushes = &mut self.brushes;
        let placed = loader.place(model, kind, solid, &at, Some(owner), brushes);
        *count += usize::from(placed);
        self.progress.advance()
    }

    /// Adds the brushes of a model, moved by `origin`.
    fn add_model(&mut self, model: usize, origin: Vec3, owner: Option<Owner>) {
        let bsp = self.bsp;
        let Some(model) = bsp.models.get(model) else {
            return;
        };
        for &index in &model.brushes {
            let Some(record) = bsp.brushes.get(index as usize) else {
                continue;
            };
            let Some(sides) = bsp.brush_sides.get(record.sides.clone()) else {
                continue;
            };
            // A brush without sides still takes time to look at.
            let cost = sides.len().max(1);
            let Some(left) = self.sides_left.checked_sub(cost) else {
                return;
            };
            self.sides_left = left;
            let brush = read_brush(bsp, sides, record.contents);
            if let Some(brush) = brush.and_then(|b| b.moved_by(origin)) {
                self.brushes.push(SolidBrush { brush, owner });
            }
        }
    }
}

/// The angles at which a prop collides. The engine never turns a solid that is a
/// bounding box. For static props that is not confirmed, as their part of the
/// engine is not in the published SDK.
fn solid_angles(solid: PropSolid, angles: Vec3) -> Vec3 {
    match solid {
        PropSolid::BoundingBox => Vec3::ZERO,
        _ => angles,
    }
}

/// Where a prop entity stands. Numbers that are there but cannot be read are NaN,
/// so that the prop is reported rather than put in a wrong place.
fn prop_placement(entity: &Entity, solid: PropSolid) -> Placement {
    let vector = |key| match entity.get(key) {
        Some(_) => entity.vec3(key).unwrap_or(Vec3::NAN),
        None => Vec3::ZERO,
    };
    Placement {
        origin: vector("origin"),
        angles: solid_angles(solid, vector("angles")),
        scale: match entity.get("modelscale") {
            Some(text) => text.trim().parse().unwrap_or(f32::NAN),
            None => 1.0,
        },
    }
}

/// `None` if a side refers to a missing plane or the sides enclose nothing.
fn read_brush(bsp: &Bsp, sides: &[BspBrushSide], contents: u32) -> Option<Brush> {
    let sides = sides.iter().map(|side| {
        let plane = bsp.planes.get(side.plane as usize)?;
        Some(BrushSide {
            normal: plane.normal,
            dist: plane.dist,
            surface_flags: side.surface_flags,
            bevel: side.bevel,
        })
    });
    Brush::from_sides(sides.collect::<Option<_>>()?, contents)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use glam::vec3;

    use super::*;
    use crate::bsp::{BspBrush, BspModel, BspPlane, MapBuilder};

    const MINS: Vec3 = vec3(-0.45, -0.45, 0.0);
    const MAXS: Vec3 = vec3(0.45, 0.45, 55.0);
    const WALK: TraceFilter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);

    fn bsp(map: MapBuilder) -> Bsp {
        Bsp::parse(&map.build()).unwrap()
    }

    fn world(map: MapBuilder) -> World {
        World::from_bsp(&bsp(map), &SolidOptions::default())
    }

    /// A floor at z = 0 and four walls, 256 high, whose inner faces are at
    /// 200 from the middle.
    fn room_map() -> MapBuilder {
        MapBuilder::new()
            .solid_box(vec3(-216., -216., -16.), vec3(216., 216., 0.))
            .solid_box(vec3(200., -216., 0.), vec3(216., 216., 256.))
            .solid_box(vec3(-216., -216., 0.), vec3(-200., 216., 256.))
            .solid_box(vec3(-216., 200., 0.), vec3(216., 216., 256.))
            .solid_box(vec3(-216., -216., 0.), vec3(216., -200., 256.))
    }

    fn room() -> World {
        world(room_map())
    }

    fn hull(world: &World, start: Vec3, end: Vec3, filter: TraceFilter) -> Trace {
        world.trace_hull(start, end, MINS, MAXS, MASK_NPCSOLID_BRUSHONLY, filter)
    }

    /// Carries a hull from one side of the room to the other, `z` above the floor.
    fn cross(world: &World, z: f32, filter: TraceFilter) -> Trace {
        hull(world, vec3(-150., 0., z), vec3(150., 0., z), filter)
    }

    /// A slab across the middle of the room.
    const SLAB: (Vec3, Vec3, u32) = (vec3(-8., -200., 0.), vec3(8., 200., 64.), CONTENTS_SOLID);

    /// The room with the slab in it as an entity, which has index 1.
    fn room_with(pairs: &[(&str, &str)]) -> World {
        world(room_map().brush_entity(pairs, &[SLAB]))
    }

    /// Fixed-seed pseudo-random numbers.
    pub(super) struct Lcg(pub u32);

    impl Lcg {
        pub fn between(&mut self, low: f32, high: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            low + (high - low) * ((self.0 >> 8) as f32 / (1 << 24) as f32)
        }

        pub fn point(&mut self, low: Vec3, high: Vec3) -> Vec3 {
            Vec3::from_array(std::array::from_fn(|i| self.between(low[i], high[i])))
        }

        /// `count` boxes, given by corners, around the origin.
        pub fn boxes(&mut self, count: usize, reach: f32) -> Vec<(Vec3, Vec3)> {
            let mut one = || {
                let mins = self.point(Vec3::splat(-reach), Vec3::splat(reach));
                (mins, mins + self.point(Vec3::splat(4.), Vec3::splat(96.)))
            };
            (0..count).map(|_| one()).collect()
        }
    }

    /// A map of world boxes, not limited by the file format's 16-bit indices.
    fn boxes_bsp(boxes: &[(Vec3, Vec3)]) -> Bsp {
        let mut bsp = bsp(MapBuilder::new());
        for (i, &(mins, maxs)) in boxes.iter().enumerate() {
            let brush = Brush::from_box(mins, maxs, CONTENTS_SOLID);
            let first = bsp.brush_sides.len();
            for side in &brush.sides {
                bsp.brush_sides.push(BspBrushSide {
                    plane: bsp.planes.len() as u32,
                    surface_flags: i as u32,
                    bevel: false,
                });
                bsp.planes.push(BspPlane {
                    normal: side.normal,
                    dist: side.dist,
                });
            }
            bsp.brushes.push(BspBrush {
                sides: first..bsp.brush_sides.len(),
                contents: brush.contents,
            });
        }
        bsp.models = vec![BspModel {
            mins: Vec3::ZERO,
            maxs: Vec3::ZERO,
            origin: Vec3::ZERO,
            brushes: (0..boxes.len() as u32).collect(),
        }];
        bsp
    }

    #[test]
    fn hull_drop_lands_on_floor() {
        let t = hull(&room(), vec3(0., 0., 50.), vec3(0., 0., -350.), WALK);
        assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3);
        assert_eq!((t.normal, t.entity), (Vec3::Z, None));
    }

    #[test]
    fn nearest_of_several_hits_wins() {
        let near = (vec3(50., -32., 0.), vec3(60., 32., 64.));
        let far = (vec3(100., -32., 0.), vec3(110., 32., 64.));
        for (a, b) in [(near, far), (far, near)] {
            let w = world(MapBuilder::new().solid_box(a.0, a.1).solid_box(b.0, b.1));
            let t = hull(&w, Vec3::ZERO, vec3(200., 0., 0.), TraceFilter::None);
            assert!((t.endpos.x - (50.0 - 0.45 - DIST_EPSILON)).abs() < 1e-3);
        }
    }

    /// The low end of a ramp whose corner there, worked out from its planes, is
    /// 0.05 short of where they end. Something that only touches that part has
    /// to be stopped too.
    #[test]
    fn a_ramp_is_hit_where_its_bounds_fall_short() {
        const EDGE: f32 = -6401.0;
        const BOTTOM: f32 = -2719.0;
        let slope = vec3(0.002_270_859_4, 0., 0.999_997_44);
        let planes = [
            (slope, -2733.5288, false),
            (Vec3::NEG_Z, -BOTTOM, false),
            (Vec3::Y, 64., false),
            (Vec3::NEG_Y, 64., false),
            (Vec3::NEG_X, 256. - EDGE, false),
            // As the map compiler adds it.
            (Vec3::X, EDGE, true),
        ];
        let mut bsp = bsp(MapBuilder::new());
        for (i, &(normal, dist, bevel)) in planes.iter().enumerate() {
            bsp.planes.push(BspPlane { normal, dist });
            bsp.brush_sides.push(BspBrushSide {
                plane: i as u32,
                surface_flags: 0,
                bevel,
            });
        }
        bsp.brushes.push(BspBrush {
            sides: 0..planes.len(),
            contents: CONTENTS_SOLID,
        });
        bsp.models[0].brushes.push(0);
        let w = World::from_bsp(&bsp, &SolidOptions::default());

        let x = EDGE - 0.0025;
        assert!(x - DIST_EPSILON > w.bounds().1.x, "{:?}", w.bounds());
        let (start, end) = (vec3(x, 0., BOTTOM + 10.), vec3(x, 0., BOTTOM - 10.));
        let t = w.trace_line(start, end, MASK_NPCSOLID, TraceFilter::None);
        assert_eq!(t.normal, slope);
        assert!((t.endpos.z - (BOTTOM + DIST_EPSILON)).abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn line_trace_hits_wall() {
        let (start, end) = (vec3(0., 0., 10.), vec3(400., 0., 10.));
        let t = room().trace_line(start, end, MASK_NPCSOLID_BRUSHONLY, TraceFilter::None);
        assert!((t.endpos.x - 200.0).abs() < 0.1);
        assert_eq!(t.normal, Vec3::NEG_X);
    }

    #[test]
    fn playerclip_is_ignored_by_npc_mask_and_monsterclip_blocks() {
        let through = |contents| {
            let w = world(room_map().box_with(SLAB.0, SLAB.1, contents, 0));
            cross(&w, 1., TraceFilter::None)
        };
        assert_eq!(through(CONTENTS_PLAYERCLIP).fraction, 1.0);
        let t = through(CONTENTS_MONSTERCLIP);
        assert!(t.fraction < 1.0);
        assert_eq!(t.contents, CONTENTS_MONSTERCLIP);
    }

    #[test]
    fn door_blocks_unfiltered_and_passes_walk_thru() {
        let w = room_with(&[("classname", "func_door")]);
        assert!(cross(&w, 1., TraceFilter::None).fraction < 1.0);
        assert_eq!(cross(&w, 1., WALK).fraction, 1.0);
        // Only the flag for its own class lets a hull through.
        let doors = TraceFilter::WalkThru(WALK_THRU_FUNC_DOORS);
        assert_eq!(cross(&w, 1., doors).fraction, 1.0);
        let others = TraceFilter::WalkThru(WALK_THRU_EVERYTHING & !WALK_THRU_FUNC_DOORS);
        assert!(cross(&w, 1., others).fraction < 1.0);
    }

    #[test]
    fn a_see_through_entity_stops_only_traces_that_stop_at_windows() {
        let wall = (vec3(-8., -64., 0.), vec3(8., 64., 128.));
        let hits = |map: MapBuilder, mask| {
            let bsp = Bsp::parse(&map.build()).unwrap();
            let world = World::from_bsp(&bsp, &SolidOptions::default());
            let (start, end) = (vec3(-50., 0., 50.), vec3(50., 0., 50.));
            let hits = world.line_hits(start, end, mask, TraceFilter::None);
            let trace = world.trace_line(start, end, mask, TraceFilter::None);
            assert_eq!(trace.fraction < 1.0, hits);
            let brush = world.find_brush_along(start, end, mask, TraceFilter::None, |_| true);
            assert_eq!(brush.is_some(), hits);
            hits
        };
        for class in ["func_brush", "func_wall", "func_door"] {
            for (render_mode, sees_through) in
                [("0", false), ("", false), ("10", true), ("1", true)]
            {
                let map = || {
                    let pairs = [("classname", class), ("RenderMode", render_mode)];
                    MapBuilder::new().brush_entity(&pairs, &[(wall.0, wall.1, CONTENTS_SOLID)])
                };
                let blind = CONTENTS_SOLID | CONTENTS_MOVEABLE;
                assert_eq!(hits(map(), blind), !sees_through, "{class} {render_mode}");
                assert!(hits(map(), blind | CONTENTS_WINDOW));
                assert!(hits(map(), MASK_NPCSOLID_BRUSHONLY));
            }
        }
        // The world has no such thing.
        assert!(hits(
            MapBuilder::new().solid_box(wall.0, wall.1),
            CONTENTS_SOLID
        ));
    }

    #[test]
    fn func_wall_always_blocks_and_reports_its_entity() {
        let w = room_with(&[("classname", "func_wall")]);
        for filter in [TraceFilter::None, WALK] {
            let t = cross(&w, 1., filter);
            assert!(t.fraction < 1.0);
            assert_eq!(t.entity, Some(1));
        }
        // The floor under it is still the world's.
        let t = hull(&w, vec3(50., 0., 50.), vec3(50., 0., -50.), WALK);
        assert_eq!((t.normal, t.entity), (Vec3::Z, None));
    }

    #[test]
    fn world_hit_before_an_entity_keeps_no_entity() {
        let map = room_map()
            .solid_box(vec3(-50., -200., 0.), vec3(-40., 200., 64.))
            .brush_entity(&[("classname", "func_wall")], &[SLAB]);
        let t = cross(&world(map), 1., WALK);
        assert!(t.endpos.x < -50.0);
        assert_eq!(t.entity, None);
    }

    #[test]
    fn trigger_never_blocks() {
        let w = room_with(&[("classname", "trigger_multiple")]);
        assert_eq!(cross(&w, 1., TraceFilter::None).fraction, 1.0);
    }

    /// Checks that an entity blocks every trace without `pairs`, and none
    /// with them.
    fn assert_turned_off_by(class: &str, pairs: &[(&str, &str)]) {
        let plain = [("classname", class)];
        let off = room_with(&[&plain, pairs].concat());
        let on = room_with(&plain);
        for filter in [TraceFilter::None, WALK] {
            let t = cross(&on, 1., filter);
            assert!(t.fraction < 1.0, "{class} {filter:?}");
            assert_eq!(t.entity, Some(1), "{class} {filter:?}");
            assert_eq!(cross(&off, 1., filter).fraction, 1.0, "{class} {filter:?}");
        }
    }

    #[test]
    fn a_rotating_brush_that_is_not_solid_never_blocks() {
        assert_turned_off_by("func_rotating", &[("spawnflags", "64")]);
    }

    #[test]
    fn a_passable_train_never_blocks() {
        assert_turned_off_by("func_tracktrain", &[("spawnflags", "8")]);
        assert_turned_off_by("func_tanktrain", &[("spawnflags", "8")]);
    }

    #[test]
    fn a_linear_mover_that_is_not_solid_never_blocks() {
        assert_turned_off_by("func_movelinear", &[("spawnflags", "8")]);
        // The same thing under an old name.
        assert_turned_off_by("momentary_door", &[("spawnflags", "8")]);
    }

    #[test]
    fn a_conveyor_that_is_not_solid_never_blocks() {
        assert_turned_off_by("func_conveyor", &[("spawnflags", "2")]);
    }

    #[test]
    fn a_wall_that_starts_off_never_blocks() {
        assert_turned_off_by("func_wall_toggle", &[("spawnflags", "1")]);
    }

    /// Unlike other doors, which stop a trace that does not walk through them.
    #[test]
    fn a_passable_door_never_blocks() {
        for class in ["func_door", "func_door_rotating"] {
            let door = |flags| room_with(&[("classname", class), ("spawnflags", flags)]);
            assert!(cross(&door("0"), 1., TraceFilter::None).fraction < 1.0);
            for filter in [TraceFilter::None, WALK] {
                assert_eq!(cross(&door("8"), 1., filter).fraction, 1.0, "{class}");
            }
        }
    }

    #[test]
    fn a_vehicle_clip_never_blocks() {
        let w = room_with(&[("classname", "func_vehicleclip")]);
        for filter in [TraceFilter::None, WALK] {
            assert_eq!(cross(&w, 1., filter).fraction, 1.0);
        }
    }

    #[test]
    fn a_disabled_func_brush_never_blocks() {
        let brush = |solidity, disabled| {
            room_with(&[
                ("classname", "func_brush"),
                ("Solidity", solidity),
                ("StartDisabled", disabled),
            ])
        };
        for filter in [TraceFilter::None, WALK] {
            assert_eq!(cross(&brush("0", "1"), 1., filter).fraction, 1.0);
            // Unless it is always solid: then the engine only hides it.
            assert!(cross(&brush("2", "1"), 1., filter).fraction < 1.0);
        }
        // An enabled one blocks what does not ask to walk through it.
        let enabled = brush("0", "0");
        assert!(cross(&enabled, 1., TraceFilter::None).fraction < 1.0);
        assert_eq!(cross(&enabled, 1., WALK).fraction, 1.0);
    }

    #[test]
    fn a_simple_ladder_keeps_its_bounds_and_blocks_nothing() {
        let wall = (vec3(300., 0., 0.), vec3(310., 32., 64.), CONTENTS_SOLID);
        let map = room_map()
            .brush_entity(
                &[("classname", "func_simpleladder"), ("origin", "0 0 1000")],
                &[SLAB],
            )
            .brush_entity(&[("classname", "func_simpleladder")], &[SLAB])
            .brush_entity(&[("classname", "func_wall")], &[wall]);
        let w = world(map);
        for filter in [TraceFilter::None, WALK, TraceFilter::Ground] {
            assert_eq!(cross(&w, 1., filter).fraction, 1.0);
        }
        let up = Vec3::Z * 1000.0;
        assert_eq!(w.entity_bounds(1), Some((SLAB.0 + up, SLAB.1 + up)));
        assert_eq!(w.entity_bounds(2), Some((SLAB.0, SLAB.1)));
        assert_eq!(w.entity_bounds(3), Some((wall.0, wall.1)));
        // They are not part of what is solid.
        assert_eq!(w.bounds().1, vec3(310., 216., 256.));
    }

    #[test]
    fn equal_fraction_between_displacement_and_entity_goes_to_the_displacement() {
        let corners = [
            vec3(-64., -64., 32.),
            vec3(-64., 64., 32.),
            vec3(64., 64., 32.),
            vec3(64., -64., 32.),
        ];
        let block = (vec3(-64., -64., 0.), vec3(64., 64., 32.), CONTENTS_SOLID);
        let wall = [("classname", "func_wall")];
        let (start, end) = (vec3(10., 20., 100.), vec3(10., 20., -50.));

        let alone = world(room_map().brush_entity(&wall, &[block]));
        let entity_hit = hull(&alone, start, end, WALK);
        assert_eq!(entity_hit.entity, Some(1));

        let map = room_map()
            .brush_entity(&wall, &[block])
            .displacement(corners, 2, &[0.0; 25]);
        let t = hull(&world(map), start, end, WALK);
        assert_eq!(t.fraction, entity_hit.fraction);
        assert!(t.on_displacement);
        assert_eq!(t.entity, None);
    }

    #[test]
    fn brush_entity_origin_moves_it() {
        let w = room_with(&[("classname", "func_wall"), ("origin", "0 0 100")]);
        assert_eq!(cross(&w, 10., WALK).fraction, 1.0);
        let t = cross(&w, 110., WALK);
        assert!((t.endpos.x - (-8.0 - 0.45 - DIST_EPSILON)).abs() < 1e-3);
        let t = hull(&w, vec3(0., 0., 200.), Vec3::ZERO, WALK);
        assert!((t.endpos.z - (164.0 + DIST_EPSILON)).abs() < 1e-3);
    }

    #[test]
    fn brush_entities_off_ignores_them() {
        let map = room_map().brush_entity(&[("classname", "func_wall")], &[SLAB]);
        let options = SolidOptions {
            brush_entities: false,
            ..SolidOptions::default()
        };
        let w = World::from_bsp(&bsp(map), &options);
        assert_eq!(cross(&w, 1., TraceFilter::None).fraction, 1.0);
        assert!(hull(&w, Vec3::ONE, Vec3::NEG_Z, WALK).fraction < 1.0);
    }

    #[test]
    fn hull_drop_lands_on_a_displacement() {
        let corners = [
            vec3(-64., -64., 32.),
            vec3(-64., 64., 32.),
            vec3(64., 64., 32.),
            vec3(64., -64., 32.),
        ];
        let map = || room_map().displacement(corners, 2, &[0.0; 25]);
        let (start, end) = (vec3(10., 20., 100.), vec3(10., 20., -50.));
        let t = hull(&world(map()), start, end, WALK);
        assert!(t.on_displacement);
        assert!((t.endpos.z - (32.0 + DIST_EPSILON)).abs() < 1e-3);
        assert_eq!((t.normal, t.contents), (Vec3::Z, CONTENTS_SOLID));

        // The mask applies to displacements too.
        let mut bsp = bsp(map());
        bsp.displacements[0].contents = CONTENTS_PLAYERCLIP;
        let w = World::from_bsp(&bsp, &SolidOptions::default());
        let t = hull(&w, start, end, WALK);
        assert!(!t.on_displacement && t.endpos.z < 1.0);
    }

    #[test]
    fn hull_embedded_in_a_displacement_is_solid() {
        let corners = [
            vec3(-64., -64., 32.),
            vec3(-64., 64., 32.),
            vec3(64., 64., 32.),
            vec3(64., -64., 32.),
        ];
        let w = world(MapBuilder::new().displacement(corners, 2, &[0.0; 25]));
        let t = hull(&w, Vec3::ZERO, Vec3::ZERO, WALK);
        assert!(t.start_solid && t.all_solid && t.on_displacement);
        assert_eq!((t.fraction, t.endpos), (0.0, Vec3::ZERO));
    }

    #[test]
    fn equal_fractions_go_to_the_lower_index_whatever_the_index_shape() {
        // Two boxes whose tops are level, both under the hull. Their own
        // extents and the filler change how the tree splits them.
        let small = (vec3(-8., -8., -8.), vec3(8., 8., 0.));
        let large = (vec3(-900., -300., -500.), vec3(100., 700., 0.));
        for filler in [0, 1, 7, 8, 9, 40, 200] {
            for swap in [false, true] {
                for filler_first in [false, true] {
                    let mut random = Lcg(filler as u32);
                    let mut boxes = random.boxes(filler, 400.0);
                    boxes.iter_mut().for_each(|(mins, maxs)| {
                        mins.z -= 600.0;
                        maxs.z -= 600.0;
                    });
                    let pair = if swap { [large, small] } else { [small, large] };
                    let at = if filler_first { boxes.len() } else { 0 };
                    boxes.splice(at..at, pair);
                    let w = World::from_bsp(&boxes_bsp(&boxes), &SolidOptions::default());
                    let t = hull(&w, vec3(0., 0., 50.), vec3(0., 0., -50.), WALK);
                    assert_eq!(t.surface_flags, at as u32);
                    assert!(t.fraction < 0.5);
                }
            }
        }
    }

    #[test]
    fn zero_length_trace_is_a_position_test() {
        let w = room();
        let wall = vec3(205., 0., 10.);
        let t = hull(&w, wall, wall, WALK);
        assert!(t.start_solid && t.all_solid);
        assert_eq!((t.fraction, t.endpos), (0.0, wall));
        let air = vec3(0., 0., 10.);
        assert_eq!(hull(&w, air, air, WALK), Trace::miss(air));
    }

    #[test]
    fn traces_outside_the_world_miss() {
        let w = room();
        for far in [1e4, 1e7, 1e30, f32::MAX] {
            let (start, end) = (Vec3::splat(far), vec3(far, far, -far));
            assert_eq!(hull(&w, start, end, WALK), Trace::miss(end));
        }
        for bad in [f32::NAN, f32::INFINITY] {
            // Any answer will do, as long as there is one.
            hull(&w, Vec3::splat(bad), Vec3::ZERO, WALK);
            hull(&w, Vec3::ZERO, Vec3::splat(bad), WALK);
        }
    }

    #[test]
    fn empty_map_never_blocks() {
        let mut no_models = bsp(MapBuilder::new());
        no_models.models.clear();
        for bsp in [bsp(MapBuilder::new()), no_models] {
            let w = World::from_bsp(&bsp, &SolidOptions::default());
            let end = vec3(0., 0., -100.);
            assert_eq!(hull(&w, Vec3::ZERO, end, WALK), Trace::miss(end));
            assert_eq!(hull(&w, end, end, WALK), Trace::miss(end));
            assert_eq!(w.bounds(), (Vec3::ZERO, Vec3::ZERO));
            assert_eq!(w.brushes_with_contents(!0).count(), 0);
        }
    }

    #[test]
    fn bounds_cover_brushes_entities_and_displacements() {
        assert_eq!(
            room().bounds(),
            (vec3(-216., -216., -16.), vec3(216., 216., 256.))
        );
        let corners = [
            vec3(300., 0., 0.),
            vec3(300., 64., 0.),
            vec3(364., 64., 0.),
            vec3(364., 0., 0.),
        ];
        let map = room_map()
            .brush_entity(
                &[("classname", "func_wall"), ("origin", "0 0 500")],
                &[SLAB],
            )
            .displacement(corners, 2, &[0.0; 25]);
        assert_eq!(
            world(map).bounds(),
            (vec3(-216., -216., -16.), vec3(364., 216., 564.))
        );
    }

    #[test]
    fn brushes_with_contents_lists_the_world_only() {
        let ladder = (vec3(0., 0., 0.), vec3(4., 32., 128.));
        let map = room_map()
            .box_with(ladder.0, ladder.1, CONTENTS_LADDER | CONTENTS_WINDOW, 0)
            .brush_entity(
                &[("classname", "func_wall")],
                &[(SLAB.0, SLAB.1, CONTENTS_LADDER)],
            );
        let w = world(map);
        let found: Vec<_> = w.brushes_with_contents(CONTENTS_LADDER).collect();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].mins, found[0].maxs), ladder);
        assert_eq!(w.brushes_with_contents(CONTENTS_SOLID).count(), 5);
    }

    #[test]
    fn entity_bounds_hold_all_brushes_of_that_entity() {
        let part = |x: f32| (vec3(x, 0., 0.), vec3(x + 4., 32., 64.), CONTENTS_LADDER);
        let wall = |origin| [("classname", "func_wall"), ("origin", origin)];
        let map = room_map()
            .entity(&[("classname", "info_player_start")])
            .brush_entity(&wall("0 0 8"), &[part(0.), part(50.)])
            .brush_entity(&[("classname", "trigger_once")], &[part(0.)])
            .brush_entity(&wall("0 0 0"), &[part(100.)]);
        let w = world(map);
        // Entity 0 is worldspawn.
        let found: Vec<_> = (0..7).map(|i| w.entity_bounds(i)).collect();
        let first = (vec3(0., 0., 8.), vec3(54., 32., 72.));
        let last = (vec3(100., 0., 0.), vec3(104., 32., 64.));
        assert_eq!(
            found,
            [None, None, Some(first), None, Some(last), None, None]
        );
    }

    #[test]
    fn file_brushes_keep_their_sides_and_bevels() {
        let mut bsp = boxes_bsp(&[(Vec3::ZERO, Vec3::splat(64.))]);
        // A bevel that cuts the box's corner would change its extent if it counted.
        bsp.planes.push(BspPlane {
            normal: Vec3::X,
            dist: 32.0,
        });
        bsp.brush_sides.push(BspBrushSide {
            plane: 6,
            surface_flags: SURF_SKY,
            bevel: true,
        });
        bsp.brushes[0].sides = 0..7;
        let w = World::from_bsp(&bsp, &SolidOptions::default());
        let brush = w.brushes_with_contents(CONTENTS_SOLID).next().unwrap();
        assert_eq!((brush.mins, brush.maxs), (Vec3::ZERO, Vec3::splat(64.)));
        assert_eq!(brush.sides.len(), 7);
        assert!(brush.sides[6].bevel && !brush.sides[5].bevel);
        assert_eq!(brush.sides[6].surface_flags, SURF_SKY);
    }

    #[test]
    fn broken_brushes_are_left_out() {
        let good = (vec3(100., 0., 0.), vec3(110., 10., 10.));
        let bad = (Vec3::splat(-5.), Vec3::splat(5.));
        let breakages: [fn(&mut Bsp); 6] = [
            |bsp| bsp.brushes[0].sides = 0..0,
            |bsp| bsp.brushes[0].sides = 0..5,
            |bsp| bsp.brushes[0].sides = 0..usize::MAX,
            |bsp| bsp.planes[0].dist = f32::NAN,
            |bsp| bsp.planes[0].dist = -50.0,
            |bsp| bsp.brush_sides[0].plane = u32::MAX,
        ];
        for (i, break_it) in breakages.iter().enumerate() {
            let mut bsp = boxes_bsp(&[bad, good]);
            break_it(&mut bsp);
            let w = World::from_bsp(&bsp, &SolidOptions::default());
            assert_eq!(w.bounds(), good, "case {i}");
            let (start, end) = (vec3(0., 0., 50.), vec3(0., 0., -100.));
            assert_eq!(hull(&w, start, end, WALK), Trace::miss(end), "case {i}");
        }
    }

    #[test]
    fn entities_naming_models_that_do_not_exist_are_left_out() {
        let mut map = room_map();
        for model in ["*0", "*7", "*99999999999999999999", "*-1", "*"] {
            map = map.entity(&[("classname", "func_wall"), ("model", model)]);
        }
        let map = map.brush_entity(
            &[("classname", "func_wall"), ("origin", "1e38 1e38 -1e38")],
            &[SLAB],
        );
        let w = world(map);
        // "*0" is the world, which must not come back as an entity.
        let t = hull(&w, vec3(0., 0., 50.), vec3(0., 0., -50.), TraceFilter::None);
        assert_eq!(t.entity, None);
        assert!(cross(&w, 1., TraceFilter::None).fraction == 1.0);
    }

    #[test]
    fn records_that_share_geometry_cannot_blow_up() {
        // 1,000 entities that each repeat a model whose 1,000 brushes all
        // repeat the same sides: seven million sides if taken at face value.
        let mut bsp = boxes_bsp(&[(Vec3::ZERO, Vec3::splat(64.))]);
        bsp.brushes = vec![bsp.brushes[0].clone(); 1000];
        let shared = BspModel {
            brushes: (0..1000).collect(),
            ..bsp.models[0].clone()
        };
        bsp.models.push(shared);
        let text = r#"{ "classname" "func_wall" "model" "*1" }"#.repeat(1000);
        bsp.entities = crate::bsp::parse_entities(text.as_bytes());
        let w = World::from_bsp(&bsp, &SolidOptions::default());
        let sides: usize = w.brushes.iter().map(|b| b.brush.sides.len()).sum();
        assert!(sides <= MAX_SHARED_SIDES + bsp.brush_sides.len());
        // Two entities may still share a model.
        assert!(w.brushes.len() > 3000);
    }

    #[test]
    fn world_can_be_shared_between_threads() {
        fn check<T: Send + Sync>() {}
        check::<World>();
    }

    #[test]
    fn bvh_agrees_with_brute_force() {
        let mut random = Lcg(7);
        let boxes = random.boxes(200, 512.0);
        let mut map = MapBuilder::new();
        for &(mins, maxs) in &boxes {
            map = map.solid_box(mins, maxs);
        }
        for i in 0..6 {
            let corner = random.point(Vec3::splat(-512.), Vec3::splat(256.));
            let far = 256.0;
            let corners = [
                corner,
                corner + Vec3::Y * far,
                corner + vec3(far, far, 0.),
                corner + Vec3::X * far,
            ];
            let power = 2 + i % 3;
            let count = ((1 << power) + 1_usize).pow(2);
            let heights: Vec<_> = (0..count).map(|_| random.between(0., 60.)).collect();
            map = map.displacement(corners, power, &heights);
        }
        // Entities, each with the filters that see it: unfiltered, walk-through.
        type Kind = (&'static [(&'static str, &'static str)], [bool; 2]);
        let kinds: [Kind; 6] = [
            (&[("classname", "func_wall")], [true, true]),
            (&[("classname", "func_door")], [true, false]),
            (&[("classname", "func_brush")], [true, false]),
            (&[("classname", "trigger_multiple")], [false, false]),
            (&[("classname", "func_simpleladder")], [false, false]),
            (
                &[("classname", "func_rotating"), ("spawnflags", "64")],
                [false, false],
            ),
        ];
        let mut entities = Vec::new();
        for (i, (mins, maxs)) in random.boxes(60, 512.0).into_iter().enumerate() {
            let (pairs, seen_by) = kinds[i % kinds.len()];
            map = map.brush_entity(pairs, &[(mins, maxs, CONTENTS_SOLID)]);
            let brush = Brush::from_box(mins, maxs, CONTENTS_SOLID);
            // Entity 0 is worldspawn.
            entities.push((i as u32 + 1, brush, seen_by));
        }
        let bsp = bsp(map);
        let w = World::from_bsp(&bsp, &SolidOptions::default());

        let brushes: Vec<_> = boxes
            .iter()
            .map(|&(mins, maxs)| Brush::from_box(mins, maxs, CONTENTS_SOLID))
            .collect();
        let meshes: Vec<_> = bsp
            .displacements
            .iter()
            .map(|d| DispMesh::from_bsp(d).unwrap())
            .collect();
        let hulls = [
            (Vec3::ZERO, Vec3::ZERO),
            (MINS, MAXS),
            (vec3(-16., -16., 0.), vec3(16., 16., 72.)),
        ];
        let mut seen = HashSet::new();
        let mut kinds_hit = HashSet::new();
        for i in 0..1500 {
            let start = random.point(Vec3::splat(-700.), Vec3::splat(700.));
            let end = match i % 5 {
                0 => random.point(Vec3::splat(-700.), Vec3::splat(700.)),
                1 => start - Vec3::Z * random.between(0., 400.),
                2 => start + Vec3::X * 25.0,
                3 => start + random.point(Vec3::splat(-30.), Vec3::splat(30.)),
                _ => start,
            };
            let (mins, maxs) = hulls[i % 3];
            let mut world_only = Trace::miss(end);
            for brush in &brushes {
                brush.sweep(start, end, mins, maxs, &mut world_only);
            }
            for mesh in &meshes {
                for t in 0..mesh.triangles().len() {
                    mesh.sweep(t, start, end, mins, maxs, &mut world_only);
                }
            }
            for (f, filter) in [TraceFilter::None, WALK].into_iter().enumerate() {
                let mut expected = world_only;
                for (entity, brush, _) in entities.iter().filter(|(_, _, by)| by[f]) {
                    let before = expected.fraction;
                    brush.sweep(start, end, mins, maxs, &mut expected);
                    if expected.fraction < before {
                        expected.entity = Some(*entity);
                    }
                }
                let got = w.trace_hull(start, end, mins, maxs, CONTENTS_SOLID, filter);
                assert_eq!(
                    got, expected,
                    "{start} to {end}, hull {mins} {maxs}, {filter:?}"
                );
                seen.insert((got.on_displacement, got.start_solid, got.fraction < 1.0));
                if let Some(entity) = got.entity {
                    kinds_hit.insert((f, (entity as usize - 1) % kinds.len()));
                }
            }
        }
        // Solid entities stopped both filters, the others only the first.
        assert_eq!(kinds_hit, HashSet::from([(0, 0), (0, 1), (0, 2), (1, 0)]));
        // Hits and position tests on both kinds, and misses, all took part.
        for kind in [
            (false, false, true),
            (true, false, true),
            (false, true, true),
            (true, true, true),
            (false, false, false),
        ] {
            assert!(seen.contains(&kind), "no {kind:?}");
        }
    }

    /// Not a check: prints a rough speed.
    /// `cargo test -p easymesh-core --release -- --ignored trace_speed --nocapture`
    #[test]
    #[ignore = "measures speed, only meaningful in release mode"]
    fn trace_speed() {
        const TRACES: usize = 1_000_000;
        let mut random = Lcg(3);
        let boxes = random.boxes(20_000, 4096.0);
        let bsp = boxes_bsp(&boxes);
        let built = std::time::Instant::now();
        let w = World::from_bsp(&bsp, &SolidOptions::default());
        let built = built.elapsed();
        let steps: Vec<_> = (0..TRACES)
            .map(|i| {
                let start = random.point(Vec3::splat(-4096.), Vec3::splat(4096.));
                let step = [vec3(25., 0., 0.), vec3(0., 25., 0.), vec3(0., 0., -100.)];
                (start, start + step[i % 3])
            })
            .collect();
        let traced = std::time::Instant::now();
        let hits = steps
            .iter()
            .filter(|&&(start, end)| hull(&w, start, end, WALK).fraction < 1.0)
            .count();
        let traced = traced.elapsed();
        println!(
            "built in {built:.2?}; {TRACES} traces, {hits} hits: {:.0} traces per second",
            TRACES as f64 / traced.as_secs_f64()
        );
        assert!(hits > 0);
    }

    #[test]
    fn masks_match_the_engine() {
        assert_eq!(MASK_NPCSOLID_BRUSHONLY, 0x0002_400b);
        assert_eq!(MASK_NPCSOLID, 0x0202_400b);
        assert_eq!(MASK_PLAYERSOLID_BRUSHONLY, 0x0001_400b);
        assert_eq!(MASK_PLAYERSOLID, 0x0201_400b);
    }
}
