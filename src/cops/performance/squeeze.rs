//! `Performance/Squeeze`: `str.gsub(/a+/, 'a')`, which `str.squeeze('a')`
//! does faster; and `gsub!`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::{interpreted, literal_call, literal_text, repeated_literal};
use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::str_literal_value},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Squeeze;

impl Cop for Squeeze {
    fn name(&self) -> &'static str {
        "Performance/Squeeze"
    }

    fn safe_fixes(&self) -> bool {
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
        // `(call $!nil? ${:gsub :gsub!} (regexp (str $#repeating_literal?)
        // (regopt)) (str $_))`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        let (bad, good) = match call.name().as_slice() {
            b"gsub" => ("gsub", "squeeze"),
            b"gsub!" => ("gsub!", "squeeze!"),
            _ => return,
        };
        let (Some(receiver), Some(selector)) = (call.receiver(), call.message_loc()) else {
            return;
        };
        let [regexp, replacement] = &ast::call_arguments(&call)[..] else {
            return;
        };
        let Some(text) = literal_text(regexp) else {
            return;
        };
        let Some((repeated, repeated_binary)) =
            repeated_literal(&text).and_then(|literal| interpreted(literal, file))
        else {
            return;
        };
        let Some(value) = str_literal_value(replacement, file) else {
            return;
        };
        // Ruby's `==`: strings past ASCII must share their encoding.
        let binary = file.match_pattern_binary();
        if value != repeated || (!value.is_ascii() && binary != repeated_binary) {
            return;
        }
        let correction = cx
            .corrections_requested()
            .then(|| {
                Some(Correction {
                    range: node.location().start_offset()..ast::source_end(node),
                    replacement: literal_call(
                        receiver.location().as_slice(),
                        call.call_operator_loc(),
                        good,
                        &(value, binary),
                        file,
                    )?,
                })
            })
            .flatten();
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: format!("Use `{good}` instead of `{bad}`."),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&Squeeze, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_squeeze_instead_of_gsub() {
        // Ported from rubocop-performance's squeeze_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("str.gsub(/a+/, 'a')", "str.squeeze('a')"),
            ("str&.gsub(/a+/, 'a')", "str&.squeeze('a')"),
            ("str.gsub!(/a+/, 'a')", "str.squeeze!('a')"),
            (r"str.gsub(/\n+/, ?\n)", r#"str.squeeze("\n")"#),
            // Also: escapes, and a call without parentheses.
            (r"str.gsub(/\\+/, '\\')", r"str.squeeze('\\')"),
            (r"str.gsub(/\.+/, '.')", "str.squeeze('.')"),
            (r#"str.gsub /'+/, "'""#, r#"str.squeeze("'")"#),
        ] {
            let source = format!("{before}\n");
            let col = before.find("gsub").unwrap() as u32 + 1;
            let bang = if before.contains('!') { "!" } else { "" };
            let message = format!("Use `squeeze{bang}` instead of `gsub{bang}`.");
            assert_eq!(found(&source), [(1, col, message)], "{before}");
            assert_correction(&Squeeze, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn leaves_other_calls_alone() {
        // Ported from rubocop-performance's squeeze_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "str.squeeze('a')",
            "str.squeeze!('a')",
            "str.gsub(/a+/, 'b')",
            // Also: no single literal, options, other receivers.
            "str.gsub(/ab+/, 'ab')",
            "str.gsub(/a/, 'a')",
            "str.gsub(/.+/, '.')",
            "str.gsub(/a+/i, 'a')",
            "str.gsub('a+', 'a')",
            "str.gsub(/a+/, a)",
            "gsub(/a+/, 'a')",
            "str.sub(/a+/, 'a')",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
