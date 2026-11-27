//! `Layout/SpaceInsideHashLiteralBraces` — the spacing inside the braces of
//! hash literals and patterns. `enforced_style` is RuboCop's `EnforcedStyle`:
//! `space` (the default), `no_space`, or `compact` (spaces, except between
//! the braces of nested hashes: `{ a: { b: 1 }}`).
//! `enforced_style_for_empty_braces` is `EnforcedStyleForEmptyBraces`:
//! `no_space` (the default, `{}`) or `space` (`{ }`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::{SourceFile, tokens::Token},
};
use ruby_prism::Node;

use super::brace_spacing::is_ruby_whitespace;

#[derive(Default)]
pub struct SpaceInsideHashLiteralBraces {
    style: Style,
    /// `enforced_style_for_empty_braces = "space"`.
    empty_space: bool,
}

/// `enforced_style`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Space,
    NoSpace,
    Compact,
}

impl Cop for SpaceInsideHashLiteralBraces {
    fn name(&self) -> &'static str {
        "Layout/SpaceInsideHashLiteralBraces"
    }
    fn settings(&self) -> &'static [Setting] {
        const SETTINGS: [Setting; 2] = [
            Setting {
                name: "enforced_style",
                kind: Kind::Choice(&["space", "no_space", "compact"]),
            },
            Setting {
                name: "enforced_style_for_empty_braces",
                kind: Kind::Choice(&["no_space", "space"]),
            },
        ];
        &SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SpaceInsideHashLiteralBraces {
            style: match values.choice("enforced_style") {
                Some("no_space") => Style::NoSpace,
                Some("compact") => Style::Compact,
                Some(_) => Style::Space,
                None => self.style,
            },
            empty_space: values
                .choice("enforced_style_for_empty_braces")
                .map_or(self.empty_space, |style| style == "space"),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let (left, right) = if let Some(hash) = node.as_hash_node() {
            (Some(hash.opening_loc()), Some(hash.closing_loc()))
        } else if let Some(pattern) = node.as_hash_pattern_node() {
            (pattern.opening_loc(), pattern.closing_loc())
        } else {
            return;
        };
        let (Some(left), Some(right)) = (left, right) else {
            return;
        };
        if left.as_slice() != b"{" || right.as_slice() != b"}" {
            return;
        }
        let (left, right) = (left.start_offset(), right.start_offset());
        if self.style != Style::Space || self.empty_space {
            self.check_styled(node, cx, file, left, right, out);
            return;
        }
        let inside = &file.bytes[left + 1..right];
        if inside.iter().copied().all(is_ruby_whitespace) {
            if !inside.is_empty() {
                super::brace_spacing::report(
                    self,
                    node,
                    cx,
                    file,
                    left + 1..right,
                    left + 1..right,
                    "",
                    "Space inside empty hash literal braces detected.",
                    out,
                );
            }
            return;
        }
        // A following comment or line break exempts the opening gap. AST
        // delimiters distinguish hashes/patterns from interpolation and blocks.
        if !is_ruby_whitespace(inside[0])
            && !inside.starts_with(b"\\\n")
            && !inside.starts_with(b"\\\r\n")
            && file
                .comments()
                .binary_search_by_key(&(left + 1), |r| r.start)
                .is_err()
        {
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                left..left + 1,
                left + 1..left + 1,
                " ",
                "Space inside { missing.",
                out,
            );
        }
        let root = cx.ancestors().next_back().unwrap_or(node);
        let protected = file.literal_token_ranges(root);
        let last = right - 1;
        let after = protected.partition_point(|r| r.start <= last);
        let literal_delimiter = after > 0 && protected[after - 1].contains(&last);
        if !is_ruby_whitespace(*inside.last().unwrap())
            || (literal_delimiter && !matches!(file.bytes[last], b'\n' | b'\r'))
        {
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                right..right + 1,
                right..right,
                " ",
                "Space inside } missing.",
                out,
            );
        }
    }
}

impl SpaceInsideHashLiteralBraces {
    /// RuboCop's token-based `on_hash`, for the styles other than the
    /// defaults: `check` of the first two and the last two tokens within the
    /// node, then `check_whitespace_only_hash` for `no_space` empty braces.
    fn check_styled(
        &self,
        node: &Node<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        left: usize,
        right: usize,
        out: &mut Vec<Offense>,
    ) {
        let location = node.location();
        let tokens = super::bracket_spacing::tokens_within(
            file,
            location.start_offset(),
            location.end_offset(),
        );
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
            return;
        };
        if first.kind != "tLBRACE" || last.kind != "tRCURLY" || tokens.len() < 2 {
            return;
        }
        // Upstream's `add_offense` keeps one offense per location.
        let mut reported: Vec<std::ops::Range<usize>> = Vec::new();
        self.check_pair(node, cx, file, tokens[0], tokens[1], &mut reported, out);
        if tokens.len() > 2 {
            let n = tokens.len();
            self.check_pair(
                node,
                cx,
                file,
                tokens[n - 2],
                tokens[n - 1],
                &mut reported,
                out,
            );
        }
        // `check_whitespace_only_hash`.
        if !self.empty_space {
            let range = left + 1..right;
            let inside = &file.bytes[range.clone()];
            if !inside.is_empty()
                && inside.iter().copied().all(is_ruby_whitespace)
                && !reported.contains(&range)
            {
                super::brace_spacing::report(
                    self,
                    node,
                    cx,
                    file,
                    range.clone(),
                    range,
                    "",
                    "Space inside empty hash literal braces detected.",
                    out,
                );
            }
        }
    }

    /// Upstream `check(token1, token2)`.
    #[allow(clippy::too_many_arguments)]
    fn check_pair(
        &self,
        node: &Node<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        token1: &Token,
        token2: &Token,
        reported: &mut Vec<std::ops::Range<usize>>,
        out: &mut Vec<Offense>,
    ) {
        if token1.line < token2.line || token2.is_comment() {
            return;
        }
        let empty = token1.kind == "tLBRACE" && token2.kind == "tRCURLY";
        // `expect_space?`.
        let expect_space = if token1.kind == token2.kind && self.style == Style::Compact {
            false
        } else if empty {
            self.empty_space
        } else {
            self.style != Style::NoSpace
        };
        // `token1.space_after?`: Ruby's `\s` right after it.
        let has_space = file
            .bytes
            .get(token1.end)
            .is_some_and(|&b| is_ruby_whitespace(b));
        if expect_space != !has_space {
            return;
        }
        let brace = if token1.kind == "tLBRACE" {
            token1
        } else {
            token2
        };
        let opening = file.bytes[brace.start] == b'{';
        let blank = |b: u8| matches!(b, b' ' | b'\t');
        // The brace, or `space_range`: the blanks after `{` or before `}`.
        let range = if expect_space {
            brace.start..brace.end
        } else if opening {
            let end = brace.end
                + file.bytes[brace.end..]
                    .iter()
                    .take_while(|&&b| blank(b))
                    .count();
            brace.start + 1..end
        } else {
            let start = brace.start
                - file.bytes[..brace.start]
                    .iter()
                    .rev()
                    .take_while(|&&b| blank(b))
                    .count();
            start..brace.end - 1
        };
        if reported.contains(&range) {
            return;
        }
        reported.push(range.clone());
        // `autocorrect`: remove blanks, or insert a space after `{` or
        // before anything else.
        let text = &file.bytes[range.clone()];
        let (edit, replacement) = if text.iter().copied().any(is_ruby_whitespace) {
            (range.clone(), "")
        } else if text == b"{" {
            (range.end..range.end, " ")
        } else {
            (range.start..range.start, " ")
        };
        let inside = if empty {
            "empty hash literal braces"
        } else if opening {
            "{"
        } else {
            "}"
        };
        let problem = if expect_space { "missing" } else { "detected" };
        super::brace_spacing::report(
            self,
            node,
            cx,
            file,
            range,
            edit,
            replacement,
            &format!("Space inside {inside} {problem}."),
            out,
        );
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's `spec/rubocop/cop/layout/space_inside_hash_literal_braces_spec.rb`
    //! at 97f30c4 (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source:?}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == SpaceInsideHashLiteralBraces::default().name())
            .collect()
    }
    #[test]
    fn pinned_nonempty_hashes_and_patterns() {
        for (before, after, positions) in [
            (
                "h = {a: 1, b: 2}",
                "h = { a: 1, b: 2 }",
                vec![(1, 5), (1, 16)],
            ),
            ("h = {a => 1}", "h = { a => 1 }", vec![(1, 5), (1, 12)]),
            ("h = { a: 1}", "h = { a: 1 }", vec![(1, 11)]),
            ("h = {a: '{'}", "h = { a: '{' }", vec![(1, 5), (1, 12)]),
            (
                "case foo\nin {k1: 0, k2: 1}\nend",
                "case foo\nin { k1: 0, k2: 1 }\nend",
                vec![(2, 4), (2, 17)],
            ),
            (
                "foo in {k1: 0, k2: 1}",
                "foo in { k1: 0, k2: 1 }",
                vec![(1, 8), (1, 21)],
            ),
            (
                "foo => {k1: 0, k2: 1}",
                "foo => { k1: 0, k2: 1 }",
                vec![(1, 8), (1, 21)],
            ),
        ] {
            let found = offenses(before);
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{before}"
            );
            for o in &found {
                let brace = if before.lines().nth(o.line as usize - 1).unwrap().as_bytes()
                    [o.col as usize - 1]
                    == b'{'
                {
                    "{"
                } else {
                    "}"
                };
                assert_eq!(o.message, format!("Space inside {brace} missing."));
                assert_eq!(o.severity, crate::offense::Severity::Convention);
            }
            assert_correction(&SpaceInsideHashLiteralBraces::default(), before, after);
            assert!(offenses(after).is_empty());
        }
    }
    #[test]
    fn pinned_empty_braces_and_nested_corrections() {
        for (before, after) in [
            ("h = { }", "h = {}"),
            ("h = {    }", "h = {}"),
            ("h = {\n}", "h = {}"),
            ("h = {\r\n \t}\r\n", "h = {}\r\n"),
            ("{}\n{key: 1}", "{}\n{ key: 1 }"),
            (
                "foo({key: value} => {key: value})",
                "foo({ key: value } => { key: value })",
            ),
            (
                "{{ a: 1 } => { b: { c: 2 }}}",
                "{ { a: 1 } => { b: { c: 2 } } }",
            ),
        ] {
            assert_correction(&SpaceInsideHashLiteralBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
        let found = offenses("h = {\n}");
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 6, 2));
        assert_eq!(
            found[0].message,
            "Space inside empty hash literal braces detected."
        );
    }
    #[test]
    fn multiline_token_exceptions_and_literal_delimiters() {
        for source in [
            "{\\\n a: 1 }",
            "{\\\r\n a: 1 }",
            "{\\\n}",
            "{ a: %q\nx\n}",
            "{ a: 1\\\n}",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
        }
        for (before, after) in [
            ("{ a: %q x }", "{ a: %q x  }"),
            ("{a: 1,\n b: 2}", "{ a: 1,\n b: 2 }"),
        ] {
            assert_correction(&SpaceInsideHashLiteralBraces::default(), before, after);
        }
    }

    #[test]
    fn empty_hash_newline_corrections_are_withheld_for_line_values() {
        for source in [
            "x = {\n}\np __LINE__\n",
            "x = {\n}\ndef f; __LINE__; end\n",
            "x = <<~H\n  #{{\n}}\nH\n",
            "%W[#{{\n}}]",
        ] {
            let found = crate::cops::testing::correction_offenses(
                &SpaceInsideHashLiteralBraces::default(),
                source,
            );
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none(), "{source}");
            assert_correction(&SpaceInsideHashLiteralBraces::default(), source, source);
        }
        for source in [
            "x = {\n} # rubocop:disable Style\n",
            "x = {\n} # rustocop:disable-next Style\n1\n",
        ] {
            assert_correction(
                &SpaceInsideHashLiteralBraces::default(),
                source,
                &source.replacen("{\n}", "{}", 1),
            );
        }
        // The highlight ends after the newline, so a directive on the next
        // line disables it, as Parser's `last_line` does.
        for prefix in ["rubocop", "rustocop"] {
            let source =
                format!("x = {{\n}} # {prefix}:disable Layout/SpaceInsideHashLiteralBraces\n");
            assert!(
                crate::pipeline::lint_str(&source)
                    .iter()
                    .all(|o| o.cop != SpaceInsideHashLiteralBraces::default().name()),
                "{source}"
            );
        }
    }

    #[test]
    fn literal_text_is_preserved_while_interpolation_is_code() {
        for (before, after) in [
            ("\"{a: 1} #{{a: 1}}\"", "\"{a: 1} #{{ a: 1 }}\""),
            ("%W[{a: 1}#{{a: 1}}]", "%W[{a: 1}#{{ a: 1 }}]"),
            ("%I[{a: 1}#{{a: 1}}]", "%I[{a: 1}#{{ a: 1 }}]"),
            ("%r[{a: 1}#{{a: 1}}]", "%r[{a: 1}#{{ a: 1 }}]"),
            ("%x[{a: 1}#{{a: 1}}]", "%x[{a: 1}#{{ a: 1 }}]"),
            (
                "x = <<~H\n  {a: 1} #{{a: 1}}\nH\n",
                "x = <<~H\n  {a: 1} #{{ a: 1 }}\nH\n",
            ),
            ("{a: <<~H}\n  {a: 1}\nH\n", "{ a: <<~H }\n  {a: 1}\nH\n"),
            ("{a: 1}\n__END__\n{a: 1}\n", "{ a: 1 }\n__END__\n{a: 1}\n"),
            ("\u{feff}{é: 1}\r\n", "\u{feff}{ é: 1 }\r\n"),
        ] {
            assert_eq!(offenses(before).len(), 2, "{before}");
            assert_correction(&SpaceInsideHashLiteralBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
        let found = offenses("\u{feff}{é: 1}\r\n");
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(1, 1), (1, 6)]
        );
    }

    #[test]
    fn vertical_tabs_are_whitespace_not_hash_contents() {
        let source = "h = {\u{000b}}";
        let found = offenses(source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 6));
        assert_eq!(
            found[0].message,
            "Space inside empty hash literal braces detected."
        );
        assert_correction(&SpaceInsideHashLiteralBraces::default(), source, "h = {}");
        for (before, after) in [
            ("h = {\u{000b}a: 1}", "h = {\u{000b}a: 1 }"),
            ("h = {a: 1\u{000b}}", "h = { a: 1\u{000b}}"),
        ] {
            assert_correction(&SpaceInsideHashLiteralBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after:?}");
        }
        for source in ["h = {\u{000b}a: 1\u{000b}}", "x in {\u{000b}a: 1\u{000b}}"] {
            assert!(offenses(source).is_empty(), "{source:?}");
            assert!(
                crate::cops::testing::correction_offenses(
                    &SpaceInsideHashLiteralBraces::default(),
                    source
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn pinned_and_synthetic_no_offense_lookalikes() {
        for source in [
            "",
            "{}",
            "{ a: 1, b: 2 }",
            "{ a => 1 }",
            "x(a: b.c)",
            "f(get: \"#{x}\")",
            "Hash[{ x: 1 } => [1]]",
            "{ key: \"{\" }",
            "{\n a: 1,\n b: 2,\n}",
            "{# Comment\n a: 1\n}",
            "{ \n# Comment\n}",
            "each {puts}",
            "-> {x}",
            "\"#{x}\"",
            "foo in k1: 0, k2: 1",
            "x in A[a: 1]",
            "# {a: 1}\n",
            "'{a: 1}'",
            "/{a: 1}/",
            "%q{a: 1}",
            "%w[{a: 1}]",
            "x = <<~H\n{a: 1}\nH\n",
            "__END__\n{a: 1}\n",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
        }
    }

    #[test]
    fn styles_other_than_the_defaults() {
        let found = |cop: &SpaceInsideHashLiteralBraces, source: &str| -> Vec<(u32, u32, String)> {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        let no_space = SpaceInsideHashLiteralBraces {
            style: Style::NoSpace,
            empty_space: false,
        };
        assert_eq!(found(&no_space, "h = {a: 1}\n"), []);
        assert_eq!(
            found(&no_space, "h = { a: 1 }\n"),
            [
                (1, 6, "Space inside { detected.".into()),
                (1, 11, "Space inside } detected.".into())
            ]
        );
        assert_correction(&no_space, "h = { a: 1 }\n", "h = {a: 1}\n");
        let compact = SpaceInsideHashLiteralBraces {
            style: Style::Compact,
            empty_space: false,
        };
        assert_eq!(found(&compact, "h = { a: { b: 1 }}\n"), []);
        assert_eq!(
            found(&compact, "h = { a: { b: 1 } }\n"),
            [(1, 18, "Space inside } detected.".into())]
        );
        assert_correction(&compact, "h = { a: { b: 1 } }\n", "h = { a: { b: 1 }}\n");
        let empty_space = SpaceInsideHashLiteralBraces {
            style: Style::Space,
            empty_space: true,
        };
        assert_eq!(found(&empty_space, "h = { }\n"), []);
        assert_eq!(
            found(&empty_space, "h = {}\n"),
            [(
                1,
                5,
                "Space inside empty hash literal braces missing.".into()
            )]
        );
        assert_correction(&empty_space, "h = {}\n", "h = { }\n");
        assert_eq!(
            found(&no_space, "h = {  }\n"),
            [(
                1,
                6,
                "Space inside empty hash literal braces detected.".into()
            )]
        );
    }
}
