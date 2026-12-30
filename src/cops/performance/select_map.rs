//! `Performance/SelectMap`: `select(&:foo).map(&:bar)` (or `filter`) is a
//! `filter_map`. Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct SelectMap;

impl Cop for SelectMap {
    fn name(&self) -> &'static str {
        "Performance/SelectMap"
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
        let Some(select) = node.as_call_node() else {
            return;
        };
        let method = match select.name().as_slice() {
            b"select" => "select",
            b"filter" => "filter",
            _ => return,
        };
        if select.arguments().is_some() {
            return;
        }
        let (Some(selector), Some(end)) = (select.message_loc(), map_end(node, cx)) else {
            return;
        };
        let start = selector.start_offset();
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end - 1),
            message: format!("Use `filter_map` instead of `{method}.map`."),
            correction: None,
        });
    }
}

/// The end of the `map` that is the parent of `select`, or of the `block`
/// that is its parent, in RuboCop's AST. As RuboCop only looks at parents,
/// `select` may also be an argument of `map`, or the whole body of a block
/// that `map` is called on; and when the `map` is the whole body of a block,
/// the end is that block's.
fn map_end<'pr>(select: &Node<'pr>, cx: &NodeContext<'_, 'pr>) -> Option<usize> {
    let mut ancestors = cx.ancestors();
    let parent = match parent(select, &mut ancestors)? {
        Parent::Block(block) => above(block, &mut ancestors)?,
        call => call,
    };
    let Parent::Call(map) = parent else {
        return None;
    };
    if ast::call_or_getter(map)?.name.as_slice() != b"map" {
        return None;
    }
    // The parent of a compound assignment's getter is the assignment.
    if map.as_call_node().is_some()
        && let Some(Parent::Block(block)) = self::parent(map, &mut ancestors)
    {
        return Some(block.location().end_offset());
    }
    Some(ast::call_or_getter_end(map))
}

/// A `send` or `csend`, or a `block`, in RuboCop's AST. The `block` is the
/// call that has the literal block, or a lambda.
enum Parent<'a, 'pr> {
    Call(&'a Node<'pr>),
    Block(&'a Node<'pr>),
}

/// The parent of a call's `send`: its literal block, or the node above it.
/// `ancestors` are left after that node.
fn parent<'a, 'pr: 'a>(
    call: &'a Node<'pr>,
    ancestors: &mut impl Iterator<Item = &'a Node<'pr>>,
) -> Option<Parent<'a, 'pr>> {
    match call.as_call_node()?.block().and_then(|b| b.as_block_node()) {
        Some(block) => {
            ast::plain_block_parameters(block.parameters()).then_some(Parent::Block(call))
        }
        None => above(call, ancestors),
    }
}

/// The parent of a node: the call it is the receiver or an argument of, or
/// the block it is the whole body of.
fn above<'a, 'pr: 'a>(
    node: &Node<'pr>,
    ancestors: &mut impl Iterator<Item = &'a Node<'pr>>,
) -> Option<Parent<'a, 'pr>> {
    let mut parent = ancestors.next()?;
    if let Some(statements) = parent.as_statements_node() {
        if statements.body().len() != 1 {
            return None;
        }
        parent = ancestors.next()?;
        let parameters = match parent {
            Node::LambdaNode { .. } => parent.as_lambda_node()?.parameters(),
            Node::BlockNode { .. } => {
                let block = parent.as_block_node()?;
                parent = ancestors.next()?;
                block.parameters()
            }
            _ => return None,
        };
        return ast::plain_block_parameters(parameters).then_some(Parent::Block(parent));
    }
    if parent.as_arguments_node().is_some() {
        parent = ancestors.next()?;
    }
    // The value of a compound assignment is not below its getter.
    let below = match ast::compound_call_getter(parent) {
        Some(getter) => getter
            .receiver
            .is_some_and(|r| r.location().start_offset() == node.location().start_offset()),
        None => parent.as_call_node().is_some(),
    };
    below.then_some(Parent::Call(parent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::correction_offenses;

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&SelectMap, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn reports_map_on_select() {
        // Ported from rubocop-performance's select_map_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, method, col, end_line) in [
            ("ary.select(&:present?).map(&:to_i)", "select", 5, 1),
            ("ary&.select(&:present?)&.map(&:to_i)", "select", 6, 1),
            ("ary.filter(&:present?).map(&:to_i)", "filter", 5, 1),
            ("ary&.select(&:present?).map(&:to_i)", "select", 6, 1),
            ("ary&.filter(&:present?).map(&:to_i)", "filter", 6, 1),
            (
                "ary.select { |o| o.present? }.map { |o| o.to_i }",
                "select",
                5,
                1,
            ),
            (
                "ary&.select { |o| o.present? }&.map { |o| o.to_i }",
                "select",
                6,
                1,
            ),
            ("ary.select { |o| o.present? }.map(&:to_i)", "select", 5, 1),
            ("ary.select(&:present?).map { |o| o.to_i }", "select", 5, 1),
            (
                "ary.do_something.select(&:present?).map(&:to_i).max",
                "select",
                18,
                1,
            ),
            ("select(&:present?).map(&:to_i)", "select", 1, 1),
            // Also: no block at all, the end of a literal block but not of a
            // numbered one, and the getter of a compound assignment.
            ("ary.select.map", "select", 5, 1),
            ("ary.select(&a).map do |o|\n  o\nend", "select", 5, 3),
            ("ary.select(&a).map do\n  _1\nend", "select", 5, 1),
            ("ary.select(&a).map +=\n  1", "select", 5, 1),
            // Whatever has `select`, or a block that is its parent, below a
            // `map`; a `map` that is the body of a block ends with that.
            ("ary.map(ary.select(&a),\n  1)", "select", 13, 2),
            ("foo { ary.select }.map", "select", 11, 1),
            ("ary.map(foo { select })", "select", 15, 1),
            ("foo do\n  ary.select(&a).map(&b)\nend", "select", 7, 3),
            ("-> do\n  ary.select(&a).map(&b)\nend", "select", 7, 3),
            ("foo do\n  it.select(&a).map(&b)\nend", "select", 6, 2),
            ("foo do\n  ary.select(&a).map(&b)\n  x\nend", "select", 7, 2),
        ] {
            let line = if source.contains("do\n  ary") || source.contains("do\n  it.s") {
                2
            } else {
                1
            };
            let message = format!("Use `filter_map` instead of `{method}.map`.");
            assert_eq!(
                found(&format!("{source}\n")),
                [(line, col, end_line, message)],
                "{source}"
            );
        }
    }

    #[test]
    fn accepts_other_chains() {
        // Ported from rubocop-performance's select_map_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "ary.filter_map { |o| o.to_i if o.present? }",
            "ary.select(&:present?)",
            "ary.do_something.select(key: value).map(&:to_i)",
            "ret = select",
            "ary.do_something.select(&:present?).stranger.map(&:to_i).max",
            "ary.select { |o| o.present? }.stranger.map { |o| o.to_i }",
            "ary.map(&:to_i).compact",
            // Also: a numbered or `it` block, parentheses, and the value of a
            // compound assignment.
            "ary.select { _1 }.map(&:to_i)",
            "ary.select { it }.map(&:to_i)",
            "(ary.select(&a)).map(&:to_i)",
            "ary.map += ary.select(&a)",
            "ary.select(1, &a).map(&:to_i)",
            "ary.map(*select)",
            "ary.map(&select)",
            "foo { x; select }.map",
            "foo { select { |a| a } }.bar",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
