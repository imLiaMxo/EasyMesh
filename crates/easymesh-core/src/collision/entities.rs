//! Which brush entities block a trace.

use crate::bsp::Entity;

use EntitySolidity::{NotSolid, Solid, WalkThru};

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
    match class.as_str() {
        name if name.starts_with("trigger_") || NOT_SOLID.contains(&name) => NotSolid,
        name if name.starts_with("func_door") => WalkThru(WalkClass::FuncDoor),
        name if name.starts_with("prop_door") => WalkThru(WalkClass::PropDoor),
        // The generator ignores it whatever it is asked to walk through.
        "func_playerinfected_clip" => NotSolid,
        "func_brush" => match number("solidity") {
            0 => WalkThru(WalkClass::ToggleBrush),
            1 => NotSolid,
            _ => Solid,
        },
        // Takes no damage without health, so it cannot be shot out of the way.
        "func_breakable" | "func_breakable_surf"
            if number("health") != 0 && number("spawnflags") & BREAKS_ON_TRIGGER_ONLY == 0 =>
        {
            WalkThru(WalkClass::Breakable)
        }
        _ => Solid,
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
