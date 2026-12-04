//! `Performance/RedundantMatch`: `str.match(/re/)` whose `MatchData` is not
//! used (or only for its truthiness) is `str =~ /re/`. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_str, style::correction::value_used},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `=~` in places where the `MatchData` returned by `#match` will not be used.";

/// Operators that bind tighter than `=~`, so an argument calling one needs
/// no parentheses.
const HIGHER_PRECEDENCE_OPERATOR_METHODS: &[&[u8]] = &[
    b"|", b"^", b"&", b"+", b"-", b"*", b"/", b"%", b"**", b">", b">=", b"<", b"<=", b"<<", b">>",
];

#[derive(Default)]
pub struct RedundantMatch;

impl Cop for RedundantMatch {
    fn name(&self) -> &'static str {
        "Performance/RedundantMatch"
    }

    fn safe_fixes(&self) -> bool {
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
        // `{(send {str regexp} :match _) (send !nil? :match {str regexp})}`,
        // without a literal block.
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"match"
            || call.is_safe_navigation()
            || call.block().is_some_and(|b| b.as_block_node().is_some())
        {
            return;
        }
        let Some(receiver) = call.receiver() else {
            return;
        };
        let arguments = ast::call_arguments(&call);
        let [argument] = &arguments[..] else {
            return;
        };
        let literal = |n: &Node<'_>| is_regexp(n) || is_str(n, file);
        if !literal(&receiver) && !literal(argument) {
            return;
        }
        // `!node.value_used? || only_truthiness_matters?(node)`: the
        // condition of an `if`, `unless`, `while`, `until` or `case`.
        let span = |n: &Node<'_>| (n.location().start_offset(), n.location().end_offset());
        // A `case … in` guard (`in pat if cond`) is an `if_guard` in
        // RuboCop's AST, though Prism makes it an `if` around the pattern.
        let guard = |parent: &Node<'_>| {
            cx.ancestors()
                .nth(1)
                .and_then(|a| a.as_in_node())
                .is_some_and(|clause| span(&clause.pattern()) == span(parent))
        };
        let condition = cx.parent().is_some_and(|parent| {
            if guard(parent) {
                return false;
            }
            let predicate = match parent {
                Node::IfNode { .. } => Some(parent.as_if_node().unwrap().predicate()),
                Node::UnlessNode { .. } => Some(parent.as_unless_node().unwrap().predicate()),
                Node::WhileNode { .. } => Some(parent.as_while_node().unwrap().predicate()),
                Node::UntilNode { .. } => Some(parent.as_until_node().unwrap().predicate()),
                Node::CaseNode { .. } => parent.as_case_node().unwrap().predicate(),
                _ => None,
            };
            predicate.is_some_and(|p| span(&p) == span(node))
        });
        if !condition && value_used(node, cx.ancestors()) {
            return;
        }
        let range = node.location().start_offset()..node.location().end_offset();
        let (line, col) = file.line_col(range.start);
        let correction = (cx.corrections_requested()
            && (is_regexp(&receiver) || is_regexp(argument)))
        .then(|| {
            let text = |n: &Node<'_>| {
                std::str::from_utf8(
                    &file.bytes[n.location().start_offset()..n.location().end_offset()],
                )
                .ok()
            };
            let (receiver, argument_text) = (text(&receiver)?, text(argument)?);
            let argument = if requires_parentheses(argument) {
                format!("({argument_text})")
            } else {
                argument_text.to_owned()
            };
            Some(Correction {
                range: range.clone(),
                replacement: format!("{receiver} =~ {argument}"),
            })
        })
        .flatten();
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message: MSG.to_owned(),
            correction,
        });
    }
}

/// A `regexp` in RuboCop's AST, interpolated or not.
fn is_regexp(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::RegularExpressionNode { .. } | Node::InterpolatedRegularExpressionNode { .. }
    )
}

/// `requires_parentheses?`: a ternary, `&&`/`||`, a range, or a call,
/// `yield` or `super` with arguments and no parentheses whose method binds
/// less tightly than `=~`.
fn requires_parentheses(node: &Node<'_>) -> bool {
    let call_like = match node {
        Node::IfNode { .. } => return node.as_if_node().unwrap().if_keyword_loc().is_none(),
        Node::AndNode { .. } | Node::OrNode { .. } | Node::RangeNode { .. } => return true,
        // A literal block makes a `block` node; `- 1` is an `int`.
        Node::CallNode { .. }
            if ast::has_literal_block(node) || ast::negated_numeric_literal(node).is_some() =>
        {
            return false;
        }
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            (
                call.name().as_slice(),
                call.closing_loc(),
                !ast::call_arguments(&call).is_empty(),
            )
        }
        Node::SuperNode { .. } if ast::has_literal_block(node) => return false,
        Node::SuperNode { .. } => {
            let call = node.as_super_node().unwrap();
            (
                b"super".as_slice(),
                call.rparen_loc(),
                call.arguments().is_some() || call.block().is_some(),
            )
        }
        Node::YieldNode { .. } => {
            let call = node.as_yield_node().unwrap();
            (
                b"yield".as_slice(),
                call.rparen_loc(),
                call.arguments().is_some(),
            )
        }
        _ => return false,
    };
    let (method, closing, arguments) = call_like;
    let parenthesized = closing.is_some_and(|l| l.as_slice() == b")");
    !parenthesized && arguments && !HIGHER_PRECEDENCE_OPERATOR_METHODS.contains(&method)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&RedundantMatch, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn rewrites_match_whose_result_is_unused() {
        // Ported from rubocop-performance's redundant_match_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            (
                "something if str.match(/regex/)\n",
                "something if str =~ /regex/\n",
            ),
            (
                "something unless str.match(/regex/)\n",
                "something unless str =~ /regex/\n",
            ),
            (
                "while str.match(/regex/)\n  do_something\nend\n",
                "while str =~ /regex/\n  do_something\nend\n",
            ),
            (
                "until str.match(/regex/)\n  do_something\nend\n",
                "until str =~ /regex/\n  do_something\nend\n",
            ),
            (
                "def method(str)\n  str.match(/regex/)\n  true\nend\n",
                "def method(str)\n  str =~ /regex/\n  true\nend\n",
            ),
            (
                "something if /regex/.match(str)\n",
                "something if /regex/ =~ str\n",
            ),
        ] {
            assert_eq!(found(before).len(), 1, "{before}");
            assert_correction(&RedundantMatch, before, after);
        }
        assert_eq!(found("something if str.match(/regex/)\n"), [(1, 14)]);
        // A string argument: reported, not corrected.
        let string = "something if str.match(\"string\")\n";
        assert_eq!(found(string), [(1, 14)]);
        assert!(
            correction_offenses(&RedundantMatch, string)[0]
                .correction
                .is_none()
        );
    }

    #[test]
    fn parenthesizes_arguments_that_bind_less_tightly() {
        // Ported from rubocop-performance's redundant_match_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for argument in [
            "a ? b : c",
            "a && b",
            "a || b",
            "a..b",
            "method a",
            "super a",
            "a == b",
            // Also: an index (its `]` is no parenthesis), a block argument.
            "a[1]",
            "a &b",
        ] {
            let before = format!("something if /regex/.match({argument})\n");
            assert_eq!(found(&before), [(1, 14)], "{before}");
            assert_correction(
                &RedundantMatch,
                &before,
                &format!("something if /regex/ =~ ({argument})\n"),
            );
        }
        let operators = [
            "|", "^", "&", "+", "-", "*", "/", "%", "**", ">", ">=", "<", "<=", "<<", ">>",
        ];
        let others = [
            "if a then b else c end",
            "method(a)",
            "method",
            "super",
            "a.==(b)",
            "super()",
            "!a",
            "- 1",
        ];
        for argument in operators
            .iter()
            .map(|op| format!("a {op} b"))
            .chain(others.iter().map(|s| s.to_string()))
        {
            let before = format!("something if /regex/.match({argument})\n");
            assert_correction(
                &RedundantMatch,
                &before,
                &format!("something if /regex/ =~ {argument}\n"),
            );
        }
    }

    #[test]
    fn accepts_a_used_result() {
        // Ported from rubocop-performance's redundant_match_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "def method(str)\n something(str.match(/regex/))\nend\n",
            "def method(str)\n @var = str.match(/regex/)\n true\nend\n",
            "def method(str)\n str.match(/regex/)\nend\n",
            "/regex/.match(str) do |m|\n  something(m)\nend\n",
            "match(\"bar\")\n",
            // Also: a safe navigation, a condition in parentheses or a
            // compound one, two arguments, no literal.
            "str&.match(/regex/)\nx\n",
            "if (str.match(/regex/)) then x end\n",
            "if a && str.match(/regex/) then x end\n",
            "/regex/.match(str, 1)\nx\n",
            "a.match(b)\nx\n",
            "/regex/.match(str) { _1 }\nx\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
        for source in [
            "case /regex/.match(str)\nwhen nil then x\nend\n",
            "x = 1 if 'a'.match(b)\n",
            "a ? 'b'.match(c) : d\nx\n",
            "__FILE__.match(x)\nx\n",
            "/#{a}/.match(x)\nx\n",
        ] {
            assert_eq!(found(source).len(), 1, "{source}");
        }
        // A pattern guard is no `if` condition.
        for source in [
            "case x\nin Integer if /a/.match(y) then 1\nend\nz\n",
            "case x\nin Integer unless /a/.match(y) then 1\nend\nz\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
