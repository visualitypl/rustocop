//! `Layout/SpaceInsideBlockBraces` — spaces in brace blocks and lambdas.
//! `enforced_style` is `space` (the default) or `no_space`;
//! `enforced_style_for_empty_braces` is RuboCop's
//! `EnforcedStyleForEmptyBraces`: `no_space` (the default) reports any
//! whitespace between empty braces, `space` reports `{}`; and
//! `space_before_block_parameters` (true by default) wants `{ |x|`, false
//! wants `{|x|`. The defaults take a short path; any other setting runs the
//! port of RuboCop's `braces_with_contents_inside`.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
use std::ops::Range;

use super::brace_spacing::is_ruby_whitespace;

#[derive(Default)]
pub struct SpaceInsideBlockBraces {
    /// `enforced_style_for_empty_braces = "space"`.
    empty_space: bool,
    /// `enforced_style = "no_space"`.
    no_space: bool,
    /// `space_before_block_parameters = false`.
    no_space_before_parameters: bool,
}
impl Cop for SpaceInsideBlockBraces {
    fn name(&self) -> &'static str {
        "Layout/SpaceInsideBlockBraces"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["space", "no_space"]),
        };
        const ENFORCED_STYLE_FOR_EMPTY_BRACES: Setting = Setting {
            name: "enforced_style_for_empty_braces",
            kind: Kind::Choice(&["no_space", "space"]),
        };
        const SPACE_BEFORE_BLOCK_PARAMETERS: Setting = Setting {
            name: "space_before_block_parameters",
            kind: Kind::Flag,
        };
        &[
            ENFORCED_STYLE,
            ENFORCED_STYLE_FOR_EMPTY_BRACES,
            SPACE_BEFORE_BLOCK_PARAMETERS,
        ]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SpaceInsideBlockBraces {
            empty_space: values
                .choice("enforced_style_for_empty_braces")
                .map_or(self.empty_space, |style| style == "space"),
            no_space: values
                .choice("enforced_style")
                .map_or(self.no_space, |style| style == "no_space"),
            no_space_before_parameters: values
                .flag("space_before_block_parameters")
                .map_or(self.no_space_before_parameters, |space| !space),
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
        let (left, right, body) = if let Some(block) = node.as_block_node() {
            (block.opening_loc(), block.closing_loc(), block.body())
        } else if let Some(lambda) = node.as_lambda_node() {
            (lambda.opening_loc(), lambda.closing_loc(), lambda.body())
        } else {
            return;
        };
        if left.as_slice() != b"{" || right.as_slice() != b"}" {
            return;
        }
        let (left, right) = (left.start_offset(), right.start_offset());
        let single_line = file.line_of(left) == file.line_of(right);
        // The pinned cop leaves multiline blocks with no body alone, even
        // if they contain parameters or comments. Empty hashes differ.
        if body.is_none() && !single_line {
            return;
        }
        let inside = &file.bytes[left + 1..right];
        if inside.is_empty() {
            if self.empty_space {
                super::brace_spacing::report(
                    self,
                    node,
                    cx,
                    file,
                    left..right + 1,
                    left..right + 1,
                    "{ }",
                    "Space missing inside empty braces.",
                    out,
                );
            }
            return;
        }
        if inside.iter().copied().all(is_ruby_whitespace) {
            if self.empty_space {
                return;
            }
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                left + 1..right,
                left + 1..right,
                "",
                "Space inside empty braces detected.",
                out,
            );
            return;
        }
        if self.no_space || self.no_space_before_parameters {
            self.contents_inside(node, cx, file, left, right, single_line, out);
            return;
        }
        if !is_ruby_whitespace(inside[0]) {
            let pipe = inside[0] == b'|';
            let highlight = if pipe {
                left..left + 2
            } else {
                left + 1..left + 2
            };
            let message = if pipe {
                "Space between { and | missing."
            } else {
                "Space missing inside {."
            };
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                highlight,
                left + 1..left + 1,
                " ",
                message,
                out,
            );
        }
        // With the fixed `space` style, a multiline closing brace is exempt,
        // even when it immediately follows the body on that line.
        if single_line && !is_ruby_whitespace(*inside.last().unwrap()) {
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                right..right + 1,
                right..right,
                " ",
                "Space missing inside }.",
                out,
            );
        }
    }
}

impl SpaceInsideBlockBraces {
    /// `braces_with_contents_inside`, with `check_left_brace` and
    /// `check_right_brace`: RuboCop's offense ranges, and its correction of
    /// each (remove a blank range, `{}` and `{|` get a space, else insert
    /// one before the range).
    #[allow(clippy::too_many_arguments)]
    fn contents_inside<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        left: usize,
        right: usize,
        single_line: bool,
        out: &mut Vec<Offense>,
    ) {
        let bytes = &file.bytes;
        let inner = &bytes[left + 1..right];
        let mut offense = |range: Range<usize>, message: &str| {
            if range.start >= range.end {
                return;
            }
            let source = &bytes[range.clone()];
            let (fix, replacement) = if source.iter().any(|b| is_ruby_whitespace(*b)) {
                (range.clone(), "")
            } else if source == b"{}" {
                (range.clone(), "{ }")
            } else if source == b"{|" {
                (range.clone(), "{ |")
            } else {
                (range.start..range.start, " ")
            };
            super::brace_spacing::report(
                self,
                node,
                cx,
                file,
                range,
                fix,
                replacement,
                message,
                out,
            );
        };
        // A block's parameters open with `|` (a lambda's with `(`).
        let pipe = node
            .as_block_node()
            .and_then(|b| b.parameters())
            .and_then(|p| p.as_block_parameters_node())
            .and_then(|p| p.opening_loc())
            .filter(|l| l.as_slice() == b"|")
            .map(|l| l.start_offset());
        let space_before_parameters = !self.no_space_before_parameters;
        if !is_ruby_whitespace(inner[0]) {
            match pipe {
                Some(pipe) if pipe == left + 1 && space_before_parameters => {
                    offense(left..pipe + 1, "Space between { and | missing.");
                }
                Some(_) => {}
                None if !self.no_space => offense(left + 1..left + 2, "Space missing inside {."),
                None => {}
            }
        } else if let Some(pipe) = pipe {
            if !space_before_parameters {
                offense(left + 1..pipe, "Space between { and | detected.");
            }
        } else if self.no_space {
            // `range_with_surrounding_space(side: :right)`: blanks, then
            // line breaks.
            let mut end = left + 1;
            while end < right && matches!(bytes[end], b' ' | b'\t') {
                end += 1;
            }
            let blanks_end = end;
            while end < bytes.len() && bytes[end] == b'\n' {
                end += 1;
            }
            let comment = file.comments().iter().any(|c| c.start == end);
            if end == blanks_end && !comment {
                offense(left + 1..end, "Space inside { detected.");
            }
        }
        // `check_right_brace`.
        let last_line = inner.rsplit(|b| *b == b'\n').next().unwrap_or(inner);
        let ends_in_code = inner
            .split(|b| *b == b'\n')
            .any(|line| line.last().is_some_and(|b| !is_ruby_whitespace(*b)));
        if single_line && ends_in_code {
            if !self.no_space {
                offense(right..right + 1, "Space missing inside }.");
            }
            return;
        }
        if !self.no_space {
            return;
        }
        let col = |offset: usize| super::alignment::effective_column(file, offset) as i64;
        // The parser's block starts at its call.
        let start = match (node, cx.parent()) {
            (Node::BlockNode { .. }, Some(call)) => call.location().start_offset(),
            _ => node.location().start_offset(),
        };
        let column = col(start);
        // `inner.split("\n").last.count(' ')`: Ruby's split drops trailing
        // empty fields.
        let last_space_count = inner
            .split(|b| *b == b'\n')
            .rev()
            .find(|line| !line.is_empty())
            .map_or(0, |line| line.iter().filter(|b| **b == b' ').count())
            as i64;
        let multiline = file.line_of(left) != file.line_of(right);
        let line_indent = {
            let line_start = file.line_start(file.line_of(left));
            bytes[line_start..]
                .iter()
                .take_while(|b| is_ruby_whitespace(**b) && **b != b'\n')
                .count() as i64
        };
        let aligned = column == col(right)
            || column == last_space_count
            || (super::alignment::starts_line(file, right) && col(right) == line_indent);
        if multiline && aligned {
            return;
        }
        // `space_inside_right_brace`: blanks, then line breaks, to the left.
        let mut begin = right;
        while begin > left + 1 && matches!(bytes[begin - 1], b' ' | b'\t') {
            begin -= 1;
        }
        while begin > left + 1 && bytes[begin - 1] == b'\n' {
            begin -= 1;
        }
        let mut begin = begin as i64;
        let mut end = right as i64;
        if bytes[begin as usize..right].contains(&b'\n') {
            begin = end - (col(right) - column);
        }
        // `closing_bracket_on_own_line?`: the last line is blanks and `]`.
        let own_line_bracket = last_line
            .iter()
            .skip_while(|b| is_ruby_whitespace(**b))
            .eq(b"]".iter());
        if own_line_bracket {
            end -= 1;
            begin = end - (last_space_count - column);
        }
        if begin >= 0 && begin < end {
            offense(begin as usize..end as usize, "Space inside } detected.");
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's `spec/rubocop/cop/layout/space_inside_block_braces_spec.rb`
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
            .filter(|o| o.cop == SpaceInsideBlockBraces::default().name())
            .collect()
    }
    #[test]
    fn empty_braces_take_a_space_in_the_space_style() {
        let cop = SpaceInsideBlockBraces {
            empty_space: true,
            ..SpaceInsideBlockBraces::default()
        };
        let found = |source: &str| {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| (o.col, o.message))
                .collect::<Vec<_>>()
        };
        for source in [
            "each { }\n",
            "each {   }\n",
            "-> { }\n",
            "[ 1, 2 ].each { }\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
        assert_eq!(
            found("each {}\n"),
            [(6, "Space missing inside empty braces.".to_owned())]
        );
        assert_correction(&cop, "each {}\n", "each { }\n");
        assert_correction(&cop, "->{}\n", "->{ }\n");
        // Non-empty braces keep the default `space` style.
        assert_correction(&cop, "each {puts}\n", "each { puts }\n");
    }

    #[test]
    fn pinned_exact_offenses_and_corrections() {
        for (before, after, columns, messages) in [
            (
                "each {puts }",
                "each { puts }",
                vec![7],
                vec!["Space missing inside {."],
            ),
            (
                "each { puts}",
                "each { puts }",
                vec![12],
                vec!["Space missing inside }."],
            ),
            (
                "each {puts}",
                "each { puts }",
                vec![7, 11],
                vec!["Space missing inside {.", "Space missing inside }."],
            ),
            (
                "each { }",
                "each {}",
                vec![7],
                vec!["Space inside empty braces detected."],
            ),
            (
                "each {|x| puts }",
                "each { |x| puts }",
                vec![6],
                vec!["Space between { and | missing."],
            ),
            (
                "[1, 2, 3].each {_1 * 2}",
                "[1, 2, 3].each { _1 * 2 }",
                vec![17, 23],
                vec!["Space missing inside {.", "Space missing inside }."],
            ),
            (
                "[1, 2, 3].each {it * 2}",
                "[1, 2, 3].each { it * 2 }",
                vec![17, 23],
                vec!["Space missing inside {.", "Space missing inside }."],
            ),
        ] {
            let found = offenses(before);
            assert_eq!(
                found.iter().map(|o| o.col).collect::<Vec<_>>(),
                columns,
                "{before}"
            );
            for (o, message) in found.iter().zip(messages) {
                assert_eq!((o.line, o.end_line), (1, 1));
                assert_eq!(o.message, message);
                assert_eq!(o.severity, crate::offense::Severity::Convention);
            }
            assert_correction(&SpaceInsideBlockBraces::default(), before, after);
            assert!(offenses(after).is_empty());
        }
    }
    #[test]
    fn pinned_multiline_parameters_lambdas_and_nested_blocks() {
        for (before, after) in [
            ("each {|x|\n  puts\n}", "each { |x|\n  puts\n}"),
            ("each {|x| puts}", "each { |x| puts }"),
            ("->(x) {x}", "->(x) { x }"),
            ("-> { }", "-> {}"),
            ("foo {bar {baz}}", "foo { bar { baz } }"),
            ("each {;}", "each { ; }"),
            ("each {||}", "each { || }"),
            ("each {|;x|x}", "each { |;x|x }"),
            ("each {puts\n}", "each { puts\n}"),
            ("each {# Comment\n  puts\n}", "each { # Comment\n  puts\n}"),
            ("each { \t }\r\n", "each {}\r\n"),
        ] {
            assert_correction(&SpaceInsideBlockBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
        let found = offenses("each {|x|\n  puts\n}");
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 6, 1));
    }
    #[test]
    fn literal_text_interpolation_and_multiline_calls() {
        for (before, after) in [
            (
                "\"each {x} #{[1].map {it}}\"",
                "\"each {x} #{[1].map { it }}\"",
            ),
            ("%W[each{x}#{[1].map {_1}}]", "%W[each{x}#{[1].map { _1 }}]"),
            ("%I[each{x}#{[1].map {_1}}]", "%I[each{x}#{[1].map { _1 }}]"),
            ("%r[each{x}#{[1].map {_1}}]", "%r[each{x}#{[1].map { _1 }}]"),
            ("%x[each{x}#{[1].map {_1}}]", "%x[each{x}#{[1].map { _1 }}]"),
            (
                "x = <<~H\n  each{x} #{[1].map {_1}}\nH\n",
                "x = <<~H\n  each{x} #{[1].map { _1 }}\nH\n",
            ),
            (
                "f {puts <<~H}\n  each{x}\nH\n",
                "f { puts <<~H }\n  each{x}\nH\n",
            ),
            (
                "each {x}\n__END__\neach {x}\n",
                "each { x }\n__END__\neach {x}\n",
            ),
            ("\u{feff}f {é}\r\n", "\u{feff}f { é }\r\n"),
            ("foo(\n 1) {x}", "foo(\n 1) { x }"),
            ("->(x =\n 1) {x}", "->(x =\n 1) { x }"),
            ("f {\\\n x\n}", "f { \\\n x\n}"),
        ] {
            assert_correction(&SpaceInsideBlockBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
        let found = offenses("\u{feff}f {é}\r\n");
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(1, 4), (1, 5)]
        );
        // Spacing after the closing parameter pipe belongs to a different cop.
        assert!(offenses("f { |x|x }").is_empty());
    }

    #[test]
    fn single_line_braces_after_multiline_calls_and_lambda_parameters() {
        for (before, after, positions, messages) in [
            (
                "f(\n 1) {x}",
                "f(\n 1) { x }",
                vec![(2, 6), (2, 7)],
                vec!["Space missing inside {.", "Space missing inside }."],
            ),
            (
                "f(\n 1) { }",
                "f(\n 1) {}",
                vec![(2, 6)],
                vec!["Space inside empty braces detected."],
            ),
            (
                "->(x =\n 1) { }",
                "->(x =\n 1) {}",
                vec![(2, 6)],
                vec!["Space inside empty braces detected."],
            ),
        ] {
            let found = offenses(before);
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{before:?}"
            );
            assert_eq!(
                found.iter().map(|o| o.message.as_str()).collect::<Vec<_>>(),
                messages
            );
            assert_correction(&SpaceInsideBlockBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after:?}");
        }
    }

    #[test]
    fn vertical_tabs_are_whitespace_not_block_contents() {
        let source = "f {\u{000b}}";
        let found = offenses(source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 4));
        assert_eq!(found[0].message, "Space inside empty braces detected.");
        assert_correction(&SpaceInsideBlockBraces::default(), source, "f {}");
        for (before, after) in [
            ("f {\u{000b}x}", "f {\u{000b}x }"),
            ("f {x\u{000b}}", "f { x\u{000b}}"),
        ] {
            assert_correction(&SpaceInsideBlockBraces::default(), before, after);
            assert!(offenses(after).is_empty(), "{after:?}");
        }
        for source in [
            "f {\u{000b}x\u{000b}}",
            "f {\u{000b}|x| x\u{000b}}",
            "f {\n\u{000b}}",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
            assert!(
                crate::cops::testing::correction_offenses(
                    &SpaceInsideBlockBraces::default(),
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
            "each {}",
            "each { puts }",
            "each{ puts }",
            "each { |x| puts }",
            "->(x) { x }",
            "each { \"f\" }",
            "each { %(\n) }",
            "each { # Comment\n}",
            "  each {\n  }",
            "each {\n  puts\n}",
            "each { |x|\n  puts\n}",
            "each {|x|\n}",
            "-> {\n}",
            "each { |x|\n x}",
            "each {\n x}",
            "each do\n puts\nend",
            "-> do\n puts\nend",
            "{key: 1}",
            "\"#{x}\"",
            "f(get: \"#{x}\")",
            "'each {x}'",
            "%q{each {x}}",
            "/each {x}/",
            "# each {x}\n",
            "x = <<~H\neach {x}\nH\n",
            "__END__\neach {x}\n",
            "BEGIN {x}",
            "END {x}",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
        }
    }

    #[test]
    fn no_space_style_and_block_parameter_spacing() {
        let found = |cop: &SpaceInsideBlockBraces, source: &str| -> Vec<(u32, u32, String)> {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        let no_space = SpaceInsideBlockBraces {
            no_space: true,
            ..SpaceInsideBlockBraces::default()
        };
        assert_eq!(found(&no_space, "a.each {x}\n"), []);
        assert_eq!(
            found(&no_space, "a.each { x }\n"),
            [
                (1, 9, "Space inside { detected.".to_owned()),
                (1, 11, "Space inside } detected.".to_owned())
            ]
        );
        assert_correction(&no_space, "a.each { x }\n", "a.each {x}\n");
        // Parameters still take a space before them.
        assert_eq!(
            found(&no_space, "a.each {|x| x}\n"),
            [(1, 8, "Space between { and | missing.".to_owned())]
        );
        let tight = SpaceInsideBlockBraces {
            no_space_before_parameters: true,
            ..SpaceInsideBlockBraces::default()
        };
        assert_eq!(found(&tight, "a.each {|x| x }\n"), []);
        assert_eq!(
            found(&tight, "a.each { |x| x }\n"),
            [(1, 9, "Space between { and | detected.".to_owned())]
        );
        assert_correction(&tight, "a.each { |x| x }\n", "a.each {|x| x }\n");
    }
}
