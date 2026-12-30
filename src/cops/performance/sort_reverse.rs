//! `Performance/SortReverse`: `sort { |a, b| b <=> a }` is `sort.reverse`.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use super::sort_block::sort_with_block;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct SortReverse;

impl Cop for SortReverse {
    fn name(&self) -> &'static str {
        "Performance/SortReverse"
    }

    fn safe_fixes(&self) -> bool {
        true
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
        let Some((sort, range)) = sort_with_block(node, true) else {
            return;
        };
        // RuboCop's cop fails on a `sort` without a receiver, and reports
        // nothing.
        let Some(dot) = sort.call_operator_loc() else {
            return;
        };
        let prefer = format!("sort{}reverse", String::from_utf8_lossy(dot.as_slice()));
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: format!("Use `{prefer}` instead."),
            correction: cx.corrections_requested().then_some(Correction {
                range,
                replacement: prefer,
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn rewrites_a_block_that_compares_in_reverse() {
        // Ported from rubocop-performance's sort_reverse_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, prefer, after) in [
            (
                "array.sort { |a, b| b <=> a }",
                "sort.reverse",
                "array.sort.reverse",
            ),
            (
                "array&.sort { |a, b| b <=> a }",
                "sort&.reverse",
                "array&.sort&.reverse",
            ),
            (
                "array.sort { _2 <=> _1 }",
                "sort.reverse",
                "array.sort.reverse",
            ),
            // Also: `::`, and a block over several lines.
            (
                "array::sort do |a, b|\n  b <=> a\nend.first",
                "sort::reverse",
                "array::sort::reverse.first",
            ),
        ] {
            let source = format!("{before}\n");
            let offenses = correction_offenses(&SortReverse, &source);
            let [offense] = &offenses[..] else {
                panic!("{source}: {offenses:?}");
            };
            let col = before.find("sort").unwrap() + 1;
            assert_eq!((offense.line, offense.col as usize), (1, col), "{source}");
            assert_eq!(offense.message, format!("Use `{prefer}` instead."));
            assert_correction(&SortReverse, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn accepts_other_blocks() {
        // Ported from rubocop-performance's sort_reverse_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "array.sort { _1 <=> _2 }",
            "array.sort { _2.x <=> _1.x }",
            "array.sort { |a, b| a <=> b }",
            "array.sort { |a, b| b.x <=> a.x }",
            "array.sort.reverse",
            // Also: no receiver.
            "sort { |a, b| b <=> a }",
        ] {
            let offenses = correction_offenses(&SortReverse, &format!("{source}\n"));
            assert!(offenses.is_empty(), "{source}");
        }
    }
}
