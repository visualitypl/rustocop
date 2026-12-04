//! `Performance/UnfreezeString`: `String.new`, `String.new('…')` and (up to
//! Ruby 3.2) `'…'.dup` are `+'…'`. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_str, policy::RubyVersion},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use unary plus to get an unfrozen string literal.";

#[derive(Default)]
pub struct UnfreezeString;

impl Cop for UnfreezeString {
    fn name(&self) -> &'static str {
        "Performance/UnfreezeString"
    }

    // `SafeAutoCorrect: false`: `String.new` is binary, `+''` is not.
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
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.is_safe_navigation() {
            return;
        }
        let Some(receiver) = call.receiver() else {
            return;
        };
        let arguments = ast::call_arguments(&call);
        let string = |n: &Node<'_>| {
            is_str(n, file)
                || matches!(
                    n,
                    Node::StringNode { .. } | Node::InterpolatedStringNode { .. }
                )
        };
        // `(send {str dstr} :dup)` up to Ruby 3.2, or `(send (const nil?
        // :String) :new {str dstr})`, or without an argument.
        let value = match (call.name().as_slice(), &arguments[..]) {
            (b"dup", []) if string(&receiver) && file.ruby_version() <= RubyVersion(3, 2) => {
                &receiver
            }
            (b"new", rest)
                if receiver
                    .as_constant_read_node()
                    .is_some_and(|c| c.name().as_slice() == b"String") =>
            {
                match rest {
                    [] => {
                        return self.report(node, None, cx, file, out);
                    }
                    [argument] if string(argument) => argument,
                    _ => return,
                }
            }
            _ => return,
        };
        self.report(node, Some(value), cx, file, out);
    }
}

impl UnfreezeString {
    fn report(
        &self,
        node: &Node<'_>,
        value: Option<&Node<'_>>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let range = node.location().start_offset()..ast::source_end(node);
        let correction = cx
            .corrections_requested()
            .then(|| {
                let value = match value {
                    Some(v) => std::str::from_utf8(
                        &file.bytes[v.location().start_offset()..v.location().end_offset()],
                    )
                    .ok()?,
                    None => "''",
                };
                let replacement = if parent_is_send(node, cx) {
                    format!("(+{value})")
                } else {
                    format!("+{value}")
                };
                Some(Correction {
                    range: range.clone(),
                    replacement,
                })
            })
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

/// `node.parent&.send_type?`: the node is the receiver or an argument of a
/// `send` (not a `csend`, a literal block's body or `/re/ =~ x`'s
/// `match_with_lvasgn`), compound assignments' synthetic sends included.
fn parent_is_send(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    // A literal block on the node is its parent.
    if ast::has_literal_block(node) {
        return false;
    }
    let Some(parent) = cx.ancestors().find(|p| p.as_arguments_node().is_none()) else {
        return false;
    };
    ast::is_send_parent(parent, node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&UnfreezeString, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn rewrites_string_new_and_dup() {
        // Ported from rubocop-performance's unfreeze_string_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("String.new\n", "+''\n"),
            ("String.new('')\n", "+''\n"),
            ("String.new('foo')\n", "+'foo'\n"),
            (
                "String.new('foo').force_encoding(Encoding::ASCII)\n",
                "(+'foo').force_encoding(Encoding::ASCII)\n",
            ),
            // Also: an argument of a send; not of a `csend`.
            ("foo(String.new)\n", "foo((+''))\n"),
            ("a&.b = String.new\n", "a&.b = +''\n"),
            ("a&.b(String.new)\n", "a&.b(+'')\n"),
            ("x = String.new\n", "x = +''\n"),
            // A compound assignment's receiver and indices are under a send,
            // its value is not.
            ("String.new.a += 1\n", "(+'').a += 1\n"),
            ("a[String.new] ||= 1\n", "a[(+'')] ||= 1\n"),
            ("a[0] += String.new\n", "a[0] += +''\n"),
        ] {
            assert_eq!(
                found(before),
                [(
                    1,
                    before.find("String").or(before.find(['"', '<'])).unwrap() as u32 + 1
                )],
                "{before}"
            );
            assert_correction(&UnfreezeString, before, after);
        }
    }

    #[test]
    fn dup_up_to_ruby_3_2() {
        // Ported from rubocop-performance's unfreeze_string_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        let at = |version, source: &str| {
            crate::pipeline::lint_str_at(version, &[&UnfreezeString], source)
                .iter()
                .map(|o| (o.line, o.col))
                .collect::<Vec<_>>()
        };
        for source in [
            "\"\".dup\n",
            "\"foo\".dup\n",
            "<<TEXT.dup\n  foo\n  bar\nTEXT\n",
            "\"foo#{bar}baz\".dup\n",
        ] {
            assert_eq!(at(RubyVersion(3, 2), source), [(1, 1)], "{source}");
            assert!(at(RubyVersion(3, 3), source).is_empty(), "{source}");
        }
    }

    #[test]
    fn accepts_unary_plus_and_other_calls() {
        for source in [
            "+\"\"\n",
            "+\"foobar\"\n",
            "String.new(capacity: 100)\n",
            "::String.new\n",
            "String.new(x)\n",
            "String.new('a', 'b')\n",
            "''&.dup\n",
            "x.dup\n",
            "`a`.dup\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
