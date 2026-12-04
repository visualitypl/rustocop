//! `Performance/MapCompact`: `map(&:foo).compact` and `map { … }.compact`
//! are `filter_map`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_basic_literal},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `filter_map` instead.";

#[derive(Default)]
pub struct MapCompact;

impl Cop for MapCompact {
    fn name(&self) -> &'static str {
        "Performance/MapCompact"
    }

    // `Safe: false`: `filter_map` drops `false` too.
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
        // `(call $(call _ {:map :collect} (block_pass (sym _))) _)` or
        // `(call (block $(call _ {:map :collect}) (args ...) _) _)`.
        let Some(compact) = node.as_call_node() else {
            return;
        };
        if compact.name().as_slice() != b"compact" || !ast::call_arguments(&compact).is_empty() {
            return;
        }
        let Some(map_node) = compact.receiver() else {
            return;
        };
        let Some(map) = map_node.as_call_node() else {
            return;
        };
        if !matches!(map.name().as_slice(), b"map" | b"collect") || map.arguments().is_some() {
            return;
        }
        match map.block() {
            Some(Node::BlockArgumentNode { .. }) => {
                let block = map.block().unwrap();
                let symbol = block.as_block_argument_node().unwrap().expression();
                if !symbol
                    .is_some_and(|s| s.as_symbol_node().is_some() && is_basic_literal(&s, file))
                {
                    return;
                }
            }
            Some(Node::BlockNode { .. }) => {
                let block = map.block().unwrap();
                if !ast::plain_block_parameters(block.as_block_node().unwrap().parameters()) {
                    return;
                }
            }
            _ => return,
        }
        let (Some(map_selector), Some(compact_selector)) =
            (map.message_loc(), compact.message_loc())
        else {
            return;
        };
        let range = map_selector.start_offset()..compact_selector.end_offset();
        let correction = cx
            .corrections_requested()
            .then(|| self.correction(node, &compact, &map_selector, &compact_selector, cx, file))
            .flatten();
        let (line, col) = file.line_col(range.start);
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

impl MapCompact {
    /// `map` becomes `filter_map`; `.compact` goes, or its whole line when
    /// the chain goes on with a `.` call on a later line
    /// (`remove_compact_method`).
    fn correction(
        &self,
        node: &Node<'_>,
        compact: &ruby_prism::CallNode<'_>,
        map_selector: &ruby_prism::Location<'_>,
        compact_selector: &ruby_prism::Location<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
    ) -> Option<Correction> {
        let mut edits = vec![(
            map_selector.start_offset()..map_selector.end_offset(),
            "filter_map".to_owned(),
        )];
        let start = node.location().start_offset();
        let end = ast::source_end(node);
        let multiline = file.line_of(start) != file.line_of(end.saturating_sub(1).max(start));
        let compact_line = file.line_of(compact_selector.start_offset());
        // The last line of the parent in RuboCop's AST if it is a call with a
        // selector, called with `.`: past an `ArgumentsNode`, a call, or the
        // getter of a compound assignment or an assignment target that
        // `compact` is the receiver of. A literal block on `compact` is the
        // parent instead.
        let parent_line = if ast::has_literal_block(node) {
            None
        } else {
            cx.ancestors()
                .find(|a| a.as_arguments_node().is_none())
                .and_then(|a| {
                    let (receiver, selector, dot) = if let Some(c) = a.as_call_node() {
                        (None, c.message_loc(), c.call_operator_loc())
                    } else if let Some(g) = ast::compound_call_getter(a) {
                        (g.receiver, g.message_loc, g.call_operator_loc)
                    } else {
                        let t = a.as_call_target_node()?;
                        (
                            Some(t.receiver()),
                            Some(t.message_loc()),
                            Some(t.call_operator_loc()),
                        )
                    };
                    if !dot.is_some_and(|dot| dot.as_slice() == b".") {
                        return None;
                    }
                    let selector = selector?;
                    // A getter runs from its receiver to its selector.
                    let end = match receiver {
                        None => ast::source_end(a),
                        Some(r) if r.location().start_offset() == start => selector.end_offset(),
                        Some(_) => return None,
                    };
                    Some(file.line_of(end.saturating_sub(1)))
                })
        };
        let whole_line = multiline
            && file.line_of(map_selector.start_offset()) != compact_line
            && parent_line.is_some_and(|line| line != compact_line);
        if whole_line {
            // `range_by_whole_lines(…, include_final_newline: true)`.
            let line_start = file.bytes[..compact_selector.start_offset()]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1);
            let line_end = file.bytes[compact_selector.end_offset()..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(file.bytes.len(), |i| compact_selector.end_offset() + i + 1);
            edits.push((line_start..line_end, String::new()));
        } else {
            let dot = compact.call_operator_loc()?;
            edits.push((dot.start_offset()..dot.end_offset(), String::new()));
            edits.push((
                compact_selector.start_offset()..compact_selector.end_offset(),
                String::new(),
            ));
        }
        Correction::from_edits(&file.bytes, edits)
    }
}

#[cfg(test)]
mod tests;
