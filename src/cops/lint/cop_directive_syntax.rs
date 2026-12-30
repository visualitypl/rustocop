//! `Lint/CopDirectiveSyntax`: validate source directive comments.
use crate::{
    cops::{Cop, NodeContext},
    directives::{
        names::{CopIndex, badge, base},
        syntax::{self, Match},
    },
    offense::{Correction, Offense},
    source::{Fact, SourceFile},
};
use ruby_prism::Node;

pub struct CopDirectiveSyntax;
const COMMON: &str = "Malformed directive comment detected.";
const SEPARATORS: &str =
    "Cop names must be separated by commas. Comment in the directive must start with `--`.";
const SIGNED: &str = "`push` and `next` arguments must be `+`- or `-`-prefixed cop names, and `pop` takes no arguments.";
const MULTIPLE: &str = "Only the first directive on a line takes effect. List the cop names in a single directive instead.";

/// Set for a file in which RuboCop's cop fails: at a name whose badge names
/// cops of several departments. The cop reports no more of the file then.
static FAILED: Fact<()> = Fact::new();

pub(crate) fn failed(file: &SourceFile) -> bool {
    FAILED.peek(file).is_some()
}

impl Cop for CopDirectiveSyntax {
    fn name(&self) -> &'static str {
        "Lint/CopDirectiveSyntax"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_program_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if node.as_program_node().is_none() {
            return;
        }
        for range in file.comments() {
            let text = &file.bytes[range.clone()];
            let Some(marker_end) = syntax::marker_end(text) else {
                if let Some(message) = near_miss(text) {
                    let (line, col) = file.line_col(range.start);
                    out.push(Offense {
                        cop: self.name(),
                        severity: self.severity(),
                        message,
                        line,
                        col,
                        end_line: file.line_of(range.end),
                        correction: None,
                    });
                }
                continue;
            };
            let matches = syntax::matches(text);
            let first = matches.first();
            let reason = first.is_some_and(|m| {
                let tail = trim(&text[m.end..]);
                tail.starts_with(b"--") && !trim(&tail[2..]).is_empty()
            });
            let multiple = matches.len() > 1
                && (!reason
                    || matches
                        .iter()
                        .skip(1)
                        .any(|m| trim(&text[m.end..]).is_empty()));
            let malformed = if multiple {
                Some(MULTIPLE)
            } else {
                malformed(text, marker_end, first)
            };
            let message = if let Some(message) = malformed {
                Some(format!("{COMMON} {message}"))
            } else if let Some(m) = first {
                if matches!(
                    m.mode,
                    "disable-next" | "todo-next" | "enable-next" | "next"
                ) && !crate::directives::starts_line(file, range.start)
                {
                    Some("A `-next` directive must be on its own line, above the statement it applies to.".into())
                } else {
                    match unknown_name(m, file) {
                        Ok(message) => message,
                        Err(Ambiguous) => {
                            FAILED.get(file, || ());
                            return;
                        }
                    }
                }
            } else {
                None
            };
            if let Some(message) = message {
                let (line, col) = file.line_col(range.start);
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message,
                    line,
                    col,
                    end_line: file.line_of(range.end),
                    correction: (multiple && cx.corrections_requested())
                        .then(|| merge(file, range.clone(), &matches))
                        .flatten(),
                });
            }
        }
    }
}

/// `malformed?` and `offense_message`: what is wrong with the directive.
fn malformed(text: &[u8], marker_end: usize, first: Option<&Match<'_>>) -> Option<&'static str> {
    let missing_name = |m: &Match<'_>| {
        m.start == 0
            && m.cops.is_none()
            && !matches!(m.mode, "push" | "pop")
            && trim(&text[m.end..]).is_empty()
    };
    let invalid_args = |m: &Match<'_>| {
        m.cops.is_some() && (m.mode == "pop" || matches!(m.mode, "push" | "next") && !m.signed)
    };
    if let Some(m) = first {
        let tail = trim(&text[m.end..]);
        if !missing_name(m) && !invalid_args(m) && (tail.is_empty() || tail.starts_with(b"--")) {
            return None;
        }
    }
    let mode = (text[marker_end..].split(|b| b.is_ascii_whitespace() || *b == b'\x0B'))
        .find(|word| !word.is_empty());
    Some(match (mode, first) {
        (None, _) => "The mode name is missing.",
        (Some(mode), Some(m)) if mode == m.mode.as_bytes() => {
            if missing_name(m) {
                "The cop name is missing."
            } else if invalid_args(m) {
                SIGNED
            } else {
                SEPARATORS
            }
        }
        _ => syntax::MODES_MESSAGE,
    })
}

/// RuboCop's `merge_directives`.
fn merge(
    file: &SourceFile,
    mut range: std::ops::Range<usize>,
    matches: &[Match<'_>],
) -> Option<Correction> {
    let text = &file.bytes[range.clone()];
    // `directives_adjacent?`
    for (i, m) in matches.iter().enumerate() {
        let to = matches.get(i + 1).map_or(text.len(), |next| next.start);
        if !trim(&text[m.end..to]).is_empty() {
            return None;
        }
    }
    // `merged_mode`
    let first = matches.first()?;
    let mut modes: Vec<&str> = Vec::new();
    for m in matches {
        if !modes.contains(&m.mode) {
            modes.push(m.mode);
        }
    }
    if modes.len() > 1 && !modes.iter().all(|m| matches!(*m, "disable" | "todo")) {
        return None;
    }
    // `merged_cops`
    let mut names: Vec<&str> = Vec::new();
    for m in matches.iter().filter(|m| !m.signed) {
        for name in m.names().map(str::trim_ascii_end) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() || names.contains(&"all") {
        return None;
    }
    if text.last() == Some(&b'\r') && file.bytes.get(range.end) == Some(&b'\n') {
        range.end -= 1;
    }
    let prefix = if text[..first.end].windows(8).any(|w| w == b"rustocop") {
        "rustocop"
    } else {
        "rubocop"
    };
    Some(Correction {
        range,
        replacement: format!("# {prefix}:{} {}", first.mode, names.join(", ")),
    })
}
fn near_miss(text: &[u8]) -> Option<String> {
    if !text.contains(&b':') {
        return None;
    }
    static NEAR: std::sync::LazyLock<regex::bytes::Regex> = std::sync::LazyLock::new(|| {
        regex::bytes::Regex::new(r"\A\#+(?-u:\s*)([A-Za-z](?-u:[\w-]*))(?-u:\s*):(?-u:\s*)(?:disable-next|enable-next|todo-next|disable|enable|todo|next|push|pop)\b").unwrap()
    });
    let captures = NEAR.captures(text)?;
    let keyword = std::str::from_utf8(captures.get(1)?.as_bytes()).ok()?;
    if matches!(keyword, "rubocop" | "rustocop") {
        return None;
    }
    let lower: Vec<_> = keyword.to_lowercase().chars().collect();
    let (distance, expected) = ["rubocop", "rustocop"]
        .into_iter()
        .map(|expected| {
            (
                crate::cops::name_similarity::levenshtein(
                    &lower,
                    &expected.chars().collect::<Vec<_>>(),
                ),
                expected,
            )
        })
        .min()?;
    (distance <= 2)
        .then(|| format!("{COMMON} The directive keyword must be `{expected}`, not `{keyword}`."))
}
fn trim(text: &[u8]) -> &[u8] {
    let whitespace = |b: &u8| b.is_ascii_whitespace() || *b == b'\x0b';
    let start = text
        .iter()
        .position(|b| !whitespace(b))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|b| !whitespace(b))
        .map_or(start, |i| i + 1);
    &text[start..end]
}
/// RuboCop's `AmbiguousCopName`.
struct Ambiguous;

fn unknown_name(m: &Match<'_>, file: &SourceFile) -> Result<Option<String>, Ambiguous> {
    if m.mode == "pop" || m.cops == Some("all") {
        return Ok(None);
    }
    let index = file.cop_index();
    let names: Vec<&str> = if matches!(m.mode, "push" | "next") {
        // RuboCop goes through the arguments by sign.
        let mut args: Vec<_> = m.signed_args().collect();
        if let Some(&(first, _)) = args.first() {
            args.sort_by_key(|(plus, _)| *plus != first);
        }
        args.into_iter().map(|(_, name)| name).collect()
    } else {
        m.names().collect()
    };
    for name in names {
        if known_name(name, index)? || file.extension_cops().may_name(name) {
            continue;
        }
        let similar = crate::cops::name_similarity::find_similar_name(name, index.names())
            .map(|similar| format!(" (did you mean `{similar}`?)"))
            .unwrap_or_default();
        return Ok(Some(format!("Unknown cop name `{name}`{similar}.")));
    }
    Ok(None)
}

/// Whether `name` is a department, or `qualified_cop_name` finds its cop:
/// it corrects a wrong department, but leaves a name whose badge names a cop
/// as written, which is then none.
fn known_name(name: &str, index: &CopIndex) -> Result<bool, Ambiguous> {
    if index.has_cop(name) || index.department(name).is_some() {
        return Ok(true);
    }
    let badge = badge(name);
    if index.has_cop(&badge) {
        return Ok(false);
    }
    let cop = index.qualify(base(&badge)).map_err(|_| Ambiguous)?;
    Ok(index.has_cop(&cop))
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's lint/cop_directive_syntax_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == CopDirectiveSyntax.name())
            .collect()
    }
    #[test]
    fn malformed_comments_have_exact_positions_and_messages() {
        for prefix in ["rubocop", "rustocop"] {
            for (text, message) in [
                ("", "The mode name is missing."),
                (
                    "disabled Layout/LineLength",
                    "The mode name must be one of `enable`, `disable`, `disable-next`, `enable-next`, `todo`, `todo-next`, `next`, `push`, or `pop`.",
                ),
                ("disable", "The cop name is missing."),
                ("next", "The cop name is missing."),
                ("enable-next", "The cop name is missing."),
                (
                    "disable Layout/LineLength Style/Encoding",
                    "Cop names must be separated by commas. Comment in the directive must start with `--`.",
                ),
                (
                    "disable Layout/LineLength == bad comment",
                    "Cop names must be separated by commas. Comment in the directive must start with `--`.",
                ),
                (
                    "next Layout/LineLength",
                    "`push` and `next` arguments must be `+`- or `-`-prefixed cop names, and `pop` takes no arguments.",
                ),
                (
                    "push Layout/LineLength",
                    "`push` and `next` arguments must be `+`- or `-`-prefixed cop names, and `pop` takes no arguments.",
                ),
                (
                    "pop +Layout/LineLength",
                    "`push` and `next` arguments must be `+`- or `-`-prefixed cop names, and `pop` takes no arguments.",
                ),
            ] {
                let s = format!("foo\n  # {prefix}:{text}\n");
                let found = offenses(&s);
                assert_eq!(found.len(), 1, "{s}");
                assert_eq!((found[0].line, found[0].col), (2, 3), "{s}");
                assert_eq!(
                    found[0].message,
                    format!("Malformed directive comment detected. {message}"),
                    "{s}"
                );
                assert!(found[0].correction.is_none());
            }
        }
    }
    #[test]
    fn keyword_typos_are_not_confused_with_project_extensions() {
        for (keyword, expected) in [
            ("rucocop", "rubocop"),
            ("RuboCop", "rubocop"),
            ("robocop", "rubocop"),
            ("Rustocop", "rustocop"),
        ] {
            let s = format!("a = 1 # {keyword}:disable Layout/LineLength\n");
            let found = offenses(&s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!((found[0].line, found[0].col), (1, 7));
            assert_eq!(
                found[0].message,
                format!("{COMMON} The directive keyword must be `{expected}`, not `{keyword}`.")
            );
        }
    }
    #[test]
    fn names_placement_and_stacked_markers() {
        for mode in [
            "disable",
            "enable",
            "disable-next",
            "enable-next",
            "next -",
            "push -",
        ] {
            let s = format!(
                "# rubocop:{mode}{}Layout/LineLenght\nfoo\n",
                if mode.ends_with('-') { "" } else { " " }
            );
            let found = offenses(&s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!(
                found[0].message,
                "Unknown cop name `Layout/LineLenght` (did you mean `Layout/LineLength`?)."
            );
        }
        assert_eq!(
            offenses("# rubocop:disable Layout/LineLength, Style/Encodingg\n")[0].message,
            "Unknown cop name `Style/Encodingg` (did you mean `Style/Encoding`?)."
        );
        assert!(offenses("# rubocop:disable Style/FrozenStringLiteralComment\n").is_empty());
        // Names are the actual landed registry, not a future-cop whitelist.
        assert!(
            offenses("# rubocop:disable Migration/Nonexistent\n")[0]
                .message
                .starts_with("Unknown cop name")
        );
        assert!(offenses("# rubocop:disable Metrics/AbcSize\n").is_empty());
        assert!(offenses("# rubocop:disable Migration/DepartmentName\n").is_empty());
        assert!(offenses("# rubocop:disable Migration\n").is_empty());
        for mode in ["disable-next", "todo-next", "enable-next", "next -"] {
            let s = format!(
                "foo # rustocop:{mode}{}Layout/LineLength\nbar\n",
                if mode.ends_with('-') { "" } else { " " }
            );
            let found = offenses(&s);
            assert_eq!((found[0].line, found[0].col), (1, 5));
            assert_eq!(
                found[0].message,
                "A `-next` directive must be on its own line, above the statement it applies to."
            );
        }
        for s in [
            "# rubocop:disable Layout/LineLength # rubocop:disable Style/Encoding\n",
            "x = 1 # rustocop:todo Style/For # rubocop:disable Style/Encoding\n",
            "# rubocop:disable Style/For -- keep it # rubocop:disable Style/Encoding\n",
        ] {
            let found = offenses(s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!(found[0].message, format!("{COMMON} {MULTIPLE}"));
        }
    }
    #[test]
    fn name_validation_qualifies_landed_cops_without_changing_suppression() {
        for prefix in ["rubocop", "rustocop"] {
            for name in [
                "Style/LineLength",
                "line_length",
                "Wrong/line_length",
                "Wrong/frozen_string_literal_comment",
                "Wrong/AbcSize",
                "abc_size",
                "Wrong/DepartmentName",
                "department_name",
            ] {
                for mode in [
                    "disable",
                    "enable",
                    "todo",
                    "disable-next",
                    "next -",
                    "push +",
                ] {
                    let separator = if mode.ends_with(['-', '+']) { "" } else { " " };
                    let source = format!("# {prefix}:{mode}{separator}{name}\nfoo\n");
                    assert!(offenses(&source).is_empty(), "{source}");
                }
            }
        }
        for name in [
            "Wrong/Nonexistent",
            "nonexistent",
            "LINE_LENGTH",
            "layout/line_length",
        ] {
            let source = format!("# rubocop:disable {name}\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(
                found[0]
                    .message
                    .starts_with(&format!("Unknown cop name `{name}`"))
            );
        }
    }
    #[test]
    fn whitespace_unicode_boundaries_and_empty_files() {
        for s in [
            "",
            "# ordinary\n",
            "#\u{a0}rucocop:disable Style/For\n",
            "# rucocop\u{a0}:disable Style/For\n",
            "# rucocop:\u{a0}disable Style/For\n",
            "#\u{b}rustocop\u{b}:\u{b}disable\u{b}Style/For\u{b}\n",
            "a = 1 # rubocop:disable Style/For -- reason\n",
            "# rubocop:disable Layout/LineLength -- see # rubocop:disable Style/Encoding in old branch\n",
        ] {
            assert!(offenses(s).is_empty(), "{s:?}");
        }
        for suffix in ["é", "中", "\u{301}", "_", "2"] {
            let s = format!("# rustocop:disable{suffix} Style/For\n");
            assert_eq!(
                offenses(&s)[0].message,
                format!("{COMMON} {}", syntax::MODES_MESSAGE)
            );
        }
    }
    #[test]
    fn valid_comments_and_non_directive_lookalikes() {
        for prefix in ["rubocop", "rustocop"] {
            for text in [
                "disable Layout/LineLength",
                "disable Layout",
                "disable Layout/LineLength, Style/Encoding",
                "disable all",
                "enable LineLength",
                "todo Layout/LineLength",
                "push",
                "pop",
                "next +Layout/LineLength -Style/For -- tradeoff",
                "push -Lint/Debugger +Style/For",
                "disable-next Layout/LineLength",
                "todo-next Layout/LineLength -- reason",
                "enable-next Layout/LineLength",
                "disable Layout/LineLength -- This is a good comment.",
                "disable Layout/LineLength -- see # rubocop:disable Style/Encoding in old branch",
            ] {
                let s = format!("# {prefix}:{text}\nfoo\n");
                assert!(offenses(&s).is_empty(), "{s}");
            }
        }
        for s in [
            "# # rubocop:disable Layout/LineLength\n",
            "# \"rubocop:disable Layout/LineLength\"\n",
            "# pylint: disable=foo\n",
            "# TODO: disable eventually\n",
            "x = '# rubocop:disabled'\n",
            "x = <<~H\n# rubocop:disabled\nH\n",
            "__END__\n# rubocop:disabled\n",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
}
