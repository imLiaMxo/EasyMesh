//! What the window shows of a finished job.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use easymesh_core::{
    LoadReport, NavArea, NavMesh, PropError, SearchPath, SkipReason, Stats, VisData,
};
use serde::Serialize;

/// An area from above, in map units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct AreaRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// The mean height of its corners.
    pub z: f32,
    /// The area's attributes as they are in the file.
    pub flags: u32,
}

/// Props with one model that are not solid although they should be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkippedModel {
    pub model: String,
    pub reason: String,
    /// How many there are in the map.
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub areas: usize,
    /// Links from one area to another; a link both ways counts twice.
    pub connections: usize,
    pub ladders: usize,
    pub nodes: usize,
    pub hiding_spots: usize,
    /// Whether it was computed which areas can see each other.
    pub visibility: bool,
    /// How many tiny areas were cleaned up.
    pub removed_areas: usize,
    pub seconds: f32,
    pub saved_to: String,
    /// Where the file that was there before is now.
    pub backup: Option<String>,
    /// The class of the spawn that was used, if it was not `info_player_start`.
    pub started_from: Option<String>,
    /// Whether all walkable ground was used to start from as well.
    pub seed_all: bool,
    /// How many static, fixed dynamic and loose props are solid.
    pub props: [usize; 3],
    /// Most frequent first. No model has the same reason twice.
    pub skipped: Vec<SkippedModel>,
    /// Sentences for the user.
    pub warnings: Vec<String>,
    pub preview: Vec<AreaRect>,
    /// The least x and y and the greatest x and y of the areas.
    pub bounds: [f32; 4],
}

impl Summary {
    /// Of a mesh that is about to be saved at `saved_to`: `seconds`, `backup`,
    /// `visibility` and `seed_all` are for the caller to fill in. `more_warnings` go
    /// before those in `report`, and `content` is what the props were loaded from.
    pub(crate) fn new(
        mesh: &NavMesh,
        stats: Stats,
        report: LoadReport,
        more_warnings: Vec<String>,
        content: &SearchPath,
        saved_to: &Path,
    ) -> Summary {
        // The report has a warning if there are props left out or models damaged.
        let mut warnings = more_warnings;
        warnings.extend(report.warnings);
        let starts_with_source = |warning: &str| {
            let after = |name| warning.strip_prefix(name)?.strip_prefix(' ');
            content
                .sources()
                .any(|source| after(source.name()).is_some())
        };
        for warning in &mut warnings {
            *warning = if starts_with_source(warning) {
                full_stop(warning)
            } else {
                sentence(warning)
            };
        }
        // After that, as this one never starts with a name.
        warnings.extend(stats.vis_data.and_then(VisData::problem).map(sentence));
        let mut seen = HashSet::new();
        warnings.retain(|warning| seen.insert(warning.clone()));

        let preview: Vec<_> = mesh.areas.iter().map(rect).collect();
        Summary {
            areas: stats.areas,
            connections: stats.connections,
            ladders: stats.ladders,
            nodes: stats.nodes,
            hiding_spots: stats.hiding_spots,
            visibility: false,
            removed_areas: stats.removed_areas,
            seconds: 0.0,
            saved_to: saved_to.display().to_string(),
            backup: None,
            started_from: stats.seed_fallback.then_some(stats.seed_class),
            seed_all: false,
            props: [
                report.static_props,
                report.dynamic_props,
                report.loose_props,
            ],
            skipped: group_skipped(&report.skipped),
            warnings,
            bounds: bounds_of(&preview),
            preview,
        }
    }
}

fn rect(area: &NavArea) -> AreaRect {
    AreaRect {
        x0: area.nw.x,
        y0: area.nw.y,
        x1: area.se.x,
        y1: area.se.y,
        z: (area.nw.z + area.ne_z + area.se.z + area.sw_z) / 4.0,
        flags: area.attributes.bits(),
    }
}

/// All zero if there are none.
fn bounds_of(areas: &[AreaRect]) -> [f32; 4] {
    let each = areas.iter().map(|a| [a.x0, a.y0, a.x1, a.y1]);
    each.reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
    .unwrap_or_default()
}

fn group_skipped(skipped: &[(String, SkipReason, usize)]) -> Vec<SkippedModel> {
    // Different reasons can come down to the same words.
    let mut counts: BTreeMap<(&str, String), usize> = BTreeMap::new();
    for (model, reason, count) in skipped {
        *counts.entry((model, in_words(reason))).or_default() += count;
    }
    let mut groups: Vec<_> = counts
        .into_iter()
        .map(|((model, reason), count)| SkippedModel {
            model: model.to_owned(),
            reason,
            count,
        })
        .collect();
    // Stable, so those that are as frequent stay in order of model.
    groups.sort_by_key(|group| std::cmp::Reverse(group.count));
    groups
}

/// Short enough for a column, as `easymesh-cli props` has them.
fn in_words(reason: &SkipReason) -> String {
    match reason {
        SkipReason::ModelNotFound => "model not found".to_owned(),
        SkipReason::ModelUnreadable(why) => format!("model unreadable: {why}"),
        SkipReason::CollisionNotFound => "collision file not found".to_owned(),
        SkipReason::CollisionUnreadable(PropError::UnsupportedCollision(what)) => {
            format!("collision file unreadable: {what}")
        }
        SkipReason::CollisionUnreadable(why) => format!("collision file unreadable: {why}"),
        SkipReason::ChecksumMismatch => "model and collision do not match".to_owned(),
        SkipReason::NoUsablePieces => "no usable collision pieces".to_owned(),
        SkipReason::ContentUnreadable(why) => format!("could not be read: {why}"),
        SkipReason::BadPlacement => "position, angles or scale not usable".to_owned(),
    }
}

/// Makes a sentence of one of the library's messages, which have no capital at the
/// start and no full stop. For one that starts with a name use [`full_stop`]: a name
/// can look like any other word.
pub(crate) fn sentence(text: &str) -> String {
    let text = text.trim();
    let first_word = text.split_whitespace().next().unwrap_or_default();
    let mut sentence = full_stop(text);
    if first_word.bytes().all(|b| b.is_ascii_lowercase()) {
        sentence[..first_word.len().min(1)].make_ascii_uppercase();
    }
    sentence
}

/// Ends a message with a full stop if it has none.
pub(crate) fn full_stop(text: &str) -> String {
    let text = text.trim();
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{text}{end}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use easymesh_core::NavAttr;
    use glam::vec3;

    #[test]
    fn messages_become_sentences() {
        for (text, expected) in [
            ("1 addon was skipped", "1 addon was skipped."),
            ("parts of it are missing", "Parts of it are missing."),
            ("the disk is full.", "The disk is full."),
            ("maps/a.bsp was skipped", "maps/a.bsp was skipped."),
            ("a.gma: no", "a.gma: no."),
            ("élan", "élan."),
        ] {
            assert_eq!(sentence(text), expected);
        }
    }

    #[test]
    fn a_warning_that_starts_with_a_source_keeps_its_name() {
        let fake = crate::fake::Fake::new();
        let session = fake.open();
        let report = LoadReport {
            warnings: vec![
                "garrysmod was not asked for more files".to_owned(),
                "garrysmodders are not a source".to_owned(),
            ],
            ..LoadReport::default()
        };
        let stats = Stats {
            nodes: 0,
            areas: 0,
            connections: 0,
            ladders: 0,
            removed_areas: 0,
            hiding_spots: 0,
            vis_data: None,
            seed_class: String::new(),
            seed_fallback: false,
        };
        let content = &session.content().path;
        let mesh = NavMesh {
            bsp_size: 0,
            analyzed: false,
            places: vec![],
            areas: vec![],
            ladders: vec![],
        };
        let summary = Summary::new(&mesh, stats, report, vec![], content, Path::new("a.nav"));
        assert_eq!(
            summary.warnings,
            [
                "garrysmod was not asked for more files.",
                "Garrysmodders are not a source."
            ]
        );
    }

    #[test]
    fn skipped_props_are_grouped_with_the_most_frequent_first() {
        use SkipReason::*;
        let skipped = [
            ("a.mdl", ChecksumMismatch, 1),
            ("a.mdl", ModelNotFound, 2),
            ("b.mdl", ModelNotFound, 5),
            ("c.mdl", BadPlacement, 1),
            // The same words.
            ("d.mdl", CollisionUnreadable(PropError::Truncated), 2),
            (
                "d.mdl",
                CollisionUnreadable(PropError::UnsupportedCollision(
                    "the file is cut short or refers past its end",
                )),
                2,
            ),
        ]
        .map(|(model, reason, count)| (model.to_owned(), reason, count));
        let groups = group_skipped(&skipped);
        let groups: Vec<_> = groups
            .iter()
            .map(|g| (&g.model[..], &g.reason[..], g.count))
            .collect();
        let cut_short = "collision file unreadable: the file is cut short or refers past its end";
        assert_eq!(
            groups,
            [
                ("b.mdl", "model not found", 5),
                ("d.mdl", cut_short, 4),
                ("a.mdl", "model not found", 2),
                ("a.mdl", "model and collision do not match", 1),
                ("c.mdl", "position, angles or scale not usable", 1),
            ]
        );
    }

    #[test]
    fn the_preview_has_mean_heights_flags_and_bounds() {
        let mut sloped = NavArea::new(1, vec3(-50., -25., 0.), vec3(0., 25., 40.), 10., 30.);
        sloped.attributes = NavAttr::CROUCH;
        let flat = NavArea::new(2, vec3(0., -100., 8.), vec3(75., 0., 8.), 8., 8.);
        let rects = [rect(&sloped), rect(&flat)];
        assert_eq!((rects[0].z, rects[1].z), (20.0, 8.0));
        assert_eq!(rects[0].flags, NavAttr::CROUCH.bits());
        assert_eq!(bounds_of(&rects), [-50., -100., 75., 25.]);
        assert_eq!(bounds_of(&[]), [0.0; 4]);
    }

    #[test]
    fn the_json_of_a_summary_is_pinned() {
        let summary = Summary {
            areas: 1,
            connections: 2,
            ladders: 3,
            nodes: 225,
            hiding_spots: 4,
            visibility: true,
            removed_areas: 5,
            seconds: 1.5,
            saved_to: "D:\\maps\\a.nav".to_owned(),
            backup: None,
            started_from: Some("info_player_terrorist".to_owned()),
            seed_all: true,
            props: [6, 7, 8],
            skipped: vec![SkippedModel {
                model: "models/a.mdl".to_owned(),
                reason: "model not found".to_owned(),
                count: 9,
            }],
            warnings: vec!["Something.".to_owned()],
            preview: vec![AreaRect {
                x0: -1.0,
                y0: -2.5,
                x1: 3.0,
                y1: 4.0,
                z: 0.5,
                flags: 2,
            }],
            bounds: [-1.0, -2.5, 3.0, 4.0],
        };
        assert_eq!(
            serde_json::to_string(&summary).unwrap(),
            "{\"areas\":1,\"connections\":2,\"ladders\":3,\"nodes\":225,\"hidingSpots\":4,\
             \"visibility\":true,\"removedAreas\":5,\"seconds\":1.5,\"savedTo\":\"D:\\\\maps\\\\a.nav\",\
             \"backup\":null,\"startedFrom\":\"info_player_terrorist\",\"seedAll\":true,\"props\":[6,7,8],\
             \"skipped\":[{\"model\":\"models/a.mdl\",\"reason\":\"model not found\",\
             \"count\":9}],\"warnings\":[\"Something.\"],\"preview\":[{\"x0\":-1.0,\"y0\":-2.5,\
             \"x1\":3.0,\"y1\":4.0,\"z\":0.5,\"flags\":2}],\"bounds\":[-1.0,-2.5,3.0,4.0]}"
        );
    }
}
