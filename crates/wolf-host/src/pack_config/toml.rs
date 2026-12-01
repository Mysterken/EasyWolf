// crates/wolf-host/src/pack_config/toml.rs
//! The part of TOML an `easywolf.toml` uses, read without a dependency: tables, bare, quoted and
//! dotted keys, strings, bare scalars (numbers, booleans and unquoted words), arrays, inline
//! tables and comments. Nothing here fails: a statement that makes no sense is skipped with its
//! line, and so are the keys under a table header that makes no sense, so that they never land in
//! the table before it. Arrays of tables are skipped the same way.

/// How deep arrays and inline tables may nest.
const MAX_DEPTH: usize = 16;

/// A value of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    /// A string, quoted or not: what it means is the reader's of the key.
    Scalar(String),
    /// An array.
    Array(Vec<Value>),
    /// An inline table. [`parse`] never returns one: its keys are joined to the path.
    Table(Vec<Entry>),
}

impl Value {
    /// The text of a scalar.
    pub(super) fn scalar(&self) -> Option<&str> {
        match self {
            Self::Scalar(text) => Some(text),
            Self::Array(_) | Self::Table(_) => None,
        }
    }

    /// The scalars of an array; anything else in it is left out.
    pub(super) fn strings(&self) -> Option<Vec<String>> {
        match self {
            Self::Array(items) => Some(
                items
                    .iter()
                    .filter_map(|item| item.scalar().map(str::to_owned))
                    .collect(),
            ),
            Self::Scalar(_) | Self::Table(_) => None,
        }
    }
}

/// One `key = value`, with the whole path of its key: the table's and the key's own parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) path: Vec<String>,
    pub(super) value: Value,
}

/// What is left to read.
struct Cursor<'a> {
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let mut chars = self.rest.chars();
        let next = chars.next()?;
        self.rest = chars.as_str();
        Some(next)
    }

    fn eat(&mut self, wanted: &str) -> bool {
        match self.rest.strip_prefix(wanted) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, wanted: &str) -> Option<()> {
        self.eat(wanted).then_some(())
    }

    /// The characters from here that `keep` takes.
    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest;
        let end = rest.find(|ch| !keep(ch)).unwrap_or(rest.len());
        let (taken, left) = rest.split_at(end);
        self.rest = left;
        taken
    }

    fn skip_blanks(&mut self) {
        self.take_while(|ch| ch == ' ' || ch == '\t');
    }

    fn skip_line(&mut self) {
        self.rest = self.rest.split_once('\n').map_or("", |(_, rest)| rest);
    }

    /// Skips blanks, line breaks and comments.
    fn skip_trivia(&mut self) {
        loop {
            self.take_while(char::is_whitespace);
            if self.peek() != Some('#') {
                return;
            }
            self.skip_line();
        }
    }

    /// Takes the rest of the line when it holds no more than a comment.
    fn end_of_line(&mut self) -> Option<()> {
        self.skip_blanks();
        if self.peek() == Some('#') {
            self.skip_line();
            return Some(());
        }
        (self.rest.is_empty() || self.eat("\r\n") || self.eat("\n")).then_some(())
    }

    fn key_part(&mut self) -> Option<String> {
        match self.peek()? {
            '"' => self.basic_string(),
            '\'' => self.literal_string(),
            _ => {
                let bare =
                    self.take_while(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
                (!bare.is_empty()).then(|| bare.to_owned())
            }
        }
    }

    /// A key, dotted or not, and the blanks after it.
    fn key_path(&mut self) -> Option<Vec<String>> {
        let mut path = Vec::new();
        loop {
            self.skip_blanks();
            path.push(self.key_part()?);
            self.skip_blanks();
            if !self.eat(".") {
                return Some(path);
            }
        }
    }

    /// The path a `[table]` line names.
    fn header(&mut self) -> Option<Vec<String>> {
        self.expect("[")?;
        let path = self.key_path()?;
        self.expect("]")?;
        self.end_of_line()?;
        Some(path)
    }

    /// `key = value`.
    fn assignment(&mut self, depth: usize) -> Option<Entry> {
        let path = self.key_path()?;
        self.expect("=")?;
        self.skip_blanks();
        let value = self.value(depth)?;
        Some(Entry { path, value })
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let text = match self.peek()? {
            '[' => return self.array(depth),
            '{' => return self.inline_table(depth),
            '"' if self.rest.starts_with("\"\"\"") => self.multiline_string("\"\"\""),
            '\'' if self.rest.starts_with("'''") => self.multiline_string("'''"),
            '"' => self.basic_string(),
            '\'' => self.literal_string(),
            _ => self.bare(),
        };
        text.map(Value::Scalar)
    }

    fn bare(&mut self) -> Option<String> {
        let word = self.take_while(|ch| !ch.is_whitespace() && !",[]{}#=\"'".contains(ch));
        (!word.is_empty()).then(|| word.to_owned())
    }

    fn array(&mut self, depth: usize) -> Option<Value> {
        self.expect("[")?;
        let mut items = Vec::new();
        loop {
            self.skip_trivia();
            if self.eat("]") {
                break;
            }
            items.push(self.value(depth + 1)?);
            self.skip_trivia();
            if !self.eat(",") {
                self.expect("]")?;
                break;
            }
        }
        Some(Value::Array(items))
    }

    fn inline_table(&mut self, depth: usize) -> Option<Value> {
        self.expect("{")?;
        let mut entries = Vec::new();
        loop {
            self.skip_blanks();
            if self.eat("}") {
                break;
            }
            entries.push(self.assignment(depth + 1)?);
            self.skip_blanks();
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        Some(Value::Table(entries))
    }

    fn basic_string(&mut self) -> Option<String> {
        self.expect("\"")?;
        let mut text = String::new();
        loop {
            match self.bump()? {
                '"' => return Some(text),
                '\\' => text.push(self.escape()?),
                '\n' => return None,
                ch => text.push(ch),
            }
        }
    }

    /// The character an escape stands for, its backslash read already.
    fn escape(&mut self) -> Option<char> {
        Some(match self.bump()? {
            'b' => '\u{8}',
            't' => '\t',
            'n' => '\n',
            'f' => '\u{c}',
            'r' => '\r',
            '"' => '"',
            '\\' => '\\',
            'u' => self.code_point(4)?,
            'U' => self.code_point(8)?,
            _ => return None,
        })
    }

    fn code_point(&mut self, digits: usize) -> Option<char> {
        let hex = self.rest.get(..digits)?;
        let code = u32::from_str_radix(hex, 16).ok()?;
        self.rest = self.rest.get(digits..)?;
        char::from_u32(code)
    }

    fn literal_string(&mut self) -> Option<String> {
        self.expect("'")?;
        let (text, rest) = self.rest.split_once('\'')?;
        if text.contains('\n') {
            return None;
        }
        self.rest = rest;
        Some(text.to_owned())
    }

    /// A `"""` or `'''` string, kept as written (no setting takes one; it is read so that its
    /// lines are not taken for keys).
    fn multiline_string(&mut self, quote: &str) -> Option<String> {
        self.expect(quote)?;
        let (text, rest) = self.rest.split_once(quote)?;
        self.rest = rest;
        Some(text.trim_start_matches(['\r', '\n']).to_owned())
    }
}

/// Adds `entry`, below `prefix`, to `out`; an inline table adds its keys instead.
fn flatten(prefix: &[String], entry: Entry, out: &mut Vec<Entry>) {
    let path = [prefix, &entry.path].concat();
    match entry.value {
        Value::Table(entries) => {
            for inner in entries {
                flatten(&path, inner, out);
            }
        }
        value => out.push(Entry { path, value }),
    }
}

/// Every `key = value` of `text`, in order.
pub(super) fn parse(text: &str) -> Vec<Entry> {
    let mut cursor = Cursor {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
    };
    // `None` below a header that makes no sense.
    let mut table = Some(Vec::new());
    let mut out = Vec::new();
    loop {
        cursor.skip_trivia();
        let line = cursor.rest;
        let read = match cursor.peek() {
            None => return out,
            Some('[') => {
                table = cursor.header();
                table.is_some()
            }
            Some(_) => statement(&mut cursor, table.as_deref(), &mut out).is_some(),
        };
        if !read {
            cursor.rest = line;
            cursor.skip_line();
        }
    }
}

/// One `key = value` line of the table `table`.
fn statement(
    cursor: &mut Cursor<'_>,
    table: Option<&[String]>,
    out: &mut Vec<Entry>,
) -> Option<()> {
    let entry = cursor.assignment(0)?;
    cursor.end_of_line()?;
    if let Some(table) = table {
        flatten(table, entry, out);
    }
    Some(())
}

/// `text` as a key: bare when it can be, else quoted.
pub(super) fn quote_key(text: &str) -> String {
    let bare = !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if bare { text.to_owned() } else { quote(text) }
}

/// `text` as a basic string, quotes included.
pub(super) fn quote(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                // Writing to a `String` cannot fail.
                let _ = write!(out, "\\u{:04X}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
