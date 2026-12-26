//! What can be changed about generation.

use super::MAX_COORD;

/// The most threads that can be asked for.
const MAX_THREADS: usize = 256;

/// The size and abilities of whoever will walk the mesh, in map units. The
/// defaults are the ones GMod generates with.
#[derive(Clone, Debug, PartialEq)]
pub struct HullOptions {
    pub half_width: f32,
    pub height: f32,
    /// Not worked out from `height`: whoever changes one has to change both.
    pub half_height: f32,
    pub crouch_height: f32,
    pub step_height: f32,
    /// Generation does not read this. It is here because the engine names it with
    /// the others, and analysis may need it.
    pub jump_height: f32,
    pub jump_crouch_height: f32,
    /// The furthest fall that is survived.
    pub death_drop: f32,
    pub climb_up_height: f32,
    /// Not read by generation either, like `jump_height`.
    pub cliff_height: f32,
}

impl Default for HullOptions {
    fn default() -> Self {
        HullOptions {
            half_width: 16.0,
            height: 71.0,
            half_height: 35.5,
            crouch_height: 55.0,
            step_height: 18.0,
            jump_height: 41.8,
            jump_crouch_height: 64.0,
            death_drop: 400.0,
            climb_up_height: 200.0,
            cliff_height: 300.0,
        }
    }
}

/// What is worked out about the areas once they are made. The default is nothing;
/// see [`GenOptions::gmod`] for what GMod works out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnalysisOptions {
    pub hiding_spots: bool,
    /// Needs `hiding_spots`, as it only tells which of them suit a sniper. GMod
    /// leaves this out unless `nav_quicksave` is 0.
    pub sniper_spots: bool,
    /// Needs `hiding_spots`. GMod leaves this out unless `nav_quicksave` is 0.
    pub encounter_spots: bool,
    pub visibility: bool,
}

impl AnalysisOptions {
    /// Whether there is anything to do.
    pub fn any(&self) -> bool {
        // Names every field, so that a new one cannot be forgotten here.
        let AnalysisOptions {
            hiding_spots,
            sniper_spots,
            encounter_spots,
            visibility,
        } = *self;
        hiding_spots || sniper_spots || encounter_spots || visibility
    }

    fn validate(&self) -> Result<(), String> {
        for (is_on, name) in [
            (self.encounter_spots, "encounter spots"),
            (self.sniper_spots, "sniper spots"),
        ] {
            if is_on && !self.hiding_spots {
                return Err(format!("{name} need hiding spots"));
            }
        }
        Ok(())
    }
}

/// How a mesh is generated. The areas that the defaults give are GMod's, except
/// that `spawn_fallback` lets maps without an `info_player_start` be generated
/// too.
///
/// The defaults include no analysis, which takes most of the time and is not
/// needed by everyone who wants the areas. [`GenOptions::gmod`] adds the analysis
/// that GMod does.
#[derive(Clone, Debug, PartialEq)]
pub struct GenOptions {
    pub hull: HullOptions,
    /// Ground is walkable if the upward part of its normal is at least this.
    pub slope_limit: f32,
    pub slope_tolerance: f32,
    /// The longest side of an area, in sampling steps.
    pub area_max_size: i32,
    pub fence_tops: bool,
    pub fixup_jump_areas: bool,
    pub jump_connections: bool,
    pub coplanar_slope_limit: f32,
    pub coplanar_slope_limit_displacement: f32,
    pub displacement_test: i32,
    /// Start from another kind of spawn if there is no `info_player_start`.
    pub spawn_fallback: bool,
    /// Find the map's ladders, and start from their ends too. The engine's
    /// generator does neither outside Left 4 Dead: ladders are added by hand.
    pub ladders: bool,
    pub analysis: AnalysisOptions,
    /// Start from all walkable ground, and not only from a spawn. The engine has
    /// nothing like it.
    pub seed_all_walkable: bool,
    /// Remove tiny groups of areas that are cut off from the rest. The engine has
    /// nothing like it.
    pub clean_tiny_areas: bool,
    /// How many threads analysis may use; 0 is as many as suit the machine. The
    /// result does not depend on it.
    pub threads: usize,
    /// How far apart areas can be and still see each other.
    pub max_view_distance: f32,
}

impl Default for GenOptions {
    /// The mesh only, without analysis. GMod would say of the file that it needs
    /// to be analyzed.
    fn default() -> Self {
        GenOptions {
            hull: HullOptions::default(),
            slope_limit: 0.7,
            slope_tolerance: 0.1,
            area_max_size: 50,
            fence_tops: true,
            fixup_jump_areas: true,
            jump_connections: true,
            coplanar_slope_limit: 0.99,
            coplanar_slope_limit_displacement: 0.7,
            displacement_test: 10000,
            spawn_fallback: true,
            ladders: false,
            analysis: AnalysisOptions::default(),
            seed_all_walkable: false,
            clean_tiny_areas: false,
            threads: 0,
            max_view_distance: 6000.0,
        }
    }
}

impl GenOptions {
    /// What GMod's `nav_generate` does if none of its settings are touched: the
    /// defaults, and then hiding spots and visibility.
    ///
    /// `nav_generate` always works out those two and marks the file as analyzed.
    /// It skips sniper spots and encounters, because `nav_quicksave` is 1.
    pub fn gmod() -> Self {
        GenOptions {
            analysis: AnalysisOptions {
                hiding_spots: true,
                visibility: true,
                ..AnalysisOptions::default()
            },
            ..GenOptions::default()
        }
    }

    /// Says which option is outside the range that generation works with.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=200).contains(&self.area_max_size) {
            let value = self.area_max_size;
            return Err(format!("area_max_size must be 1 to 200, not {value}"));
        }
        // Written so that NaN fails too.
        let part_of_one = |v: f32| v > 0.0 && v <= 1.0;
        for (name, value) in [
            ("slope_limit", self.slope_limit),
            ("coplanar_slope_limit", self.coplanar_slope_limit),
            (
                "coplanar_slope_limit_displacement",
                self.coplanar_slope_limit_displacement,
            ),
        ] {
            if !part_of_one(value) {
                return Err(format!("{name} must be above 0 and at most 1, not {value}"));
            }
        }
        let tolerance = self.slope_tolerance;
        if tolerance.is_nan() || tolerance < 0.0 {
            return Err(format!(
                "slope_tolerance must be 0 or more, not {tolerance}"
            ));
        }
        if self.displacement_test < 0 {
            let value = self.displacement_test;
            return Err(format!("displacement_test must be 0 or more, not {value}"));
        }
        if self.threads > MAX_THREADS {
            let value = self.threads;
            return Err(format!("threads must be 0 to {MAX_THREADS}, not {value}"));
        }
        let distance = self.max_view_distance;
        // NaN is outside too.
        if !(100.0..=100_000.0).contains(&distance) {
            return Err(format!(
                "max_view_distance must be 100 to 100000, not {distance}"
            ));
        }
        self.analysis.validate()?;
        self.hull.validate()
    }
}

impl HullOptions {
    fn validate(&self) -> Result<(), String> {
        // Names every field, so that a new one cannot be forgotten here.
        let HullOptions {
            half_width,
            height,
            half_height,
            crouch_height,
            step_height,
            jump_height,
            jump_crouch_height,
            death_drop,
            climb_up_height,
            cliff_height,
        } = *self;
        for (name, value) in [
            ("half_width", half_width),
            ("height", height),
            ("half_height", half_height),
            ("crouch_height", crouch_height),
            ("step_height", step_height),
            ("jump_height", jump_height),
            ("jump_crouch_height", jump_crouch_height),
            ("death_drop", death_drop),
            ("climb_up_height", climb_up_height),
            ("cliff_height", cliff_height),
        ] {
            // Searches go up or down these a unit at a time, so they need an end.
            // NaN fails too.
            if !(value > 0.0 && value <= MAX_COORD) {
                return Err(format!(
                    "{name} must be above 0 and at most {MAX_COORD}, not {value}"
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sets an option to each value and checks which ones are let through. A
    /// refusal has to name the option.
    fn check<T: Copy + std::fmt::Debug>(
        name: &str,
        set: impl Fn(&mut GenOptions, T),
        good: &[T],
        bad: &[T],
    ) {
        let validate = |&value: &T| {
            let mut opts = GenOptions::default();
            set(&mut opts, value);
            opts.validate()
        };
        for value in good {
            assert_eq!(validate(value), Ok(()), "{name} {value:?}");
        }
        for value in bad {
            let why = validate(value).expect_err(name);
            assert!(why.starts_with(&format!("{name} ")), "{name}: {why}");
        }
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(GenOptions::default().validate(), Ok(()));
    }

    #[test]
    fn whole_numbers_have_bounds() {
        let bad = [0, -1, 201, i32::MIN, i32::MAX];
        check("area_max_size", |o, v| o.area_max_size = v, &[1, 200], &bad);
        let good = [0, 1, i32::MAX];
        let set = |o: &mut GenOptions, v| o.displacement_test = v;
        check("displacement_test", set, &good, &[-1, i32::MIN]);
    }

    #[test]
    fn analysis_numbers_have_bounds() {
        let set = |o: &mut GenOptions, v| o.max_view_distance = v;
        let bad = [99.9, 100000.1, -1.0, 0.0, f32::NAN, f32::INFINITY];
        check("max_view_distance", set, &[100.0, 100000.0], &bad);
        let set = |o: &mut GenOptions, v| o.threads = v;
        check("threads", set, &[0, 1, 256], &[257, usize::MAX]);
    }

    #[test]
    fn some_analysis_needs_hiding_spots() {
        type Set = fn(&mut AnalysisOptions);
        let steps: [(Set, &str); 2] = [
            (
                |a| a.encounter_spots = true,
                "encounter spots need hiding spots",
            ),
            (|a| a.sniper_spots = true, "sniper spots need hiding spots"),
        ];
        for (set, why) in steps {
            let mut opts = GenOptions::default();
            set(&mut opts.analysis);
            assert_eq!(opts.validate(), Err(why.to_owned()));
            opts.analysis.hiding_spots = true;
            assert_eq!(opts.validate(), Ok(()));
        }
        let mut opts = GenOptions::default();
        opts.analysis.visibility = true;
        assert_eq!(opts.validate(), Ok(()));
    }

    #[test]
    fn slopes_have_bounds() {
        type Set = fn(&mut GenOptions, f32);
        let limits: [(&str, Set); 3] = [
            ("slope_limit", |o, v| o.slope_limit = v),
            ("coplanar_slope_limit", |o, v| o.coplanar_slope_limit = v),
            ("coplanar_slope_limit_displacement", |o, v| {
                o.coplanar_slope_limit_displacement = v
            }),
        ];
        let bad = [0.0, -0.5, 1.001, f32::NAN, f32::INFINITY];
        for (name, set) in limits {
            check(name, set, &[0.001, 1.0], &bad);
        }
        let set = |o: &mut GenOptions, v| o.slope_tolerance = v;
        check("slope_tolerance", set, &[0.0, 0.5], &[-0.001, f32::NAN]);
    }

    #[test]
    fn hull_numbers_have_bounds() {
        type Set = fn(&mut HullOptions, f32);
        let numbers: [(&str, Set); 10] = [
            ("half_width", |h, v| h.half_width = v),
            ("height", |h, v| h.height = v),
            ("half_height", |h, v| h.half_height = v),
            ("crouch_height", |h, v| h.crouch_height = v),
            ("step_height", |h, v| h.step_height = v),
            ("jump_height", |h, v| h.jump_height = v),
            ("jump_crouch_height", |h, v| h.jump_crouch_height = v),
            ("death_drop", |h, v| h.death_drop = v),
            ("climb_up_height", |h, v| h.climb_up_height = v),
            ("cliff_height", |h, v| h.cliff_height = v),
        ];
        let bad = [
            0.0,
            -1.0,
            16384.1,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        for (name, set) in numbers {
            check(name, |o, v| set(&mut o.hull, v), &[0.5, 16384.0], &bad);
        }
    }

    /// Names every step, so that a new one has to be decided on here.
    #[test]
    fn gmod_adds_hiding_spots_and_visibility_to_the_defaults() {
        let mut gmod = GenOptions::gmod();
        assert_eq!(gmod.validate(), Ok(()));
        let quick_save = AnalysisOptions {
            hiding_spots: true,
            sniper_spots: false,
            encounter_spots: false,
            visibility: true,
        };
        assert_eq!(gmod.analysis, quick_save);
        gmod.analysis = AnalysisOptions::default();
        assert_eq!(gmod, GenOptions::default());
    }

    #[test]
    fn defaults_are_gmods() {
        let o = GenOptions::default();
        assert_eq!(
            (
                o.slope_limit,
                o.area_max_size,
                o.hull.death_drop,
                o.hull.jump_crouch_height,
                o.hull.climb_up_height
            ),
            (0.7, 50, 400.0, 64.0, 200.0)
        );
        let h = o.hull;
        assert_eq!(
            (h.half_width, h.height, h.half_height, h.crouch_height),
            (16.0, 71.0, 35.5, 55.0)
        );
        assert_eq!(
            (h.step_height, h.jump_height, h.cliff_height),
            (18.0, 41.8, 300.0)
        );
        assert_eq!(
            (
                o.slope_tolerance,
                o.coplanar_slope_limit,
                o.coplanar_slope_limit_displacement,
                o.displacement_test
            ),
            (0.1, 0.99, 0.7, 10000)
        );
        assert!(o.fence_tops && o.fixup_jump_areas && o.jump_connections && o.spawn_fallback);
        assert!(!o.ladders);
        assert_eq!((o.threads, o.max_view_distance), (0, 6000.0));
        assert!(!o.seed_all_walkable && !o.clean_tiny_areas && !o.analysis.any());
    }
}
