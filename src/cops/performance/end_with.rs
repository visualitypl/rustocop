//! `Performance/EndWith`: a regexp match anchored to the end of the string
//! (`str.match?(/bc\z/)`, `/bc\z/ =~ str`), which `str.end_with?('bc')` does
//! faster. Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::{self as metacharacter, SAFE_MULTILINE};
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct EndWith {
    /// `SafeMultiline`: `bc$` matches before any line break, so only `bc\z`
    /// counts.
    safe_multiline: bool,
}

impl Default for EndWith {
    fn default() -> Self {
        EndWith {
            safe_multiline: true,
        }
    }
}

impl Cop for EndWith {
    fn name(&self) -> &'static str {
        "Performance/EndWith"
    }

    fn settings(&self) -> &'static [Setting] {
        &[SAFE_MULTILINE]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(EndWith {
            safe_multiline: values.flag("safe_multiline").unwrap_or(self.safe_multiline),
        }))
    }

    // `SafeAutoCorrect: false`: the receiver may have no `end_with?`.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        let method = call.name().as_slice();
        if !matches!(method, b"match" | b"=~" | b"match?") {
            return;
        }
        let literal = |node: &Node<'_>| {
            metacharacter::literal_text(node)
                .filter(|text| metacharacter::literal_at_end(text, self.safe_multiline))
        };
        let args = ast::call_arguments(&call);
        // `(call $!nil? {:match :=~ :match?} (regexp …))`; else `(send
        // (regexp …) {:match :match?} $_)` or `(send (regexp …) :=~ $_)`;
        // else `(send (regexp …) $_)`, which captures the method name, whose
        // `source` RuboCop's correction then raises on.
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
        let (receiver, text) = if !match_op
            && let (Some(receiver), [arg]) = (&regexp_receiver, &args[..])
            && let Some(text) = literal(arg)
        {
            (Some(span(receiver)), text)
        } else if !call.is_safe_navigation()
            && let Some(regexp) = &regexp_receiver
            && let Some(text) = literal(regexp)
        {
            match &args[..] {
                [arg] => (Some(span(arg)), text),
                [] => (None, text),
                _ => return,
            }
        } else {
            return;
        };
        let value = metacharacter::interpreted(metacharacter::drop_end_metacharacter(&text), file);
        // Where RuboCop's correction raises, the offense is lost, on a line
        // where the cop is enabled.
        let location = node.location();
        let (line, col) = file.line_col(location.start_offset());
        if (receiver.is_none() || value.is_none())
            // `enabled_lines?`: every line of the offense.
            && file.cop_enabled_for_lines(self.name(), line, file.line_of(ast::source_end(node) - 1))
        {
            return;
        }
        let range = location.start_offset()..ast::source_end(node);
        let correction = value
            .zip(receiver)
            .filter(|_| cx.corrections_requested())
            .and_then(|(value, receiver)| {
                let literal = metacharacter::string_literal(&value, file)?;
                let dot = call
                    .call_operator_loc()
                    .map_or(".".into(), |dot| String::from_utf8_lossy(dot.as_slice()));
                // A receiver that is not UTF-8 is not rewritten, rather than
                // written with replacement characters.
                let receiver = std::str::from_utf8(&file.bytes[receiver]).ok()?;
                Some(Correction {
                    range: range.clone(),
                    replacement: format!("{receiver}{dot}end_with?({literal})"),
                })
            });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message:
                "Use `String#end_with?` instead of a regex match anchored to the end of the string."
                    .to_owned(),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    const MESSAGE: &str =
        "Use `String#end_with?` instead of a regex match anchored to the end of the string.";

    fn found(cop: &EndWith, source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_end_with_instead_of_an_anchored_match() {
        // Ported from rubocop-performance's end_with_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        let cop = EndWith::default();
        for (before, after) in [
            ("str.match?(/abc\\z/)", "str.end_with?('abc')"),
            ("/abc\\z/.match?(str)", "str.end_with?('abc')"),
            ("str =~ /abc\\z/", "str.end_with?('abc')"),
            ("/abc\\z/ =~ str", "str.end_with?('abc')"),
            ("str.match(/abc\\z/)", "str.end_with?('abc')"),
            ("/abc\\z/.match(str)", "str.end_with?('abc')"),
            ("/abc\\z/ =~ /def\\z/", "/def\\z/.end_with?('abc')"),
            ("/abc\\z/.=~(/def\\z/)", "/abc\\z/.end_with?('def')"),
            ("str&.match?(/abc\\z/)", "str&.end_with?('abc')"),
            ("str.match?(/\\n\\z/)", "str.end_with?(\"\\n\")"),
            ("str.match?(/\\.\\z/)", "str.end_with?('.')"),
            (
                "str.match?(/\\xEF\\xBB\\xBF\\z/)",
                "str.end_with?(\"\\xEF\\xBB\\xBF\")",
            ),
        ] {
            let source = format!("{before}\n");
            assert_eq!(
                found(&cop, &source),
                [(1, 1, MESSAGE.to_owned())],
                "{before}"
            );
            assert_correction(&cop, &source, &format!("{after}\n"));
        }
        let unsafe_multiline = EndWith {
            safe_multiline: false,
        };
        assert_correction(
            &unsafe_multiline,
            "str.match?(/abc$/)\n",
            "str.end_with?('abc')\n",
        );
    }

    #[test]
    fn leaves_other_matches_alone() {
        let cop = EndWith::default();
        for source in [
            "str.match?(/abc$/)",
            "str.match?(/abc/)",
            "str.match?(/ab.\\z/)",
            "str.match?(/abc\\z/i)",
            "str.match?(/a#{b}\\z/)",
            "str.match?(/\\Aabc/)",
            "match?(/abc\\z/)",
            "str.match?(/abc\\z/, 1)",
            "/abc\\z/&.match?(str)",
            "str.end_with?(/abc\\z/)",
            "str.match?(\"abc\")",
            // RuboCop's correction raises on `source` of the method name.
            "/abc\\z/.match",
            "/(?<x>y)/ =~ /abc\\z/",
            "/abc/i =~ /def\\z/",
            "/abc/ =~ /def\\z/ ? 1 : 2",
        ] {
            assert!(found(&cop, &format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
