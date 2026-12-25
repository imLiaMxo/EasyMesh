//! What can be changed about generation.

/// The size and abilities of whoever will walk the mesh, in map units. The
/// defaults are the ones GMod generates with.
#[derive(Clone, Debug, PartialEq)]
pub struct HullOptions {
    pub half_width: f32,
    pub height: f32,
    pub half_height: f32,
    pub crouch_height: f32,
    pub step_height: f32,
    pub jump_height: f32,
    pub jump_crouch_height: f32,
    /// The furthest fall that is survived.
    pub death_drop: f32,
    pub climb_up_height: f32,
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

/// How a mesh is generated. The defaults copy GMod, except that
/// `spawn_fallback` lets maps without an `info_player_start` be generated too.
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
    pub split_place_on_ground: bool,
    /// Start from another kind of spawn if there is no `info_player_start`.
    pub spawn_fallback: bool,
    /// Find the map's ladders, and start from their ends too. The engine's
    /// generator does neither outside Left 4 Dead: ladders are added by hand.
    pub ladders: bool,
}

impl Default for GenOptions {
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
            split_place_on_ground: false,
            spawn_fallback: true,
            ladders: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!o.split_place_on_ground && !o.ladders);
    }
}
