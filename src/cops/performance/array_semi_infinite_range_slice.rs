//! `Performance/ArraySemiInfiniteRangeSlice`: `array[..2]` is
//! `array.take(3)`, and `array[2..]` is `array.drop(2)`. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct ArraySemiInfiniteRangeSlice;

impl Cop for ArraySemiInfiniteRangeSlice {
    fn name(&self) -> &'static str {
        "Performance/ArraySemiInfiniteRangeSlice"
    }

    // `Safe: false`: strings have no `take` and `drop`.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::IndexOperatorWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(call $!any_str {:[] :slice} $#endless_range?)`; also the getter
        // of a compound assignment (`a[2..] += b`), which Prism fuses into
        // the write.
        let (method, receiver, arguments, end) = if let Some(call) = node.as_call_node() {
            let method = match call.name().as_slice() {
                b"[]" => "[]",
                b"slice" => "slice",
                _ => return,
            };
            let arguments = ast::call_arguments(&call);
            (method, call.receiver(), arguments, ast::source_end(node))
        } else if let Some(getter) = ast::compound_index_getter(node) {
            (
                "[]",
                Some(getter.receiver),
                getter.arguments,
                getter.closing_end,
            )
        } else {
            return;
        };
        let [range] = &arguments[..] else {
            return;
        };
        if receiver.as_ref().is_some_and(is_any_str) {
            return;
        }
        let Some((prefer, count)) = take_or_drop(range, file) else {
            return;
        };
        let start = node.location().start_offset();
        let (line, col) = file.line_col(start);
        let end_line = file.line_of(end - 1);
        // The correction raises without a receiver, and the offense is lost
        // where the cop is enabled.
        if receiver.is_none() && file.cop_enabled_for_lines(self.name(), line, end_line) {
            return;
        }
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line,
            message: format!("Use `{prefer}` instead of `{method}` with semi-infinite range."),
            correction: cx
                .corrections_requested()
                .then(|| {
                    Some(Correction {
                        range: start..end,
                        replacement: format!(
                            "{}.{prefer}({count})",
                            file.node_text(receiver.as_ref()?)?
                        ),
                    })
                })
                .flatten(),
        });
    }
}

/// `any_str`: a string or command literal, or `__FILE__`.
fn is_any_str(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StringNode { .. }
            | Node::InterpolatedStringNode { .. }
            | Node::XStringNode { .. }
            | Node::InterpolatedXStringNode { .. }
            | Node::SourceFileNode { .. }
    )
}

/// What `#endless_range?`, a range of one positive integer and nothing,
/// becomes: the method and its argument.
fn take_or_drop(node: &Node<'_>, file: &SourceFile) -> Option<(&'static str, String)> {
    let range = node.as_range_node()?;
    let (method, bound, add) = match (range.left(), range.right()) {
        (Some(begin), None) => ("drop", begin, false),
        (None, Some(end)) => ("take", end, !range.is_exclude_end()),
        _ => return None,
    };
    let mut digits = if bound.as_source_line_node().is_some() {
        vec![file.line_of(bound.location().start_offset())]
    } else {
        let (negative, digits) = ast::integer_literal(&bound)?;
        if negative {
            return None;
        }
        digits
    };
    if digits.iter().all(|&digit| digit == 0) {
        return None;
    }
    if add {
        let carried = digits.iter_mut().all(|digit| {
            *digit = digit.wrapping_add(1);
            *digit == 0
        });
        if carried {
            digits.push(1);
        }
    }
    Some((method, ast::unsigned_integer_decimal(&digits)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&ArraySemiInfiniteRangeSlice, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn rewrites_slices_as_take_and_drop() {
        // Ported from rubocop-performance's
        // array_semi_infinite_range_slice_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for (before, after, method) in [
            ("array[..2]", "array.take(3)", "[]"),
            ("array[...2]", "array.take(2)", "[]"),
            ("array[2..]", "array.drop(2)", "[]"),
            ("array[2...]", "array.drop(2)", "[]"),
            ("array.slice(2..)", "array.drop(2)", "slice"),
            ("array.slice(..2)", "array.take(3)", "slice"),
            ("array&.slice(2..)", "array.drop(2)", "slice"),
            ("array&.slice(..2)", "array.take(3)", "slice"),
            // Also: other spellings of integers, a carry, `__LINE__`.
            ("a.b[..0xff]", "a.b.take(256)", "[]"),
            ("a[1_000..]", "a.drop(1000)", "[]"),
            ("a[..4294967295]", "a.take(4294967296)", "[]"),
            (
                "a[..18446744073709551615]",
                "a.take(18446744073709551616)",
                "[]",
            ),
            ("a[__LINE__..]", "a.drop(1)", "[]"),
        ] {
            let before = format!("{before}\n");
            let prefer = if after.contains("take") {
                "take"
            } else {
                "drop"
            };
            let message = format!("Use `{prefer}` instead of `{method}` with semi-infinite range.");
            assert_eq!(found(&before), [(1, 1, 1, message)], "{before}");
            assert_correction(&ArraySemiInfiniteRangeSlice, &before, &format!("{after}\n"));
        }
        for (before, after) in [
            ("a[2..] += b\n", "a.drop(2) += b\n"),
            ("a.slice(2..) { }\n", "a.drop(2) { }\n"),
        ] {
            let offenses = correction_offenses(&ArraySemiInfiniteRangeSlice, before);
            let correction = offenses[0].correction.clone().unwrap();
            let mut fixed = before.to_owned();
            fixed.replace_range(correction.range, &correction.replacement);
            assert_eq!(fixed, after);
        }
        assert_eq!(found("a.slice(\n  2..\n)\n")[0].2, 3);
    }

    #[test]
    fn accepts_other_slices() {
        // Ported from rubocop-performance's
        // array_semi_infinite_range_slice_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for source in [
            "array[0..2]",
            "array[..index]",
            "array[index..]",
            "array[..-2]",
            "array[-2..]",
            "'str'[3..]",
            "\"string#{interpolation}\"[3..]",
            "`str`[3..]",
            // Also: zero, an explicit nil, parentheses, other arguments, and
            // no receiver, on which the correction raises.
            "array[0..]",
            "array[..0]",
            "array[2..nil]",
            "array[(2..)]",
            "array[2.., 1]",
            "array[1.5..]",
            "array[2..] = 1",
            "array.slice!(2..)",
            "__FILE__[3..]",
            "slice(2..)",
        ] {
            let source = format!("{source}\n");
            assert!(found(&source).is_empty(), "{source}");
        }
        // Where the cop is disabled, the correction is not made.
        let disabled = "slice(2..) # rubocop:disable Performance/ArraySemiInfiniteRangeSlice, Lint/RedundantCopDisableDirective\n";
        assert!(found(disabled).is_empty());
    }
}
