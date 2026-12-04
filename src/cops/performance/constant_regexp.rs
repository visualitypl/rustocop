//! `Performance/ConstantRegexp`: a regexp whose interpolations are all
//! constants is built again on every evaluation; `/o` builds it once.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str =
    "Extract this regexp into a constant, memoize it, or append an `/o` option to its options.";

#[derive(Default)]
pub struct ConstantRegexp;

impl Cop for ConstantRegexp {
    fn name(&self) -> &'static str {
        "Performance/ConstantRegexp"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::InterpolatedRegularExpressionNode { .. }
                | Node::InterpolatedMatchLastLineNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `on_regexp`: an interpolated regexp (a condition's too), without
        // `/o` (`single_interpolation?`).
        let (parts, once) = match node {
            Node::InterpolatedRegularExpressionNode { .. } => {
                let n = node.as_interpolated_regular_expression_node().unwrap();
                (n.parts(), n.is_once())
            }
            Node::InterpolatedMatchLastLineNode { .. } => {
                let n = node.as_interpolated_match_last_line_node().unwrap();
                (n.parts(), n.is_once())
            }
            _ => return,
        };
        if once || !interpolated_constants(&parts) || within_allowed_assignment(node, cx) {
            return;
        }
        let location = node.location();
        let (line, col) = file.line_col(location.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(
                location
                    .end_offset()
                    .saturating_sub(1)
                    .max(location.start_offset()),
            ),
            message: MSG.to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range: location.end_offset()..location.end_offset(),
                replacement: "o".to_owned(),
            }),
        });
    }
}

/// `include_interpolated_const?`: the regexp has a `#{…}`, and each one
/// starts with a constant or `Regexp.escape(CONST)` (`#@var` parts are no
/// `begin`).
fn interpolated_constants(parts: &ruby_prism::NodeList<'_>) -> bool {
    let mut any = false;
    for part in parts.iter() {
        let Some(embedded) = part.as_embedded_statements_node() else {
            continue;
        };
        any = true;
        let first = embedded.statements().and_then(|s| s.body().iter().next());
        if !first.is_some_and(|n| ast::is_const(&n) || regexp_escape(&n)) {
            return false;
        }
    }
    any
}

/// `(send (const nil? :Regexp) :escape const_type?)`.
fn regexp_escape(node: &Node<'_>) -> bool {
    let Some(call) = node.as_call_node() else {
        return false;
    };
    call.name().as_slice() == b"escape"
        && !call.is_safe_navigation()
        && !ast::has_literal_block(node)
        && call
            .receiver()
            .and_then(|r| r.as_constant_read_node())
            .is_some_and(|c| c.name().as_slice() == b"Regexp")
        && matches!(&ast::call_arguments(&call)[..], [argument] if ast::is_const(argument))
}

/// `within_allowed_assignment?`: a `casgn` or `or_asgn` ancestor.
fn within_allowed_assignment(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let children = std::iter::once(node).chain(cx.ancestors());
    cx.ancestors().zip(children).any(|(parent, child)| {
        matches!(
            parent,
            Node::ConstantWriteNode { .. }
                | Node::ConstantPathWriteNode { .. }
                | Node::ConstantPathTargetNode { .. }
                | Node::LocalVariableOrWriteNode { .. }
                | Node::InstanceVariableOrWriteNode { .. }
                | Node::ClassVariableOrWriteNode { .. }
                | Node::GlobalVariableOrWriteNode { .. }
                | Node::ConstantOrWriteNode { .. }
                | Node::ConstantPathOrWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
        ) || ast::constant_path_write_target(parent).is_some_and(|target| {
            target.location().start_offset() == child.location().start_offset()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&ConstantRegexp, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn appends_o_to_regexps_of_constants() {
        // Ported from rubocop-performance's constant_regexp_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            (
                "str.match?(/\\A#{CONST}/)\n",
                "str.match?(/\\A#{CONST}/o)\n",
            ),
            (
                "str.match?(/\\A#{CONST1}something#{CONST2}\\z/)\n",
                "str.match?(/\\A#{CONST1}something#{CONST2}\\z/o)\n",
            ),
            (
                "str.match?(/\\A#{CONST1}something#{Regexp.escape(CONST2)}\\z/)\n",
                "str.match?(/\\A#{CONST1}something#{Regexp.escape(CONST2)}\\z/o)\n",
            ),
            // Also: options stay before the `o`; a condition's regexp.
            ("x =~ /#{A::B}/i\n", "x =~ /#{A::B}/io\n"),
            ("foo if /#{A}/\n", "foo if /#{A}/o\n"),
        ] {
            assert_eq!(found(before).len(), 1, "{before}");
            assert_correction(&ConstantRegexp, before, after);
        }
        for source in [
            "str.match?(/foo/)\n",
            "CONST = str.match?(/#{ANOTHER_CONST}/)\n",
            "@regexp ||= /#{ANOTHER_CONST}/\n",
            "str.match?(/#{CONST}/o)\n",
            "str.match?(/#{CONST}#{do_something(1)}/)\n",
            // Also: `#@var` alone is no `begin`; an empty `#{}`; a constant
            // path target; other or-assignments.
            "str.match?(/#@var/)\n",
            "str.match?(/#{}/)\n",
            "x.y ||= /#{A}/\n",
            "Foo::BAR = /#{A}/\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
