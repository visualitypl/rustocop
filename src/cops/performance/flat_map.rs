//! `Performance/FlatMap`: `map { … }.flatten(1)` (or `collect`, or
//! `flatten!`) is `flat_map { … }`. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::{content_children, string_children},
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

const FLATTEN_MULTIPLE_LEVELS: &str = " Beware, `flat_map` only flattens 1 level and `flatten` can be used to flatten multiple levels.";

#[derive(Default)]
pub struct FlatMap {
    /// `EnabledForFlattenWithoutParams`: also report `flatten` without a
    /// level, with no correction.
    without_params: bool,
}

impl Cop for FlatMap {
    fn name(&self) -> &'static str {
        "Performance/FlatMap"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn settings(&self) -> &'static [Setting] {
        &[Setting {
            name: "enabled_for_flatten_without_params",
            kind: Kind::Flag,
        }]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(FlatMap {
            without_params: values
                .flag("enabled_for_flatten_without_params")
                .unwrap_or(self.without_params),
        }))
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
        // `(call {(block (call _ {:collect :map}) …) (call _ {:collect :map}
        // (block_pass _))} {:flatten :flatten!} $…)`; also the getter of a
        // compound assignment (`x.map { }.flatten += y`), which Prism fuses
        // into the write.
        let (receiver, flatten, first, end) = if let Some(call) = node.as_call_node() {
            let flatten = match call.name().as_slice() {
                b"flatten" => "flatten",
                b"flatten!" => "flatten!",
                _ => return,
            };
            let first = ast::call_arguments(&call).into_iter().next();
            (call.receiver(), flatten, first, ast::source_end(node))
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            if getter.name.as_slice() != b"flatten" {
                return;
            }
            (getter.receiver, "flatten", None, selector.end_offset())
        } else {
            return;
        };
        let Some(map) = receiver.as_ref().and_then(|r| r.as_call_node()) else {
            return;
        };
        let method = match map.name().as_slice() {
            b"map" => "map",
            b"collect" => "collect",
            _ => return,
        };
        // A `block` (not a numblock or itblock), or one block-pass argument.
        let Some(block) = map.block() else {
            return;
        };
        if let Some(block) = block.as_block_node()
            && matches!(
                block.parameters(),
                Some(Node::NumberedParametersNode { .. } | Node::ItParametersNode { .. })
            )
        {
            return;
        }
        if map.arguments().is_some() {
            return;
        }
        let Some(selector) = map.message_loc() else {
            return;
        };
        // `flatten_level, = *params.first`: the first argument's first child.
        let one = first.as_ref().is_some_and(|f| is_one(f, file));
        let message = format!("Use `flat_map` instead of `{method}...{flatten}`.");
        let message = if one {
            message
        } else if self.without_params && first.as_ref().is_none_or(|f| first_child_nil(f, file)) {
            message + FLATTEN_MULTIPLE_LEVELS
        } else {
            return;
        };
        let start = selector.start_offset();
        let (line, col) = file.line_col(start);
        let correction = (one && cx.corrections_requested())
            .then(|| {
                Correction::from_edits(
                    &file.bytes,
                    vec![
                        (map.location().end_offset()..end, String::new()),
                        (start..selector.end_offset(), "flat_map".to_owned()),
                    ],
                )
            })
            .flatten();
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            message,
            correction,
        });
    }
}

/// Whether the argument's value `== 1` in RuboCop's AST: an `int`, `float`
/// or `rational` literal (a prefix minus folded in), or `__LINE__` on line 1.
fn is_one(node: &Node<'_>, file: &SourceFile) -> bool {
    fn one(integer: ruby_prism::Integer<'_>, negative: bool) -> bool {
        let (sign, digits) = integer.to_u32_digits();
        sign == negative && digits == [1]
    }
    let negated = ast::negated_numeric_literal(node);
    let literal = negated.as_ref().unwrap_or(node);
    let negated = negated.is_some();
    match literal {
        Node::IntegerNode { .. } => one(literal.as_integer_node().unwrap().value(), negated),
        Node::FloatNode { .. } => {
            literal.as_float_node().unwrap().value() == if negated { -1.0 } else { 1.0 }
        }
        Node::RationalNode { .. } => {
            let rational = literal.as_rational_node().unwrap();
            one(rational.denominator(), false) && one(rational.numerator(), negated)
        }
        Node::SourceLineNode { .. } => file.line_of(literal.location().start_offset()) == 1,
        // `(nth_ref 1)`: `$1`.
        Node::NumberedReferenceReadNode { .. } => {
            literal.as_numbered_reference_read_node().unwrap().number() == 1
        }
        _ => false,
    }
}

/// Whether RuboCop's node has no children or a `nil` first one, so that
/// `flatten_level, = *node` is `nil`.
fn first_child_nil(node: &Node<'_>, file: &SourceFile) -> bool {
    let literal_block =
        |block: Option<Node<'_>>| block.is_some_and(|b| b.as_block_node().is_some());
    match node {
        // `(send nil :foo)`; with a literal block it is a `block`.
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            ast::negated_numeric_literal(node).is_none()
                && call.receiver().is_none()
                && !literal_block(call.block())
        }
        // `(const nil :X)`, `(casgn nil :X …)`, `(true)`, `(begin)`, …
        Node::ConstantReadNode { .. }
        | Node::ConstantWriteNode { .. }
        | Node::TrueNode { .. }
        | Node::FalseNode { .. }
        | Node::NilNode { .. }
        | Node::SelfNode { .. }
        | Node::ForwardingArgumentsNode { .. }
        | Node::RedoNode { .. }
        | Node::RetryNode { .. } => true,
        Node::ParenthesesNode { .. } => node.as_parentheses_node().unwrap().body().is_none(),
        Node::BeginNode { .. } => {
            let begin = node.as_begin_node().unwrap();
            begin.statements().is_none()
                && begin.rescue_clause().is_none()
                && begin.else_clause().is_none()
                && begin.ensure_clause().is_none()
        }
        Node::ArrayNode { .. } => node.as_array_node().unwrap().elements().is_empty(),
        Node::HashNode { .. } => node.as_hash_node().unwrap().elements().is_empty(),
        Node::RangeNode { .. } => node.as_range_node().unwrap().left().is_none(),
        Node::CaseNode { .. } => node.as_case_node().unwrap().predicate().is_none(),
        // Anonymous `*` and `&` are forwarded: `(forwarded_restarg)`,
        // `(block_pass nil)`.
        Node::SplatNode { .. } => node.as_splat_node().unwrap().expression().is_none(),
        Node::BlockArgumentNode { .. } => node
            .as_block_argument_node()
            .unwrap()
            .expression()
            .is_none(),
        Node::SuperNode { .. } => {
            let call = node.as_super_node().unwrap();
            call.arguments().is_none() && call.block().is_none()
        }
        Node::ForwardingSuperNode { .. } => {
            node.as_forwarding_super_node().unwrap().block().is_none()
        }
        Node::YieldNode { .. } => node.as_yield_node().unwrap().arguments().is_none(),
        // An empty `dstr`, `xstr` or `dsym`.
        Node::StringNode { .. } => {
            let string = node.as_string_node().unwrap();
            let opening = string.opening_loc();
            let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
            !opening.is_empty() && opening != b"?" && string_children(node, file) == 0
        }
        Node::XStringNode { .. } => {
            let string = node.as_x_string_node().unwrap();
            let opening = string.opening_loc();
            let raw = string.content_loc();
            if opening.as_slice().starts_with(b"<<") {
                raw.as_slice().is_empty()
            } else {
                content_children(raw.as_slice(), string.unescaped(), opening.as_slice(), file) == 0
            }
        }
        Node::SymbolNode { .. } => {
            let symbol = node.as_symbol_node().unwrap();
            let opening = symbol.opening_loc();
            let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
            symbol.closing_loc().is_some()
                && symbol.value_loc().is_some_and(|raw| {
                    content_children(raw.as_slice(), symbol.unescaped(), opening, file) == 0
                })
        }
        // `# shareable_constant_value:` wraps a constant write.
        Node::ShareableConstantNode { .. } => {
            first_child_nil(&node.as_shareable_constant_node().unwrap().write(), file)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(cop: &FlatMap, source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    const WITHOUT_PARAMS: FlatMap = FlatMap {
        without_params: true,
    };

    #[test]
    fn rewrites_map_then_flatten_one() {
        // Ported from rubocop-performance's flat_map_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for cop in [FlatMap::default(), WITHOUT_PARAMS] {
            for method in ["map", "collect"] {
                for flatten in ["flatten", "flatten!"] {
                    let message = format!("Use `flat_map` instead of `{method}...{flatten}`.");
                    for (before, after) in [
                        (
                            "[1, 2, 3, 4].M { |e| [e, e] }.F(1)\n",
                            "[1, 2, 3, 4].flat_map { |e| [e, e] }\n",
                        ),
                        (
                            "[1, 2, 3, 4]&.M { |e| [e, e] }&.F(1)\n",
                            "[1, 2, 3, 4]&.flat_map { |e| [e, e] }\n",
                        ),
                        (
                            "[1, 2, 3, 4].M(&:foo).F(1)\n",
                            "[1, 2, 3, 4].flat_map(&:foo)\n",
                        ),
                        (
                            "[1, 2, 3, 4]&.M(&:foo).F(1)\n",
                            "[1, 2, 3, 4]&.flat_map(&:foo)\n",
                        ),
                        (
                            "[1, 2, 3, 4].M(&foo).F(1)\n",
                            "[1, 2, 3, 4].flat_map(&foo)\n",
                        ),
                        (
                            "[1, 2, 3, 4]\n  .M { |e| [e, e] }\n  .F(1)\n  .size\n",
                            "[1, 2, 3, 4]\n  .flat_map { |e| [e, e] }\n  .size\n",
                        ),
                        (
                            "[1, 2, 3, 4]\n  .M(&:foo)\n  .F(1)\n  .size\n",
                            "[1, 2, 3, 4]\n  .flat_map(&:foo)\n  .size\n",
                        ),
                    ] {
                        let before = before.replace(".M", &format!(".{method}"));
                        let before = before.replace(".F", &format!(".{flatten}"));
                        let col = before.find(method).unwrap() as u32 + 1;
                        let line = before[..col as usize].matches('\n').count() as u32 + 1;
                        let col = col
                            - before[..col as usize]
                                .rfind('\n')
                                .map_or(0, |i| i as u32 + 1);
                        let end_line = if before.contains("\n  .") { 3 } else { 1 };
                        assert_eq!(
                            found(&cop, &before),
                            [(line, col, end_line, message.clone())],
                            "{before}"
                        );
                        assert_correction(&cop, &before, after);
                    }
                    for source in [
                        "[1, 2, 3, 4].M { |e| [e, e] }.F(3)\n",
                        "[1, 2, 3, 4].M! { |e| [e, e] }.F\n",
                    ] {
                        let source = source.replace(".M", &format!(".{method}"));
                        let source = source.replace(".F", &format!(".{flatten}"));
                        assert!(found(&cop, &source).is_empty(), "{source}");
                    }
                }
            }
        }
    }

    #[test]
    fn flatten_without_a_level_only_when_configured() {
        // Ported from rubocop-performance's flat_map_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for method in ["map", "collect"] {
            for flatten in ["flatten", "flatten!"] {
                let source = format!("[1, 2, 3, 4].{method} {{ |e| [e, e] }}.{flatten}\n");
                assert!(found(&FlatMap::default(), &source).is_empty());
                let message = format!(
                    "Use `flat_map` instead of `{method}...{flatten}`.{FLATTEN_MULTIPLE_LEVELS}"
                );
                assert_eq!(found(&WITHOUT_PARAMS, &source), [(1, 14, 1, message)]);
                let offenses = correction_offenses(&WITHOUT_PARAMS, &source);
                assert!(offenses[0].correction.is_none());
            }
        }
    }

    #[test]
    fn the_level_is_the_first_childs_value() {
        // `flatten_level, = *params.first`: `== 1` for these.
        for level in [
            "1", "+1", "0b1", "0x1", "1.0", "1e0", "1r", "1.0r", "- -1", "__LINE__", "1, 2", "$1",
        ] {
            let source = format!("x.map {{ }}.flatten({level})\n");
            assert_eq!(found(&FlatMap::default(), &source).len(), 1, "{source}");
            assert_eq!(found(&WITHOUT_PARAMS, &source).len(), 1, "{source}");
        }
        // A `nil` first child counts as no level.
        for level in [
            "depth",
            "depth(1)",
            "DEPTH",
            "X = 1",
            "true",
            "nil",
            "self",
            "[]",
            "{}",
            "()",
            "begin; end",
            "..1",
            "super()",
            "%q()",
            ":\"\"",
            "``",
            "case; when 1; end",
            ":\"\\\n\"",
            "`\\\n`",
            "%x(\\\n)",
        ] {
            let source = format!("x.map {{ }}.flatten({level})\n");
            assert!(found(&FlatMap::default(), &source).is_empty(), "{source}");
            assert_eq!(found(&WITHOUT_PARAMS, &source).len(), 1, "{source}");
        }
        // Anything else is another level.
        for level in [
            "2",
            "-1",
            "- 1",
            "+ 1",
            "1i",
            "'1'",
            "''",
            "@depth",
            "x.depth",
            "::DEPTH",
            "A::DEPTH",
            "depth { }",
            "[1]",
            "{a: 1}",
            "a: 1",
            "1..",
            "&b",
            "*a",
            "\"#{x}\"",
            "/a/",
            ":a",
            "__FILE__",
            "__ENCODING__",
            "-> { }",
        ] {
            let source = format!("x.map {{ }}.flatten({level})\n");
            assert!(found(&WITHOUT_PARAMS, &source).is_empty(), "{source}");
        }
        assert_eq!(
            found(&FlatMap::default(), "\nx.map { }.flatten(__LINE__)\n").len(),
            0
        );
        let shareable = "# shareable_constant_value: literal\nx.map { }.flatten(X = [])\n";
        assert_eq!(found(&WITHOUT_PARAMS, shareable).len(), 1);
    }

    #[test]
    fn other_shapes_are_left_alone() {
        for source in [
            "x.map { _1 }.flatten(1)\n",
            "x.map { it }.flatten(1)\n",
            "x.map(1) { }.flatten(1)\n",
            "x.map.flatten(1)\n",
            "(x.map { }).flatten(1)\n",
            "x.each { }.flatten(1)\n",
            "x.flat_map { }.flatten(1)\n",
        ] {
            assert!(found(&WITHOUT_PARAMS, source).is_empty(), "{source}");
        }
    }

    #[test]
    fn reports_the_getter_of_a_compound_assignment() {
        let message =
            format!("Use `flat_map` instead of `map...flatten`.{FLATTEN_MULTIPLE_LEVELS}");
        for op in ["+=", "||=", "&&="] {
            let source = format!("x.map {{ }}.flatten {op} y\n");
            assert!(found(&FlatMap::default(), &source).is_empty());
            assert_eq!(
                found(&WITHOUT_PARAMS, &source),
                [(1, 3, 1, message.clone())]
            );
        }
    }
}
