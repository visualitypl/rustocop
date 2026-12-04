//! `Performance/ReverseEach`: `items.reverse.each { … }` whose value is not
//! used is `items.reverse_each { … }`. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `reverse_each` instead of `reverse.each`.";

#[derive(Default)]
pub struct ReverseEach;

impl Cop for ReverseEach {
    fn name(&self) -> &'static str {
        "Performance/ReverseEach"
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
        // `(call (call _ :reverse) :each)`: neither has arguments, and
        // `reverse` no literal block.
        let Some(each) = node.as_call_node() else {
            return;
        };
        if each.name().as_slice() != b"each" || !ast::call_arguments(&each).is_empty() {
            return;
        }
        let Some(reverse) = each.receiver() else {
            return;
        };
        let Some(reverse_call) = reverse.as_call_node() else {
            return;
        };
        if reverse_call.name().as_slice() != b"reverse"
            || !ast::call_arguments(&reverse_call).is_empty()
            || ast::has_literal_block(&reverse)
        {
            return;
        }
        let (Some(start), Some(end)) = (reverse_call.message_loc(), each.message_loc()) else {
            return;
        };
        if use_return_value(node, cx) {
            return;
        }
        let range = start.start_offset()..end.end_offset();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message: MSG.to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range,
                replacement: "reverse_each".to_owned(),
            }),
        });
    }
}

/// `use_return_value?`: an ancestor in RuboCop's AST is an assignment, a
/// `send` (not a `csend`) or a `return`.
fn use_return_value(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let children = std::iter::once(node).chain(cx.ancestors());
    cx.ancestors()
        .zip(children)
        .any(|(parent, child)| match parent {
            // A call is the `send` above its receiver and arguments (a block
            // argument among them), but a literal block's body is under the
            // `block` node instead. `/re/ =~ x` is a `match_with_lvasgn`. A
            // `csend` counts as an attribute write (`a&.b = v`), which
            // `assignment?` is.
            Node::CallNode { .. } => {
                let call = parent.as_call_node().unwrap();
                let in_literal_block = call.block().is_some_and(|b| {
                    b.as_block_node().is_some()
                        && b.location().start_offset() == child.location().start_offset()
                });
                let match_with_lvasgn = call.name().as_slice() == b"=~"
                    && call.call_operator_loc().is_none()
                    && call
                        .receiver()
                        .is_some_and(|r| r.as_regular_expression_node().is_some());
                !in_literal_block
                    && (!call.is_safe_navigation() || call.is_attribute_write())
                    && !match_with_lvasgn
            }
            // A `for` or `rescue =>` target: `(send x :y=)`, `(send a :[]=
            // i)`; in a multiple assignment the `masgn` counts anyway.
            Node::CallTargetNode { .. } => {
                !parent.as_call_target_node().unwrap().is_safe_navigation()
            }
            Node::IndexTargetNode { .. } => true,
            // `casgn` too: a `for` or `rescue =>` target `recv::Const`.
            Node::ReturnNode { .. } | Node::ConstantPathTargetNode { .. } => true,
            _ => ast::is_assignment(parent),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&ReverseEach, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn rewrites_reverse_each() {
        // Ported from rubocop-performance's reverse_each_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        assert_eq!(found("[1, 2, 3].reverse.each { |e| puts e }\n"), [(1, 11)]);
        assert_eq!(found("array&.reverse.each { |e| puts e }\n"), [(1, 8)]);
        assert_eq!(found("array&.reverse&.each { |e| puts e }\n"), [(1, 8)]);
        assert_eq!(
            found("arr = [1, 2, 3]\narr.reverse.each { |e| puts e }\n"),
            [(2, 5)]
        );
        assert_eq!(found("arr.\n  reverse.\n  each { |e| puts e }\n"), [(2, 3)]);
        for (before, after) in [
            (
                "[1, 2].reverse.each { |e| puts e }\n",
                "[1, 2].reverse_each { |e| puts e }\n",
            ),
            (
                "arr.\n  reverse.\n  each { |e| puts e }\n",
                "arr.\n  reverse_each { |e| puts e }\n",
            ),
            (
                "arr\n  .reverse\n  .each { |e| puts e }\n",
                "arr\n  .reverse_each { |e| puts e }\n",
            ),
            ("reverse.each { }\n", "reverse_each { }\n"),
            (
                "foo do\n  x.reverse.each { }\nend\n",
                "foo do\n  x.reverse_each { }\nend\n",
            ),
            ("foo&.bar(x.reverse.each)\n", "foo&.bar(x.reverse_each)\n"),
            ("[x.reverse.each]\n", "[x.reverse_each]\n"),
            ("super(x.reverse.each)\n", "super(x.reverse_each)\n"),
            ("/a/ =~ x.reverse.each\n", "/a/ =~ x.reverse_each\n"),
            (
                "for x.reverse.each&.y in z; end\n",
                "for x.reverse_each&.y in z; end\n",
            ),
        ] {
            assert_correction(&ReverseEach, before, after);
        }
    }

    #[test]
    fn accepts_a_used_value() {
        // Ported from rubocop-performance's reverse_each_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "[1, 2, 3].reverse\n",
            "[1, 2, 3].each { |e| puts e }\n",
            "ret = [1, 2, 3].reverse.each { |e| puts e }\n",
            "@ret = [1, 2, 3].reverse.each { |e| puts e }\n",
            "@@ret = [1, 2, 3].reverse.each { |e| puts e }\n",
            "$ret = [1, 2, 3].reverse.each { |e| puts e }\n",
            "RET = [1, 2, 3].reverse.each { |e| puts e }\n",
            "[1, 2, 3].reverse.each { |e| puts e }.last\n",
            "return [1, 2, 3].reverse.each { |e| puts e }\n",
            // Also: any send or assignment above, arguments.
            "foo(x.reverse.each)\n",
            "foo(&x.reverse.each)\n",
            "foo(x.reverse.each) { }\n",
            "a ||= x.reverse.each\n",
            "a.b = x.reverse.each\n",
            "a, b = x.reverse.each\n",
            "!x.reverse.each\n",
            "x.reverse.each(&b)\n",
            "x.reverse(1).each\n",
            "x.reverse { }.each\n",
            "a&.foo = x.reverse.each\n",
            "x.reverse.each&.foo = 1\n",
            "for x.reverse.each.y in z; end\n",
            "for a[x.reverse.each] in z; end\n",
            "begin; rescue => x.reverse.each.y; end\n",
            "for x.reverse.each::Foo in z; end\n",
            "begin; rescue => (x.reverse.each)::Foo; end\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
