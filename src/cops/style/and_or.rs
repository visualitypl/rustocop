//! `Style/AndOr` — keyword operators in conditions (the default
//! `conditionals` style) or anywhere (`always`); unsafe correction.
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct AndOr {
    always: bool,
}
impl Cop for AndOr {
    fn name(&self) -> &'static str {
        "Style/AndOr"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["conditionals", "always"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(AndOr {
            always: values
                .choice("enforced_style")
                .map_or(self.always, |style| style == "always"),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if keyword(node).is_none() {
            return;
        }
        let start = node.location().start_offset();
        let end = node.location().end_offset();
        // How many ancestors are checked with this node: all of them, or those
        // in the outermost condition around it.
        let checked = if self.always {
            Some(usize::MAX)
        } else {
            cx.ancestors()
                .zip(cx.ancestors().skip(1))
                .enumerate()
                .rfind(|(_, (ancestor, parent))| {
                    // Prism models pattern guards as If/Unless, unlike RuboCop's
                    // if_guard/unless_guard. Those guards are not on_if callbacks.
                    if parent.as_in_node().is_some() {
                        return false;
                    }
                    let predicate = if let Some(n) = ancestor.as_if_node() {
                        Some(n.predicate())
                    } else if let Some(n) = ancestor.as_unless_node() {
                        Some(n.predicate())
                    } else if let Some(n) = ancestor.as_while_node() {
                        Some(n.predicate())
                    } else {
                        ancestor.as_until_node().map(|n| n.predicate())
                    };
                    predicate.is_some_and(|n| {
                        n.location().start_offset() <= start && end <= n.location().end_offset()
                    })
                })
                .map(|(index, _)| index)
        };
        // The outermost operator reports the ones inside it too, as RuboCop
        // merges their corrections.
        if checked.is_none_or(|n| cx.ancestors().take(n).any(|n| keyword(n).is_some())) {
            return;
        }
        let mut operators = Operators {
            in_and: cx.parent().is_some_and(|p| p.as_and_node().is_some()),
            stack: Vec::new(),
            found: Vec::new(),
        };
        walk(&mut operators, node);
        let mut merged = Edits::default();
        for operator in &operators.found {
            let lines = &operator.range;
            let (first, last) = (file.line_of(lines.start), file.line_of(lines.end - 1));
            if file.cop_enabled_for_lines(self.name(), first, last) {
                merged.wraps.extend_from_slice(&operator.edits.wraps);
                merged.other.extend_from_slice(&operator.edits.other);
            }
        }
        let merged = merged.correction(file);
        for operator in operators.found {
            let (line, col) = file.line_col(operator.range.start);
            let (prefer, current) = operator.words;
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(operator.range.end - 1),
                message: format!("Use `{prefer}` instead of `{current}`."),
                correction: cx
                    .corrections_requested()
                    .then(|| merged.clone().or_else(|| operator.edits.correction(file)))
                    .flatten(),
            });
        }
    }
}

type Range = std::ops::Range<usize>;

/// The operator of an `and` or `or` written as a word, and its replacement.
fn keyword(node: &Node<'_>) -> Option<(Range, (&'static str, &'static str))> {
    let operator = match node.as_and_node() {
        Some(n) => n.operator_loc(),
        None => node.as_or_node()?.operator_loc(),
    };
    let words = match operator.as_slice() {
        b"and" => ("&&", "and"),
        b"or" => ("||", "or"),
        _ => return None,
    };
    Some((operator.start_offset()..operator.end_offset(), words))
}

struct Operator {
    range: Range,
    words: (&'static str, &'static str),
    edits: Edits,
}

struct Operators<'pr> {
    /// Whether the outermost operator is in an `&&`.
    in_and: bool,
    stack: Vec<Node<'pr>>,
    found: Vec<Operator>,
}

impl<'pr> NodeVisitor<'pr> for Operators<'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        if let Some((range, words)) = keyword(&node)
            && let in_and = self
                .stack
                .last()
                .map_or(self.in_and, |parent| parent.as_and_node().is_some())
            && let Some(edits) = edits(&node, &range, words.0, in_and)
        {
            self.found.push(Operator {
                range,
                words,
                edits,
            });
        }
        self.stack.push(node);
    }
    fn leave(&mut self) {
        self.stack.pop();
    }
}

/// The edits of one correction: wraps, and other insertions/replacements.
#[derive(Default)]
struct Edits {
    wraps: Vec<Range>,
    other: Vec<(Range, String)>,
}

impl Edits {
    fn correction(self, file: &SourceFile) -> Option<Correction> {
        // Nested wraps: the larger range's parentheses go outside.
        let mut opens = self.wraps.clone();
        opens.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
        let mut closes = self.wraps;
        closes.sort_by_key(|r| (r.end, std::cmp::Reverse(r.start)));
        let mut all: Vec<(Range, String)> = opens
            .into_iter()
            .map(|r| (r.start..r.start, "(".to_owned()))
            .collect();
        all.extend(self.other);
        all.extend(closes.into_iter().map(|r| (r.end..r.end, ")".to_owned())));
        Correction::from_edits(&file.bytes, all)
    }
}

/// Upstream's `process_logical_operator` corrector block.
fn edits(node: &Node<'_>, operator: &Range, prefer: &str, in_and: bool) -> Option<Edits> {
    let (left, right, or) = match node.as_and_node() {
        Some(n) => (n.left(), n.right(), false),
        None => {
            let n = node.as_or_node()?;
            (n.left(), n.right(), true)
        }
    };
    let mut edits = Edits::default();
    for (expr, last) in [(&left, false), (&right, true)] {
        if let Some(call) = call_type(expr) {
            correct_send(expr, &call, last, &mut edits);
        } else if matches!(
            expr,
            Node::ReturnNode { .. }
                | Node::NextNode { .. }
                | Node::BreakNode { .. }
                | Node::YieldNode { .. }
        ) || crate::cops::ast::is_assignment(expr)
        {
            correct_other(expr, last, &mut edits);
        }
    }
    edits.other.push((operator.clone(), prefer.to_owned()));
    // keep_operator_precedence
    let span = |n: &Node<'_>| n.location().start_offset()..n.location().end_offset();
    if or && in_and {
        edits.wraps.push(span(node));
    } else if !or && right.as_or_node().is_some() {
        edits.wraps.push(span(&right));
    }
    Some(edits)
}

/// A `send` or `csend` of RuboCop's AST (`call_type?`).
fn call_type<'pr>(node: &Node<'pr>) -> Option<ruby_prism::CallNode<'pr>> {
    node.as_call_node()
        .filter(|call| !ast::has_literal_block(node) && !ast::is_match_with_lvasgn(call))
}

/// `correct_send`.
fn correct_send(node: &Node<'_>, call: &ruby_prism::CallNode<'_>, last: bool, edits: &mut Edits) {
    let name = call.name().as_slice();
    if name == b"!" {
        // correct_not: `!x` recurses into a call receiver; `not x` wraps.
        if call.message_loc().is_some_and(|m| m.as_slice() == b"not") {
            return correct_other(node, last, edits);
        }
        if let Some(receiver) = call.receiver()
            && let Some(inner) = call_type(&receiver)
        {
            correct_send(&receiver, &inner, false, edits);
        }
        return;
    }
    let arguments = ast::call_arguments(call);
    if call.is_attribute_write() {
        // correct_setter
        let (Some(receiver), Some(last_argument)) = (call.receiver(), arguments.last()) else {
            return;
        };
        let start = receiver.location().start_offset();
        let end = last_argument.location().end_offset();
        edits.other.push((start..start, "(".into()));
        edits.other.push((end..end, ")".into()));
        return;
    }
    if matches!(name, b"==" | b"===" | b"!=" | b"<=" | b">=" | b">" | b"<") {
        return correct_other(node, last, edits);
    }
    // correctable_send?
    if call.opening_loc().is_some() || arguments.is_empty() || name == b"[]" {
        return;
    }
    let Some(selector) = call.message_loc() else {
        return;
    };
    let begin = selector.end_offset();
    let source = node.location().as_slice();
    let predicate_glued = source
        .windows(2)
        .any(|w| w[0] == b'?' && !matches!(w[1], b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\x0b'));
    let end = if predicate_glued { begin } else { begin + 1 };
    let close = arguments.last().unwrap().location().end_offset();
    edits.other.push((begin..begin, "(".into()));
    edits.other.push((begin..end, String::new()));
    edits.other.push((close..close, ")".into()));
}

/// `correct_other`: wrap, unless a parenthesized call or a bare keyword
/// that is the operator's last child.
fn correct_other(node: &Node<'_>, last: bool, edits: &mut Edits) {
    let parenthesized = match node {
        Node::CallNode { .. } => node
            .as_call_node()
            .unwrap()
            .opening_loc()
            .is_some_and(|o| o.as_slice() == b"("),
        Node::YieldNode { .. } => node.as_yield_node().unwrap().lparen_loc().is_some(),
        _ => false,
    };
    if parenthesized {
        return;
    }
    let childless = match node {
        Node::ReturnNode { .. } => node.as_return_node().unwrap().arguments().is_none(),
        Node::NextNode { .. } => node.as_next_node().unwrap().arguments().is_none(),
        Node::BreakNode { .. } => node.as_break_node().unwrap().arguments().is_none(),
        Node::YieldNode { .. } => node.as_yield_node().unwrap().arguments().is_none(),
        _ => false,
    };
    if childless && last {
        return;
    }
    let loc = node.location();
    edits.wraps.push(loc.start_offset()..loc.end_offset());
}

#[cfg(test)]
mod tests {
    //! Ported/adapted RuboCop style/and_or_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::correction_offenses;
    #[test]
    fn only_conditional_subtrees_with_exact_operator_locations() {
        for (s, line, col) in [
            ("if a and b; end", 1, 6),
            ("work unless a or b", 1, 15),
            ("begin; work; end while a and b", 1, 26),
            ("if foo { a and b }; end", 1, 12),
            ("(a and b) ? x : y", 1, 4),
        ] {
            let found = correction_offenses(&AndOr::default(), s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!((found[0].line, found[0].col), (line, col), "{s}");
            assert!(found[0].correction.is_some());
        }
    }
    #[test]
    fn bodies_flow_control_and_pattern_guards_are_not_if_conditions() {
        for s in [
            "foo and return",
            "x = a or b",
            "if a; b and c; end",
            "case x; in y if (a or b); end",
            "case x; in y unless (a and b); end",
            "work if a && b",
        ] {
            assert!(correction_offenses(&AndOr::default(), s).is_empty(), "{s}");
        }
    }

    #[test]
    fn always_style_reports_every_keyword_operator() {
        let cop = super::AndOr { always: true };
        let found = crate::pipeline::lint_str_with(&[&cop], "foo and bar\nx = a or b\n");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].message, "Use `&&` instead of `and`.");
        assert_eq!(found[1].message, "Use `||` instead of `or`.");
        assert!(
            crate::pipeline::lint_str_with(&[&super::AndOr::default()], "foo and bar\n").is_empty()
        );
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "a do\n  b if c or d\nend or e\n",
                "a do\n  b if c || d\nend or e\n",
            ),
            (
                "f if a do\n  b if c or d\nend or e and g\n",
                "f if (a do\n  b if c || d\nend || e) && g\n",
            ),
            (
                "a(b) { while c and d; e and f; end } and g\n",
                "a(b) { while c && d; e and f; end } and g\n",
            ),
            (
                "if a and b or c and d\n  e\nend\n",
                "if (a && b || c) && d\n  e\nend\n",
            ),
            (
                "if a b and /c/ =~ d and e&.f g\n  h\nend\n",
                "if a(b) && /c/ =~ d && e&.f(g)\n  h\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::AndOr::default(), before),
                after,
                "{before}"
            );
        }
    }
}
