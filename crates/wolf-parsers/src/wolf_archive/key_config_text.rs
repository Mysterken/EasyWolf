//! The reader of the keys file: a small TOML subset (see the documentation of
//! the parent module for the format). It takes no dependency and keeps no
//! text of the file in an error.

use super::key_config::{ArchiveKeyConfig, KeyConfigError, push_unique};

/// How many arrays and inline tables may nest.
const MAX_DEPTH: u8 = 3;

const V3_V6: &str = "v3_v6_candidates";
const V8_331: &str = "v8_331_keys";
const V8_350: &str = "v8_350_salts";
const SEEDS_SECTION: &str = "v8_legacy_seeds";
const SEEDS_V2: &str = "v8_legacy_seeds.v2";
const SEEDS_V300: &str = "v8_legacy_seeds.v300";
const SEEDS_V314: &str = "v8_legacy_seeds.v314";
const CHACHA: &str = "v8_legacy_seeds.chacha";

/// A `ChaCha20` key and nonce.
type ChaChaPair = ([u8; 32], [u8; 12]);

/// A value with the line it starts on.
struct Node {
    line: usize,
    kind: Kind,
}

enum Kind {
    Text(String),
    List(Vec<Node>),
    Table(Vec<(String, Node)>),
}

/// Reads `text` into a configuration that holds what the text names.
pub(super) fn parse(text: &str) -> Result<ArchiveKeyConfig, KeyConfigError> {
    let mut scanner = Scanner::new(text.strip_prefix('\u{feff}').unwrap_or(text));
    let mut config = ArchiveKeyConfig::empty();
    let mut section: Option<&'static str> = None;
    loop {
        scanner.skip_trivia();
        match scanner.peek() {
            None => return Ok(config),
            Some(b'[') => section = Some(scanner.header()?),
            Some(_) => {
                let (name, node) = scanner.assignment(section)?;
                apply(&mut config, &name, &node)?;
            }
        }
    }
}

/// The reading position in the text and its line.
struct Scanner<'a> {
    text: &'a str,
    at: usize,
    line: usize,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn bump(&mut self) {
        if self.peek() == Some(b'\n') {
            self.line = self.line.saturating_add(1);
        }
        self.at = self.at.saturating_add(1);
    }

    fn syntax(&self, expected: &'static str) -> KeyConfigError {
        KeyConfigError::Syntax {
            line: self.line,
            expected,
        }
    }

    fn expect(&mut self, byte: u8, expected: &'static str) -> Result<(), KeyConfigError> {
        if self.peek() == Some(byte) {
            self.bump();
            Ok(())
        } else {
            Err(self.syntax(expected))
        }
    }

    /// Skips spaces and tabs.
    fn skip_inline(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.bump();
        }
    }

    /// Skips a `#` comment up to the end of its line.
    fn skip_comment(&mut self) {
        if self.peek() == Some(b'#') {
            while !matches!(self.peek(), None | Some(b'\n')) {
                self.bump();
            }
        }
    }

    /// Skips white space, line ends and comments.
    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.bump(),
                Some(b'#') => self.skip_comment(),
                _ => break,
            }
        }
    }

    /// Requires the end of the line, after a comment at most.
    fn end_of_line(&mut self) -> Result<(), KeyConfigError> {
        self.skip_inline();
        self.skip_comment();
        match self.peek() {
            None | Some(b'\n' | b'\r') => Ok(()),
            Some(_) => Err(self.syntax("the end of the line")),
        }
    }

    /// Takes the bytes that satisfy `accept`.
    fn take_while(&mut self, accept: impl Fn(u8) -> bool) -> &'a str {
        let start = self.at;
        while self.peek().is_some_and(&accept) {
            self.bump();
        }
        self.text.get(start..self.at).unwrap_or_default()
    }

    /// A `[section]` header; the one section there is.
    fn header(&mut self) -> Result<&'static str, KeyConfigError> {
        let line = self.line;
        self.bump();
        self.skip_inline();
        let name = self.take_while(is_name_byte);
        self.skip_inline();
        self.expect(b']', "`]` after the section name")?;
        self.end_of_line()?;
        if name == SEEDS_SECTION {
            Ok(SEEDS_SECTION)
        } else {
            Err(KeyConfigError::UnknownKey { line })
        }
    }

    /// A `name = value` line: the full name (with its section) and the value.
    fn assignment(&mut self, section: Option<&str>) -> Result<(String, Node), KeyConfigError> {
        let name = self.take_while(is_name_byte);
        if name.is_empty() {
            return Err(self.syntax("a name or a [section]"));
        }
        let full = section.map_or_else(|| name.to_owned(), |section| format!("{section}.{name}"));
        self.skip_inline();
        self.expect(b'=', "`=` after the name")?;
        self.skip_inline();
        let node = self.value(MAX_DEPTH)?;
        self.end_of_line()?;
        Ok((full, node))
    }

    fn value(&mut self, depth: u8) -> Result<Node, KeyConfigError> {
        let line = self.line;
        let kind = match self.peek() {
            Some(quote @ (b'"' | b'\'')) => Kind::Text(self.string(quote)?),
            Some(b'[') => Kind::List(self.list(depth)?),
            Some(b'{') => Kind::Table(self.table(depth)?),
            _ => return Err(self.syntax("a quoted string, an array or an inline table")),
        };
        Ok(Node { line, kind })
    }

    /// A string without escapes, on one line.
    fn string(&mut self, quote: u8) -> Result<String, KeyConfigError> {
        self.bump();
        let text = self.take_while(|byte| byte != quote && byte != b'\n');
        let text = text.to_owned();
        self.expect(quote, "a closing quote")?;
        Ok(text)
    }

    fn list(&mut self, depth: u8) -> Result<Vec<Node>, KeyConfigError> {
        let depth = depth
            .checked_sub(1)
            .ok_or_else(|| self.syntax("less nesting"))?;
        self.bump();
        let mut items = Vec::new();
        loop {
            self.skip_trivia();
            if self.peek() == Some(b']') {
                self.bump();
                return Ok(items);
            }
            items.push(self.value(depth)?);
            self.skip_trivia();
            match self.peek() {
                Some(b',') => self.bump(),
                Some(b']') => {}
                _ => return Err(self.syntax("`,` or `]`")),
            }
        }
    }

    fn table(&mut self, depth: u8) -> Result<Vec<(String, Node)>, KeyConfigError> {
        let depth = depth
            .checked_sub(1)
            .ok_or_else(|| self.syntax("less nesting"))?;
        self.bump();
        let mut fields = Vec::new();
        loop {
            self.skip_trivia();
            if self.peek() == Some(b'}') {
                self.bump();
                return Ok(fields);
            }
            let name = self.take_while(is_name_byte);
            if name.is_empty() {
                return Err(self.syntax("a name or `}`"));
            }
            let name = name.to_owned();
            self.skip_inline();
            self.expect(b'=', "`=` after the name")?;
            self.skip_inline();
            fields.push((name, self.value(depth)?));
            self.skip_trivia();
            match self.peek() {
                Some(b',') => self.bump(),
                Some(b'}') => {}
                _ => return Err(self.syntax("`,` or `}`")),
            }
        }
    }
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
}

/// Stores the value of the entry `name` in `config`.
fn apply(config: &mut ArchiveKeyConfig, name: &str, node: &Node) -> Result<(), KeyConfigError> {
    let seeds = &mut config.v8_legacy_seeds;
    match name {
        V3_V6 => add(&mut config.v3_v6_candidates, variable(node, V3_V6)?),
        V8_331 => add(&mut config.v8_331_keys, fixed(node, V8_331)?),
        V8_350 => add(&mut config.v8_350_salts, fixed(node, V8_350)?),
        SEEDS_V2 => add(&mut seeds.v2, variable(node, SEEDS_V2)?),
        SEEDS_V300 => add(&mut seeds.v300, variable(node, SEEDS_V300)?),
        SEEDS_V314 => add(&mut seeds.v314, variable(node, SEEDS_V314)?),
        CHACHA => add(&mut seeds.chacha, chacha_pairs(node)?),
        _ => return Err(KeyConfigError::UnknownKey { line: node.line }),
    }
    Ok(())
}

fn add<T: PartialEq>(into: &mut Vec<T>, items: Vec<T>) {
    for item in items {
        push_unique(into, item);
    }
}

const HEX_STRINGS: &str = "a hex string or an array of hex strings";

/// The strings of a value that is one string or an array of strings, each
/// with its line.
fn texts<'a>(node: &'a Node, field: &'static str) -> Result<Vec<(&'a str, usize)>, KeyConfigError> {
    let wrong = |line| KeyConfigError::WrongType {
        line,
        field,
        expected: HEX_STRINGS,
    };
    match &node.kind {
        Kind::Text(text) => Ok(vec![(text.as_str(), node.line)]),
        Kind::List(items) => items
            .iter()
            .map(|item| match &item.kind {
                Kind::Text(text) => Ok((text.as_str(), item.line)),
                Kind::List(_) | Kind::Table(_) => Err(wrong(item.line)),
            })
            .collect(),
        Kind::Table(_) => Err(wrong(node.line)),
    }
}

/// Entries of any length.
fn variable(node: &Node, field: &'static str) -> Result<Vec<Vec<u8>>, KeyConfigError> {
    texts(node, field)?
        .into_iter()
        .map(|(text, line)| decode_hex(text, line, field))
        .collect()
}

/// Entries of exactly `N` bytes.
fn fixed<const N: usize>(node: &Node, field: &'static str) -> Result<Vec<[u8; N]>, KeyConfigError> {
    texts(node, field)?
        .into_iter()
        .map(|(text, line)| fixed_entry(text, line, field))
        .collect()
}

fn fixed_entry<const N: usize>(
    text: &str,
    line: usize,
    field: &'static str,
) -> Result<[u8; N], KeyConfigError> {
    let bytes = decode_hex(text, line, field)?;
    <[u8; N]>::try_from(bytes.as_slice()).map_err(|_| KeyConfigError::WrongLength {
        line,
        field,
        expected: N,
        found: bytes.len(),
    })
}

/// The `{ key = "...", nonce = "..." }` entries of a value that is one table
/// or an array of them.
fn chacha_pairs(node: &Node) -> Result<Vec<ChaChaPair>, KeyConfigError> {
    match &node.kind {
        Kind::Table(_) => Ok(vec![chacha_pair(node)?]),
        Kind::List(items) => items.iter().map(chacha_pair).collect(),
        Kind::Text(_) => Err(KeyConfigError::WrongType {
            line: node.line,
            field: CHACHA,
            expected: "an inline table or an array of them",
        }),
    }
}

fn chacha_pair(node: &Node) -> Result<ChaChaPair, KeyConfigError> {
    let Kind::Table(fields) = &node.kind else {
        return Err(KeyConfigError::WrongType {
            line: node.line,
            field: CHACHA,
            expected: "an inline table with a key and a nonce",
        });
    };
    let mut key = None;
    let mut nonce = None;
    for (name, value) in fields {
        let Kind::Text(text) = &value.kind else {
            return Err(KeyConfigError::WrongType {
                line: value.line,
                field: CHACHA,
                expected: "a hex string",
            });
        };
        match name.as_str() {
            "key" => key = Some(fixed_entry::<32>(text, value.line, CHACHA)?),
            "nonce" => nonce = Some(fixed_entry::<12>(text, value.line, CHACHA)?),
            _ => return Err(KeyConfigError::UnknownKey { line: value.line }),
        }
    }
    let missing = |missing| KeyConfigError::MissingField {
        line: node.line,
        field: CHACHA,
        missing,
    };
    Ok((
        key.ok_or_else(|| missing("key"))?,
        nonce.ok_or_else(|| missing("nonce"))?,
    ))
}

/// The bytes of a string of hexadecimal byte pairs. White space and colons
/// separate groups; a group may start with `0x`.
fn decode_hex(text: &str, line: usize, field: &'static str) -> Result<Vec<u8>, KeyConfigError> {
    let invalid = || KeyConfigError::InvalidHex { line, field };
    let mut bytes = Vec::new();
    let groups = text
        .split(|c: char| c.is_ascii_whitespace() || c == ':')
        .filter(|group| !group.is_empty());
    for group in groups {
        let digits = group
            .strip_prefix("0x")
            .or_else(|| group.strip_prefix("0X"))
            .unwrap_or(group);
        let (pairs, rest) = digits.as_bytes().as_chunks::<2>();
        if pairs.is_empty() || !rest.is_empty() {
            return Err(invalid());
        }
        for &[high, low] in pairs {
            bytes.push(hex_byte(high, low).ok_or_else(invalid)?);
        }
    }
    if bytes.is_empty() {
        return Err(KeyConfigError::Empty { line, field });
    }
    Ok(bytes)
}

fn hex_byte(high: u8, low: u8) -> Option<u8> {
    let high = char::from(high).to_digit(16)?;
    let low = char::from(low).to_digit(16)?;
    u8::try_from(high.saturating_mul(16).saturating_add(low)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(text: &str) -> ArchiveKeyConfig {
        parse(text).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn hex_takes_spaces_colons_prefixes_and_either_case() {
        let expected = vec![0x00, 0x01, 0x02];
        for text in [
            "000102",
            "00 01 02",
            "00:01:02",
            "0x000102",
            "0x00 0X01 0x02",
        ] {
            assert_eq!(decode_hex(text, 1, V3_V6), Ok(expected.clone()), "{text}");
        }
        assert_eq!(decode_hex("aB:Cd", 1, V3_V6), Ok(vec![0xAB, 0xCD]));
    }

    #[test]
    fn hex_refuses_odd_digits_signs_and_nothing() {
        for text in ["0", "000", "0x", "+1", "0g", "zz", "00-01", "0x 01"] {
            assert_eq!(
                decode_hex(text, 4, V3_V6),
                Err(KeyConfigError::InvalidHex {
                    line: 4,
                    field: V3_V6
                }),
                "{text}"
            );
        }
        assert_eq!(
            decode_hex(" : ", 2, V3_V6),
            Err(KeyConfigError::Empty {
                line: 2,
                field: V3_V6
            })
        );
    }

    #[test]
    fn the_four_name_shapes_and_the_section_read() {
        let config = parse_ok(
            "# a comment\n\
             v3_v6_candidates = [\"00 01\", \"02:03\"] # trailing\n\
             v8_350_salts = \"0x040506\"\n\
             v8_legacy_seeds.v2 = ['07 08']\n\
             \n\
             [v8_legacy_seeds]\n\
             v300 = [\n  \"09\",\n  \"0A\",\n]\n\
             v314 = \"0B\"\n",
        );
        assert_eq!(config.v3_v6_candidates, [vec![0, 1], vec![2, 3]]);
        assert_eq!(config.v8_350_salts, [[4, 5, 6]]);
        assert_eq!(config.v8_legacy_seeds.v2, [vec![7, 8]]);
        assert_eq!(config.v8_legacy_seeds.v300, [vec![9], vec![10]]);
        assert_eq!(config.v8_legacy_seeds.v314, [vec![11]]);
    }

    #[test]
    fn a_chacha_pair_takes_a_table_or_an_array_of_them() {
        let key = "11".repeat(32);
        let nonce = "22".repeat(12);
        let one = parse_ok(&format!(
            "v8_legacy_seeds.chacha = {{ key = \"{key}\", nonce = \"{nonce}\" }}"
        ));
        assert_eq!(one.v8_legacy_seeds.chacha, [([0x11; 32], [0x22; 12])]);
        let two = parse_ok(&format!(
            "[v8_legacy_seeds]\nchacha = [\n {{ nonce = \"{nonce}\", key = \"{key}\" }},\n {{ key = \"{}\", nonce = \"{nonce}\" }},\n]",
            "33".repeat(32)
        ));
        assert_eq!(
            two.v8_legacy_seeds.chacha,
            [([0x11; 32], [0x22; 12]), ([0x33; 32], [0x22; 12])]
        );
    }

    #[test]
    fn repeats_inside_a_file_are_kept_once() {
        let config =
            parse_ok("v3_v6_candidates = [\"00 01\", \"00 01\"]\nv3_v6_candidates = \"0001\"");
        assert_eq!(config.v3_v6_candidates, [vec![0, 1]]);
    }

    #[test]
    fn errors_name_the_line_and_never_the_bytes() {
        let written = "5A5B5C5D5E5F";
        let cases = [
            format!("v3_v6_candidates = [\"{written}\", \"zz\"]"),
            format!("v8_331_keys = \"{written}\""),
            format!("v8_350_salts = \"{written}\""),
            format!("unknown = \"{written}\""),
            format!("{written} = \"00\""),
            format!("[{written}]"),
            format!("v3_v6_candidates = \"{written}\" junk"),
            format!("v3_v6_candidates = \"{written}"),
            format!("v8_legacy_seeds.chacha = {{ key = \"{written}\" }}"),
            format!("v3_v6_candidates = {{ a = \"{written}\" }}"),
            format!("v3_v6_candidates = [[[[[\"{written}\"]]]]]"),
        ];
        for text in &cases {
            let error = parse(text).expect_err(text);
            for shown in [error.to_string(), format!("{error:?}")] {
                assert!(!shown.contains(written), "{shown}");
                assert!(!shown.to_ascii_lowercase().contains("5a5b"), "{shown}");
            }
        }
    }

    #[test]
    fn errors_say_which_line_and_field() {
        assert_eq!(
            parse("\n\nv8_331_keys = \"00 01\""),
            Err(KeyConfigError::WrongLength {
                line: 3,
                field: V8_331,
                expected: 53,
                found: 2
            })
        );
        assert_eq!(
            parse("v3_v6_candidates = [\n\"00\",\n\"xx\"]"),
            Err(KeyConfigError::InvalidHex {
                line: 3,
                field: V3_V6
            })
        );
        assert_eq!(
            parse("v9 = \"00\""),
            Err(KeyConfigError::UnknownKey { line: 1 })
        );
        assert_eq!(
            parse("v8_legacy_seeds.chacha = { key = \"00\" }"),
            Err(KeyConfigError::WrongLength {
                line: 1,
                field: CHACHA,
                expected: 32,
                found: 1
            })
        );
        let key = "00".repeat(32);
        assert_eq!(
            parse(&format!("v8_legacy_seeds.chacha = {{ key = \"{key}\" }}")),
            Err(KeyConfigError::MissingField {
                line: 1,
                field: CHACHA,
                missing: "nonce"
            })
        );
    }

    #[test]
    fn nothing_and_comments_only_is_the_empty_configuration() {
        assert_eq!(parse_ok(""), ArchiveKeyConfig::empty());
        assert_eq!(
            parse_ok("# nothing\n\n  # here\r\n"),
            ArchiveKeyConfig::empty()
        );
        assert_eq!(
            parse_ok("\u{feff}[v8_legacy_seeds]\n"),
            ArchiveKeyConfig::empty()
        );
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_stack_overflow() {
        let text = format!("v3_v6_candidates = {}", "[".repeat(10_000));
        assert!(parse(&text).is_err());
    }
}
