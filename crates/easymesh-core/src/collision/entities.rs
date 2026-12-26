//! Which entities block a trace.

use crate::bsp::Entity;
use crate::props::PropSolid;

use EntitySolidity::{BoundsOnly, NotSolid, Solid, WalkThru};

/// Why the generator may walk through an entity although it is solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkClass {
    PropDoor,
    FuncDoor,
    Breakable,
    ToggleBrush,
}

impl WalkClass {
    /// The `WALK_THRU_` constant for this class.
    pub(super) fn flag(self) -> u8 {
        match self {
            WalkClass::PropDoor => super::WALK_THRU_PROP_DOORS,
            WalkClass::FuncDoor => super::WALK_THRU_FUNC_DOORS,
            WalkClass::Breakable => super::WALK_THRU_BREAKABLES,
            WalkClass::ToggleBrush => super::WALK_THRU_TOGGLE_BRUSHES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntitySolidity {
    NotSolid,
    Solid,
    /// Solid, unless a trace asks to pass through this class.
    WalkThru(WalkClass),
    /// Never stops a trace, but the place it takes up matters.
    BoundsOnly,
}

/// Classes that have a brush model but nothing to bump into.
const NOT_SOLID: [&str; 26] = [
    "func_illusionary",
    "func_areaportal",
    "func_areaportalwindow",
    "func_occluder",
    "func_clip_vphysics",
    "func_precipitation",
    "func_dustmotes",
    "func_dustcloud",
    "func_smokevolume",
    "func_viscluster",
    "func_buyzone",
    "func_bomb_target",
    "func_hostage_rescue",
    "func_nav_blocker",
    "func_nav_avoid",
    "func_nav_prefer",
    "func_nav_prerequisite",
    "func_water_analog",
    "func_ladder",
    "env_embers",
    "func_fish_pool",
    "func_proprespawnzone",
    "func_regenerate",
    "func_nobuild",
    "func_respawnroom",
    "func_respawnroomvisualizer",
];

/// The spawn flag of a breakable that only map logic can break.
const BREAKS_ON_TRIGGER_ONLY: i32 = 0x1;

// Spawn flags that turn collision off. The values are those of the published
// SDK; Garry's Mod's own entity definitions are still to be checked.
const ROTATING_NOT_SOLID: i32 = 0x40;
const TRAIN_PASSABLE: i32 = 0x8;
const MOVELINEAR_NOT_SOLID: i32 = 0x8;
const CONVEYOR_NOT_SOLID: i32 = 0x2;
const DOOR_PASSABLE: i32 = 0x8;
/// Not there until something turns it on.
const WALL_STARTS_OFF: i32 = 0x1;

/// How traces treat `entity`. Class names are compared without case.
///
/// Only what the engine's generator walks through counts as such. Platforms,
/// trains and pushable objects block it, wherever they were compiled.
pub(crate) fn classify(entity: &Entity) -> EntitySolidity {
    if entity.brush_model().is_none() {
        return NotSolid;
    }
    let class = entity.classname().to_ascii_lowercase();
    let number = |key| leading_int(entity.get(key).unwrap_or(""));
    let has_flag = |flag| number("spawnflags") & flag != 0;
    match class.as_str() {
        name if name.starts_with("trigger_") || NOT_SOLID.contains(&name) => NotSolid,
        // Lets everything through, open or closed.
        name if name.starts_with("func_door") && has_flag(DOOR_PASSABLE) => NotSolid,
        name if name.starts_with("func_door") => WalkThru(WalkClass::FuncDoor),
        name if name.starts_with("prop_door") => WalkThru(WalkClass::PropDoor),
        // The generator ignores it whatever it is asked to walk through.
        "func_playerinfected_clip" => NotSolid,
        "func_brush" => match number("solidity") {
            1 => NotSolid,
            // Always solid: disabling it only hides it.
            2 => Solid,
            // Not there until something turns it on.
            _ if number("startdisabled") != 0 => NotSolid,
            0 => WalkThru(WalkClass::ToggleBrush),
            _ => Solid,
        },
        "func_rotating" if has_flag(ROTATING_NOT_SOLID) => NotSolid,
        "func_tracktrain" | "func_tanktrain" if has_flag(TRAIN_PASSABLE) => NotSolid,
        // The second is an old name of the first.
        "func_movelinear" | "momentary_door" if has_flag(MOVELINEAR_NOT_SOLID) => NotSolid,
        "func_conveyor" if has_flag(CONVEYOR_NOT_SOLID) => NotSolid,
        "func_wall_toggle" if has_flag(WALL_STARTS_OFF) => NotSolid,
        // Stops vehicles only.
        "func_vehicleclip" => NotSolid,
        // Climbed, not bumped into. Ladders are found by its bounds.
        "func_simpleladder" => BoundsOnly,
        // Takes no damage without health, so it cannot be shot out of the way.
        "func_breakable" | "func_breakable_surf"
            if number("health") != 0 && !has_flag(BREAKS_ON_TRIGGER_ONLY) =>
        {
            WalkThru(WalkClass::Breakable)
        }
        _ => Solid,
    }
}

/// Whether `entity` is drawn in any way but the normal one, as glass, holograms
/// and hidden walls are. The engine keeps one byte of the number.
pub(crate) fn is_see_through(entity: &Entity) -> bool {
    leading_int(entity.get("rendermode").unwrap_or("")) & 0xff != 0
}

/// What part a prop entity plays in the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PropRole {
    /// Stays where it is.
    Fixed,
    Door,
    /// Can be pushed around.
    Loose,
}

// Spawn flags of props.
const DYNAMIC_NOT_SOLID: i32 = 0x100;
const PHYSICS_MOTION_DISABLED: i32 = 0x8;

/// How `entity` collides if it is a solid prop: one that shows a model instead
/// of brushes. Class names are compared without case.
///
/// A `prop_dynamic` that starts disabled is still solid, because the engine only
/// hides it. One without a `solid` key is not.
pub(crate) fn classify_prop(entity: &Entity) -> Option<(PropRole, PropSolid)> {
    let class = entity.classname().to_ascii_lowercase();
    let number = |key| leading_int(entity.get(key).unwrap_or(""));
    let has_flag = |flag| number("spawnflags") & flag != 0;
    match class.as_str() {
        "prop_dynamic" | "prop_dynamic_override" => {
            let solid = match number("solid") {
                2 => PropSolid::BoundingBox,
                6 => PropSolid::Collision,
                _ => return None,
            };
            (!has_flag(DYNAMIC_NOT_SOLID)).then_some((PropRole::Fixed, solid))
        }
        "prop_physics"
        | "prop_physics_multiplayer"
        | "prop_physics_override"
        | "prop_physics_respawnable" => {
            let role = if has_flag(PHYSICS_MOTION_DISABLED) {
                PropRole::Fixed
            } else {
                PropRole::Loose
            };
            Some((role, PropSolid::Collision))
        }
        "prop_door_rotating" => Some((PropRole::Door, PropSolid::Collision)),
        _ => None,
    }
}

/// The whole number `text` starts with, or 0, which is how the engine reads
/// numbers from key values.
fn leading_int(text: &str) -> i32 {
    let text = text.trim_start();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let value = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i32, |n, d| {
            n.saturating_mul(10).saturating_add(i32::from(d - b'0'))
        });
    sign * value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::parse_entities;

    fn solidity(pairs: &[(&str, &str)]) -> EntitySolidity {
        let mut text = r#"{ "model" "*1""#.to_owned();
        for (key, value) in pairs {
            text += &format!(r#" "{key}" "{value}""#);
        }
        classify(&parse_entities((text + "}").as_bytes())[0])
    }

    fn solidity_of(class: &str, pairs: &[(&str, &str)]) -> EntitySolidity {
        solidity(&[&[("classname", class)], pairs].concat())
    }

    fn of_class(class: &str) -> EntitySolidity {
        solidity(&[("classname", class)])
    }

    #[test]
    fn without_a_brush_model_nothing_is_solid() {
        let text = r#"{ "classname" "func_wall" }
            { "classname" "prop_door_rotating" "model" "models/door.mdl" }"#;
        for entity in parse_entities(text.as_bytes()) {
            assert_eq!(classify(&entity), NotSolid);
        }
    }

    #[test]
    fn volumes_without_collision() {
        for class in [
            "trigger_multiple",
            "Trigger_Hurt",
            "func_illusionary",
            "func_areaportal",
            "func_ladder",
            "func_buyzone",
            "func_respawnroomvisualizer",
            "env_embers",
            "func_playerinfected_clip",
            "func_vehicleclip",
        ] {
            assert_eq!(of_class(class), NotSolid, "{class}");
        }
    }

    #[test]
    fn doors() {
        for class in ["func_door", "func_door_rotating", "FUNC_DOOR"] {
            assert_eq!(of_class(class), WalkThru(WalkClass::FuncDoor), "{class}");
        }
        assert_eq!(
            of_class("prop_door_rotating"),
            WalkThru(WalkClass::PropDoor)
        );
    }

    #[test]
    fn breakables_need_health_and_to_break_when_shot() {
        let breakable = WalkThru(WalkClass::Breakable);
        for class in ["func_breakable", "func_breakable_surf"] {
            let with = |pairs: &[_]| solidity(&[&[("classname", class)], pairs].concat());
            assert_eq!(with(&[("health", "50")]), breakable);
            assert_eq!(with(&[("health", "50"), ("spawnflags", "2")]), breakable);
            assert_eq!(with(&[]), Solid);
            assert_eq!(with(&[("health", "0")]), Solid);
            assert_eq!(with(&[("health", "50"), ("spawnflags", "3")]), Solid);
        }
    }

    #[test]
    fn func_brush_goes_by_its_solidity() {
        let brush = |value| solidity(&[("classname", "func_brush"), ("Solidity", value)]);
        let toggle = WalkThru(WalkClass::ToggleBrush);
        assert_eq!(brush("0"), toggle);
        assert_eq!(brush("1"), NotSolid);
        assert_eq!(brush("2"), Solid);
        // Unset or unreadable numbers are zero to the engine.
        assert_eq!(brush(""), toggle);
        assert_eq!(of_class("func_brush"), toggle);
    }

    #[test]
    fn a_disabled_func_brush_is_solid_only_if_always_solid() {
        let brush = |disabled, solidity| {
            solidity_of(
                "func_brush",
                &[("StartDisabled", disabled), ("Solidity", solidity)],
            )
        };
        for disabled in ["1", "2"] {
            assert_eq!(brush(disabled, "0"), NotSolid);
            assert_eq!(brush(disabled, "1"), NotSolid);
            // The engine only hides these.
            assert_eq!(brush(disabled, "2"), Solid);
        }
        assert_eq!(brush("0", "0"), WalkThru(WalkClass::ToggleBrush));
        assert_eq!(brush("", "2"), Solid);
        // Other classes do not go by it here.
        assert_eq!(solidity_of("func_wall", &[("StartDisabled", "1")]), Solid);
    }

    #[test]
    fn spawn_flags_that_turn_collision_off() {
        for (class, flag) in [
            ("func_rotating", 64),
            ("func_tracktrain", 8),
            ("func_tanktrain", 8),
            ("func_movelinear", 8),
            ("momentary_door", 8),
            ("func_conveyor", 2),
            ("Func_MoveLinear", 8),
        ] {
            let with = |flags: i32| solidity_of(class, &[("spawnflags", &flags.to_string())]);
            assert_eq!(with(0), Solid, "{class}");
            assert_eq!(with(flag), NotSolid, "{class}");
            assert_eq!(with(flag | 1), NotSolid, "{class}");
            assert_eq!(with(1023 & !flag), Solid, "{class}");
        }
        assert_eq!(solidity_of("func_wall", &[("spawnflags", "75")]), Solid);
    }

    #[test]
    fn a_wall_that_starts_off_is_not_solid() {
        let wall = |flags| solidity_of("func_wall_toggle", &[("spawnflags", flags)]);
        assert_eq!((wall("0"), wall("2")), (Solid, Solid));
        assert_eq!((wall("1"), wall("3")), (NotSolid, NotSolid));
    }

    #[test]
    fn a_passable_door_is_not_solid() {
        let closed = WalkThru(WalkClass::FuncDoor);
        for class in ["func_door", "Func_Door_Rotating"] {
            let door = |flags| solidity_of(class, &[("spawnflags", flags)]);
            assert_eq!((door("0"), door("1015")), (closed, closed), "{class}");
            assert_eq!((door("8"), door("696")), (NotSolid, NotSolid), "{class}");
        }
    }

    #[test]
    fn a_simple_ladder_has_bounds_only() {
        assert_eq!(of_class("Func_SimpleLadder"), BoundsOnly);
    }

    #[test]
    fn everything_else_is_solid() {
        for class in [
            "func_wall",
            "func_detail_unknown",
            "",
            // Move or break, but the generator does not expect them to.
            "func_movelinear",
            "func_tracktrain",
            "func_rotating",
            "momentary_door",
            "func_physbox",
            "func_pushable",
        ] {
            assert_eq!(of_class(class), Solid, "{class}");
        }
    }

    fn prop(class: &str, pairs: &[(&str, &str)]) -> Option<(PropRole, PropSolid)> {
        let mut text = format!(r#"{{ "model" "models/a.mdl" "classname" "{class}""#);
        for (key, value) in pairs {
            text += &format!(r#" "{key}" "{value}""#);
        }
        classify_prop(&parse_entities((text + "}").as_bytes())[0])
    }

    #[test]
    fn dynamic_props_go_by_their_solid_key() {
        let collision = Some((PropRole::Fixed, PropSolid::Collision));
        let bounds = Some((PropRole::Fixed, PropSolid::BoundingBox));
        for class in ["prop_dynamic", "Prop_Dynamic_Override"] {
            assert_eq!(prop(class, &[("solid", "6")]), collision);
            assert_eq!(prop(class, &[("Solid", "2")]), bounds);
            assert_eq!(prop(class, &[("solid", "0")]), None);
            // The engine starts from not solid.
            assert_eq!(prop(class, &[]), None);
            // Disabled is only hidden.
            let disabled = [("solid", "6"), ("StartDisabled", "1")];
            assert_eq!(prop(class, &disabled), collision);
            for (flags, expected) in [
                ("255", collision),
                ("512", collision),
                ("256", None),
                ("320", None),
            ] {
                let pairs = [("solid", "6"), ("spawnflags", flags)];
                assert_eq!(prop(class, &pairs), expected, "{flags}");
            }
        }
    }

    #[test]
    fn physics_props_are_loose_unless_frozen() {
        for class in [
            "prop_physics",
            "prop_physics_multiplayer",
            "prop_physics_override",
            "prop_physics_respawnable",
        ] {
            let role = |flags| prop(class, &[("spawnflags", flags)]);
            let is = |role| Some((role, PropSolid::Collision));
            assert_eq!(prop(class, &[]), is(PropRole::Loose), "{class}");
            assert_eq!(role("256"), is(PropRole::Loose), "{class}");
            // Every other flag.
            assert_eq!(role("503"), is(PropRole::Loose), "{class}");
            assert_eq!(role("8"), is(PropRole::Fixed), "{class}");
            assert_eq!(role("264"), is(PropRole::Fixed), "{class}");
        }
    }

    #[test]
    fn other_classes_with_a_model_are_no_solid_props() {
        let door = prop("prop_door_rotating", &[]);
        assert_eq!(door, Some((PropRole::Door, PropSolid::Collision)));
        for class in ["prop_ragdoll", "prop_vehicle_jeep", "env_sprite", ""] {
            assert_eq!(prop(class, &[("solid", "6")]), None, "{class}");
        }
    }

    #[test]
    fn numbers_are_read_leniently() {
        for (text, number) in [
            ("12", 12),
            (" -3 ", -3),
            ("+4", 4),
            ("1.9", 1),
            ("7abc", 7),
            ("x", 0),
            ("-", 0),
            ("", 0),
            ("99999999999", i32::MAX),
        ] {
            assert_eq!(leading_int(text), number, "{text:?}");
        }
    }
}
