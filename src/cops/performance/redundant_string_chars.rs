//! `Performance/RedundantStringChars`: a character or a slice of
//! `str.chars` (`str.chars.first`, `str.chars[0..2]`), or its size, which the
//! string gives itself (`str[0]`, `str[0..2].chars`). Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct RedundantStringChars;

impl Cop for RedundantStringChars {
    fn name(&self) -> &'static str {
        "Performance/RedundantStringChars"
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
                | Node::IndexOperatorWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send $(send !nil? :chars) $_ $...)`; also the getter of a compound
        // assignment (`x.chars[0] ||= 1`), which Prism fuses into the write.
        let (receiver, name, args, safe_navigation, end) = if let Some(call) = node.as_call_node() {
            (
                call.receiver(),
                call.name().as_slice(),
                ast::call_arguments(&call),
                call.is_safe_navigation(),
                ast::source_end(node),
            )
        } else if let Some(getter) = ast::compound_call_getter(node)
            && let Some(selector) = getter.message_loc
        {
            (
                getter.receiver,
                getter.name.as_slice(),
                Vec::new(),
                getter.safe_navigation,
                selector.end_offset(),
            )
        } else if let Some(getter) = ast::compound_index_getter(node) {
            (
                Some(getter.receiver),
                b"[]".as_slice(),
                getter.arguments,
                getter.safe_navigation,
                getter.closing_end,
            )
        } else {
            return;
        };
        if safe_navigation || args.len() == 2 {
            return;
        }
        let Some(chars_node) = receiver else {
            return;
        };
        let Some(chars) = chars_node.as_call_node() else {
            return;
        };
        if chars.name().as_slice() != b"chars"
            || chars.receiver().is_none()
            || chars.is_safe_navigation()
            || !ast::call_arguments(&chars).is_empty()
            || ast::has_literal_block(&chars_node)
        {
            return;
        }
        let source = |node: &Node<'pr>| node.location().as_slice();
        let all = args.iter().map(source).collect::<Vec<_>>().join(&b", "[..]);
        let good = match (name, args.first()) {
            (b"[]" | b"first", Some(range)) if range.as_range_node().is_some() => {
                [b"[", &all[..], b"].chars"].concat()
            }
            (b"[]", Some(index)) => [b"[", source(index), b"]"].concat(),
            (b"[]" | b"first", None) => b"[0]".to_vec(),
            (b"first" | b"take", Some(count)) => [b"[0...", source(count), b"].chars"].concat(),
            (b"slice", _) => [b"[", &all[..], b"].chars"].concat(),
            (b"last", None) => b"[-1]".to_vec(),
            (b"length" | b"size" | b"empty?", _) => [b".", name].concat(),
            // RuboCop's `take` without an argument raises.
            _ => return,
        };
        let bad = match name {
            b"[]" => [b"chars[", &all[..], b"]"].concat(),
            _ if args.is_empty() => [b"chars.", name].concat(),
            _ => [b"chars.", name, b"(", &all, b")"].concat(),
        };
        let (Some(selector), Some(dot)) = (chars.message_loc(), chars.call_operator_loc()) else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end - 1),
            message: format!(
                "Use `{}` instead of `{}`.",
                file.reference_source(&good),
                file.reference_source(&bad)
            ),
            // `None` where the arguments are not UTF-8.
            correction: String::from_utf8(good)
                .ok()
                .filter(|_| cx.corrections_requested())
                .map(|replacement| Correction {
                    range: dot.start_offset()..end,
                    replacement,
                }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&RedundantStringChars, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_the_string_instead_of_its_chars() {
        // Ported from rubocop-performance's redundant_string_chars_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (bad, good) in [
            ("chars[0..2]", "[0..2].chars"),
            ("chars.slice(0..2)", "[0..2].chars"),
            ("chars.first", "[0]"),
            ("chars[0]", "[0]"),
            ("chars[42]", "[42]"),
            ("chars.first(2)", "[0...2].chars"),
            ("chars.last", "[-1]"),
            ("chars.take(2)", "[0...2].chars"),
            ("chars.length", ".length"),
            ("chars.size", ".size"),
            ("chars.empty?", ".empty?"),
            // Also: other numbers of arguments, and arguments RuboCop does
            // not look at.
            ("chars[]", "[0]"),
            ("chars[1, 2, 3]", "[1]"),
            ("chars.slice(1)", "[1].chars"),
            ("chars.slice(1, 2, 3)", "[1, 2, 3].chars"),
            ("chars.first(1..)", "[1..].chars"),
            ("chars.size(1)", ".size"),
            ("chars.first(1, 2, 3)", "[0...1].chars"),
        ] {
            let source = format!("str.{bad}\n");
            let message = format!("Use `{good}` instead of `{bad}`.");
            assert_eq!(found(&source), [(1, 5, message)], "{bad}");
            assert_correction(&RedundantStringChars, &source, &format!("str{good}\n"));
        }
        // The getter of a compound assignment is a send, too.
        for (before, after) in [
            ("s.chars[0] ||= 1\n", "s[0] ||= 1\n"),
            ("s.chars.first += 1\n", "s[0] += 1\n"),
        ] {
            assert_correction(&RedundantStringChars, before, after);
        }
    }

    #[test]
    fn leaves_other_calls_alone() {
        // Ported from rubocop-performance's redundant_string_chars_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "str.chars.last(2)",
            "str.chars.drop(2)",
            "str.chars[0, 2]",
            "str.chars.max",
            "chars.size",
            // Also: `&.`, arguments and a block of `chars`, a write, and a
            // `take` that RuboCop raises on.
            "str&.chars.first",
            "str.chars&.first",
            "str.chars(1).first",
            "str.chars { }.first",
            "str.chars[0] = 1",
            "str.chars.take",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
