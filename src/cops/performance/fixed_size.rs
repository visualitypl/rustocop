//! `Performance/FixedSize`: `size`, `length` or `count` of a string, symbol,
//! array or hash literal whose size is fixed, outside constants and blocks.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, lint::reference_basic_literal::is_basic_literal},
    offense::Offense,
    source::SourceFile,
};

const MSG: &str = "Do not compute the size of statically sized objects.";

#[derive(Default)]
pub struct FixedSize;

impl Cop for FixedSize {
    fn name(&self) -> &'static str {
        "Performance/FixedSize"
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
        // `(call ${array hash str sym} {:count :length :size} $...)`; also the
        // getter of a compound assignment (`'a'.size += 1`), which Prism
        // fuses into the write.
        let (receiver, end) = if let Some(call) = node.as_call_node() {
            if !counter(call.name().as_slice()) {
                return;
            }
            // A literal block is the send's parent in RuboCop's AST; a block
            // argument is its argument.
            let block_pass = match call.block() {
                Some(block) if block.as_block_node().is_some() => return,
                block => block.is_some(),
            };
            // `allowed_argument?`: the first argument, if any, is a `str`.
            match call.arguments().and_then(|a| a.arguments().iter().next()) {
                Some(first) if !is_str(&first, file) => return,
                None if block_pass => return,
                _ => {}
            }
            (call.receiver(), node.location().end_offset())
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            if !counter(getter.name.as_slice()) {
                return;
            }
            (getter.receiver, selector.end_offset())
        } else {
            return;
        };
        if !receiver.is_some_and(|r| fixed_size(&r, file)) {
            return;
        }
        // `allowed_parent?`: inside a constant assignment or any block.
        let children = std::iter::once(node).chain(cx.ancestors());
        if cx.ancestors().zip(children).any(|(parent, child)| {
            matches!(
                parent,
                Node::ConstantWriteNode { .. }
                    | Node::ConstantPathWriteNode { .. }
                    | Node::ConstantPathTargetNode { .. }
                    | Node::LambdaNode { .. }
            ) || ast::has_literal_block(parent)
                // The scope's `casgn` in `A::B ||= 1`: the target, not the value.
                || ast::constant_path_write_target(parent).is_some_and(|target| {
                    target.location().start_offset() == child.location().start_offset()
                })
        }) {
            return;
        }
        let start = node.location().start_offset();
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            message: MSG.to_owned(),
            correction: None,
        });
    }
}

fn counter(name: &[u8]) -> bool {
    matches!(name, b"count" | b"length" | b"size")
}

/// An `array` without a splat, a `hash` without a double splat, a `str` or a
/// `sym` in RuboCop's AST. An anonymous `*` or `**` is forwarded
/// (`forwarded_restarg`), not a splat.
fn fixed_size(node: &Node<'_>, file: &SourceFile) -> bool {
    if let Some(array) = node.as_array_node() {
        return !array
            .elements()
            .iter()
            .any(|e| e.as_splat_node().is_some_and(|s| s.expression().is_some()));
    }
    if let Some(hash) = node.as_hash_node() {
        return !hash
            .elements()
            .iter()
            .any(|e| e.as_assoc_splat_node().is_some_and(|s| s.value().is_some()));
    }
    is_str(node, file) || node.as_symbol_node().is_some() && is_basic_literal(node, file)
}

/// A `str` in RuboCop's AST: a string literal without interpolation that the
/// parser adapter does not split into parts, or `__FILE__`.
fn is_str(node: &Node<'_>, file: &SourceFile) -> bool {
    match node {
        Node::StringNode { .. } | Node::InterpolatedStringNode { .. } => {
            is_basic_literal(node, file)
        }
        Node::SourceFileNode { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::correction_offenses;

    fn found(source: &str) -> Vec<(u32, u32, u32)> {
        correction_offenses(&FixedSize, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col, o.end_line)
            })
            .collect()
    }

    #[test]
    fn reports_the_size_of_literals() {
        // Ported from rubocop-performance's fixed_size_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for method in ["size", "length", "count"] {
            for receiver in [
                "'a'",
                "\"a\"",
                "%q(a)",
                "%Q(a)",
                "%(a)",
                ":foo",
                ":'foo-bar'",
                "%s(foo-bar)",
                "[1, 2, foo]",
                "%w(1, 2, foo)",
                "%W(1, 2, foo)",
                "{a: 1, b: 2}",
                // Also in RuboCop's AST: a character, `__FILE__`, a one-line
                // heredoc, an interpolated array element.
                "?a",
                "__FILE__",
                "%W(#{a} b)",
            ] {
                for dot in [".", "&."] {
                    let source = format!("{receiver}{dot}{method}\n");
                    assert_eq!(found(&source), [(1, 1, 1)], "{source}");
                }
            }
        }
        for source in [
            "\"foo\".count('o')\n",
            "[1, 2, 3].count('o')\n",
            "{a: 1, b: 2}.count('o')\n",
            "'a'.count('o', x)\n",
            "'a'.count(?o)\n",
            "'a'.size(__FILE__)\n",
            "def m = 'a'.size\n",
            "'a'.size += 1\n",
            "'a'&.length ||= 1\n",
            "X ||= 'a'.size\n",
            "X += 'a'.size\n",
            "X, Y = 'a'.size, 1\n",
            "A::B ||= ('a'.size)::C\n",
            "A::B += 'a'.size\n",
            "<<~A.size\n  a\nA\n",
            "x = 'abc'.count(<<~A)\n  a\nA\n",
        ] {
            assert_eq!(found(source).len(), 1, "{source}");
        }
        assert_eq!(found("[1,\n 2].size\n"), [(1, 1, 2)]);
        assert_eq!(found("foo('a'.size)\n"), [(1, 5, 1)]);
    }

    #[test]
    fn accepts_sizes_that_vary_or_are_allowed() {
        // Ported from rubocop-performance's fixed_size_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for method in ["size", "length", "count"] {
            for source in [
                "\"#{foo}\".M",
                "%Q(#{foo}).M",
                "%(#{foo}).M",
                ":\"foo-#{bar}\".M",
                "CONST = 'a'.M",
                "CONST = \"a\".M",
                "CONST = %q(a).M + 1 * 20",
                "CONST = :foo.M",
                "CONST = [1, 2, 3].M",
                "CONST = {a: 1, b: 2}.M",
                "foo = \"abc\"\nfoo.M",
                "[1, 2, *foo].M",
                "{a: 1, **foo}.M",
                "foo = [1, 2, 3]\nfoo.M",
                // Also in RuboCop's AST: a `dstr` (a multi-line string, an
                // empty percent string, adjacent strings), parentheses, a
                // namespaced constant, and anything inside any block.
                "'a\nb'.M",
                "%q().M",
                "'a' 'b'.M",
                "('a').M",
                "`a`.M",
                "/a/.M",
                "1.M",
                "<<~A.M\n  a\n  b\nA",
                "Foo::BAR = 'a'.M",
                "foo { 'a'.M }",
                "foo do 'a'.M end",
                "foo { _1; 'a'.M }",
                "-> { 'a'.M }",
                "->(x = 'a'.M) {}",
                "'a'.M.times { }",
                "foo('a'.M) { }",
                "super('a'.M) { }",
                "super { 'a'.M }",
                "foo { 'a'.M += 1 }",
                // The scope of a compound or multiple constant assignment
                // is under a `casgn` too.
                "'a'.M::X ||= 1",
                "'a'.M::X &&= 1",
                "'a'.M::X += 1",
                "'a'.M::X::Y ||= 1",
                "('a'.M)::X ||= 1",
                "'a'.M::X, b = 1, 2",
                "for 'a'.M::X in []; end",
                "begin; rescue => 'a'.M::X; end",
            ] {
                let source = format!("{}\n", source.replace(".M", &format!(".{method}")));
                assert!(found(&source).is_empty(), "{source}");
            }
        }
        for receiver in ["\"foo\"", "[1, 2, 3]", "{a: 1, b: 2}"] {
            for call in [
                "count(bar)",
                "count(@bar)",
                "count { |v| v == 'a' }",
                "count { _1 == 'a' }",
                "count { it == 'a' }",
                "count(&:any?)",
                "count(\"#{x}\")",
                "count(*x)",
                "count(a: 1)",
                "size(1)",
            ] {
                let source = format!("{receiver}.{call}\n");
                assert!(found(&source).is_empty(), "{source}");
            }
        }
    }

    #[test]
    fn anonymous_splats_are_forwarded_not_splats() {
        assert_eq!(found("def m(*) = [*].size\n"), [(1, 12, 1)]);
        assert_eq!(found("def m(**) = {**}.size\n"), [(1, 13, 1)]);
    }
}
