//! `Performance/RedundantSortBlock`: `sort { |a, b| a <=> b }` is `sort`.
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
pub struct RedundantSortBlock;

impl Cop for RedundantSortBlock {
    fn name(&self) -> &'static str {
        "Performance/RedundantSortBlock"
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
        let Some((_, range)) = sort_with_block(node, false) else {
            return;
        };
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: "Use `sort` without block.".to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range,
                replacement: "sort".to_owned(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn drops_a_block_that_compares_in_order() {
        // Ported from rubocop-performance's redundant_sort_block_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("array.sort { |a, b| a <=> b }", "array.sort"),
            ("array&.sort { |a, b| a <=> b }", "array&.sort"),
            ("array.sort { _1 <=> _2 }", "array.sort"),
            ("array&.sort { _1 <=> _2 }", "array&.sort"),
            // Also: other spellings, and two parameters of one name.
            (
                "array.sort() do |a, b,|\n  a.<=>(b) # x\nend.first",
                "array.sort.first",
            ),
            ("sort { |a, b| a <=> b }", "sort"),
            ("array.sort { |_, _| _ <=> _ }", "array.sort"),
        ] {
            let source = format!("{before}\n");
            let offenses = correction_offenses(&RedundantSortBlock, &source);
            let [offense] = &offenses[..] else {
                panic!("{source}: {offenses:?}");
            };
            let col = before.find("sort").unwrap() + 1;
            assert_eq!((offense.line, offense.col as usize), (1, col), "{source}");
            assert_eq!(offense.message, "Use `sort` without block.");
            assert_correction(&RedundantSortBlock, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn accepts_other_blocks() {
        // Ported from rubocop-performance's redundant_sort_block_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "array.sort { |a, b| b <=> a }",
            "array.sort { |a, b| a.x <=> b.x }",
            "array.sort",
            "array.sort { _2 <=> _1 }",
            "array.sort { _1.x <=> _2.x }",
            // Also: other parameters, bodies and calls.
            "array.sort { |a, b, c| a <=> b }",
            "array.sort { |a, b; c| a <=> b }",
            "array.sort { |a, b = 1| a <=> b }",
            "array.sort { |a, (b)| a <=> b }",
            "array.sort { |a, b| (a <=> b) }",
            "array.sort { |a, b| x; a <=> b }",
            "array.sort { |a, b| a&.<=>(b) }",
            "array.sort { |a, b| a.<=>(b) { } }",
            "array.sort { |a, b| }",
            "array.sort { _1 <=> _2 + _3 }",
            "array.sort { it <=> it }",
            "array.sort(1) { |a, b| a <=> b }",
            "array.sort! { |a, b| a <=> b }",
        ] {
            let offenses = correction_offenses(&RedundantSortBlock, &format!("{source}\n"));
            assert!(offenses.is_empty(), "{source}");
        }
    }
}
