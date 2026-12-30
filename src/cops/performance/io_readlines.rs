//! `Performance/IoReadlines`: `readlines.map` loads a whole file where
//! `each_line.map` reads it line by line. Ported from rubocop-performance
//! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::ENUMERABLE_METHODS;
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct IoReadlines;

impl Cop for IoReadlines {
    fn name(&self) -> &'static str {
        "Performance/IoReadlines"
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
        // `$(send $(send (const nil? {:IO :File}) :readlines ...) _)` or
        // `$(send $(send ${nil? !const_type?} :readlines ...) _ ...)`; also
        // the getter of a compound assignment (`x.readlines.first ||= y`),
        // which Prism fuses into the write.
        let call = node.as_call_node();
        let (name, receiver, selector, dot) = if let Some(call) = &call {
            if call.is_safe_navigation() {
                return;
            }
            (
                call.name(),
                call.receiver(),
                call.message_loc(),
                call.call_operator_loc(),
            )
        } else if let Some(getter) = ast::compound_call_getter(node) {
            if getter.safe_navigation {
                return;
            }
            (
                getter.name,
                getter.receiver,
                getter.message_loc,
                getter.call_operator_loc,
            )
        } else {
            return;
        };
        let Some(readlines) = receiver
            .filter(|r| !ast::has_literal_block(r))
            .and_then(|r| r.as_call_node())
        else {
            return;
        };
        if readlines.name().as_slice() != b"readlines" || readlines.is_safe_navigation() {
            return;
        }
        let Some(&name) = (ENUMERABLE_METHODS.iter()).find(|m| m.as_bytes() == name.as_slice())
        else {
            return;
        };
        let io = readlines.receiver();
        if io.as_ref().is_some_and(ast::is_const) {
            let on_class = io
                .as_ref()
                .and_then(|io| io.as_constant_read_node())
                .is_some_and(|c| matches!(c.name().as_slice(), b"IO" | b"File"));
            let arguments = call.as_ref().map_or(0, |c| ast::call_arguments(c).len());
            if !on_class || arguments > 0 {
                return;
            }
        }
        let (Some(readlines_selector), Some(selector), Some(dot)) =
            (readlines.message_loc(), selector, dot)
        else {
            return;
        };
        let start = readlines_selector.start_offset();
        // `IO.readlines` and a bare `readlines` have no correction.
        let correct = cx.corrections_requested() && io.is_some_and(|io| !ast::is_const(&io));
        let correction = correct
            .then(|| {
                // `each` goes with its arguments, a block argument too.
                let end = match (name, &call) {
                    ("each", Some(_)) => ast::source_end(node),
                    ("each", None) => selector.end_offset(),
                    _ => dot.start_offset(),
                };
                let arguments: Option<Vec<_>> = ast::call_arguments(&readlines)
                    .iter()
                    .map(|argument| file.node_text(argument))
                    .collect();
                let arguments = arguments?;
                Some(Correction {
                    range: start..end,
                    replacement: if arguments.is_empty() {
                        "each_line".to_owned()
                    } else {
                        format!("each_line({})", arguments.join(", "))
                    },
                })
            })
            .flatten();
        let good = match name {
            "each" => "each_line".to_owned(),
            _ => format!("each_line.{name}"),
        };
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(selector.start_offset()),
            message: format!("Use `{good}` instead of `readlines.{name}`."),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&IoReadlines, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn reports_readlines_with_an_enumerable_method() {
        // Ported from rubocop-performance's io_readlines_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, col, good, bad) in [
            (
                "File.readlines('testfile').map { |l| l.size }",
                6,
                "each_line.map",
                "map",
            ),
            (
                "IO.readlines('testfile').map { |l| l.size }",
                4,
                "each_line.map",
                "map",
            ),
            (
                "IO.readlines('testfile').each { |l| puts l }",
                4,
                "each_line",
                "each",
            ),
            // Also: no receiver.
            (
                "readlines.sort_by(&:size)",
                1,
                "each_line.sort_by",
                "sort_by",
            ),
        ] {
            let source = format!("{source}\n");
            let message = format!("Use `{good}` instead of `readlines.{bad}`.");
            assert_eq!(found(&source), [(1, col, 1, message)], "{source}");
            let offenses = correction_offenses(&IoReadlines, &source);
            assert!(offenses[0].correction.is_none(), "{source}");
        }
    }

    #[test]
    fn rewrites_readlines_on_an_instance() {
        // Ported from rubocop-performance's io_readlines_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            (
                "file.readlines(10).map { |l| l.size }",
                "file.each_line(10).map { |l| l.size }",
            ),
            (
                "file.readlines(10).each { |l| puts l }",
                "file.each_line(10) { |l| puts l }",
            ),
            // Also: `each` loses its arguments, and what is before the dot of
            // another method goes.
            ("file.readlines.each(&block)", "file.each_line"),
            ("file.readlines.each(1) { }", "file.each_line { }"),
            (
                "file.readlines(1,\n  chomp: true) # c\n  .first(2)",
                "file.each_line(1, chomp: true).first(2)",
            ),
            ("file.readlines(&b).to_a", "file.each_line(&b).to_a"),
            ("file.readlines.first ||= 1", "file.each_line.first ||= 1"),
        ] {
            let before = format!("{before}\n");
            assert_eq!(found(&before).len(), 1, "{before}");
            assert_correction(&IoReadlines, &before, &format!("{after}\n"));
        }
        assert_eq!(found("file.readlines\n  .to_a\n")[0].2, 2);
    }

    #[test]
    fn accepts_other_calls() {
        // Ported from rubocop-performance's io_readlines_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "File.readlines('testfile').not_enumerable_method",
            "file.readlines.not_enumerable_method",
            // Also: arguments on a class, other constants, `&.`, a block.
            "File.readlines(f).first(1)",
            "File.readlines(f).map(&:size)",
            "::File.readlines(f).to_a",
            "Foo.readlines.map { }",
            "file&.readlines.to_a",
            "file.readlines&.to_a",
            "file.readlines { }.to_a",
            "file.readlines",
        ] {
            let source = format!("{source}\n");
            assert!(found(&source).is_empty(), "{source}");
        }
    }
}
