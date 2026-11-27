//! `Style/FormatStringToken` — format tokens in the `enforced_style`
//! (`annotated`, the default, `template` or `unannotated`), with up to
//! `max_unannotated_placeholders_allowed` (1) unannotated tokens accepted,
//! every string checked (`mode = "aggressive"`) or only the format strings of
//! `format`, `sprintf`, `printf` and `%` (`"conservative"`), and the strings
//! inside the calls `allowed_methods` and `allowed_patterns` name left alone.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use regex::bytes::Regex;
use ruby_prism::{CallNode, Node};
use std::sync::LazyLock;

// Sequence grammar ported from RuboCop's Utils::FormatString (MIT License,
// Copyright (c) 2012-26 Bozhidar Batsov). ASCII word names/digits deliberately
// match Ruby's \\w/\\d, not Unicode regex classes.
pub(super) static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    let flag = r"(?:[ #0+\-]|[0-9]+\$)";
    let number = r"(?:[0-9]+|\*(?:[0-9]+\$)?|\#\{[^\n]*?\})";
    let width = format!("{number}?");
    let precision = format!(r"(?:\.{number}?)?");
    // Ruby excludes a template name immediately preceded by '#'. Only flags
    // can end in '#', so constrain their final byte when neither width nor
    // precision separates them from the name. Filtering after a match would
    // lose alternatives such as %#{w}{x}, where '#{w}' is the width.
    let template_flags = format!(r"(?:{flag}*(?:[ 0+\-]|[0-9]+\$))?");
    let template_prefix =
        format!(r"(?:{flag}*(?:{number}{precision}|\.{number}?)|{template_flags})");
    Regex::new(&format!(r"(?-u)%%|%(?:{flag}*(?:{width}{precision}(?P<name_after><[A-Za-z0-9_]+>)?|{width}(?P<name_middle><[A-Za-z0-9_]+>){precision}|(?P<name_before><[A-Za-z0-9_]+>){flag}*{width}{precision})[bBdiouxXeEfgGaAcps]|{template_prefix}(?P<template>\{{[A-Za-z0-9_]+\}}))")).unwrap()
});

fn typical(call: &CallNode<'_>, string: &Node<'_>) -> bool {
    if call.is_safe_navigation() {
        return false;
    }
    let Some(arguments) = call.arguments() else {
        return false;
    };
    let arguments = arguments.arguments();
    let same = |n: &Node<'_>| {
        n.location().start_offset() == string.location().start_offset()
            && n.location().end_offset() == string.location().end_offset()
    };
    if call.name().as_slice() == b"%" {
        return call.receiver().is_some_and(|r| same(&r)) && arguments.len() == 1;
    }
    matches!(call.name().as_slice(), b"format" | b"sprintf" | b"printf")
        && arguments.iter().next().as_ref().is_some_and(same)
}

fn direct_context(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    cx.ancestors()
        .find(|p| p.as_arguments_node().is_none())
        .and_then(|p| p.as_call_node())
        .is_some_and(|c| typical(&c, node))
}
/// RuboCop's `format_string_context?`: the string, or an interpolated
/// string around it, is the format of a typical format call.
fn format_context(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    if direct_context(node, cx) {
        return true;
    }
    let ancestors: Vec<_> = cx.ancestors().collect();
    ancestors.iter().enumerate().any(|(i, d)| {
        d.as_interpolated_string_node().is_some()
            && ancestors[i + 1..]
                .iter()
                .find(|p| p.as_arguments_node().is_none())
                .and_then(|p| p.as_call_node())
                .is_some_and(|c| typical(&c, d))
    })
}
/// `EnforcedStyle`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Annotated,
    Template,
    Unannotated,
}

impl Style {
    fn text(self) -> &'static str {
        match self {
            Style::Annotated => "annotated tokens (like `%<foo>s`)",
            Style::Template => "template tokens (like `%{foo}`)",
            Style::Unannotated => "unannotated tokens (like `%s`)",
        }
    }
}

pub struct FormatStringToken {
    style: Style,
    /// `MaxUnannotatedPlaceholdersAllowed`.
    max_unannotated: usize,
    /// `Mode: conservative`.
    conservative: bool,
    allowed_methods: Vec<String>,
    allowed_patterns: Vec<Regex>,
}

impl Default for FormatStringToken {
    fn default() -> Self {
        FormatStringToken {
            style: Style::Annotated,
            max_unannotated: 1,
            conservative: false,
            allowed_methods: Vec::new(),
            allowed_patterns: Vec::new(),
        }
    }
}

/// A `FormatSequence` of RuboCop's `Utils::FormatString`, split from a token
/// that `TOKENS` matched: its flags (with any after the name), width,
/// precision (without its `.`), name and type (none for a template).
struct Sequence {
    style: Style,
    flags: String,
    width: String,
    precision: String,
    name: Option<String>,
    kind: Option<u8>,
}

const FLAG: &str = r"(?:[ #0+\-]|[0-9]+\$)";
const NUMBER: &str = r"(?:[0-9]+|\*(?:[0-9]+\$)?|\#\{[^\n]*?\})";

/// `SEQUENCE`'s typed alternatives, anchored, with Ruby's preferences.
static TYPED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u)\A%(?P<flags>{FLAG}*)(?:(?P<w1>{NUMBER})?(?:\.(?P<p1>{NUMBER}?))?(?:<(?P<n1>[A-Za-z0-9_]+)>)?|(?P<w2>{NUMBER})?<(?P<n2>[A-Za-z0-9_]+)>(?:\.(?P<p2>{NUMBER}?))?|<(?P<n3>[A-Za-z0-9_]+)>(?P<more>{FLAG}*)(?P<w3>{NUMBER})?(?:\.(?P<p3>{NUMBER}?))?)(?P<kind>[bBdiouxXeEfgGaAcps])\z"
    ))
    .unwrap()
});

/// `SEQUENCE`'s template alternative, anchored: flags not ending in `#`
/// right before the name, which Ruby's `(?<!\#)` rejects.
static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u)\A%(?:(?P<f1>{FLAG}*)(?P<w>{NUMBER})(?:\.(?P<p1>{NUMBER}?))?|(?P<f2>{FLAG}*)\.(?P<p2>{NUMBER}?)|(?P<f3>(?:{FLAG}*(?:[ 0+\-]|[0-9]+\$))?))\{{(?P<name>[A-Za-z0-9_]+)\}}\z"
    ))
    .unwrap()
});

impl Sequence {
    fn parse(token: &[u8]) -> Option<Sequence> {
        let text = |caps: &regex::bytes::Captures<'_>, names: &[&str]| {
            names
                .iter()
                .find_map(|name| caps.name(name))
                .map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
        };
        let (flags, width, precision, name, kind) = if token.ends_with(b"}")
            && let Some(caps) = TEMPLATE.captures(token)
        {
            (
                text(&caps, &["f1", "f2", "f3"]).unwrap_or_default(),
                text(&caps, &["w"]).unwrap_or_default(),
                text(&caps, &["p1", "p2"]).unwrap_or_default(),
                text(&caps, &["name"]),
                None,
            )
        } else {
            let caps = TYPED.captures(token)?;
            (
                text(&caps, &["flags"]).unwrap_or_default()
                    + &text(&caps, &["more"]).unwrap_or_default(),
                text(&caps, &["w1", "w2", "w3"]).unwrap_or_default(),
                text(&caps, &["p1", "p2", "p3"]).unwrap_or_default(),
                text(&caps, &["n1", "n2", "n3"]),
                caps.name("kind").map(|m| m.as_bytes()[0]),
            )
        };
        let style = match &name {
            Some(_) if token.contains(&b'<') => Style::Annotated,
            Some(_) if token.contains(&b'{') => Style::Template,
            _ => Style::Unannotated,
        };
        Some(Sequence {
            style,
            flags,
            width,
            precision,
            name,
            kind,
        })
    }
}

impl Cop for FormatStringToken {
    fn name(&self) -> &'static str {
        "Style/FormatStringToken"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["annotated", "template", "unannotated"]),
        };
        const MAX: Setting = Setting {
            name: "max_unannotated_placeholders_allowed",
            kind: Kind::Size,
        };
        const MODE: Setting = Setting {
            name: "mode",
            kind: Kind::Choice(&["aggressive", "conservative"]),
        };
        const ALLOWED_METHODS: Setting = Setting {
            name: "allowed_methods",
            kind: Kind::Strings,
        };
        const ALLOWED_PATTERNS: Setting = Setting {
            name: "allowed_patterns",
            kind: Kind::Patterns,
        };
        &[STYLE, MAX, MODE, ALLOWED_METHODS, ALLOWED_PATTERNS]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(FormatStringToken {
            style: match values.choice("enforced_style") {
                Some("template") => Style::Template,
                Some("unannotated") => Style::Unannotated,
                Some(_) => Style::Annotated,
                None => self.style,
            },
            max_unannotated: values
                .count("max_unannotated_placeholders_allowed")
                .unwrap_or(self.max_unannotated),
            conservative: values
                .choice("mode")
                .map_or(self.conservative, |mode| mode == "conservative"),
            allowed_methods: values
                .strings("allowed_methods")
                .map_or_else(|| self.allowed_methods.clone(), <[String]>::to_vec),
            allowed_patterns: values
                .patterns("allowed_patterns")
                .map_or_else(|| self.allowed_patterns.clone(), <[Regex]>::to_vec),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_string_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(string) = node.as_string_node() else {
            return;
        };
        if !string.unescaped().contains(&b'%')
            || cx.ancestors().any(|n| {
                matches!(
                    n,
                    Node::XStringNode { .. }
                        | Node::InterpolatedXStringNode { .. }
                        | Node::RegularExpressionNode { .. }
                        | Node::InterpolatedRegularExpressionNode { .. }
                )
            })
            || self.in_allowed_method(node, cx)
        {
            return;
        }
        let content = string.content_loc();
        let bytes = content.as_slice();
        let context = direct_context(node, cx);
        // `collect_detections`, without the sequences `allowed_string?`
        // accepts.
        let detections: Vec<_> = TOKENS
            .captures_iter(bytes)
            .filter_map(|caps| {
                let token = caps.get(0).unwrap();
                if token.as_bytes() == b"%%" {
                    return None;
                }
                let sequence = Sequence::parse(token.as_bytes())?;
                let allowed =
                    (sequence.style == Style::Unannotated || self.conservative) && !context;
                (!allowed).then_some((token.start()..token.end(), sequence))
            })
            .collect();
        if detections.is_empty() || self.allowed_unannotated(&detections) {
            return;
        }
        for (range, sequence) in detections {
            if sequence.style == self.style || !self.correctable(sequence.kind) {
                continue;
            }
            let start = content.start_offset() + range.start;
            let end = content.start_offset() + range.end;
            let (line, col) = file.line_col(start);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                message: format!(
                    "Prefer {} over {}.",
                    self.style.text(),
                    sequence.style.text()
                ),
                line,
                col,
                end_line: file.line_of(end.saturating_sub(1)),
                correction: (cx.corrections_requested() && format_context(node, cx))
                    .then(|| self.correction(&sequence, start..end))
                    .flatten(),
            });
        }
    }
}

impl FormatStringToken {
    /// `use_allowed_method?`: the nearest parser `send` around the string
    /// (not `csend`, and not a call whose block holds the string).
    fn in_allowed_method(&self, node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
        if self.allowed_methods.is_empty() && self.allowed_patterns.is_empty() {
            return false;
        }
        let mut child = node.location().start_offset()..node.location().end_offset();
        for ancestor in cx.ancestors() {
            if let Some(call) = ancestor.as_call_node()
                && !call.is_safe_navigation()
                && !call.block().is_some_and(|block| {
                    let loc = block.location();
                    block.as_block_node().is_some()
                        && (loc.start_offset(), loc.end_offset()) == (child.start, child.end)
                })
            {
                let name = call.name().as_slice();
                return self.allowed_methods.iter().any(|m| m.as_bytes() == name)
                    || self.allowed_patterns.iter().any(|p| p.is_match(name));
            }
            child = ancestor.location().start_offset()..ancestor.location().end_offset();
        }
        false
    }

    /// `correctable_sequence?`.
    fn correctable(&self, kind: Option<u8>) -> bool {
        kind == Some(b's') || matches!(self.style, Style::Annotated | Style::Unannotated)
    }

    /// `allowed_unannotated?`.
    fn allowed_unannotated(&self, detections: &[(std::ops::Range<usize>, Sequence)]) -> bool {
        if !detections
            .iter()
            .all(|(_, s)| s.style == Style::Unannotated)
        {
            return false;
        }
        detections.len() <= self.max_unannotated
            || detections.iter().any(|(_, s)| !self.correctable(s.kind))
    }

    /// `autocorrect_sequence`.
    fn correction(&self, sequence: &Sequence, range: std::ops::Range<usize>) -> Option<Correction> {
        let name = sequence.name.as_ref()?;
        let Sequence {
            flags,
            width,
            precision,
            ..
        } = sequence;
        let replacement = match self.style {
            Style::Unannotated => return None,
            Style::Annotated => {
                let kind = match sequence.style {
                    Style::Template => 's',
                    _ => char::from(sequence.kind?),
                };
                format!("%<{name}>{flags}{width}{precision}{kind}")
            }
            Style::Template => format!("%{flags}{width}{precision}{{{name}}}"),
        };
        Some(Correction { range, replacement })
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop format_string_token_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov). Fixed annotated/aggressive/Max=1.
    use super::*;
    use crate::pipeline::lint_str;
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == FormatStringToken::default().name())
            .collect()
    }
    #[test]
    fn pinned_template_diagnostics() {
        for (s, line, col) in [
            ("\"%{foo}\"", 1, 2),
            ("redirect(\"%{foo}\")", 1, 11),
            ("\"c#{b}%{template}\"", 1, 7),
            ("format(\"c#{b}%{template}\")", 1, 14),
            ("<<-MSG\n  %{colour} is not valid\nMSG\n", 2, 3),
            ("{ bar: format('%{foo}', foo: 'foo') }", 1, 16),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (line, col), "{s}");
            assert_eq!(
                o[0].message,
                "Prefer annotated tokens (like `%<foo>s`) over template tokens (like `%{foo}`)."
            );
        }
    }
    #[test]
    fn pinned_dual_unannotated_and_flags() {
        for token in [
            "A", "B", "E", "G", "X", "a", "b", "c", "d", "e", "f", "g", "i", "o", "p", "s", "u",
            "x", "-20s", "2$s", "*.*f",
        ] {
            let s = format!("format('%{token} %s', foo, bar)");
            let o = offenses(&s);
            assert_eq!(o.len(), 2, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 9));
            assert_eq!(o[1].col, 11 + token.len() as u32);
            assert_eq!(
                o[0].message,
                "Prefer annotated tokens (like `%<foo>s`) over unannotated tokens (like `%s`)."
            );
            assert!(offenses(&format!("format('%{token}', foo)")).is_empty());
        }
    }
    #[test]
    fn template_exclusion_allows_alternative_width_matches() {
        for s in ["'%#{w}{x}'", "'%##{w}{x}'", "'%#{w}.#{p}{x}'"] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 2), "{s}");
            assert_eq!(
                o[0].message,
                "Prefer annotated tokens (like `%<foo>s`) over template tokens (like `%{foo}`)."
            );
        }
        for s in ["'%#{x}'", "'%0#{x}'", "'% #{x}'", "'%##{x}'", "'%%#{w}{x}'"] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn comparison_in_interpolated_width_or_precision_is_not_a_name() {
        for s in [
            "format('%10.#{a<b}s %s', 1, 2)",
            "format('%#{a<b}.20s %s', 1, 2)",
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 2, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 9), "{s}");
            assert_eq!((o[1].line, o[1].col), (1, 21), "{s}");
            for offense in o {
                assert_eq!(
                    offense.message,
                    "Prefer annotated tokens (like `%<foo>s`) over unannotated tokens (like `%s`)."
                );
            }
        }
        for s in [
            "format('%10.#{a<b}s', 1)",
            "format('%10.#{a<b}<x>s', x: 1)",
            "format('%10<x>.#{a<b}s', x: 1)",
            "format('%<x>10.#{a<b}s', x: 1)",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn direct_closed_consumers_get_canonical_edits() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            ("format('%{a}', a: 1)", "format('%<a>s', a: 1)"),
            (
                "sprintf('%{foo}', foo: 'bar')",
                "sprintf('%<foo>s', foo: 'bar')",
            ),
            ("'%{foo}' % { foo: 'bar' }", "'%<foo>s' % { foo: 'bar' }"),
            (
                "Kernel.format('%{foo}', foo: 'bar')",
                "Kernel.format('%<foo>s', foo: 'bar')",
            ),
            (
                "::Kernel.sprintf('%{foo}', foo: 'bar')",
                "::Kernel.sprintf('%<foo>s', foo: 'bar')",
            ),
            (
                "format('%{a}/%%/%{b}', a: 1, b: :two)",
                "format('%<a>s/%%/%<b>s', a: 1, b: :two)",
            ),
            ("format(%q[%{a}], a: 1)", "format(%q[%<a>s], a: 1)"),
        ] {
            assert_correction(&FormatStringToken::default(), before, after);
        }
    }
    #[test]
    fn five_applicable_pinned_corrections_apply_exactly() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            (
                "sprintf('%{foo}', foo: 'bar')\n",
                "sprintf('%<foo>s', foo: 'bar')\n",
            ),
            (
                "'%{foo}' % { foo: 'bar' }\n",
                "'%<foo>s' % { foo: 'bar' }\n",
            ),
            (
                "Kernel.format('%{foo}', foo: 'bar')\n",
                "Kernel.format('%<foo>s', foo: 'bar')\n",
            ),
            (
                "Kernel.sprintf('%{foo}', foo: 'bar')\n",
                "Kernel.sprintf('%<foo>s', foo: 'bar')\n",
            ),
            (
                "{ bar: format('%{foo}', foo: 'foo') }\n",
                "{ bar: format('%<foo>s', foo: 'foo') }\n",
            ),
        ] {
            assert_correction(&FormatStringToken::default(), before, after);
        }
    }
    #[test]
    fn aggressive_detection_keeps_fragment_ownership_and_physical_positions() {
        for (s, positions) in [
            ("format(\"%\" \"%{x}\", x:1)", vec![(1, 13)]),
            ("format(\"#{'%'}%{x}\", x:1)", vec![(1, 15)]),
            ("'é%{x}'\n'%{y}'", vec![(1, 3), (2, 2)]),
            ("%q[%{x}]", vec![(1, 4)]),
            ("%w[%{x} %{y}]", vec![(1, 4), (1, 9)]),
            ("\"%{a}\" \"%{b}\"", vec![(1, 2), (1, 9)]),
        ] {
            let o = offenses(s);
            assert_eq!(
                o.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{s}"
            );
        }
    }
    #[test]
    fn pure_data_never_gets_safe_edits_and_mixed_styles_keep_all_offenses() {
        use crate::cops::testing::correction_offenses;
        for s in [
            "'https://gitlab.com/%{project_path}/-/blob/%{default_branch}/file'",
            "validates :colour, format: { message: '%{colour} is not a valid hex colour' }",
            "<<-MSG\n  %{colour} is not valid\nMSG\n",
            "foo('%{bar}')",
            "'%{foo}'",
        ] {
            let o = correction_offenses(&FormatStringToken::default(), s);
            assert!(!o.is_empty(), "{s}");
            assert!(o.iter().all(|o| o.correction.is_none()), "{s}");
        }
        assert_eq!(offenses("format('%s/%{x}', x: 1)").len(), 2);
        assert_eq!(offenses("format('%s/%<x>s', x: 1)").len(), 1);
        assert!(offenses("format('%s/%%', 1)").is_empty());
        assert!(offenses("format('%s', '%s %s')").is_empty());
    }
    #[test]
    fn named_only_whole_formats_still_get_canonical_edits() {
        use crate::cops::testing::assert_correction;
        for format in [
            "%{x}/%%/%{y}",
            "%<x>10.2s/%{y}/%%/%{x}",
            "%{x}/%%/%{y}/%<x>-10.2s",
            "%%%%%{x}/%<y>06.2f",
        ] {
            let before = format!("format('{format}', x: 1, y: 2)");
            let after = before.replace("%{x}", "%<x>s").replace("%{y}", "%<y>s");
            assert_correction(&FormatStringToken::default(), &before, &after);
        }
    }
    #[test]
    fn pinned_no_offense_lookalikes() {
        for s in [
            "format('%<hit_rate>6.2f%%', hit_rate: 12.34)",
            "`echo \"%s %<annotated>s %{template}\"`",
            "/foo %{x} %u/",
            "%r{foo %{x} %u}",
            "Time.strptime('2017-12-13', '%Y-%m-%d')",
            "time_format = '%Y-%m-%d'",
            "'%s %s'",
            "foo('%s %s')",
            "'https://ru.wikipedia.org/wiki/%D0%90_' '(%D0%BA)'",
            "format('%<day>s %<start>s-%<end>s', day: time.strftime('%a'))",
            "__FILE__",
            "object&.format('%s %s', 1, 2)",
            "'%s %s'&.%([1, 2])",
            "'%<x>s'",
            "'%%{x}'",
            "'%{not-a-name}'",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }

    fn styled(cop: &FormatStringToken, source: &str) -> Vec<(u32, String)> {
        crate::pipeline::lint_str_with(&[cop], source)
            .into_iter()
            .map(|o| (o.col, o.message))
            .collect()
    }

    #[test]
    fn template_and_unannotated_styles() {
        use crate::cops::testing::assert_correction;
        let template = FormatStringToken {
            style: Style::Template,
            ..FormatStringToken::default()
        };
        assert_eq!(styled(&template, "format('%{a} %{b}', a: 1, b: 2)\n"), []);
        assert_eq!(
            styled(&template, "format('%<a>s', a: 1)\n"),
            [(
                9,
                "Prefer template tokens (like `%{foo}`) over annotated tokens (like `%<foo>s`)."
                    .to_owned()
            )]
        );
        // Not correctable to a template: another type than `s`.
        assert_eq!(styled(&template, "format('%<a>d', a: 1)\n"), []);
        assert_correction(
            &template,
            "format('%<a>-5s', a: 1)\n",
            "format('%-5{a}', a: 1)\n",
        );
        let unannotated = FormatStringToken {
            style: Style::Unannotated,
            ..FormatStringToken::default()
        };
        assert_eq!(
            styled(&unannotated, "format('%{a}', a: 1)\n"),
            [(
                9,
                "Prefer unannotated tokens (like `%s`) over template tokens (like `%{foo}`)."
                    .to_owned()
            )]
        );
        // RuboCop drops a template's `.` before its precision.
        assert_correction(
            &FormatStringToken::default(),
            "format('%.2{a}', a: 1)\n",
            "format('%<a>2s', a: 1)\n",
        );
    }

    #[test]
    fn placeholders_mode_and_allowed_methods() {
        let source = "format('%s %s', a, b)\n";
        assert_eq!(styled(&FormatStringToken::default(), source).len(), 2);
        let two = FormatStringToken {
            max_unannotated: 2,
            ..FormatStringToken::default()
        };
        assert_eq!(styled(&two, source), []);
        let conservative = FormatStringToken {
            conservative: true,
            ..FormatStringToken::default()
        };
        assert_eq!(styled(&conservative, "puts '%{a}'\n"), []);
        assert_eq!(
            styled(&FormatStringToken::default(), "puts '%{a}'\n").len(),
            1
        );
        let allowed = FormatStringToken {
            allowed_methods: vec!["redirect".into()],
            ..FormatStringToken::default()
        };
        assert_eq!(styled(&allowed, "redirect('%{a}')\n"), []);
        assert_eq!(styled(&allowed, "redirect(x) { '%{a}' }\n").len(), 1);
        let pattern = FormatStringToken {
            allowed_patterns: vec![Regex::new("^redir").unwrap()],
            ..FormatStringToken::default()
        };
        assert_eq!(styled(&pattern, "redirect('%{a}')\n"), []);
    }
}
