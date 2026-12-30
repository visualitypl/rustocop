//! `Performance/ZipWithoutBlock`: `map { |id| [id] }` is `zip`. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `zip` without a block argument instead.";

#[derive(Default)]
pub struct ZipWithoutBlock;

impl Cop for ZipWithoutBlock {
    fn name(&self) -> &'static str {
        "Performance/ZipWithoutBlock"
    }

    // `Safe: false`: the receiver may be no Enumerable.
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
        // `(block (call !nil? {:map :collect}) (args (arg _)) (array (lvar
        // _)))`, or the same `numblock` or `itblock`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        if !matches!(call.name().as_slice(), b"map" | b"collect")
            || call.receiver().is_none()
            || call.arguments().is_some()
        {
            return;
        }
        let Some(block) = call.block().and_then(|b| b.as_block_node()) else {
            return;
        };
        if !block.parameters().is_some_and(|p| one_parameter(&p)) || !wraps_a_local(block.body()) {
            return;
        }
        let Some(selector) = call.message_loc() else {
            return;
        };
        let range = selector.start_offset()..block.closing_loc().end_offset();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: MSG.to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range,
                replacement: "zip".to_owned(),
            }),
        });
    }
}

/// `(args (arg _))`, `_1` alone, or `it`.
fn one_parameter(parameters: &Node<'_>) -> bool {
    match parameters {
        Node::ItParametersNode { .. } => true,
        Node::NumberedParametersNode { .. } => {
            parameters.as_numbered_parameters_node().unwrap().maximum() == 1
        }
        _ => {
            let Some(parameters) = parameters.as_block_parameters_node() else {
                return false;
            };
            let Some(list) = parameters.parameters() else {
                return false;
            };
            parameters.locals().is_empty()
                && list.requireds().len() == 1
                && (list.requireds().iter()).all(|p| p.as_required_parameter_node().is_some())
                && list.optionals().is_empty()
                // `|a,|` too is one `arg`.
                && (list.rest()).is_none_or(|rest| rest.as_implicit_rest_node().is_some())
                && list.posts().is_empty()
                && list.keywords().is_empty()
                && list.keyword_rest().is_none()
                && list.block().is_none()
        }
    }
}

/// `(array (lvar _))`: any local variable, not only the parameter.
fn wraps_a_local(body: Option<Node<'_>>) -> bool {
    let Some(statements) = body.and_then(|b| b.as_statements_node()) else {
        return false;
    };
    let statements = statements.body();
    let Some(array) = statements.first().and_then(|s| s.as_array_node()) else {
        return false;
    };
    let elements = array.elements();
    statements.len() == 1
        && elements.len() == 1
        && elements.iter().all(|e| {
            matches!(
                e,
                Node::LocalVariableReadNode { .. } | Node::ItLocalVariableReadNode { .. }
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&ZipWithoutBlock, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn rewrites_a_map_to_arrays_of_one_as_zip() {
        // Ported from rubocop-performance's zip_without_block_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after, col) in [
            ("[1, 2, 3].map { |id| [id] }", "[1, 2, 3].zip", 11),
            ("[1, 2, 3].map { |e| [e] }", "[1, 2, 3].zip", 11),
            ("(1..3).map { |x| [x] }", "(1..3).zip", 8),
            ("[1, 2, 3]&.map { |id| [id] }", "[1, 2, 3]&.zip", 12),
            (
                "[nil, tuple].flatten.map { |e| [e] }.call",
                "[nil, tuple].flatten.zip.call",
                22,
            ),
            ("[1, 2, 3].collect { |id| [id] }", "[1, 2, 3].zip", 11),
            ("[1, 2, 3].collect { [_1] }", "[1, 2, 3].zip", 11),
            ("[1, 2, 3].collect { [it] }", "[1, 2, 3].zip", 11),
            ("foo.map { |id| [id] }", "foo.zip", 5),
            // Also: a trailing comma, empty parentheses, another local.
            ("x.map { |a,| [a] }", "x.zip", 3),
            ("x::map() { |a| [a] }", "x::zip", 4),
            ("y = 1; x.map { |a| [y] }", "y = 1; x.zip", 10),
        ] {
            let before = format!("{before}\n");
            assert_eq!(found(&before), [(1, col, 1, MSG.to_owned())], "{before}");
            assert_correction(&ZipWithoutBlock, &before, &format!("{after}\n"));
        }
        for (before, after) in [
            ("(a..b).map do\n  |m| [m]\nend\n", "(a..b).zip\n"),
            ("(a..b)&.map do\n  |m| [m]\nend\n", "(a..b)&.zip\n"),
        ] {
            assert_eq!(found(before)[0].2, 3);
            assert_correction(&ZipWithoutBlock, before, after);
        }
    }

    #[test]
    fn accepts_other_blocks() {
        // Ported from rubocop-performance's zip_without_block_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "[1, 2, 3].map { |id| id }",
            "[1, 2, 3].map { |id| [id, id] }",
            "[1, 2, 3].select { |id| [id] }",
            "[1, 2, 3].map { |id| }",
            "[1, 2, 3].map { |id| [[id]] }",
            "map { |id| [id] }",
            // Also: other parameters and bodies.
            "x.map { |(a)| [a] }",
            "x.map { |a, b| [a] }",
            "x.map { |a, *| [a] }",
            "x.map { |a = 1| [a] }",
            "x.map { |a; b| [a] }",
            "x.map { |*a| [a] }",
            "a = 1; x.map { [a] }",
            "x.map { [_2] }",
            "x.map { |a| [*a] }",
            "x.map { |a| ([a]) }",
            "x.map { |a| y; [a] }",
            "x.map(1) { |a| [a] }",
            "x.map(&:a)",
            "->(a) { [a] }",
        ] {
            let source = format!("{source}\n");
            assert!(found(&source).is_empty(), "{source}");
        }
    }
}
