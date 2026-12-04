//! `Performance/RangeInclude`: `(a..b).include?(x)` and `member?` iterate
//! the range; `cover?` compares with its ends. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct RangeInclude;

impl Cop for RangeInclude {
    fn name(&self) -> &'static str {
        "Performance/RangeInclude"
    }

    // `Safe: false`: `('a'..'z').cover?('yellow')` is true.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::CallNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(call {range (begin range)} ${:include? :member?} ...)`: a range
        // in one pair of parentheses, which is how one can be a receiver.
        let Some(call) = node.as_call_node() else {
            return;
        };
        let method = match call.name().as_slice() {
            b"include?" => "include?",
            b"member?" => "member?",
            _ => return,
        };
        let Some(selector) = call.message_loc() else {
            return;
        };
        if !call.receiver().is_some_and(|r| parenthesized_range(&r)) {
            return;
        }
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: format!("Use `Range#cover?` instead of `Range#{method}`."),
            correction: cx.corrections_requested().then(|| Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: "cover?".to_owned(),
            }),
        });
    }
}

/// `(begin range)`: parentheses around one range literal.
fn parenthesized_range(node: &Node<'_>) -> bool {
    let Some(body) = node.as_parentheses_node().and_then(|p| p.body()) else {
        return false;
    };
    match body.as_statements_node() {
        Some(statements) => {
            let body = statements.body();
            body.len() == 1 && body.iter().all(|n| n.as_range_node().is_some())
        }
        None => body.as_range_node().is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&RangeInclude, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_include_and_member_on_a_range_literal() {
        // Ported from rubocop-performance's range_include_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for method in ["include?", "member?"] {
            for (before, after) in [
                ("(a..b).M 1\n", "(a..b).cover? 1\n"),
                ("(a..b)&.M 1\n", "(a..b)&.cover? 1\n"),
                ("(a...b).M 1\n", "(a...b).cover? 1\n"),
                ("(a..b).M(1)\n", "(a..b).cover?(1)\n"),
                ("(a...b).M(1)\n", "(a...b).cover?(1)\n"),
                ("(..b).M(1)\n", "(..b).cover?(1)\n"),
                ("(a..).M(1)\n", "(a..).cover?(1)\n"),
                ("(\n  a..b\n).M(1)\n", "(\n  a..b\n).cover?(1)\n"),
            ] {
                let before = before.replace(".M", &format!(".{method}"));
                assert_eq!(
                    found(&before),
                    [(
                        before.lines().count() as u32,
                        before.lines().last().unwrap().find(method).unwrap() as u32 + 1,
                        format!("Use `Range#cover?` instead of `Range#{method}`.")
                    )],
                    "{before}"
                );
                assert_correction(&RangeInclude, &before, after);
            }
        }
    }

    #[test]
    fn other_receivers_are_left_alone() {
        for source in [
            "((a..b)).include?(1)\n",
            "(x; a..b).include?(1)\n",
            "r.include?(1)\n",
            "Range.new(a, b).include?(1)\n",
            "[a..b].include?(1)\n",
            "(a..b).cover?(1)\n",
            "include?(1)\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
