//! `Performance/BlockGivenWithExplicitBlock`: in a method with a `&block`
//! parameter, `block_given?` is `block`. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, variables::assigns_local},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Check block argument explicitly instead of using `block_given?`.";

#[derive(Default)]
pub struct BlockGivenWithExplicitBlock;

impl Cop for BlockGivenWithExplicitBlock {
    fn name(&self) -> &'static str {
        "Performance/BlockGivenWithExplicitBlock"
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
        // Any `block_given?` send, whatever its receiver and arguments.
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"block_given?" || call.is_safe_navigation() {
            return;
        }
        let Some(def) = cx.ancestors().find(|n| n.as_def_node().is_some()) else {
            return;
        };
        let Some(name) = (def.as_def_node())
            .and_then(|d| d.parameters()?.block()?.name())
            .map(|name| name.as_slice())
        else {
            return;
        };
        if assigns_local(def, name) {
            return;
        }
        let range = node.location().start_offset()..ast::source_end(node);
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: MSG.to_owned(),
            correction: cx
                .corrections_requested()
                .then(|| {
                    Some(Correction {
                        range,
                        replacement: std::str::from_utf8(name).ok()?.to_owned(),
                    })
                })
                .flatten(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    /// The columns on the second line.
    fn columns(source: &str) -> Vec<u32> {
        correction_offenses(&BlockGivenWithExplicitBlock, source)
            .into_iter()
            .map(|o| {
                assert_eq!((o.line, o.message.as_str()), (2, MSG));
                o.col
            })
            .collect()
    }

    #[test]
    fn checks_the_block_parameter() {
        // Ported from rubocop-performance's
        // block_given_with_explicit_block_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for (head, before, after) in [
            (
                "def method(x, &block)",
                "do_something if block_given?",
                "do_something if block",
            ),
            (
                "def self.method(x, &block)",
                "do_something if block_given?",
                "do_something if block",
            ),
            (
                "def method(x, &myblock)",
                "do_something if block_given?",
                "do_something if myblock",
            ),
            // Also: a receiver, arguments, a block, a nested block's
            // parameter, and bindings that are no `lvasgn`.
            ("def m(&b)", "Kernel.block_given?(1)", "b"),
            ("def m(&b)", "block_given? { }", "b { }"),
            ("def m(&b)", "x { |b| block_given? }", "x { |b| b }"),
            ("def m(&b)", "x => b; block_given?", "x => b; b"),
            (
                "def m(&b)",
                "/(?<b>.)/ =~ x; block_given?",
                "/(?<b>.)/ =~ x; b",
            ),
        ] {
            let before = format!("{head}\n  {before}\nend\n");
            assert_eq!(columns(&before).len(), 1, "{before}");
            let after = format!("{head}\n  {after}\nend\n");
            assert_correction(&BlockGivenWithExplicitBlock, &before, &after);
        }
        assert_eq!(
            columns("def m(&b)\n  block_given? || block_given?\nend\n"),
            [3, 19]
        );
    }

    #[test]
    fn accepts_other_methods() {
        // Ported from rubocop-performance's
        // block_given_with_explicit_block_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for source in [
            "def method(x)\n  do_something if block_given?\nend\n",
            "def method(a, &block)\n  block ||= -> {}\n  do_something if block_given?\nend\n",
            "do_something if block_given?\n",
            "def method(x, &)\n  raise ArgumentError, \"block required\" unless block_given?\n  do_something(&)\nend\n",
            // Also: other assignments, nested scopes included, the nearest
            // method, safe navigation.
            "def m(&b)\n  block_given?\n  b, c = 1\nend\n",
            "def m(&b)\n  block_given?\nrescue => b\nend\n",
            "def m(&b)\n  for b in x do block_given? end\nend\n",
            "def m(&b)\n  block_given?\n  def n; b = 1; end\nend\n",
            "def m(&b)\n  def n; block_given?; end\nend\n",
            "def m(&b)\n  x&.block_given?\nend\n",
            "define_method(:m) { |&b| block_given? }\n",
        ] {
            assert!(columns(source).is_empty(), "{source}");
        }
    }
}
