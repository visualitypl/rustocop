//! `Performance/StringBytesize`: `str.bytes.size` (`length`, `count`), which
//! `str.bytesize` does without the array. Ported from rubocop-performance
//! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `String#bytesize` instead of calculating the size of the bytes array.";

#[derive(Default)]
pub struct StringBytesize;

impl Cop for StringBytesize {
    fn name(&self) -> &'static str {
        "Performance/StringBytesize"
    }

    // `Safe: false`: the receiver may have `bytes` but no `bytesize`.
    fn unsafe_fixes(&self) -> bool {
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
        // `(call (call !{nil? int} :bytes) {:size :length :count})`; also the
        // getter of a compound assignment (`x.bytes.size += 1`), which Prism
        // fuses into the write. A literal block on `count` is not looked at.
        let (receiver, name, end) = if let Some(call) = node.as_call_node() {
            if !ast::call_arguments(&call).is_empty() {
                return;
            }
            (call.receiver(), call.name(), ast::source_end(node))
        } else if let Some(getter) = ast::compound_call_getter(node)
            && let Some(selector) = getter.message_loc
        {
            (getter.receiver, getter.name, selector.end_offset())
        } else {
            return;
        };
        if !matches!(name.as_slice(), b"size" | b"length" | b"count") {
            return;
        }
        let Some(bytes_node) = receiver else {
            return;
        };
        let Some(bytes) = bytes_node.as_call_node() else {
            return;
        };
        if bytes.name().as_slice() != b"bytes"
            || !ast::call_arguments(&bytes).is_empty()
            || ast::has_literal_block(&bytes_node)
            // `__LINE__` is an `int` too.
            || bytes.receiver().is_none_or(|r| {
                ast::integer_literal(&r).is_some() || r.as_source_line_node().is_some()
            })
        {
            return;
        }
        let Some(selector) = bytes.message_loc() else {
            return;
        };
        let range = selector.start_offset()..end;
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end - 1),
            message: MSG.to_owned(),
            correction: cx.corrections_requested().then(|| Correction {
                range,
                replacement: "bytesize".to_owned(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&StringBytesize, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn uses_bytesize_instead_of_the_size_of_the_bytes() {
        // Ported from rubocop-performance's string_bytesize_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("string.bytes.size", "string.bytesize"),
            ("string.bytes.length", "string.bytesize"),
            ("string.bytes.count", "string.bytesize"),
            ("\"foobar\".bytes.count", "\"foobar\".bytesize"),
            ("string&.bytes&.count", "string&.bytesize"),
            ("string&.bytes.count", "string&.bytesize"),
            // Also: a block of `count`, a compound assignment, a float.
            ("s.bytes.count { |b| b > 9 }", "s.bytesize { |b| b > 9 }"),
            ("s.bytes().size()", "s.bytesize"),
            ("s.bytes.size += 1", "s.bytesize += 1"),
            ("1.0.bytes.size", "1.0.bytesize"),
        ] {
            let source = format!("{before}\n");
            let col = before.find("bytes").unwrap() as u32 + 1;
            assert_eq!(found(&source), [(1, col)], "{before}");
            assert_correction(&StringBytesize, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn leaves_other_calls_alone() {
        // Ported from rubocop-performance's string_bytesize_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "string.bytes",
            "bytes.size",
            "3.bytes.size",
            // Also: arguments, a block of `bytes`.
            "-3.bytes.size",
            "__LINE__.bytes.size",
            "string.bytes(1).size",
            "string.bytes.count(1)",
            "string.bytes.count(&:odd?)",
            "string.bytes { }.size",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
