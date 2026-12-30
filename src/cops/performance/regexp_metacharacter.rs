//! rubocop-performance's `RegexpMetacharacter` mixin (MIT License, Copyright
//! (c) 2012-26 Bozhidar Batsov): whether a regexp's source is literal text
//! anchored at the start or end of the string, which a string method can do.
use std::sync::LazyLock;

use regex::Regex;
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting},
        style::correction,
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

/// The mixin's `SafeMultiline` setting: `^` and `$` match at any line
/// break, so only `\A` and `\z` count unless it is off.
pub(crate) const SAFE_MULTILINE: Setting = Setting {
    name: "safe_multiline",
    kind: Kind::Flag,
};

/// RuboCop's `Util::LITERAL_REGEX`: one character that only matches itself.
/// Ruby's `\w` and `\s` are ASCII.
const LITERAL: &str =
    r#"(?:[a-zA-Z0-9_ \t\r\n\f\v\-,"'!#%&<>=;:`~/]|\\[^AbBdDgGhHkpPRwWXsSzZ0-9])"#;

fn anchored(pattern: &'static LazyLock<Regex>, source: &str) -> bool {
    pattern.is_match(source)
}

/// `literal_at_start?`: `\Aliteral`, or `^literal` unless `safe_multiline`.
pub(crate) fn literal_at_start(source: &str, safe_multiline: bool) -> bool {
    static BACKSLASH_A: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A\\A{LITERAL}+\z")).unwrap());
    static CARET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A\^{LITERAL}+\z")).unwrap());
    anchored(&BACKSLASH_A, source) || (!safe_multiline && anchored(&CARET, source))
}

/// `literal_at_end?`: `literal\z`, or `literal$` unless `safe_multiline`.
pub(crate) fn literal_at_end(source: &str, safe_multiline: bool) -> bool {
    static BACKSLASH_Z: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}+\\z\z")).unwrap());
    static DOLLAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}+\$\z")).unwrap());
    anchored(&BACKSLASH_Z, source) || (!safe_multiline && anchored(&DOLLAR, source))
}

/// StringInclude's `literal?`, and the `DETERMINISTIC_REGEX`
/// (`\A(?:LITERAL_REGEX)+\Z`) of StringReplacement and
/// RedundantSplitRegexpArgument: literal characters only (`\Z` also before a
/// final newline, which `LITERAL_REGEX` matches anyway).
pub(crate) fn deterministic(source: &str) -> bool {
    static DETERMINISTIC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}+\z")).unwrap());
    anchored(&DETERMINISTIC, source)
}

/// Squeeze's `repeating_literal?`, without its `+`: `LITERAL_REGEX\+`.
pub(crate) fn repeated_literal(source: &str) -> Option<&str> {
    static REPEATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}\+\z")).unwrap());
    source
        .strip_suffix('+')
        .filter(|_| anchored(&REPEATED, source))
}

/// `drop_start_metacharacter`: without its `\A` or `^`.
pub(crate) fn drop_start_metacharacter(source: &str) -> &str {
    source.strip_prefix(r"\A").unwrap_or_else(|| {
        let mut chars = source.chars();
        chars.next();
        chars.as_str()
    })
}

/// `drop_end_metacharacter`: without its `\z` or `$`.
pub(crate) fn drop_end_metacharacter(source: &str) -> &str {
    source.strip_suffix(r"\z").unwrap_or_else(|| {
        let mut chars = source.chars();
        chars.next_back();
        chars.as_str()
    })
}

/// `(regexp (str $text) (regopt))`: the text of a regexp literal without
/// options, which the pinned translator makes one `str` of Prism's decoded
/// source, unless a line break other than a continuation splits it.
pub(crate) fn literal_text(node: &Node<'_>) -> Option<String> {
    let regexp = node.as_regular_expression_node()?;
    if regexp.closing_loc().as_slice().len() != 1 || !one_line(regexp.content_loc().as_slice()) {
        return None;
    }
    String::from_utf8(regexp.unescaped().to_vec()).ok()
}

/// `(regexp (str _) (regopt …))`: a regexp literal whose text the pinned
/// translator makes exactly one `str` (not empty, not split by a line
/// break).
pub(crate) fn one_str(regexp: &ruby_prism::RegularExpressionNode<'_>) -> bool {
    let raw = regexp.content_loc();
    !raw.as_slice().is_empty() && one_line(raw.as_slice())
}

/// Whether a regexp's raw content is one line: no line break, other than a
/// `\`-continuation, with more after it.
pub(crate) fn one_line(raw: &[u8]) -> bool {
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            // A continuation is `\` and a line break, `\r\n` too.
            b'\\' if raw[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' if i + 1 < raw.len() => return false,
            _ => i += 1,
        }
    }
    true
}

/// The value of the anchor-less `text`, `interpret_string_escapes`, encoded as
/// Ruby's `gsub` encodes it: `None` where Ruby raises, and RuboCop's
/// correction with it.
pub(crate) fn interpreted(text: &str, file: &SourceFile) -> Option<(Vec<u8>, bool)> {
    correction::interpret_string_escapes(text, file.match_pattern_binary())
}

/// `to_string_literal` of an [`interpreted`] value; `None` where rustocop
/// cannot write it.
pub(crate) fn string_literal(
    (value, binary): &(Vec<u8>, bool),
    file: &SourceFile,
) -> Option<String> {
    correction::to_string_literal_as(value, file, *binary)
}

/// `receiver.method('value')`, the call that replaces a match with a literal
/// regexp; `None` where rustocop cannot write it.
pub(crate) fn literal_call(
    receiver: &[u8],
    dot: Option<ruby_prism::Location<'_>>,
    method: &str,
    value: &(Vec<u8>, bool),
    file: &SourceFile,
) -> Option<String> {
    let literal = string_literal(value, file)?;
    let dot = dot.map_or(".".into(), |dot| {
        String::from_utf8_lossy(dot.as_slice()).into_owned()
    });
    // A receiver that is not UTF-8 is not rewritten, rather than written with
    // replacement characters.
    let receiver = std::str::from_utf8(receiver).ok()?;
    Some(format!("{receiver}{dot}{method}({literal})"))
}

/// Where in the string the regexp of StartWith, EndWith or StringInclude
/// matches.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    Start,
    End,
    Anywhere,
}

/// StartWith's, EndWith's and StringInclude's `on_send`: a regexp literal of
/// literal characters, anchored to one end of the string or not at all,
/// matched with `match`, `=~` or `match?`, becomes `start_with?`, `end_with?`
/// or `include?` of its text. StringInclude also takes `str !~ /re/` and
/// `/re/ === str`.
pub(crate) fn check_literal_match<'pr>(
    cop: &dyn Cop,
    anchor: Anchor,
    safe_multiline: bool,
    node: &Node<'pr>,
    cx: &NodeContext<'_, 'pr>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
) {
    let Some(call) = node.as_call_node() else {
        return;
    };
    let method = call.name().as_slice();
    let (on_string, on_regexp) = match method {
        b"match" | b"=~" | b"match?" => (true, true),
        b"!~" => (anchor == Anchor::Anywhere, false),
        b"===" => (false, anchor == Anchor::Anywhere),
        _ => return,
    };
    let replacement = match anchor {
        Anchor::Start => "start_with?",
        Anchor::End => "end_with?",
        Anchor::Anywhere => "include?",
    };
    let anchored = |text: &str| match anchor {
        Anchor::Start => literal_at_start(text, safe_multiline),
        Anchor::End => literal_at_end(text, safe_multiline),
        Anchor::Anywhere => deterministic(text),
    };
    let literal = |node: &Node<'_>| literal_text(node).filter(|text| anchored(text));
    let args = ast::call_arguments(&call);
    // `(call $!nil? {:match :=~ :match?} (regexp …))`; else `(send
    // (regexp …) {:match :match?} $_)` or `(send (regexp …) :=~ $_)`;
    // else, for EndWith, `(send (regexp …) $_)`, which captures the method
    // name, whose `source` RuboCop's correction then raises on.
    let span = |node: &Node<'_>| node.location().start_offset()..node.location().end_offset();
    let regexp_receiver = call.receiver();
    // `/re/ =~ x` with a static regexp is a `match_with_lvasgn` in
    // RuboCop's AST (with named captures or not), which only `(… (regexp
    // …) $_)` matches: the regexp on the left counts, not an argument.
    let match_op = method == b"=~"
        && call.call_operator_loc().is_none()
        && regexp_receiver
            .as_ref()
            .is_some_and(|r| r.as_regular_expression_node().is_some());
    let (receiver, text) = if on_string
        && !match_op
        && let (Some(receiver), [arg]) = (&regexp_receiver, &args[..])
        && let Some(text) = literal(arg)
    {
        (Some(span(receiver)), text)
    } else if on_regexp
        && !call.is_safe_navigation()
        && let Some(regexp) = &regexp_receiver
        && let Some(text) = literal(regexp)
    {
        match &args[..] {
            [arg] => (Some(span(arg)), text),
            [] if anchor == Anchor::End => (None, text),
            _ => return,
        }
    } else {
        return;
    };
    let text = match anchor {
        Anchor::Start => drop_start_metacharacter(&text),
        Anchor::End => drop_end_metacharacter(&text),
        Anchor::Anywhere => &text,
    };
    // As in RuboCop, `str&.!~(/re/)` loses its negation.
    let negation = if method == b"!~" && !call.is_safe_navigation() {
        "!"
    } else {
        ""
    };
    let value = interpreted(text, file);
    // Where RuboCop's correction raises, the offense is lost, on a line
    // where the cop is enabled.
    let location = node.location();
    let (line, col) = file.line_col(location.start_offset());
    if (receiver.is_none() || value.is_none())
        // `enabled_lines?`: every line of the offense.
        && file.cop_enabled_for_lines(cop.name(), line, file.line_of(ast::source_end(node) - 1))
    {
        return;
    }
    let range = location.start_offset()..ast::source_end(node);
    let correction = value
        .zip(receiver)
        .filter(|_| cx.corrections_requested())
        .and_then(|(value, receiver)| {
            let call = literal_call(
                &file.bytes[receiver],
                call.call_operator_loc(),
                replacement,
                &value,
                file,
            )?;
            Some(Correction {
                range: range.clone(),
                replacement: format!("{negation}{call}"),
            })
        });
    out.push(Offense {
        cop: cop.name(),
        severity: cop.severity(),
        line,
        col,
        end_line: file.line_of(range.end - 1),
        message: format!(
            "Use `{negation}String#{replacement}` instead of a regex match {}.",
            match anchor {
                Anchor::Start => "anchored to the beginning of the string",
                Anchor::End => "anchored to the end of the string",
                Anchor::Anywhere => "with literal-only pattern",
            }
        ),
        correction,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_with_an_anchor() {
        assert!(literal_at_start(r"\Afoo", true));
        assert!(literal_at_start(r"\Afoo\.bar\/\x41", true));
        assert!(!literal_at_start(r"^foo", true));
        assert!(literal_at_start(r"^foo", false));
        assert!(!literal_at_start(r"\A", true));
        assert!(!literal_at_start(r"\Afo.", true));
        assert!(!literal_at_start(r"\Afoo\d", true));
        assert!(!literal_at_start(r"\Afoo\1", true));
        assert!(literal_at_start("\\A\\é", true));
        assert!(!literal_at_start("\\Aé", true));
        assert!(literal_at_end(r"foo\z", true));
        assert!(!literal_at_end(r"foo\\z", true));
        assert!(literal_at_end(r"foo\\\z", true));
        assert!(!literal_at_end(r"foo$", true));
        assert!(literal_at_end(r"foo$", false));
        assert_eq!(drop_start_metacharacter(r"\Afoo"), "foo");
        assert_eq!(drop_start_metacharacter("^foo"), "foo");
        assert_eq!(drop_end_metacharacter(r"foo\z"), "foo");
        assert_eq!(drop_end_metacharacter("foo$"), "foo");
    }
}
