//! YAML frontmatter loading on top of libyaml's scanner and parser, in safe Rust.
//!
//! Frontmatter used to be read with `serde_yaml`, which drives libyaml through the unsafe
//! `unsafe-libyaml` translation (unmaintained: RUSTSEC-2024-0449). [`super::libyaml`] is the
//! same scanner and parser in safe Rust (vendored from `libyaml-safer`), so the lexical rules
//! (tabs, comments, indicators, block scalars, BOMs, line breaks, printable characters) stay
//! those of libyaml. This module replaces the part of `serde_yaml` that turned libyaml events
//! into values, with the same observable behaviour, so existing `page_index.json` files and
//! skill metadata do not change:
//!
//! - plain scalars resolve with the same rules (`012` stays a string, `0b101` is 5, `-0x1F` is
//!   -31, `1e400` stays a string, integers just past the 64-bit range fail the document);
//! - core-schema tags force their type even on quoted scalars (`!!int "5"` is 5), a mismatch
//!   fails the document, and other core tags (`!!binary`, `!!timestamp`) keep their text;
//! - local tags (`!foo`, and the non-specific `!`) are transparent in values, but a tagged root
//!   is not a mapping and a tagged key is not a string key;
//! - duplicate keys (compared as values: `1` and `1.0` differ, `0` and `-0` do not), unknown
//!   aliases, nesting deeper than 128 collections and alias expansion bombs fail the document;
//!   keys that are not strings are skipped;
//! - anything but exactly one document fails.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Number, Value};

use super::libyaml::{Event, Parser, ScalarStyle};

const TAG_BOOL: &[u8] = b"tag:yaml.org,2002:bool";
const TAG_INT: &[u8] = b"tag:yaml.org,2002:int";
const TAG_FLOAT: &[u8] = b"tag:yaml.org,2002:float";
const TAG_NULL: &[u8] = b"tag:yaml.org,2002:null";

/// Deepest collection nesting `serde_yaml` deserializes (alias expansion included).
const MAX_DEPTH: usize = 128;

/// `serde_yaml` fails a document once alias dereferences exceed this many per node event.
const ALIAS_JUMPS_PER_EVENT: usize = 100;

/// Parse a frontmatter body into its root `(key, value)` pairs in source order.
///
/// Returns `None` when the body is not valid YAML, holds more or fewer than one document,
/// or its root is not an untagged mapping.
pub fn parse_root_mapping(body: &str) -> Option<Vec<(String, Value)>> {
    let events = parse_events(body)?;
    let document = Document::load(&events)?;
    let mut replay = Replay {
        document: &document,
        jumps: 0,
        max_jumps: document.events.len().saturating_mul(ALIAS_JUMPS_PER_EVENT),
    };
    let mut pos = 0;
    let Yaml::Map(entries) = replay.node(&mut pos, MAX_DEPTH)? else {
        return None;
    };
    Some(string_entries(entries))
}

/// Every event of the stream, as `serde_yaml` sets libyaml up (UTF-8 input); `None` on the
/// first scanner or parser error.
///
/// The parser is a state machine, so deeply nested input cannot overflow the stack.
fn parse_events(body: &str) -> Option<Vec<Event>> {
    Parser::new(body).ok()?.collect::<Result<_, _>>().ok()
}

/// A node as `serde_yaml::Value` holds it.
enum Yaml {
    Null,
    Bool(bool),
    PosInt(u64),
    NegInt(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Self>),
    Map(Vec<(Self, Self)>),
    /// A node with a local (`!name`) or non-specific (`!`) tag, stored as `serde_yaml`'s
    /// `parse_tag` gives it (without the first `!`, unless that leaves nothing).
    Tagged(String, Box<Self>),
}

impl Yaml {
    /// `serde_yaml` stores every non-negative integer as unsigned.
    fn from_i64(int: i64) -> Self {
        u64::try_from(int).map_or(Self::NegInt(int), Self::PosInt)
    }
}

/// A node event of the document, with aliases already turned into anchor ids.
enum Node<'a> {
    Alias(usize),
    Scalar {
        tag: Option<&'a [u8]>,
        value: &'a str,
        style: ScalarStyle,
    },
    SequenceStart(Option<&'a [u8]>),
    SequenceEnd,
    MappingStart(Option<&'a [u8]>),
    MappingEnd,
}

/// The single document as `serde_yaml`'s loader records it.
struct Document<'a> {
    events: Vec<Node<'a>>,
    /// Where each anchor id's node starts in `events`.
    aliases: HashMap<usize, usize>,
}

impl<'a> Document<'a> {
    /// Record the node events and anchors of the only document; `None` for an unknown alias
    /// or a second document.
    ///
    /// Like `serde_yaml`, an anchor gets the id `anchors.len()` when its node starts. A
    /// redefined name does not grow the map, so the next new name reuses an id and moves it
    /// to its own node: aliases are resolved through the final positions, which can be a
    /// different or later node, or a collection that contains the alias.
    fn load(events: &'a [Event]) -> Option<Self> {
        let mut anchors: HashMap<&'a str, usize> = HashMap::new();
        let mut document = Self {
            events: Vec::new(),
            aliases: HashMap::new(),
        };
        let mut documents = 0_usize;
        for event in events {
            let (anchor, node) = match event {
                Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => continue,
                Event::DocumentStart => {
                    documents += 1;
                    if documents > 1 {
                        return None;
                    }
                    continue;
                }
                Event::Alias { anchor } => (None, Node::Alias(*anchors.get(anchor.as_str())?)),
                Event::Scalar {
                    anchor,
                    tag,
                    value,
                    style,
                } => (
                    anchor.as_deref(),
                    Node::Scalar {
                        tag: tag.as_deref(),
                        value,
                        style: *style,
                    },
                ),
                Event::SequenceStart { anchor, tag } => {
                    (anchor.as_deref(), Node::SequenceStart(tag.as_deref()))
                }
                Event::SequenceEnd => (None, Node::SequenceEnd),
                Event::MappingStart { anchor, tag } => {
                    (anchor.as_deref(), Node::MappingStart(tag.as_deref()))
                }
                Event::MappingEnd => (None, Node::MappingEnd),
            };
            if let Some(anchor) = anchor {
                let id = anchors.len();
                anchors.insert(anchor, id);
                document.aliases.insert(id, document.events.len());
            }
            document.events.push(node);
        }
        Some(document)
    }
}

/// Builds values from the document the way `serde_yaml` deserializes a `Value`: an alias
/// replays the events of its anchor's node.
struct Replay<'d, 'a> {
    document: &'d Document<'a>,
    /// Alias dereferences so far, replays included.
    jumps: usize,
    max_jumps: usize,
}

impl Replay<'_, '_> {
    /// The node starting at `pos`, leaving `pos` after it. `depth` is how many more nested
    /// collections are allowed; replays keep counting from where the alias is.
    fn node(&mut self, pos: &mut usize, depth: usize) -> Option<Yaml> {
        let events = &self.document.events;
        let event = events.get(*pos)?;
        *pos += 1;
        match event {
            Node::Alias(id) => {
                self.jumps += 1;
                if self.jumps > self.max_jumps {
                    return None;
                }
                let mut target = *self.document.aliases.get(id)?;
                self.node(&mut target, depth)
            }
            Node::Scalar { tag, value, style } => {
                Some(wrap_local_tag(*tag, resolve_scalar(value, *style, *tag)?))
            }
            Node::SequenceStart(tag) => {
                let depth = depth.checked_sub(1)?;
                let mut items = Vec::new();
                while !matches!(events.get(*pos)?, Node::SequenceEnd) {
                    items.push(self.node(pos, depth)?);
                }
                *pos += 1;
                Some(wrap_local_tag(*tag, Yaml::Seq(items)))
            }
            Node::MappingStart(tag) => {
                let depth = depth.checked_sub(1)?;
                let mut items = Vec::new();
                while !matches!(events.get(*pos)?, Node::MappingEnd) {
                    items.push(self.node(pos, depth)?);
                }
                *pos += 1;
                Some(wrap_local_tag(*tag, Yaml::Map(map_entries(items)?)))
            }
            Node::SequenceEnd | Node::MappingEnd => None,
        }
    }
}

/// Wrap a node in its local tag (`!name`, or the non-specific `!`); `serde_yaml` keeps other
/// tags, and local tags that are not UTF-8 (from `%XX` escapes), out of the value.
fn wrap_local_tag(tag: Option<&[u8]>, value: Yaml) -> Yaml {
    match tag.filter(|tag| tag.starts_with(b"!")).map(str::from_utf8) {
        Some(Ok(tag)) => Yaml::Tagged(strip_bang(tag).to_owned(), Box::new(value)),
        _ => value,
    }
}

/// `tag` without its first `!`, unless that leaves nothing (`serde_yaml`'s `parse_tag`, and
/// again `nobang` when tags are compared).
fn strip_bang(tag: &str) -> &str {
    tag.strip_prefix('!')
        .filter(|rest| !rest.is_empty())
        .unwrap_or(tag)
}

/// Pair up mapping items. Two keys equal as values (`k` and `'k'`, `0` and `-0`, the same
/// tag) are a duplicate, which fails the parse.
fn map_entries(items: Vec<Yaml>) -> Option<Vec<(Yaml, Yaml)>> {
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(items.len() / 2);
    let mut items = items.into_iter();
    while let Some(key) = items.next() {
        let value = items.next()?;
        let mut canonical = String::new();
        canonical_key(&key, &mut canonical);
        if !seen.insert(canonical) {
            return None;
        }
        entries.push((key, value));
    }
    Some(entries)
}

/// An encoding of `value` where equal `serde_yaml` values (and only those) encode alike.
fn canonical_key(value: &Yaml, out: &mut String) {
    let push_text = |out: &mut String, kind: char, text: &str| {
        out.push(kind);
        out.push_str(&text.len().to_string());
        out.push(':');
        out.push_str(text);
    };
    match value {
        Yaml::Null => out.push('n'),
        Yaml::Bool(b) => out.push(if *b { 'T' } else { 'F' }),
        Yaml::PosInt(int) => push_text(out, 'p', &int.to_string()),
        Yaml::NegInt(int) => push_text(out, 'i', &int.to_string()),
        // YAML has one NaN, and `-0.0 == 0.0` (adding 0.0 turns -0.0 into 0.0).
        Yaml::Float(f) if f.is_nan() => out.push('N'),
        Yaml::Float(f) => push_text(out, 'f', &(f + 0.0).to_bits().to_string()),
        Yaml::Str(text) => push_text(out, 's', text),
        Yaml::Seq(items) => {
            push_text(out, '[', &items.len().to_string());
            for item in items {
                canonical_key(item, out);
            }
        }
        Yaml::Map(entries) => {
            // Mappings compare without regard to order.
            let mut encoded: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    let mut entry = String::new();
                    canonical_key(key, &mut entry);
                    canonical_key(value, &mut entry);
                    entry
                })
                .collect();
            encoded.sort_unstable();
            push_text(out, '{', &encoded.len().to_string());
            for entry in encoded {
                push_text(out, 'e', &entry);
            }
        }
        Yaml::Tagged(tag, inner) => {
            // Tags compare after `nobang`: one more leading `!` goes (`!<!!x>` equals `!x`).
            push_text(out, 't', strip_bang(tag));
            canonical_key(inner, out);
        }
    }
}

/// Root or nested mapping entries as JSON, keeping string keys only.
fn string_entries(entries: Vec<(Yaml, Yaml)>) -> Vec<(String, Value)> {
    entries
        .into_iter()
        .filter_map(|(key, value)| match key {
            Yaml::Str(key) => Some((key, to_json(value))),
            _ => None,
        })
        .collect()
}

fn to_json(value: Yaml) -> Value {
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(b) => Value::Bool(b),
        Yaml::PosInt(int) => i64::try_from(int).map_or_else(
            |_| float_to_json(u64_to_f64(int)),
            |int| Value::Number(int.into()),
        ),
        Yaml::NegInt(int) => Value::Number(int.into()),
        Yaml::Float(f) => float_to_json(f),
        Yaml::Str(text) => Value::String(text),
        Yaml::Seq(items) => Value::Array(items.into_iter().map(to_json).collect()),
        Yaml::Map(entries) => {
            let mut obj = Map::new();
            obj.extend(string_entries(entries));
            Value::Object(obj)
        }
        Yaml::Tagged(_, inner) => to_json(*inner),
    }
}

/// Resolve one scalar from its text, style and full tag, as `serde_yaml` does.
fn resolve_scalar(text: &str, style: ScalarStyle, tag: Option<&[u8]>) -> Option<Yaml> {
    match tag {
        Some(TAG_BOOL) => parse_bool(text).map(Yaml::Bool),
        Some(TAG_INT) => match parse_int(text) {
            Int::Value(value) => Some(value),
            Int::NotAnInteger | Int::OutOfRange => None,
        },
        Some(TAG_FLOAT) => parse_float(text).map(Yaml::Float),
        Some(TAG_NULL) => parse_null(text).then_some(Yaml::Null),
        Some(tag) if tag.starts_with(b"!") && style == ScalarStyle::Plain => resolve_plain(text),
        None if style == ScalarStyle::Plain => resolve_plain(text),
        // `!!str`, `!!binary`, `!!timestamp`, quoted and block scalars: the text itself.
        _ => Some(Yaml::Str(text.to_owned())),
    }
}

/// Core-schema resolution of an untagged (or locally tagged) plain scalar.
fn resolve_plain(text: &str) -> Option<Yaml> {
    if text.is_empty() || parse_null(text) {
        return Some(Yaml::Null);
    }
    if let Some(b) = parse_bool(text) {
        return Some(Yaml::Bool(b));
    }
    match parse_int(text) {
        Int::Value(value) => return Some(value),
        Int::OutOfRange => return None,
        Int::NotAnInteger => {}
    }
    if !digits_but_not_number(text)
        && let Some(f) = parse_float(text)
    {
        return Some(Yaml::Float(f));
    }
    Some(Yaml::Str(text.to_owned()))
}

fn parse_null(text: &str) -> bool {
    matches!(text, "null" | "Null" | "NULL" | "~")
}

fn parse_bool(text: &str) -> Option<bool> {
    match text {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

/// Outcome of integer resolution.
enum Int {
    NotAnInteger,
    /// An integer outside the 64-bit range: it fails the document.
    OutOfRange,
    Value(Yaml),
}

/// Resolve an integer: unsigned 64-bit first, then negative 64-bit.
fn parse_int(text: &str) -> Int {
    if let Some(int) = parse_unsigned(text, u64::from_str_radix) {
        return Int::Value(Yaml::PosInt(int));
    }
    if let Some(int) = parse_negative(text, i64::from_str_radix) {
        return Int::Value(Yaml::from_i64(int));
    }
    if parse_unsigned(text, u128::from_str_radix).is_some()
        || parse_negative(text, i128::from_str_radix).is_some()
    {
        return Int::OutOfRange;
    }
    Int::NotAnInteger
}

/// Unsigned integer with an optional `+` sign: `0x`, `0o`, `0b` or decimal digits.
fn parse_unsigned<T>(
    text: &str,
    from_str_radix: fn(&str, u32) -> Result<T, std::num::ParseIntError>,
) -> Option<T> {
    let unsigned = text.strip_prefix('+').unwrap_or(text);
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = unsigned.strip_prefix(prefix) {
            if digits.starts_with(['+', '-']) {
                return None;
            }
            if let Ok(int) = from_str_radix(digits, radix) {
                return Some(int);
            }
        }
    }
    if unsigned.starts_with(['+', '-']) || digits_but_not_number(text) {
        return None;
    }
    from_str_radix(unsigned, 10).ok()
}

/// Negative integer: `-0x`, `-0o`, `-0b` or decimal digits.
fn parse_negative<T>(
    text: &str,
    from_str_radix: fn(&str, u32) -> Result<T, std::num::ParseIntError>,
) -> Option<T> {
    for (prefix, radix) in [("-0x", 16), ("-0o", 8), ("-0b", 2)] {
        if let Some(digits) = text.strip_prefix(prefix)
            && let Ok(int) = from_str_radix(&format!("-{digits}"), radix)
        {
            return Some(int);
        }
    }
    if digits_but_not_number(text) {
        return None;
    }
    from_str_radix(text, 10).ok()
}

fn parse_float(text: &str) -> Option<f64> {
    let unsigned = match text.strip_prefix('+') {
        Some(rest) if rest.starts_with(['+', '-']) => return None,
        Some(rest) => rest,
        None => text,
    };
    if matches!(unsigned, ".inf" | ".Inf" | ".INF") {
        return Some(f64::INFINITY);
    }
    if matches!(text, "-.inf" | "-.Inf" | "-.INF") {
        return Some(f64::NEG_INFINITY);
    }
    if matches!(text, ".nan" | ".NaN" | ".NAN") {
        return Some(f64::NAN);
    }
    unsigned.parse::<f64>().ok().filter(|f| f.is_finite())
}

/// Leading zeros followed only by digits (`012`, `-007`) are a string in YAML 1.2.
fn digits_but_not_number(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    digits.len() > 1 && digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit())
}

/// JSON has no NaN or infinity: those floats become `null`, as they always have.
fn float_to_json(f: f64) -> Value {
    Number::from_f64(f).map_or(Value::Null, Value::Number)
}

/// Nearest `f64` to `int`: both 32-bit halves convert exactly, and the high half is scaled
/// by a power of two, so the single rounding happens in the final addition.
fn u64_to_f64(int: u64) -> f64 {
    let high = u32::try_from(int >> 32).unwrap_or(u32::MAX);
    let low = u32::try_from(int & u64::from(u32::MAX)).unwrap_or(u32::MAX);
    f64::from(high).mul_add(4_294_967_296.0, f64::from(low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(body: &str) -> Option<Value> {
        let mut obj = Map::new();
        obj.extend(parse_root_mapping(body)?);
        Some(Value::Object(obj))
    }

    #[test]
    fn resolves_plain_numbers_like_serde_yaml() {
        assert_eq!(
            object(
                "a: 012\nb: -012\nc: 0b101\nd: -0x1F\ne: +0x1F\nf: -0o17\ng: 0X1F\nh: 1e400\ni: 012.5\nj: 1_000\nk: +12\nl: 0\nm: -0\nn: 1.\no: 0x8000000000000000\np: 9223372036854775807\nq: -9223372036854775808\nr: inf\ns: .NaN\nt: 08"
            ),
            Some(json!({
                "a": "012", "b": "-012", "c": 5, "d": -31, "e": 31, "f": -15, "g": "0X1F",
                "h": "1e400", "i": 12.5, "j": "1_000", "k": 12, "l": 0, "m": 0, "n": 1.0,
                "o": 9_223_372_036_854_775_808_f64, "p": 9_223_372_036_854_775_807_i64,
                "q": -9_223_372_036_854_775_808_i64, "r": "inf", "s": null, "t": "08"
            }))
        );
    }

    #[test]
    fn integers_just_past_64_bits_fail_like_serde_yaml() {
        for body in [
            "v: 18446744073709551616",
            "v: -9223372036854775809",
            "v: 0x10000000000000000",
            "v: !!int 18446744073709551616",
        ] {
            assert_eq!(object(body), None, "{body}");
        }
        assert_eq!(
            object("v: 340282366920938463463374607431768211456"),
            Some(json!({"v": 3.402_823_669_209_385e38}))
        );
    }

    #[test]
    fn core_tags_apply_to_quoted_scalars() {
        assert_eq!(
            object(
                "a: !!float 012\nb: !!float \"1e3\"\nc: !!bool \"True\"\nd: !!null \"~\"\ne: !!str 012\nf: !foo \"7\"\ng: !!binary 12\nh: !<tag:yaml.org,2002:int> 7\ni: ! 5\nj: !foo 5"
            ),
            Some(json!({
                "a": 12.0, "b": 1000.0, "c": true, "d": null, "e": "012", "f": "7", "g": "12",
                "h": 7, "i": 5, "j": 5
            }))
        );
    }

    #[test]
    fn local_tags_wrap_collections_and_keys() {
        assert_eq!(object("!custom {a: 1}"), None);
        assert_eq!(object("! {a: 1}"), None);
        assert_eq!(object("!!map {a: 1}"), Some(json!({"a": 1})));
        assert_eq!(
            object("a: !seq [1, 2]\nb: !map {c: 3}\n!k d: 4\ne: 5\n! f: 6\ng: {! h: 7}"),
            Some(json!({"a": [1, 2], "b": {"c": 3}, "e": 5, "g": {}}))
        );
    }

    #[test]
    fn duplicate_keys_compare_as_values() {
        for body in [
            "a: 1\n'a': 2",
            "0: a\n-0: b",
            "1.0: a\n1.0e0: b",
            ".nan: a\n.NaN: b",
            "~: a\nnull: b",
            "[1, 2]: a\n[1, 2]: b",
            "{x: 1, y: 2}: a\n{y: 2, x: 1}: b",
            "!t a: 1\n!t a: 2",
            "0.0: a\n-0.0: b",
        ] {
            assert_eq!(object(body), None, "{body}");
        }
        assert_eq!(
            object("1: a\n1.0: b\n'1': c\n!t x: d\n!u x: e\nx: f"),
            Some(json!({"1": "c", "x": "f"}))
        );
    }

    #[test]
    fn accepts_unindented_quoted_and_flow_continuation_lines() {
        assert_eq!(
            object(
                "a: \"one\ntwo\"\nb: 'it''s\nfine'\nc: \"x\n\ty\"\nd: [1, 2,\n3]\ne: {x: 1,\ny: 2}\nf:\n- j: [a,\nb]"
            ),
            Some(json!({
                "a": "one two", "b": "it's fine", "c": "x y", "d": [1, 2, 3],
                "e": {"x": 1, "y": 2}, "f": [{"j": ["a", "b"]}]
            }))
        );
    }

    #[test]
    fn lexical_rules_follow_libyaml() {
        for body in [
            "\ta: 1",
            "a: 1\n\t# c",
            "-\tb",
            ": v",
            "...\na: 1",
            "a: [?]",
            "a: &x.y 1",
            "a: !x#y 1",
            "a: {b\n: c}",
            "a: \u{7f}",
        ] {
            assert_eq!(object(body), None, "{body:?}");
        }
        assert_eq!(
            object("a: 'q'#c\nb: [-]\nc: [?x]\nd: |\n  x\ne:\n|\n  y\nf: >+\n  z"),
            Some(json!({
                "a": "q", "b": ["-"], "c": [{"x": null}], "d": "x\n", "e": "y\n", "f": "z"
            }))
        );
        assert_eq!(
            object("a: 1\r\nb: 2\rc: 3\u{85}d: \"x\u{feff}y\""),
            Some(json!({"a": 1, "b": 2, "c": 3, "d": "x\u{feff}y"}))
        );
        assert_eq!(object("\u{feff}a: 1"), Some(json!({"a": 1})));
    }

    #[test]
    fn escaped_tags_keep_libyaml_bytes() {
        // `%XX` escapes are raw bytes: a local tag that is not UTF-8 is dropped from the value
        // (the root stays a mapping), and a `%00` ends the tag like libyaml's C strings.
        assert_eq!(object("k: !a%C3%A9 5"), Some(json!({"k": 5})));
        assert_eq!(object("k: !a%ED%A0%80 x"), Some(json!({"k": "x"})));
        assert_eq!(object("!a%ED%A0%80\nk: 1"), Some(json!({"k": 1})));
        assert_eq!(object("!a%ED%A0%80 k: 1"), Some(json!({"k": 1})));
        assert_eq!(object("k: !%00x 5"), Some(json!({"k": 5})));
        assert_eq!(object("k: !<a%00b> 5"), Some(json!({"k": "5"})));
        assert_eq!(object("k: !!int%00x '5'"), Some(json!({"k": 5})));
        assert_eq!(object("k: !a%C3 5"), None, "truncated UTF-8 sequence");
    }

    #[test]
    fn scanner_edge_cases_match_unsafe_libyaml() {
        // A backslash at the end of a double-quoted scalar is an unknown escape, not a panic.
        assert_eq!(object("k: \"\\"), None);
        assert_eq!(object("k: \"a\\"), None);
        // A simple key may span 1024 bytes of UTF-8 (`unsafe-libyaml` counts bytes).
        let key = |unit: &str, count: usize| format!("{}: 1", unit.repeat(count));
        assert!(object(&key("\u{e9}", 512)).is_some());
        assert_eq!(object(&key("\u{e9}", 513)), None);
        assert!(object(&key("a", 1024)).is_some());
        assert_eq!(object(&key("a", 1025)), None);
        // LS and PS are line breaks that stay in the text instead of becoming LF.
        assert_eq!(
            object("a: \"x\u{2028}y\"\nb: |\n  x\u{2029}  y\nc: x\u{2028}  y"),
            Some(json!({"a": "x\u{2028}y", "b": "x\u{2029}y\n", "c": "x\u{2028}y"}))
        );
    }

    #[test]
    fn documents_other_than_one_fail() {
        assert_eq!(object(""), None);
        assert_eq!(object("a: 1\n---\nb: 2"), None);
        assert_eq!(object("a: 1\n..."), Some(json!({"a": 1})));
    }

    #[test]
    fn nesting_and_alias_limits_fail_the_document() {
        let nested = |depth: usize| format!("a: {}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(object(&nested(127)).is_some());
        assert_eq!(object(&nested(128)), None);
        assert_eq!(object(&nested(20_000)), None, "no stack overflow");
        assert_eq!(
            object("a: &x [[[1]]]\nb: [[[[[*x]]]]]"),
            Some(json!({"a": [[[1]]], "b": [[[[[[[[1]]]]]]]]}))
        );
        assert_eq!(object("a: &x [*x]"), None, "an alias inside its own anchor");
        assert_eq!(
            object("a: &x 1\nb: &x [*x]"),
            None,
            "an anchor name refers to the newest, still open, node"
        );
        assert_eq!(
            object("a: &x 1\nb: &x 2\nc: *x"),
            Some(json!({"a": 1, "b": 2, "c": 2}))
        );
        assert_eq!(object("a: *x"), None, "an unknown alias");
    }

    #[test]
    fn redefined_anchors_reuse_ids_like_serde_yaml() {
        // An anchor's id is the number of distinct names seen so far, so after a redefinition
        // the next new name takes over an existing id and its aliases.
        assert_eq!(
            object("a: &x\n  b: &x 1\nc: *x"),
            Some(json!({"a": {"b": 1}, "c": 1}))
        );
        assert_eq!(
            object("a: &x 1\nb: &x 2\nc: &y 3\nd: *x"),
            Some(json!({"a": 1, "b": 2, "c": 3, "d": 3}))
        );
        assert_eq!(
            object("a: &x 1\nb: &x 2\nc: *x\nd: &y [q]"),
            Some(json!({"a": 1, "b": 2, "c": ["q"], "d": ["q"]}))
        );
        assert_eq!(
            object("a: &x 1\nb: &x\n  - *x\n  - &x []"),
            Some(json!({"a": 1, "b": [[], []]}))
        );
        assert_eq!(object("a: &x 1\nb: &x 2\nc: *x\nd: &y\n  e: *x"), None);
        assert_eq!(
            object("a: &x 1\nb: &x 2\n*x : v\nd: &y k"),
            Some(json!({"a": 1, "b": 2, "k": "v", "d": "k"}))
        );
        assert_eq!(
            object("a: &x {k: 1}\nb: &y {k: *x}\nc: &x 3\nd: *y"),
            Some(json!({"a": {"k": 1}, "b": {"k": {"k": 1}}, "c": 3, "d": {"k": {"k": 1}}}))
        );
    }

    #[test]
    fn tags_compare_after_two_bang_strips() {
        assert_eq!(object("!<!!foo> a: 1\n!foo a: 2\nk: v"), None);
        assert_eq!(object("!<!foo> a: 1\n!foo a: 2\nk: v"), None);
        assert_eq!(object("!<!> a: 1\n! a: 2\nk: v"), None);
        assert_eq!(
            object("!<!!!foo> a: 1\n!!foo a: 2\nk: v"),
            Some(json!({"a": 2, "k": "v"}))
        );
    }

    #[test]
    fn directives_follow_libyaml() {
        assert_eq!(
            object("%TAG ! tag:example,2000:\r--- {k: ! 5}"),
            Some(json!({"k": 5}))
        );
        assert_eq!(
            object("%TAG ! tag:example,2000:\r--- {k: !%00x 5}"),
            Some(json!({"k": 5}))
        );
        assert_eq!(
            object("%TAG ! tag:example,2000:\r--- {k: !x 5}"),
            Some(json!({"k": "5"}))
        );
        assert_eq!(
            object("%TAG !e! tag:e,2000:%00zz\r--- {k: !e!int '5'}"),
            Some(json!({"k": "5"}))
        );
        assert_eq!(
            object("%TAG !! tag:example,2000:\r--- {k: !!int 5}"),
            Some(json!({"k": "5"}))
        );
        assert_eq!(object("%YAML 1.3\r--- {}"), None);
        assert_eq!(object("%YAML 1.1\r%YAML 1.1\r--- {}"), None);
        assert_eq!(object("%TAG !e! a:\r%TAG !e! b:\r--- {}"), None);
    }

    #[test]
    fn u64_to_f64_matches_nearest_float() {
        for (int, expected) in [
            (0_u64, 0.0_f64),
            (1 << 53, 9_007_199_254_740_992.0),
            ((1 << 53) + 1, 9_007_199_254_740_992.0),
            (u64::MAX, 18_446_744_073_709_551_616.0),
            (9_223_372_036_854_775_808, 9_223_372_036_854_775_808.0),
        ] {
            assert!((u64_to_f64(int) - expected).abs() < f64::EPSILON, "{int}");
        }
    }
}
