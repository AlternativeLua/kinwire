//! Code as it is easier to read: words of the language stand out, and comments step back. And what a compiler, a linter or a
//! test complained about in the output of a command.

use super::theme;
use gpui_kit::{FontStyle, FontWeight, HighlightStyle};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Longer ones are shown as they are. They come from programs, and nobody reads them.
const LONGEST: usize = 600;
/// How many lines of one text are looked at.
const MOST: usize = 1500;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// What a part of a line is, as far as it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Word,
    Comment,
    Text,
    Number,
    Name,
    Type,
}

pub type Parts = Vec<(Range<usize>, Part)>;

fn part_of(scope: &str) -> Option<Part> {
    let is = |prefix: &str| scope.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    Some(match () {
        _ if is("comment") => Part::Comment,
        _ if is("string") || is("constant.character") => Part::Text,
        _ if is("constant") || is("support.constant") => Part::Number,
        _ if is("keyword.operator") => return None,
        _ if is("keyword") || is("storage") => Part::Word,
        _ if is("entity.name.function") || is("support.function") || is("variable.function") => Part::Name,
        _ if is("entity.name.tag") => Part::Word,
        _ if is("entity.name") || is("support.type") || is("support.class") => Part::Type,
        _ if is("entity.other.attribute-name") => Part::Name,
        _ => return None,
    })
}

/// How that looks. Without colours only weight, slant and the second grey tell them apart.
pub fn look(part: Part) -> HighlightStyle {
    let plain = HighlightStyle::default();
    let quiet = HighlightStyle { color: Some(theme::muted()), ..plain };
    if theme::has_color() {
        let color = Some(theme::code(part));
        let slant = (part == Part::Comment).then_some(FontStyle::Italic);
        return HighlightStyle { color, font_style: slant, ..plain };
    }
    match part {
        Part::Word => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..plain },
        Part::Comment => HighlightStyle { font_style: Some(FontStyle::Italic), ..quiet },
        Part::Text | Part::Number => quiet,
        Part::Name | Part::Type => plain,
    }
}

/// The language of a file by its name, or of a block by what it says.
fn language(name: &str) -> Option<&'static SyntaxReference> {
    let file = name.rsplit('/').next().unwrap_or(name);
    let ending = file.rsplit('.').next().unwrap_or(file).to_lowercase();
    let ending = match ending.as_str() {
        "luau" => "lua",
        "mjs" | "cjs" | "jsx" => "js",
        "mts" | "cts" => "ts",
        "lock" => "toml",
        other => other,
    };
    let found = SYNTAXES.find_syntax_by_token(file).or_else(|| SYNTAXES.find_syntax_by_token(ending));
    found.filter(|s| s.name != "Plain Text")
}

#[derive(Clone)]
struct Reader {
    parser: ParseState,
    scopes: ScopeStack,
}

impl Reader {
    fn line(&mut self, text: &str) -> Parts {
        let line = format!("{text}\n");
        let mut out: Parts = Vec::new();
        let Ok(changes) = self.parser.parse_line(&line, &SYNTAXES) else { return out };
        let mut from = 0;
        let mut add = |range: Range<usize>, scopes: &ScopeStack| {
            let range = range.start..range.end.min(text.len());
            // The innermost one that says something counts, and a quote is a part of what it is around.
            let part = scopes.scopes.iter().rev().find_map(|s| part_of(&s.build_string()));
            match (part, out.last_mut()) {
                _ if range.is_empty() => {}
                (Some(part), Some((last, known))) if *known == part && last.end == range.start => last.end = range.end,
                (Some(part), _) => out.push((range, part)),
                _ => {}
            }
        };
        for (at, change) in changes {
            add(from..at, &self.scopes);
            let _ = self.scopes.apply(&change);
            from = at;
        }
        add(from..line.len(), &self.scopes);
        out
    }
}

thread_local! {
    /// What was worked out already, as the same lines are drawn again and again.
    static KNOWN: RefCell<HashMap<u64, Rc<Vec<Parts>>>> = RefCell::default();
}

/// The parts of each line. A line begins with its sign where it is from a list of changes: those that are gone and those that
/// are new are two texts, which have the lines without a sign in common.
pub fn read(name: &str, lines: &[String], signs: bool) -> Rc<Vec<Parts>> {
    let mut key = DefaultHasher::new();
    (name, lines, signs).hash(&mut key);
    let key = key.finish();
    if let Some(known) = KNOWN.with_borrow(|k| k.get(&key).cloned()) {
        return known;
    }
    let parts = match language(name) {
        None => Vec::new(),
        Some(syntax) => {
            let mut new = Reader { parser: ParseState::new(syntax), scopes: ScopeStack::new() };
            let mut old = new.clone();
            let each = lines.iter().take(MOST).map(|line| {
                if line.len() > LONGEST {
                    return Vec::new();
                }
                match (signs, line.chars().next()) {
                    (false, _) => new.line(line),
                    (true, Some('-')) => old.line(&line[1..]),
                    (true, Some('+')) => new.line(&line[1..]),
                    (true, Some(sign)) => {
                        let rest = &line[sign.len_utf8()..];
                        old.line(rest);
                        new.line(rest)
                    }
                    (true, None) => Vec::new(),
                }
            });
            each.collect()
        }
    };
    let parts = Rc::new(parts);
    KNOWN.with_borrow_mut(|known| {
        if known.len() > 400 {
            known.clear();
        }
        known.insert(key, parts.clone());
    });
    parts
}

pub fn styles(parts: &Parts) -> Vec<(Range<usize>, HighlightStyle)> {
    parts.iter().map(|(range, part)| (range.clone(), look(*part))).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trouble {
    Error,
    Warning,
}

/// Whether a line of output is about something wrong, as the usual compilers, linters and tests write it.
pub fn trouble(line: &str) -> Option<Trouble> {
    let line = line.trim_start();
    let begins = |word: &str| {
        let rest = line.get(..word.len()).filter(|w| w.eq_ignore_ascii_case(word)).map(|_| &line[word.len()..]);
        rest.is_some_and(|rest| rest.starts_with([':', '[']))
    };
    // `a.rs:3:4: error: …`, `a.ts(3,4): error TS1: …`, `  3:4  error  …` and `a.py:3: warning`.
    let placed = |word: &str| {
        let Some(at) = line.find(word) else { return false };
        let (before, after) = (line[..at].trim_end(), &line[at + word.len()..]);
        let place = before.trim_end_matches([':', ')', ' ']);
        let ends = place.ends_with(|c: char| c.is_ascii_digit()) && place.contains([':', '(']);
        ends && after.starts_with([' ', ':', '[']) && !before.contains("  ")
    };
    match () {
        // A summary such as `error: could not compile` only says again that there were some.
        _ if line.starts_with("error: could not compile") || line.starts_with("error: aborting due to") => None,
        _ if begins("error") || placed("error") => Some(Trouble::Error),
        _ if line.starts_with("FAILED ") || line.starts_with("--- FAIL") || line.starts_with("✗ ") || line.starts_with("✖ ") => {
            Some(Trouble::Error)
        }
        _ if line.starts_with("test ") && line.ends_with("... FAILED") => Some(Trouble::Error),
        _ if begins("warning") && !line.contains(" generated ") => Some(Trouble::Warning),
        _ if placed("warning") => Some(Trouble::Warning),
        _ => None,
    }
}

/// How many of each there are.
pub fn troubles(output: &str) -> (usize, usize) {
    let all = || output.lines().filter_map(trouble);
    (all().filter(|t| *t == Trouble::Error).count(), all().filter(|t| *t == Trouble::Warning).count())
}

/// In words, or nothing where all is well.
pub fn in_words((errors, warnings): (usize, usize)) -> Option<String> {
    let some = |n: usize, one: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    };
    let words: Vec<String> = some(errors, "error").into_iter().chain(some(warnings, "warning")).collect();
    (!words.is_empty()).then(|| words.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_read_line_by_line_also_in_changes() {
        let text = |s: &str| s.lines().map(String::from).collect::<Vec<_>>();
        let parts = read("src/a.rs", &text("fn go() { // now\n    let x = \"é\";"), false);
        assert_eq!(parts[0][0], (0..2, Part::Word));
        assert_eq!(parts[0].last(), Some(&(10..16, Part::Comment)));
        assert!(parts[1].contains(&(12..16, Part::Text)));
        // A comment that was begun in what is gone is not one in what is new.
        let parts = read("a.rs", &text("-/* old\n+fn new() {}\n }"), true);
        assert_eq!((parts[0][0].1, parts[1][0].clone()), (Part::Comment, (0..2, Part::Word)));
        assert!(read("notes", &text("just words"), false).is_empty());
        for name in ["a.luau", "b.tsx", "c.py", "Cargo.toml", "d.json", "e.swift", "Dockerfile", "bash"] {
            assert!(language(name).is_some(), "{name}");
        }
    }

    #[test]
    fn what_is_wrong_is_found_in_the_output() {
        let errors = [
            "error[E0433]: failed to resolve",
            "error: expected `;`",
            "src/main.c:3:7: error: unknown type",
            "src/app.ts(12,5): error TS2322: no",
            "  12:5  error  'x' is not defined  no-undef",
            "test net::lag ... FAILED",
            "FAILED tests/a.py::test_b - assert 1 == 2",
        ];
        assert!(errors.iter().all(|l| trouble(l) == Some(Trouble::Error)), "{:?}", errors.map(trouble));
        let warnings = ["warning: unused variable: `x`", "  3:1  warning  Unexpected console statement"];
        assert!(warnings.iter().all(|l| trouble(l) == Some(Trouble::Warning)));
        let fine = [
            "0 errors",
            "no error: fine",
            "warning: `kinwire` (lib) generated 2 warnings",
            "error: could not compile `x` due to 1 previous error",
            "Finished without an error at 12:30",
            "test result: ok. 14 passed; 0 failed",
        ];
        assert!(fine.iter().all(|l| trouble(l).is_none()), "{:?}", fine.map(trouble));
        assert_eq!(in_words(troubles(&errors.join("\n"))).as_deref(), Some("7 errors"));
        assert_eq!((in_words((1, 2)).as_deref(), in_words((0, 0))), (Some("1 error, 2 warnings"), None));
    }
}
