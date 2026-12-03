//! `Performance/CompareWithBlock`: `sort { |a, b| a.foo <=> b.foo }`, which
//! `sort_by(&:foo)` does faster (and `sort!`, `min`, `max`, `minmax`
//! likewise). Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::{CallNode, Node};

use crate::{
    cops::{Cop, NodeContext, ast, lint::reference_basic_literal::is_basic_literal},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct CompareWithBlock;

impl Cop for CompareWithBlock {
    fn name(&self) -> &'static str {
        "Performance/CompareWithBlock"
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
        let Some(call) = node.as_call_node() else {
            return;
        };
        let Some(Found {
            replacement: name,
            method,
            a,
            b,
            key,
            range,
        }) = compare(&call, file)
        else {
            return;
        };
        let compare = String::from_utf8_lossy(call.name().as_slice());
        // The message quotes the key as RuboCop's buffer has it; the
        // correction keeps the file's bytes.
        let spell = |key: &str| {
            (
                format!(" {{ |a| a[{key}] }}"),
                format!("{a}[{key}]"),
                format!("{b}[{key}]"),
            )
        };
        let (instead, str_a, str_b) = match &key {
            Some(key) => spell(&file.reference_source(&file.bytes[key.clone()])),
            None => (
                format!("(&:{method})"),
                format!("{a}.{method}"),
                format!("{b}.{method}"),
            ),
        };
        // A key that is not UTF-8 is not rewritten, rather than written with
        // replacement characters.
        let replacement = match &key {
            Some(key) => std::str::from_utf8(&file.bytes[key.clone()])
                .ok()
                .map(|key| format!("{name} {{ |a| a[{key}] }}")),
            None => Some(format!("{name}{instead}")),
        };
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: format!(
                "Use `{name}{instead}` instead of `{compare} {{ |{a}, {b}| {str_a} <=> {str_b} }}`."
            ),
            correction: replacement
                .filter(|_| cx.corrections_requested())
                .map(|replacement| Correction { range, replacement }),
        });
    }
}

/// A block that compares by one method or key.
struct Found {
    replacement: &'static str,
    /// The compared method.
    method: String,
    /// The block's variables.
    a: String,
    b: String,
    /// The key of `a[key] <=> b[key]`, where `a[key]` spells it.
    key: Option<std::ops::Range<usize>>,
    /// From the selector to the end of the block.
    range: std::ops::Range<usize>,
}

/// `(block $(send _ {:sort :sort! :min :max :minmax}) (args (arg $_a) (arg
/// $_b)) $send)` whose body is `a.method <=> b.method`, or `a[key] <=>
/// b[key]` with the same `sym`, `str` or `int` key.
fn compare(call: &CallNode<'_>, file: &SourceFile) -> Option<Found> {
    if call.is_safe_navigation() || call.arguments().is_some() {
        return None;
    }
    let replacement = match call.name().as_slice() {
        b"sort" => "sort_by",
        b"sort!" => "sort_by!",
        b"min" => "min_by",
        b"max" => "max_by",
        b"minmax" => "minmax_by",
        _ => return None,
    };
    let block = call.block()?.as_block_node()?;
    // Two plain arguments: no block-local variables, nothing else, a
    // trailing comma (`|a, b,|`) aside.
    let params = block.parameters()?.as_block_parameters_node()?;
    if !params.locals().is_empty() {
        return None;
    }
    let params = params.parameters()?;
    if !params.optionals().is_empty()
        || params
            .rest()
            .is_some_and(|rest| rest.as_implicit_rest_node().is_none())
        || !params.posts().is_empty()
        || !params.keywords().is_empty()
        || params.keyword_rest().is_some()
        || params.block().is_some()
    {
        return None;
    }
    let requireds: Vec<_> = params.requireds().iter().collect();
    let [a, b] = &requireds[..] else {
        return None;
    };
    let a = a.as_required_parameter_node()?.name();
    let b = b.as_required_parameter_node()?.name();

    let body = block.body()?.as_statements_node()?;
    let [body] = &body.body().iter().collect::<Vec<_>>()[..] else {
        return None;
    };
    // A `<=>` with a block of its own is a `block`, not a `send`.
    let spaceship = body.as_call_node()?;
    if spaceship.is_safe_navigation()
        || spaceship.name().as_slice() != b"<=>"
        || spaceship
            .block()
            .is_some_and(|b| b.as_block_node().is_some())
    {
        return None;
    }
    let lhs = spaceship.receiver()?.as_call_node()?;
    let [rhs] = &ast::call_arguments(&spaceship)[..] else {
        return None;
    };
    let rhs = rhs.as_call_node()?;
    // `(send (lvar a) $_method $...)` and `(send (lvar b) _method $...)`.
    let on = |send: &CallNode<'_>, var: &[u8]| {
        !send.is_safe_navigation()
            && send.block().is_none_or(|b| b.as_block_node().is_none())
            && send
                .receiver()
                .and_then(|r| r.as_local_variable_read_node())
                .is_some_and(|lvar| lvar.name().as_slice() == var)
    };
    if !on(&lhs, a.as_slice())
        || !on(&rhs, b.as_slice())
        || lhs.name().as_slice() != rhs.name().as_slice()
    {
        return None;
    }
    let (args_a, args_b) = (ast::call_arguments(&lhs), ast::call_arguments(&rhs));
    let key = if lhs.name().as_slice() == b"[]" {
        let ([key_a], [key_b]) = (&args_a[..], &args_b[..]) else {
            return None;
        };
        if key_value(key_a, file)? != key_value(key_b, file)? {
            return None;
        }
        Some(key_a.location().start_offset()..key_a.location().end_offset())
    } else if args_a.is_empty() && args_b.is_empty() {
        None
    } else {
        return None;
    };
    let name = |n: ruby_prism::ConstantId<'_>| String::from_utf8_lossy(n.as_slice()).into_owned();
    let range = call.message_loc()?.start_offset()..block.closing_loc().end_offset();
    Some(Found {
        replacement,
        method: name(lhs.name()),
        // The variables appear in the message only.
        a: file.reference_source(a.as_slice()),
        b: file.reference_source(b.as_slice()),
        key,
        range,
    })
}

/// A key that RuboCop's AST compares by value: a `sym`, `str` or `int`. A
/// string or symbol literal is one only when the pinned translator makes it
/// a single `str` (`sym`): an empty `%q()` or `:""`, or one that a line
/// break splits, is a `dstr` (`dsym`), and a heredoc that a continuation
/// joins is a `str`.
#[derive(PartialEq)]
enum Key {
    Sym(Vec<u8>),
    Str(Vec<u8>),
    Int(bool, Vec<u32>),
    /// `__FILE__`, a `str` of the file's path in RuboCop's AST: equal to
    /// another `__FILE__`, not to a literal of the same path.
    File,
}

fn key_value(node: &Node<'_>, file: &SourceFile) -> Option<Key> {
    let int = |negative: bool, digits: &[u32]| {
        let len = digits.len() - digits.iter().rev().take_while(|&&d| d == 0).count();
        Key::Int(negative && len > 0, digits[..len].to_vec())
    };
    let basic = || is_basic_literal(node, file);
    Some(match node {
        Node::SymbolNode { .. } if basic() => Key::Sym(node.as_symbol_node()?.unescaped().to_vec()),
        Node::StringNode { .. } if basic() => Key::Str(node.as_string_node()?.unescaped().to_vec()),
        Node::InterpolatedStringNode { .. } if basic() => {
            let mut value = Vec::new();
            for part in node.as_interpolated_string_node()?.parts().iter() {
                value.extend_from_slice(part.as_string_node()?.unescaped());
            }
            Key::Str(value)
        }
        Node::SymbolNode { .. } | Node::StringNode { .. } | Node::InterpolatedStringNode { .. } => {
            return None;
        }
        Node::IntegerNode { .. } => {
            let value = node.as_integer_node()?.value();
            let (negative, digits) = value.to_u32_digits();
            int(negative, digits)
        }
        // `__LINE__` is an `int` of its line in RuboCop's AST.
        Node::SourceLineNode { .. } => int(false, &[file.line_of(node.location().start_offset())]),
        Node::SourceFileNode { .. } => Key::File,
        _ => {
            // `- 1`, which RuboCop's AST folds into the literal -1.
            let literal = ast::negated_numeric_literal(node)?.as_integer_node()?;
            let value = literal.value();
            let (negative, digits) = value.to_u32_digits();
            int(!negative, digits)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&CompareWithBlock, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_a_comparison_by_one_method_or_key() {
        // Ported from rubocop-performance's compare_with_block_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (method, replacement) in [
            ("sort", "sort_by"),
            ("sort!", "sort_by!"),
            ("max", "max_by"),
            ("min", "min_by"),
            ("minmax", "minmax_by"),
        ] {
            for (body, instead) in [
                ("a.foo <=> b.foo", "(&:foo)"),
                ("a[:foo] <=> b[:foo]", " { |a| a[:foo] }"),
                ("a['foo'] <=> b['foo']", " { |a| a['foo'] }"),
                ("a[1] <=> b[1]", " { |a| a[1] }"),
            ] {
                let source = format!("array.{method} {{ |a, b| {body} }}\n");
                let message = format!(
                    "Use `{replacement}{instead}` instead of `{method} {{ |a, b| {body} }}`."
                );
                assert_eq!(found(&source), [(1, 7, message)], "{source}");
                assert_correction(
                    &CompareWithBlock,
                    &source,
                    &format!("array.{replacement}{instead}\n"),
                );
            }
            for source in [
                format!("array.{method} {{ |a, b| b <=> a }}\n"),
                format!("array.{replacement} {{ |a| a.baz }}\n"),
            ] {
                assert!(found(&source).is_empty(), "{source}");
            }
        }
    }

    #[test]
    fn keys_compare_by_value_and_messages_spell_them_as_the_first() {
        for (source, message, after) in [
            (
                "array.sort { |a, b| a['x'] <=> b[\"x\"] }\n",
                "Use `sort_by { |a| a['x'] }` instead of `sort { |a, b| a['x'] <=> b['x'] }`.",
                "array.sort_by { |a| a['x'] }\n",
            ),
            (
                "array.sort { |a, b| a[1] <=> b[0x1] }\n",
                "Use `sort_by { |a| a[1] }` instead of `sort { |a, b| a[1] <=> b[1] }`.",
                "array.sort_by { |a| a[1] }\n",
            ),
            (
                "array.sort { |a, b| a[- 1] <=> b[-1] }\n",
                "Use `sort_by { |a| a[- 1] }` instead of `sort { |a, b| a[- 1] <=> b[- 1] }`.",
                "array.sort_by { |a| a[- 1] }\n",
            ),
            (
                "array.sort { |a, b| a[%s(x)] <=> b[:x] }\n",
                "Use `sort_by { |a| a[%s(x)] }` instead of `sort { |a, b| a[%s(x)] <=> b[%s(x)] }`.",
                "array.sort_by { |a| a[%s(x)] }\n",
            ),
            (
                "array.sort { |a, b| a[__LINE__] <=> b[1] }\n",
                "Use `sort_by { |a| a[__LINE__] }` instead of `sort { |a, b| a[__LINE__] <=> b[__LINE__] }`.",
                "array.sort_by { |a| a[__LINE__] }\n",
            ),
            (
                "array.sort { |a, b| a[<<~A] <=> b[\"xy\\n\"] }\nx\\\ny\nA\n",
                "Use `sort_by { |a| a[<<~A] }` instead of `sort { |a, b| a[<<~A] <=> b[<<~A] }`.",
                "array.sort_by { |a| a[<<~A] }\nx\\\ny\nA\n",
            ),
            (
                "array.sort { |a, b| -a <=> -b }\n",
                "Use `sort_by(&:-@)` instead of `sort { |a, b| a.-@ <=> b.-@ }`.",
                "array.sort_by(&:-@)\n",
            ),
            (
                "array.sort { |a, b,| a.() <=> b.() }\n",
                "Use `sort_by(&:call)` instead of `sort { |a, b| a.call <=> b.call }`.",
                "array.sort_by(&:call)\n",
            ),
            (
                "array.sort do |a, b|\n  a.foo.<=>(b.foo)\nend.size\n",
                "Use `sort_by(&:foo)` instead of `sort { |a, b| a.foo <=> b.foo }`.",
                "array.sort_by(&:foo).size\n",
            ),
        ] {
            assert_eq!(found(source), [(1, 7, message.to_owned())], "{source}");
            assert_correction(&CompareWithBlock, source, after);
        }
    }

    #[test]
    fn leaves_other_blocks_alone() {
        for source in [
            "array.sort { |a, b| a.foo <=> b.bar }",
            "array.sort { |a, b| a.foo&.<=>(b.foo) }",
            "array.sort { |a, b| a&.foo <=> b.foo }",
            "array.sort { |a, b| b.foo <=> a.foo }",
            "array&.sort { |a, b| a.foo <=> b.foo }",
            "array.sort(x) { |a, b| a.foo <=> b.foo }",
            "array.sort { |a, b| (a.foo <=> b.foo) }",
            "array.sort { |a, b| x; a.foo <=> b.foo }",
            "array.sort { |a, b; c| a.foo <=> b.foo }",
            "array.sort { |a, b = 1| a.foo <=> b.foo }",
            "array.sort { |a, (b)| a.foo <=> b.foo }",
            "array.sort { |a, *b| a.foo <=> b.foo }",
            "array.sort { _1.foo <=> _2.foo }",
            "array.sort { |a, b| a[1.0] <=> b[1.0] }",
            "array.sort { |a, b| a[x] <=> b[x] }",
            "array.sort { |a, b| a[1, 2] <=> b[1, 2] }",
            "array.sort { |a, b| a[\"x#{1}\"] <=> b[\"x#{1}\"] }",
            "array.sort { |a, b| a[:\"x#{1}\"] <=> b[:\"x#{1}\"] }",
            "array.sort { |a, b| a[:x] <=> b['x'] }",
            "array.sort { |a, b| a[1] <=> b[2] }",
            "array.sort { |a, b| a.foo { } <=> b.foo { } }",
            "array.sort { |a, b| a.foo(1) <=> b.foo(1) }",
            "array.sort { |a, b| a.foo.bar <=> b.foo.bar }",
            "array.sort_by { |a, b| a.foo <=> b.foo }",
            "array.sort { |a, b| a.foo.<=>(b.foo) { } }",
            "array.sort { |a, b| a[%q()] <=> b[%q()] }",
            "array.sort { |a, b| a[:\"\"] <=> b[:\"\"] }",
            "array.sort { |a, b| a[\"x\ny\"] <=> b[\"x\ny\"] }",
            "array.sort { |a, b| a[:\"x\ny\"] <=> b[:\"x\ny\"] }",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
