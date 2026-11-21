//! The regular expressions of command 122's Regex Replace (`0x40400`) and
//! Regex Extract (`0x40500`).
//!
//! Game.exe builds a `std::wregex` with its default (ECMAScript) syntax; the
//! engine reads the patterns with the `regex` crate, after [`translate`] has
//! turned the ECMAScript spellings the crate rejects or reads differently
//! into ones it takes:
//!
//! - `[^]` (any character) and `[]` (none) become `(?s:.)` and `[^\s\S]`;
//! - `\d` and `\w` (and their negations) cover ASCII only, as the C locale's
//!   `regex_traits<wchar_t>` does (not confirmed), inside a class too;
//! - `\<` and `\>` are the characters themselves, not word edges;
//! - `[`, `&` and `~` inside a class are literals, not set operations.
//!
//! What the crate lacks (backreferences, lookahead) makes the pattern invalid:
//! it finds nothing.
//!
//! A compiled pattern is kept ([`with_compiled`], [`with_whole_match`]): a script loop runs
//! the same command 112 or 122 with the same pattern every pass, and compiling it is far
//! dearer than matching. An invalid pattern is kept as such. The cache holds at most
//! [`REGEX_CACHE_CAPACITY`] patterns of each kind and starts over when full.

use std::cell::RefCell;

use regex::{Captures, Regex};
use rustc_hash::FxHashMap;

/// Game.exe's cap on the capture groups [`extract`] appends.
const MAX_EXTRACTED_GROUPS: usize = 100;

/// `pattern`, an ECMAScript regular expression, as the `regex` crate reads
/// it.
pub(crate) fn translate(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len().saturating_add(8));
    let mut chars = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(next) = chars.next() else {
                    out.push('\\');
                    break;
                };
                out.push_str(&escape(next, in_class));
            }
            '[' if in_class => out.push_str("\\["),
            '[' => match (chars.peek().copied(), chars.clone().nth(1)) {
                (Some(']'), _) => {
                    chars.next();
                    out.push_str("[^\\s\\S]");
                }
                (Some('^'), Some(']')) => {
                    chars.next();
                    chars.next();
                    out.push_str("(?s:.)");
                }
                _ => {
                    in_class = true;
                    out.push('[');
                    if chars.peek() == Some(&'^') {
                        chars.next();
                        out.push('^');
                    }
                }
            },
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            '&' | '~' if in_class => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// What the escape `\next` becomes.
fn escape(next: char, in_class: bool) -> String {
    match (next, in_class) {
        ('d', false) => "[0-9]".to_owned(),
        ('d', true) => "0-9".to_owned(),
        ('D', false) => "[^0-9]".to_owned(),
        ('w', false) => "[A-Za-z0-9_]".to_owned(),
        ('w', true) => "A-Za-z0-9_".to_owned(),
        ('W', false) => "[^A-Za-z0-9_]".to_owned(),
        ('<' | '>', _) => next.to_string(),
        _ => format!("\\{next}"),
    }
}

/// How many compiled patterns of each kind the cache keeps before it starts over.
pub(crate) const REGEX_CACHE_CAPACITY: usize = 64;

/// Compiled patterns by their source text; `None` for an invalid one.
type PatternCache = FxHashMap<Box<str>, Option<Regex>>;

thread_local! {
    /// The ECMAScript patterns of command 122, as [`translate`] reads them.
    static ECMA_PATTERNS: RefCell<PatternCache> = RefCell::new(PatternCache::default());
    /// The whole-text patterns of command 112's regex comparison.
    static WHOLE_PATTERNS: RefCell<PatternCache> = RefCell::new(PatternCache::default());
}

/// Runs `f` on `pattern` compiled by `compile` from `cache`, compiling it on the first use.
fn with_cached<R>(
    cache: &'static std::thread::LocalKey<RefCell<PatternCache>>,
    pattern: &str,
    compile: impl FnOnce(&str) -> Option<Regex>,
    f: impl FnOnce(Option<&Regex>) -> R,
) -> R {
    cache.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(pattern) {
            if cache.len() >= REGEX_CACHE_CAPACITY {
                cache.clear();
            }
            cache.insert(pattern.into(), compile(pattern));
        }
        f(cache.get(pattern).and_then(Option::as_ref))
    })
}

/// Runs `f` on the compiled ECMAScript `pattern`; `None` for an invalid one (`std::regex`
/// throws there).
pub(crate) fn with_compiled<R>(pattern: &str, f: impl FnOnce(Option<&Regex>) -> R) -> R {
    with_cached(
        &ECMA_PATTERNS,
        pattern,
        |pattern| Regex::new(&translate(pattern)).ok(),
        f,
    )
}

/// Runs `f` on `pattern` (read by the `regex` crate as it is) anchored to match a whole text;
/// `None` when the pattern is invalid. It is checked alone first: wrapping an unbalanced
/// pattern (`a)|(b`) could make it valid.
pub(crate) fn with_whole_match<R>(pattern: &str, f: impl FnOnce(Option<&Regex>) -> R) -> R {
    with_cached(
        &WHOLE_PATTERNS,
        pattern,
        |pattern| {
            Regex::new(pattern).ok()?;
            Regex::new(&format!(r"\A(?:{pattern})\z")).ok()
        },
        f,
    )
}

/// Regex Extract: the capture groups of every match of `pattern` in `text`,
/// in order, each followed by a line feed (a group that took no part gives an
/// empty line), the last line feed dropped. A pattern without groups, one
/// that is invalid and a text it does not match give an empty string. At most
/// 100 groups are taken.
///
/// An empty match moves the search on by a character: Game.exe searches
/// again from where it ended and would not stop on a pattern without groups.
pub(crate) fn extract(text: &str, pattern: &str) -> String {
    with_compiled(pattern, |regex| {
        regex.map_or_else(String::new, |regex| extract_with(regex, text))
    })
}

/// [`extract`] with the pattern compiled.
fn extract_with(regex: &Regex, text: &str) -> String {
    let mut lines = 0;
    let mut result = String::new();
    let mut from = 0;
    while from <= text.len() {
        let Some(found) = regex.captures_at(text, from) else {
            break;
        };
        let whole = found.get(0).map_or(from..from, |m| m.range());
        for group in 1..found.len() {
            result.push_str(found.get(group).map_or("", |m| m.as_str()));
            result.push('\n');
            lines = usize::saturating_add(lines, 1);
            if lines >= MAX_EXTRACTED_GROUPS {
                result.pop();
                return result;
            }
        }
        from = if whole.is_empty() {
            text[whole.end..]
                .chars()
                .next()
                .map_or(text.len().saturating_add(1), |c| {
                    whole.end.saturating_add(c.len_utf8())
                })
        } else {
            whole.end
        };
    }
    if result.ends_with('\n') {
        result.pop();
    }
    result
}

/// Regex Extract (Single Entry): the first capture group of the first match of `pattern` in
/// `text`, without a trailing line feed. An empty pattern, an invalid one, a text it does not
/// match and a pattern without a group give an empty string; a first group that took no part in
/// the match does too.
pub(crate) fn extract_one(text: &str, pattern: &str) -> String {
    if pattern.is_empty() {
        return String::new();
    }
    with_compiled(pattern, |regex| {
        regex
            .and_then(|regex| regex.captures(text))
            .and_then(|found| found.get(1).map(|group| group.as_str().to_owned()))
            .unwrap_or_default()
    })
}

/// Regex Replace: every match of `pattern` in `text` replaced by
/// `replacement`, read as an ECMAScript format string ([`format_match`]).
/// An invalid pattern leaves `text` as it is.
pub(crate) fn replace_all(text: &str, pattern: &str, replacement: &str) -> String {
    with_compiled(pattern, |regex| {
        regex.map_or_else(
            || text.to_owned(),
            |regex| replace_all_with(regex, text, replacement),
        )
    })
}

/// [`replace_all`] with the pattern compiled.
fn replace_all_with(regex: &Regex, text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for found in regex.captures_iter(text) {
        let Some(whole) = found.get(0) else { continue };
        out.push_str(&text[last..whole.start()]);
        format_match(&mut out, replacement, &found, text);
        last = whole.end();
    }
    out.push_str(&text[last..]);
    out
}

/// The value of the decimal digit `c`.
fn digit_value(c: char) -> Option<usize> {
    c.to_digit(10).and_then(|digit| usize::try_from(digit).ok())
}

/// Appends `format` to `out` with its ECMAScript references filled in: `$&`
/// the match, `` $` `` the text before it, `$'` the text after it, `$n` and
/// `$nn` a group (the two-digit form when the group exists, else the first
/// digit alone), `$$` a dollar sign. Any other `$`, and a reference to a
/// group that does not exist, stays as written.
fn format_match(out: &mut String, format: &str, found: &Captures<'_>, text: &str) {
    let Some(whole) = found.get(0) else { return };
    let mut chars = format.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let rest = &format[at.saturating_add(1)..];
        match rest.chars().next() {
            Some('$') => {
                out.push('$');
                chars.next();
            }
            Some('&') => {
                out.push_str(whole.as_str());
                chars.next();
            }
            Some('`') => {
                out.push_str(&text[..whole.start()]);
                chars.next();
            }
            Some('\'') => {
                out.push_str(&text[whole.end()..]);
                chars.next();
            }
            Some(d) if d.is_ascii_digit() => {
                let first = digit_value(d).unwrap_or(0);
                let two = rest
                    .chars()
                    .nth(1)
                    .and_then(digit_value)
                    .map(|second| first.saturating_mul(10).saturating_add(second))
                    .filter(|&n| n >= 1 && n < found.len());
                let (group, digits) = match two {
                    Some(n) => (n, 2),
                    None => (first, 1),
                };
                if group >= 1 && group < found.len() {
                    out.push_str(found.get(group).map_or("", |m| m.as_str()));
                    for _ in 0..digits {
                        chars.next();
                    }
                } else {
                    out.push('$');
                }
            }
            _ => out.push('$'),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached(cache: &'static std::thread::LocalKey<RefCell<PatternCache>>) -> usize {
        cache.with(|cache| cache.borrow().len())
    }

    #[test]
    fn compiled_patterns_are_kept_and_answer_as_when_compiled_afresh() {
        // Each test runs on its own thread: the caches start empty.
        for _ in 0..3 {
            assert_eq!(extract("a1b22", r"(\d+)"), "1\n22");
            assert_eq!(extract_one("a1b22", r"b(\d)"), "2");
            assert_eq!(replace_all("a1b22", r"\d", "#"), "a#b##");
            // Invalid patterns stay invalid.
            assert_eq!(extract("a1", r"(\d"), "");
            assert_eq!(replace_all("a1", r"(\d", "#"), "a1");
        }
        assert_eq!(cached(&ECMA_PATTERNS), 4);
        for _ in 0..3 {
            assert!(with_whole_match("W.*", |re| re.is_some_and(|re| re.is_match("Wolf"))));
            assert!(!with_whole_match("ol", |re| re.is_some_and(|re| re.is_match("Wolf"))));
            assert!(with_whole_match("a)|(b", |re| re.is_none()));
        }
        assert_eq!(cached(&WHOLE_PATTERNS), 3);
    }

    #[test]
    fn the_pattern_cache_is_bounded() {
        for n in 0..REGEX_CACHE_CAPACITY * 3 {
            let pattern = format!("x{n}");
            assert_eq!(replace_all(&pattern, &pattern, "y"), "y");
            assert!(cached(&ECMA_PATTERNS) <= REGEX_CACHE_CAPACITY);
        }
    }

    #[test]
    fn extract_takes_the_groups_of_one_match() {
        assert_eq!(extract("<br2>", r"<br(\d+)"), "2");
        assert_eq!(extract("<special14>", r"<special(\d+)"), "14");
    }

    #[test]
    fn extract_lists_every_group_of_every_match_by_lines() {
        assert_eq!(
            extract("a=1,b=2,c=3", r"(\w)=(\d)"),
            "a\n1\nb\n2\nc\n3",
            "no trailing line feed"
        );
    }

    #[test]
    fn extract_gives_nothing_without_a_match_a_group_or_a_valid_pattern() {
        assert_eq!(extract("abc", r"x(\d)"), "");
        assert_eq!(extract("abc", r"b"), "", "no groups");
        assert_eq!(extract("abc", r"(b"), "", "invalid");
        assert_eq!(
            extract("abc", r"(?=b)(b)"),
            "",
            "lookahead is not available"
        );
    }

    #[test]
    fn extract_one_takes_only_the_first_group_of_the_first_match() {
        assert_eq!(extract_one("a=1,b=2", r"(\w)=(\d)"), "a");
        assert_eq!(extract_one("<br2><br3>", r"<br(\d+)"), "2");
        assert_eq!(extract_one("img=\nb.png x", r"img=([^].*) "), "\nb.png");
    }

    #[test]
    fn extract_one_gives_nothing_without_a_pattern_a_match_a_group_or_a_valid_pattern() {
        assert_eq!(extract_one("abc", ""), "", "empty pattern");
        assert_eq!(extract_one("abc", r"x(\d)"), "", "no match");
        assert_eq!(extract_one("abc", r"b"), "", "no group");
        assert_eq!(extract_one("abc", r"(b"), "", "invalid");
        assert_eq!(extract_one("b", r"(a)?(b)"), "", "group 1 took no part");
    }

    #[test]
    fn extract_gives_an_empty_line_for_a_group_that_took_no_part() {
        assert_eq!(extract("b", r"(a)?(b)"), "\nb");
    }

    #[test]
    fn extract_stops_at_100_groups() {
        let text = "x".repeat(150);
        let lines = extract(&text, "(x)");
        assert_eq!(lines.matches('x').count(), 100);
        assert!(!lines.ends_with('\n'));
    }

    #[test]
    fn extract_moves_on_after_an_empty_match() {
        // Game.exe would search again from the same place; the engine steps on.
        assert_eq!(extract("ab", r"()"), "\n\n");
    }

    #[test]
    fn extract_reads_the_ecmascript_spellings() {
        // `[^]` is any character, line feed included.
        assert_eq!(extract("img=\nb.png x", r"img=([^].*) "), "\nb.png");
        // `\d` is ASCII, also in a class.
        assert_eq!(extract("٣4", r"(\d)"), "4");
        assert_eq!(extract("x-5", r"([\d-])"), "-\n5");
        // `\<` is a literal.
        assert_eq!(extract("<a>", r"\<(a)\>"), "a");
        // A `[` inside a class is a literal.
        assert_eq!(extract("[x]", r"([[x])"), "[\nx");
    }

    #[test]
    fn replace_all_replaces_every_match() {
        assert_eq!(replace_all("a1b22", r"\d+", "#"), "a#b#");
        assert_eq!(replace_all("abc", r"(b)", "<$1>"), "a<b>c");
        assert_eq!(replace_all("abc", r"(b)", "$&$&"), "abbc");
        assert_eq!(replace_all("abc", r"b", "[$`|$']"), "a[a|c]c");
        assert_eq!(replace_all("abc", r"b", "$$"), "a$c");
    }

    #[test]
    fn replace_all_reads_references_as_ecmascript_does() {
        // Two digits when the group exists, else one digit then the text.
        assert_eq!(replace_all("ab", r"(a)(b)", "$21"), "b1");
        assert_eq!(replace_all("ab", r"(a)(b)", "$12"), "a2");
        // A group that does not exist, `$0` and a lone `$` stay as written.
        assert_eq!(replace_all("ab", r"(a)", "$3"), "$3b");
        assert_eq!(replace_all("ab", r"(a)", "$0 $"), "$0 $b");
    }

    #[test]
    fn replace_all_leaves_the_text_for_an_invalid_pattern() {
        assert_eq!(replace_all("abc", r"(b", "x"), "abc");
    }
}
