//! `Performance/Size`: `count` without arguments on an array or a hash
//! (a literal, `to_a`/`to_h`, `Array[x]`, `Array(x)`, …) is `size`. Ported
//! from rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar
//! Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Size;

impl Cop for Size {
    fn name(&self) -> &'static str {
        "Performance/Size"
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
        // `(call {#array? #hash?} :count)`; also the getter of a compound
        // assignment (`[1].count += 1`), which Prism fuses into the write.
        let (receiver, selector) = if let Some(call) = node.as_call_node() {
            if call.name().as_slice() != b"count" || !ast::call_arguments(&call).is_empty() {
                return;
            }
            // `node.parent&.block_type?`: a literal block of its own (which
            // is the parent, whatever surrounds it), or the whole body of one.
            match call.block().filter(|b| b.as_block_node().is_some()) {
                Some(block) if is_block(&block) => return,
                Some(_) => {}
                None if ast::sole_body_of_block(cx.ancestors()) => return,
                None => {}
            }
            (call.receiver(), call.message_loc())
        } else if let Some(getter) = ast::compound_call_getter(node) {
            if getter.name.as_slice() != b"count" {
                return;
            }
            (getter.receiver, getter.message_loc)
        } else {
            return;
        };
        let Some(selector) = selector else {
            return;
        };
        if !receiver.is_some_and(|r| collection(&r)) {
            return;
        }
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: "Use `size` instead of `count`.".to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: "size".to_owned(),
            }),
        });
    }
}

/// A `block` in RuboCop's AST: a literal block or a lambda, but not one
/// with numbered or `it` parameters (a `numblock`, an `itblock`).
fn is_block(node: &Node<'_>) -> bool {
    match node {
        Node::BlockNode { .. } => {
            ast::plain_block_parameters(node.as_block_node().unwrap().parameters())
        }
        Node::LambdaNode { .. } => {
            ast::plain_block_parameters(node.as_lambda_node().unwrap().parameters())
        }
        _ => false,
    }
}

/// `#array?` or `#hash?`: an array or hash literal, `to_a`/`to_h` without
/// arguments, `Array[x]`/`Hash[x]` or `Array(x)`/`Hash(x)` with one.
fn collection(node: &Node<'_>) -> bool {
    if matches!(node, Node::ArrayNode { .. } | Node::HashNode { .. }) {
        return true;
    }
    let Some(call) = node.as_call_node() else {
        return false;
    };
    if ast::has_literal_block(node) {
        return false;
    }
    let arguments = ast::call_arguments(&call).len();
    let receiver = call.receiver();
    match call.name().as_slice() {
        b"to_a" | b"to_h" => arguments == 0,
        b"[]" => {
            arguments == 1
                && !call.is_safe_navigation()
                && receiver
                    .and_then(|r| r.as_constant_read_node())
                    .is_some_and(|c| matches!(c.name().as_slice(), b"Array" | b"Hash"))
        }
        b"Array" | b"Hash" => arguments == 1 && receiver.is_none(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&Size, source)
            .into_iter()
            .map(|o| (o.line, o.col))
            .collect()
    }

    #[test]
    fn rewrites_count_on_arrays_and_hashes() {
        // Ported from rubocop-performance's size_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "[1, 2, 3].count",
            "[1, 2, 3]&.count",
            "(1..3).to_a.count",
            "(1..3)&.to_a&.count",
            "Array[*1..5].count",
            "Array(1..5).count",
            "{a: 1, b: 2, c: 3}.count",
            "[[:foo, :bar], [1, 2]].to_h.count",
            "[[:foo, :bar], [1, 2]]&.to_h&.count",
            "Hash[*('a'..'z')].count",
            "Hash(key: :value).count",
            // Also: a numbered or `it` block is no `block`, and a compound
            // assignment's getter is a send.
            "[1, 2, 3].count { _1 > 3 }",
            "[1, 2, 3].count { it > 3 }",
            "to_a.count",
            "x { _1; [1].count }",
            "x { [1].count { _1 } }",
            "-> { [1].count { it } }",
        ] {
            let before = format!("{source}\n");
            let col = before.rfind("count").unwrap() as u32 + 1;
            assert_eq!(found(&before), [(1, col)], "{before}");
            let at = col as usize - 1;
            let after = format!("{}size{}", &before[..at], &before[at + 5..]);
            assert_correction(&Size, &before, &after);
        }
        assert_eq!(found("[1].count += 1\n"), [(1, 5)]);
    }

    #[test]
    fn accepts_other_receivers_and_counts() {
        // Ported from rubocop-performance's size_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "count(items)",
            "object.count(items)",
            "[1, 2, 3].size",
            "[1, 2, 3].each",
            "[1, 2, 3].count { |e| e > 3 }",
            "[1, 2, 3].count(&:nil?)",
            "[1, 2, 3].count(1)",
            "{a: 1, b: 2, c: 3}.count { |e| e > 3 }",
            "{a: 1, b: 2, c: 3}.count(&:nil?)",
            "{a: 1, b: 2, c: 3}.count(1)",
            // Also: the body of a block, other `Array[]` forms, `to_a` with
            // a block or an argument.
            "x { [1].count }",
            "x do |a| [1].count end",
            "-> { [1].count }",
            "Array[1, 2].count",
            "::Array[1].count",
            "Array&.[](1).count",
            "x.Array(1).count",
            "x.to_a(1).count",
            "x.to_a { }.count",
            "x.count",
        ] {
            let source = format!("{source}\n");
            assert!(found(&source).is_empty(), "{source}");
        }
    }
}
