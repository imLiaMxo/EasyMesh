//! The entity lump: braced blocks of quoted key/value pairs.

use glam::Vec3;

/// One entity's key/value pairs, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entity {
    pairs: Vec<(String, String)>,
}

impl Entity {
    /// The value of `key`, ignoring case. The last duplicate wins.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// The class name, or `""` if the entity has none.
    pub fn classname(&self) -> &str {
        self.get("classname").unwrap_or("")
    }

    /// A value of the form `"x y z"`.
    pub fn vec3(&self, key: &str) -> Option<Vec3> {
        let mut parts = self.get(key)?.split_whitespace();
        let mut next = || {
            let n: f32 = parts.next()?.parse().ok()?;
            n.is_finite().then_some(n)
        };
        Some(Vec3::new(next()?, next()?, next()?))
    }

    /// The brush model this entity uses: `"model" "*3"` is model 3.
    pub fn brush_model(&self) -> Option<usize> {
        self.get("model")?.strip_prefix('*')?.parse().ok()
    }
}

/// Reads the entities up to the first NUL. Anything unfinished is dropped.
pub fn parse_entities(lump: &[u8]) -> Vec<Entity> {
    let text = lump.split(|&b| b == 0).next().unwrap_or_default();
    let text = String::from_utf8_lossy(text);

    let mut entities = Vec::new();
    let mut open: Option<Entity> = None;
    let mut key: Option<&str> = None;
    let mut rest: &str = &text;
    while let Some(at) = rest.find(['{', '}', '"']) {
        let (token, tail) = rest[at..].split_at(1);
        rest = tail;
        match token {
            "{" => {
                open = Some(Entity::default());
                key = None;
            }
            "}" => entities.extend(open.take()),
            _ => {
                let Some((string, tail)) = rest.split_once('"') else {
                    break;
                };
                rest = tail;
                if let Some(entity) = &mut open {
                    match key.take() {
                        Some(key) => entity.pairs.push((key.to_owned(), string.to_owned())),
                        None => key = Some(string),
                    }
                }
            }
        }
    }
    entities
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::vec3;

    fn one(body: &str) -> Entity {
        parse_entities(format!("{{ {body} }}").as_bytes()).remove(0)
    }

    #[test]
    fn entity_lump_oddities() {
        let ents = parse_entities(
            b"{\n\"classname\" \"a{b}\"\n\"k\" \"1\"\n\"K\" \"2\"\n}\n{\n\"classname\" \"\xff\xfe\"\n}",
        ); // no trailing NUL
        assert_eq!(ents.len(), 2);
        assert_eq!(ents[0].classname(), "a{b}");
        assert_eq!(ents[0].get("k"), Some("2"));
        assert_eq!(ents[1].classname(), "\u{fffd}\u{fffd}");
    }

    #[test]
    fn stops_at_the_nul_and_drops_unfinished_entities() {
        assert_eq!(parse_entities(b"{ \"a\" \"1\" }\0{ \"b\" \"2\" }").len(), 1);
        assert!(parse_entities(b"{ \"a\" \"1\"").is_empty());
        assert!(parse_entities(b"{ \"a\" \"unterminated }").is_empty());
        assert!(parse_entities(b"} \"stray\" }").is_empty());
        assert!(parse_entities(b"").is_empty());
    }

    #[test]
    fn a_key_without_a_value_is_dropped() {
        let ents = parse_entities(b"{ \"lonely\" } { \"a\" \"1\" }");
        assert_eq!(ents[0], Entity::default());
        assert_eq!(ents[1].get("a"), Some("1"));
        assert_eq!(ents[1].classname(), "");
    }

    #[test]
    fn reads_vectors_and_brush_models() {
        let e = one(r#""origin" " 1.5 -2  3 " "model" "*3""#);
        assert_eq!(e.vec3("ORIGIN"), Some(vec3(1.5, -2., 3.)));
        assert_eq!(e.brush_model(), Some(3));
        assert_eq!(e.vec3("missing"), None);

        let e = one(r#""origin" "1 2" "angles" "0 nan 0" "model" "models/a.mdl""#);
        assert_eq!(e.vec3("origin"), None);
        assert_eq!(e.vec3("angles"), None);
        assert_eq!(e.brush_model(), None);
    }
}
