//! `Performance/BigDecimalWithNumericArgument`: `BigDecimal(1.5)` and
//! `1.5.to_d` are faster from a string, `BigDecimal('1')` and `'1'.to_d` from
//! an integer. Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::str_literal_value, style::correction::wrap},
    offense::{Correction, Offense},
    source::SourceFile,
};

const FLOAT_MSG: &str = "Convert float literal to string and pass it to `BigDecimal`.";
const STRING_MSG: &str = "Convert string literal to integer and pass it to `BigDecimal`.";

#[derive(Default)]
pub struct BigDecimalWithNumericArgument;

impl Cop for BigDecimalWithNumericArgument {
    fn name(&self) -> &'static str {
        "Performance/BigDecimalWithNumericArgument"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::CallOperatorWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::CallAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send nil? :BigDecimal ${float_type? str_type?} ...)` or `(send
        // ${float_type? str_type?} :to_d ...)`; also the getter of a compound
        // assignment (`1.5.to_d += 1`), which Prism fuses into the write.
        let (numeric, to_d) = if let Some(call) = node.as_call_node() {
            if call.is_safe_navigation() {
                return;
            }
            let mut arguments = ast::call_arguments(&call);
            match (call.name().as_slice(), call.receiver()) {
                (b"BigDecimal", None) if !arguments.is_empty() => (arguments.remove(0), None),
                (b"to_d", Some(receiver)) => (receiver, Some((arguments, ast::source_end(node)))),
                _ => return,
            }
        } else if let Some(getter) = ast::compound_call_getter(node) {
            match (getter.name.as_slice(), getter.receiver, getter.message_loc) {
                (b"to_d", Some(receiver), Some(selector)) if !getter.safe_navigation => {
                    (receiver, Some((Vec::new(), selector.end_offset())))
                }
                _ => return,
            }
        } else {
            return;
        };
        let integer = if is_float(&numeric) {
            None
        } else {
            // `/\A\d+\z/`
            match str_literal_value(&numeric, file).map(String::from_utf8) {
                Some(Ok(value))
                    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    Some(value)
                }
                _ => return,
            }
        };
        let location = numeric.location();
        let range = location.start_offset()..location.end_offset();
        let correct = || match (&integer, &to_d) {
            (None, None) => wrap(file, range.clone(), "'", "'"),
            (None, Some((arguments, end))) => {
                let mut replacement = format!("BigDecimal('{}'", file.node_text(&numeric)?);
                for argument in arguments {
                    replacement.push_str(", ");
                    replacement.push_str(file.node_text(argument)?);
                }
                replacement.push(')');
                Some(Correction {
                    range: range.start..*end,
                    replacement,
                })
            }
            (Some(value), None) => Some(Correction {
                range: range.clone(),
                replacement: value.clone(),
            }),
            // The arguments of `to_d` go.
            (Some(value), Some((_, end))) => Some(Correction {
                range: range.start..*end,
                replacement: format!("{value}.to_d"),
            }),
        };
        let correction = cx.corrections_requested().then(correct).flatten();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: match integer {
                Some(_) => STRING_MSG,
                None => FLOAT_MSG,
            }
            .to_owned(),
            correction,
        });
    }
}

/// A `float` in RuboCop's AST, `- 1.5` included.
fn is_float(node: &Node<'_>) -> bool {
    let negated = ast::negated_numeric_literal(node);
    negated.as_ref().unwrap_or(node).as_float_node().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&BigDecimalWithNumericArgument, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn converts_floats_to_strings_and_digits_to_integers() {
        // Ported from rubocop-performance's
        // big_decimal_with_numeric_argument_spec.rb (MIT License, Copyright
        // (c) 2012-26 Bozhidar Batsov).
        for (before, after, col, message) in [
            (
                "BigDecimal(1.5, exception: true)",
                "BigDecimal('1.5', exception: true)",
                12,
                FLOAT_MSG,
            ),
            (
                "1.5.to_d(exception: true)",
                "BigDecimal('1.5', exception: true)",
                1,
                FLOAT_MSG,
            ),
            (
                "BigDecimal(3.14, 1)",
                "BigDecimal('3.14', 1)",
                12,
                FLOAT_MSG,
            ),
            ("3.14.to_d(1)", "BigDecimal('3.14', 1)", 1, FLOAT_MSG),
            (
                "BigDecimal(3.14, precision)",
                "BigDecimal('3.14', precision)",
                12,
                FLOAT_MSG,
            ),
            (
                "3.14.to_d(precision)",
                "BigDecimal('3.14', precision)",
                1,
                FLOAT_MSG,
            ),
            (
                "BigDecimal(3.14, 1, exception: true)",
                "BigDecimal('3.14', 1, exception: true)",
                12,
                FLOAT_MSG,
            ),
            (
                "3.14.to_d(1, exception: true)",
                "BigDecimal('3.14', 1, exception: true)",
                1,
                FLOAT_MSG,
            ),
            ("BigDecimal('1')", "BigDecimal(1)", 12, STRING_MSG),
            ("'1'.to_d", "1.to_d", 1, STRING_MSG),
            // Also: signs, the string's value, the arguments and the block of
            // `to_d`.
            ("BigDecimal -1.5", "BigDecimal '-1.5'", 12, FLOAT_MSG),
            ("BigDecimal(- 1.5)", "BigDecimal('- 1.5')", 12, FLOAT_MSG),
            ("BigDecimal('007')", "BigDecimal(007)", 12, STRING_MSG),
            ("BigDecimal(\"\\u0031\")", "BigDecimal(1)", 12, STRING_MSG),
            ("'1'.to_d(2)", "1.to_d", 1, STRING_MSG),
            ("1.5.to_d { }", "BigDecimal('1.5') { }", 1, FLOAT_MSG),
            ("'1'.to_d ||= 1", "1.to_d ||= 1", 1, STRING_MSG),
        ] {
            let before = format!("{before}\n");
            assert_eq!(
                found(&before),
                [(1, col, 1, message.to_owned())],
                "{before}"
            );
            assert_correction(
                &BigDecimalWithNumericArgument,
                &before,
                &format!("{after}\n"),
            );
        }
        assert_eq!(found("BigDecimal(\"\\\n1\")\n")[0].2, 2);
    }

    #[test]
    fn accepts_other_arguments() {
        // Ported from rubocop-performance's
        // big_decimal_with_numeric_argument_spec.rb (MIT License, Copyright
        // (c) 2012-26 Bozhidar Batsov).
        for source in [
            "BigDecimal(1)",
            "1.to_d",
            // Also: other strings and calls.
            "BigDecimal('1.5')",
            "BigDecimal('-1')",
            "BigDecimal('')",
            "BigDecimal(\"1\\n\")",
            "BigDecimal(\"１\")",
            "BigDecimal(\"1#{a}\")",
            "BigDecimal(1.5r)",
            "BigDecimal((1.5))",
            "BigDecimal(a, 1.5)",
            "BigDecimal",
            "Kernel.BigDecimal(1.5)",
            "1.5&.to_d",
            "to_d(1.5)",
        ] {
            let source = format!("{source}\n");
            assert!(found(&source).is_empty(), "{source}");
        }
    }
}
