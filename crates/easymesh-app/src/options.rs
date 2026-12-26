//! The values under Advanced, and the presets that stand for some of them.

use easymesh_core::{AnalysisOptions, GenOptions, HullOptions, SolidOptions};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    /// What GMod's `nav_generate` does with its default settings.
    Gmod,
    /// No analysis.
    MeshOnly,
    /// What `nav_generate` does with `nav_quicksave 0`.
    Full,
    /// Options that no other preset stands for.
    Custom,
}

/// Every value that can be changed. The defaults do what GMod does, analysis
/// included, which the core leaves out by default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub spawn_fallback: bool,
    pub seed_all_walkable: bool,

    pub slope_limit: f32,
    pub slope_tolerance: f32,
    pub area_max_size: i32,
    pub fence_tops: bool,
    pub fixup_jump_areas: bool,
    pub jump_connections: bool,
    pub coplanar_slope_limit: f32,
    pub coplanar_slope_limit_displacement: f32,
    pub max_view_distance: f32,

    pub half_width: f32,
    pub height: f32,
    pub crouch_height: f32,
    pub step_height: f32,
    pub jump_height: f32,
    pub jump_crouch_height: f32,
    pub death_drop: f32,

    pub static_props: bool,
    pub brush_entities: bool,
    pub dynamic_props: bool,
    pub loose_props: bool,

    pub hiding_spots: bool,
    pub sniper_spots: bool,
    pub encounter_spots: bool,
    pub visibility: bool,

    pub clean_tiny_areas: bool,
    pub ladders: bool,

    /// 0 is as many as suit the machine.
    pub threads: u32,
}

impl Default for Options {
    fn default() -> Options {
        let gen = GenOptions::default();
        let solid = SolidOptions::default();
        Options {
            spawn_fallback: gen.spawn_fallback,
            seed_all_walkable: gen.seed_all_walkable,
            slope_limit: gen.slope_limit,
            slope_tolerance: gen.slope_tolerance,
            area_max_size: gen.area_max_size,
            fence_tops: gen.fence_tops,
            fixup_jump_areas: gen.fixup_jump_areas,
            jump_connections: gen.jump_connections,
            coplanar_slope_limit: gen.coplanar_slope_limit,
            coplanar_slope_limit_displacement: gen.coplanar_slope_limit_displacement,
            max_view_distance: gen.max_view_distance,
            half_width: gen.hull.half_width,
            height: gen.hull.height,
            crouch_height: gen.hull.crouch_height,
            step_height: gen.hull.step_height,
            jump_height: gen.hull.jump_height,
            jump_crouch_height: gen.hull.jump_crouch_height,
            death_drop: gen.hull.death_drop,
            static_props: solid.static_props,
            brush_entities: solid.brush_entities,
            dynamic_props: solid.dynamic_props,
            loose_props: solid.loose_props,
            hiding_spots: true,
            sniper_spots: false,
            encounter_spots: false,
            visibility: true,
            clean_tiny_areas: gen.clean_tiny_areas,
            ladders: gen.ladders,
            threads: 0,
        }
    }
}

impl Options {
    /// The options that a preset stands for. [`Preset::Custom`] stands for none in
    /// particular and gives the defaults.
    pub fn for_preset(preset: Preset) -> Options {
        let defaults = Options::default();
        match preset {
            Preset::Gmod | Preset::Custom => defaults,
            Preset::MeshOnly => Options {
                hiding_spots: false,
                visibility: false,
                ..defaults
            },
            Preset::Full => Options {
                sniper_spots: true,
                encounter_spots: true,
                ..defaults
            },
        }
    }

    /// The preset that stands for exactly these options.
    pub fn preset(&self) -> Preset {
        [Preset::Gmod, Preset::MeshOnly, Preset::Full]
            .into_iter()
            .find(|&preset| *self == Options::for_preset(preset))
            .unwrap_or(Preset::Custom)
    }

    /// Whether any kind of prop is solid, which takes the game's models.
    pub(crate) fn needs_models(&self) -> bool {
        self.static_props || self.dynamic_props || self.loose_props
    }

    /// The options as the library takes them, or what it says is wrong with them.
    pub fn to_core(&self) -> Result<(GenOptions, SolidOptions), String> {
        let gen = GenOptions {
            hull: HullOptions {
                half_width: self.half_width,
                height: self.height,
                half_height: self.height / 2.0,
                crouch_height: self.crouch_height,
                step_height: self.step_height,
                jump_height: self.jump_height,
                jump_crouch_height: self.jump_crouch_height,
                death_drop: self.death_drop,
                ..HullOptions::default()
            },
            slope_limit: self.slope_limit,
            slope_tolerance: self.slope_tolerance,
            area_max_size: self.area_max_size,
            fence_tops: self.fence_tops,
            fixup_jump_areas: self.fixup_jump_areas,
            jump_connections: self.jump_connections,
            coplanar_slope_limit: self.coplanar_slope_limit,
            coplanar_slope_limit_displacement: self.coplanar_slope_limit_displacement,
            spawn_fallback: self.spawn_fallback,
            ladders: self.ladders,
            analysis: AnalysisOptions {
                hiding_spots: self.hiding_spots,
                sniper_spots: self.sniper_spots,
                encounter_spots: self.encounter_spots,
                // Always 0 in GMod, so there is nothing to choose.
                occupy_times: false,
                visibility: self.visibility,
            },
            seed_all_walkable: self.seed_all_walkable,
            clean_tiny_areas: self.clean_tiny_areas,
            threads: self.threads as usize,
            max_view_distance: self.max_view_distance,
            ..GenOptions::default()
        };
        gen.validate()?;
        let solid = SolidOptions {
            brush_entities: self.brush_entities,
            static_props: self.static_props,
            dynamic_props: self.dynamic_props,
            loose_props: self.loose_props,
        };
        Ok((gen, solid))
    }
}

/// What the library says is wrong with an option, without the names that options
/// have in its code.
pub(crate) fn in_plain_words(why: &str) -> String {
    why.replace('_', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map, Value};
    use std::path::Path;

    /// The defaults with some fields changed, by the names that the window uses.
    fn with(changes: &Map<String, Value>) -> Options {
        let mut all = serde_json::to_value(Options::default()).unwrap();
        for (name, value) in changes {
            // A misspelt name would otherwise change nothing.
            *all.get_mut(name).expect(name) = value.clone();
        }
        serde_json::from_value(all).unwrap()
    }

    #[test]
    fn the_defaults_are_the_librarys_with_the_analysis_of_gmod() {
        let (gen, solid) = Options::default().to_core().unwrap();
        let expected = GenOptions {
            analysis: AnalysisOptions {
                hiding_spots: true,
                visibility: true,
                ..AnalysisOptions::default()
            },
            ..GenOptions::default()
        };
        assert_eq!(gen, expected);
        let expected = SolidOptions::default();
        assert_eq!(format!("{solid:?}"), format!("{expected:?}"));
    }

    #[test]
    fn presets_and_options_agree() {
        for preset in [Preset::Gmod, Preset::MeshOnly, Preset::Full] {
            let options = Options::for_preset(preset);
            assert_eq!(options.preset(), preset);
            options.to_core().unwrap();
        }
        let analysis = |preset| Options::for_preset(preset).to_core().unwrap().0.analysis;
        assert!(!analysis(Preset::MeshOnly).any());
        assert_eq!(Options::default().preset(), Preset::Gmod);
        let gmod = AnalysisOptions {
            hiding_spots: true,
            visibility: true,
            ..AnalysisOptions::default()
        };
        assert_eq!(analysis(Preset::Gmod), gmod);
        let full = AnalysisOptions {
            sniper_spots: true,
            encounter_spots: true,
            ..gmod
        };
        assert_eq!(analysis(Preset::Full), full);
    }

    /// Also shows that every field gets to the library.
    #[test]
    fn any_single_change_is_custom_and_reaches_the_library() {
        for preset in [Preset::Gmod, Preset::MeshOnly, Preset::Full] {
            let options = Options::for_preset(preset);
            let Value::Object(fields) = serde_json::to_value(&options).unwrap() else {
                panic!("not an object");
            };
            let core = |options: &Options| format!("{:?}", options.to_core());
            for (name, value) in &fields {
                let changed = match value {
                    Value::Bool(on) => json!(!on),
                    Value::Number(n) if n.is_u64() => json!(n.as_u64().unwrap() + 1),
                    // Still in range for all of them.
                    Value::Number(n) => json!(n.as_f64().unwrap() * 0.9),
                    other => panic!("{name}: {other}"),
                };
                let mut fields = fields.clone();
                fields.insert(name.clone(), changed);
                let changed: Options = serde_json::from_value(fields.into()).unwrap();
                assert_eq!(changed.preset(), Preset::Custom, "{name}");
                assert_ne!(core(&changed), core(&options), "{name}");
            }
        }
    }

    #[test]
    fn values_out_of_range_get_the_librarys_message() {
        for (name, value, message) in [
            (
                "slopeLimit",
                json!(1.5),
                "slope_limit must be above 0 and at most 1, not 1.5",
            ),
            (
                "areaMaxSize",
                json!(0),
                "area_max_size must be 1 to 200, not 0",
            ),
            ("threads", json!(257), "threads must be 0 to 256, not 257"),
            (
                "height",
                json!(-1),
                "height must be above 0 and at most 16384, not -1",
            ),
        ] {
            let options = with(&Map::from_iter([(name.to_owned(), value)]));
            assert_eq!(options.to_core().unwrap_err(), message);
        }
        for (name, message) in [
            ("sniperSpots", "sniper spots need hiding spots"),
            ("encounterSpots", "encounter spots need hiding spots"),
        ] {
            let changes = [("hidingSpots", json!(false)), (name, json!(true))];
            let options = with(
                &changes
                    .map(|(k, v)| (k.to_owned(), v))
                    .into_iter()
                    .collect(),
            );
            assert_eq!(options.to_core().unwrap_err(), message);
        }
    }

    /// `ui/src/lib/options.ts` has a copy of these limits, so that the window can
    /// answer while someone types. If this fails, that has to change too.
    #[test]
    fn the_limits_are_those_that_the_window_has() {
        type Range<'a> = (&'a str, &'a [f64], &'a [f64]);
        let part_of_one: [&[f64]; 2] = [&[0.001, 1.0], &[0.0, 1.001]];
        let length: [&[f64]; 2] = [&[0.001, 16384.0], &[0.0, 16385.0]];
        let mut ranges: Vec<Range> = vec![
            ("slopeTolerance", &[0.0, 5.0], &[-0.001]),
            ("areaMaxSize", &[1.0, 200.0], &[0.0, 201.0]),
            ("maxViewDistance", &[100.0, 100_000.0], &[99.0, 100_001.0]),
            ("threads", &[0.0, 256.0], &[257.0]),
        ];
        for name in [
            "slopeLimit",
            "coplanarSlopeLimit",
            "coplanarSlopeLimitDisplacement",
        ] {
            ranges.push((name, part_of_one[0], part_of_one[1]));
        }
        for name in [
            "halfWidth",
            "height",
            "crouchHeight",
            "stepHeight",
            "jumpHeight",
            "jumpCrouchHeight",
            "deathDrop",
        ] {
            ranges.push((name, length[0], length[1]));
        }
        let is_whole = |name| matches!(name, "areaMaxSize" | "threads");
        for (name, good, bad) in ranges {
            for (values, is_good) in [(good, true), (bad, false)] {
                for &value in values {
                    let json = match is_whole(name) {
                        true => json!(value as i64),
                        false => json!(value),
                    };
                    let options = with(&Map::from_iter([(name.to_owned(), json)]));
                    assert_eq!(options.to_core().is_ok(), is_good, "{name} {value}");
                }
            }
        }
    }

    /// The window has the rules of presets too, and checks them against the same
    /// file.
    #[test]
    fn the_windows_table_of_presets_holds() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/lib/presets.fixture.json");
        let text = std::fs::read(path).unwrap();
        let table: Value = serde_json::from_slice(&text).unwrap();
        let object = |value: &Value| value.as_object().unwrap().clone();
        let defaults = object(&table["defaults"]);
        let ours = object(&serde_json::to_value(Options::default()).unwrap());
        assert!(defaults.keys().eq(ours.keys()));
        assert_eq!(with(&defaults), Options::default());
        let cases = table["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let preset = with(&object(&case["changes"])).preset();
            assert_eq!(json!(preset), case["preset"], "{case}");
        }
    }

    #[test]
    fn the_json_of_options_is_pinned() {
        let expected = "{\"spawnFallback\":true,\"seedAllWalkable\":false,\"slopeLimit\":0.7,\
            \"slopeTolerance\":0.1,\"areaMaxSize\":50,\"fenceTops\":true,\"fixupJumpAreas\":true,\
            \"jumpConnections\":true,\"coplanarSlopeLimit\":0.99,\
            \"coplanarSlopeLimitDisplacement\":0.7,\"maxViewDistance\":6000.0,\"halfWidth\":16.0,\
            \"height\":71.0,\"crouchHeight\":55.0,\"stepHeight\":18.0,\"jumpHeight\":41.8,\
            \"jumpCrouchHeight\":64.0,\"deathDrop\":400.0,\"staticProps\":true,\
            \"brushEntities\":true,\"dynamicProps\":false,\"looseProps\":false,\
            \"hidingSpots\":true,\"sniperSpots\":false,\"encounterSpots\":false,\
            \"visibility\":true,\"cleanTinyAreas\":false,\
            \"ladders\":false,\"threads\":0}";
        let options = Options::default();
        assert_eq!(serde_json::to_string(&options).unwrap(), expected);
        assert_eq!(serde_json::from_str::<Options>(expected).unwrap(), options);
        // JavaScript writes whole numbers without a fraction.
        let whole = expected.replace(".0,", ",");
        assert_eq!(serde_json::from_str::<Options>(&whole).unwrap(), options);
        let presets = [Preset::Gmod, Preset::MeshOnly, Preset::Full, Preset::Custom];
        assert_eq!(
            json!(presets),
            json!(["gmod", "meshOnly", "full", "custom"])
        );
    }
}
