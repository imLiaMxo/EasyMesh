//! Valve's KeyValues text, as Steam uses it for its library list and app
//! manifests: a key followed by either a value or a `{ ... }` block of more.

/// Longest text accepted, in bytes. Steam's own files are a few kilobytes.
pub(crate) const MAX_KV_TEXT: usize = 16 * 1024 * 1024;

/// Deepest nesting of blocks accepted. Steam's own files use about four; the
/// limit also keeps dropping a [`Kv`], which recurses, off the end of the stack.
const MAX_DEPTH: usize = 64;

/// Most keys accepted in one text, as each costs more memory than text.
const MAX_NODES: usize = 1_000_000;

/// A key and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kv {
    pub key: String,
    pub value: KvValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KvValue {
    Text(String),
    Block(Vec<Kv>),
}

impl Kv {
    /// The first child with this key, ignoring ASCII case.
    pub fn get(&self, key: &str) -> Option<&Kv> {
        let is_wanted = |child: &&Kv| child.key.eq_ignore_ascii_case(key);
        self.children().iter().find(is_wanted)
    }

    /// The value, if it is not a block.
    pub fn text(&self) -> Option<&str> {
        match &self.value {
            KvValue::Text(text) => Some(text),
            KvValue::Block(_) => None,
        }
    }

    /// What is in the block; nothing if the value is not one.
    pub fn children(&self) -> &[Kv] {
        match &self.value {
            KvValue::Text(_) => &[],
            KvValue::Block(children) => children,
        }
    }
}

/// Reads the one key, usually with a block, that the text consists of. `None`
/// if it is malformed or beyond the limits.
///
/// Tokens are quoted, with the escapes `\\`, `\"`, `\n` and `\t`, or bare
/// words. A `//` between tokens starts a comment.
pub fn parse_kv(text: &str) -> Option<Kv> {
    if text.len() > MAX_KV_TEXT {
        return None;
    }
    let mut tokens = Tokens {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
    };
    let mut nodes = 0;
    // The blocks that are open, outermost first, with what they hold so far.
    let mut open: Vec<(String, Vec<Kv>)> = Vec::new();
    loop {
        let (key, value) = match tokens.next()? {
            Token::Close => {
                let (key, children) = open.pop()?;
                (key, KvValue::Block(children))
            }
            Token::Open => return None,
            Token::Text(key) => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return None;
                }
                match tokens.next()? {
                    Token::Text(value) => (key, KvValue::Text(value)),
                    Token::Open if open.len() < MAX_DEPTH => {
                        open.push((key, Vec::new()));
                        continue;
                    }
                    Token::Open | Token::Close => return None,
                }
            }
        };
        let done = Kv { key, value };
        match open.last_mut() {
            Some((_, children)) => children.push(done),
            None => return tokens.is_at_end().then_some(done),
        }
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

struct Tokens<'a> {
    rest: &'a str,
}

impl Tokens<'_> {
    /// Skips space and comments, and says whether nothing else is left.
    fn is_at_end(&mut self) -> bool {
        loop {
            self.rest = self.rest.trim_start();
            if !self.rest.starts_with("//") {
                return self.rest.is_empty();
            }
            let end = self.rest.find('\n').unwrap_or(self.rest.len());
            self.rest = &self.rest[end..];
        }
    }

    /// The next token; `None` at the end, or if a quote is never closed.
    fn next(&mut self) -> Option<Token> {
        if self.is_at_end() {
            return None;
        }
        if let Some(rest) = self.rest.strip_prefix('{') {
            self.rest = rest;
            return Some(Token::Open);
        }
        if let Some(rest) = self.rest.strip_prefix('}') {
            self.rest = rest;
            return Some(Token::Close);
        }
        if let Some(rest) = self.rest.strip_prefix('"') {
            self.rest = rest;
            return self.quoted().map(Token::Text);
        }
        let ends_word = |c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"');
        let end = self.rest.find(ends_word).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(Token::Text(word.to_owned()))
    }

    /// The rest of a quoted token, after its opening quote.
    fn quoted(&mut self) -> Option<String> {
        let mut text = String::new();
        loop {
            let stop = self.rest.find(['"', '\\'])?;
            text.push_str(&self.rest[..stop]);
            let is_quote = self.rest[stop..].starts_with('"');
            self.rest = &self.rest[stop + 1..];
            if is_quote {
                return Some(text);
            }
            let escaped = match self.rest.chars().next()? {
                '\\' => '\\',
                '"' => '"',
                'n' => '\n',
                't' => '\t',
                // Not an escape: the backslash stands for itself.
                _ => {
                    text.push('\\');
                    continue;
                }
            };
            text.push(escaped);
            self.rest = &self.rest[1..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> Option<String> {
        parse_kv(text)?.text().map(str::to_owned)
    }

    #[test]
    fn kv_reads_quoted_and_bare_tokens() {
        let text =
            "\u{feff}// a comment\nRoot // another\n{\n\tbare word\"quoted key\"\"a // b\"\n\
                    Block{x{}y \"\"}\n}\n// the end";
        let root = parse_kv(text).unwrap();
        assert_eq!(root.key, "Root");
        assert_eq!(root.text(), None);
        assert_eq!(root.get("BARE").unwrap().text(), Some("word"));
        assert_eq!(root.get("Quoted Key").unwrap().text(), Some("a // b"));
        let block = root.get("block").unwrap();
        let keys: Vec<&str> = block.children().iter().map(|k| k.key.as_str()).collect();
        assert_eq!(keys, ["x", "y"]);
        assert_eq!(block.get("x").unwrap().value, KvValue::Block(Vec::new()));
        assert_eq!(block.get("y").unwrap().text(), Some(""));
        assert!(block.get("y").unwrap().children().is_empty());
        assert!(root.get("missing").is_none());
    }

    #[test]
    fn kv_understands_escapes() {
        assert_eq!(value(r#"k "a\\b\"c\nd\te""#).unwrap(), "a\\b\"c\nd\te");
        // Others are not escapes, so the backslash is kept.
        assert_eq!(value(r#"k "D:\Games""#).unwrap(), r"D:\Games");
    }

    #[test]
    fn kv_rejects_unbalanced_braces_and_survives_garbage() {
        for bad in [
            "",
            "// nothing",
            "key",
            "{",
            "}",
            "{}",
            "key }",
            "key {",
            "key { a",
            "key { a }",
            "key { a b",
            "key { a { b c }",
            "key { a b } }",
            "key value more",
            "key \"value",
            "key \"value\\",
            "key { { a b } }",
        ] {
            assert_eq!(parse_kv(bad), None, "{bad:?}");
        }

        let good = r#""a" { "b" "c\\d" e f // g
            "h" { "i" "j" } }"#;
        assert!(parse_kv(good).is_some());
        for end in 0..good.len() {
            assert_eq!(parse_kv(&good[..end]), None, "{end}");
        }
        for i in 0..good.len() {
            for flip in 1..=255 {
                let mut bytes = good.as_bytes().to_vec();
                bytes[i] ^= flip;
                let _ = parse_kv(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    #[test]
    fn kv_limits_nesting() {
        let nested = |depth| format!("{}a b{}", "k{".repeat(depth), "}".repeat(depth));
        assert!(parse_kv(&nested(MAX_DEPTH)).is_some());
        assert_eq!(parse_kv(&nested(MAX_DEPTH + 1)), None);
        assert_eq!(parse_kv(&"k{".repeat(1_000_000)), None);
    }

    #[test]
    fn kv_limits_size_and_node_count() {
        // The block itself is a node too.
        let with_children = |count| format!("k{{{}}}", "a b ".repeat(count));
        assert!(parse_kv(&with_children(MAX_NODES - 1)).is_some());
        assert_eq!(parse_kv(&with_children(MAX_NODES)), None);

        let padded = |length: usize| format!("k v{}", " ".repeat(length - 3));
        assert!(parse_kv(&padded(MAX_KV_TEXT)).is_some());
        assert_eq!(parse_kv(&padded(MAX_KV_TEXT + 1)), None);
    }
}
