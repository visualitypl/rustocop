//! `Style/NestedTernaryOperator` — nested ternaries at any descendant depth.
use crate::{
    cops::{
        Cop, NodeContext,
        walk::{NodeVisitor, walk},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct NestedTernaryOperator;
impl Cop for NestedTernaryOperator {
    fn name(&self) -> &'static str {
        "Style/NestedTernaryOperator"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if !ternary(node) || cx.ancestors().any(ternary) {
            return;
        }
        // Only disjoint outermost ternaries walk their subtrees. Every node is
        // inspected at most once, including typed children and block bodies.
        let mut nested = Nested::default();
        walk(&mut nested, node);
        if nested.offenses.is_empty() {
            return;
        }
        // The first offense that no directive disables makes the outer ternary
        // an `if`; the other ones wait for the next pass.
        let mut correction = cx
            .corrections_requested()
            .then(|| rewrite(node, cx, file))
            .flatten();
        for n in &nested.offenses {
            let (line, col) = file.line_col(n.start_offset());
            let end_line = file.line_of(n.end_offset().saturating_sub(1).max(n.start_offset()));
            let enabled = file.cop_enabled_for_lines(self.name(), line, end_line);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line,
                message: "Ternary operators must not be nested. Prefer `if` or `else` constructs instead.".into(),
                correction: correction.take_if(|_| enabled),
            });
        }
    }
}
fn ternary(n: &Node<'_>) -> bool {
    n.as_if_node().is_some_and(|c| c.if_keyword_loc().is_none())
}
#[derive(Default)]
struct Nested<'pr> {
    inside: bool,
    offenses: Vec<ruby_prism::Location<'pr>>,
}
impl<'pr> NodeVisitor<'pr> for Nested<'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        if self.inside && ternary(&node) {
            self.offenses.push(node.location());
        }
        self.inside = true;
    }
}
fn transparent(n: &Node<'_>) -> bool {
    n.as_arguments_node().is_some() || n.as_statements_node().is_some_and(|s| s.body().len() == 1)
}
fn first_arg(n: &Node<'_>, arg: Option<ruby_prism::ArgumentsNode<'_>>) -> bool {
    arg.and_then(|a| a.arguments().first())
        .is_some_and(|a| a.location().start_offset() == n.location().start_offset())
}
fn modifier_position(n: &Node<'_>, parent: Option<&Node<'_>>) -> bool {
    let Some(p) = parent else { return false };
    if matches!(
        p,
        Node::ReturnNode { .. } | Node::BreakNode { .. } | Node::NextNode { .. }
    ) {
        return true;
    }
    if let Some(c) = p.as_call_node() {
        return c.closing_loc().is_none_or(|l| l.as_slice() != b")")
            && (c.name().as_slice() == b"!"
                && c.message_loc().is_some_and(|l| l.as_slice() == b"not")
                || first_arg(n, c.arguments()));
    }
    if let Some(c) = p.as_defined_node() {
        return c.lparen_loc().is_none();
    }
    if let Some(c) = p.as_yield_node() {
        return c.lparen_loc().is_none() && first_arg(n, c.arguments());
    }
    if let Some(c) = p.as_super_node() {
        return c.lparen_loc().is_none() && first_arg(n, c.arguments());
    }
    false
}
fn rewrite(node: &Node<'_>, cx: &NodeContext<'_, '_>, file: &SourceFile) -> Option<Correction> {
    if file.contains_heredoc(cx.ancestors().next_back()?, node) {
        return None;
    }
    let ternary = node.as_if_node()?;
    let span = node.location().start_offset()..node.location().end_offset();
    // The range of a `?` or `:` with the whitespace around it.
    let separator = |loc: ruby_prism::Location<'_>| {
        let blank = |b: &&u8| super::is_ruby_whitespace(**b);
        let before = &file.bytes[span.start..loc.start_offset()];
        let after = &file.bytes[loc.end_offset()..span.end];
        loc.start_offset() - before.iter().rev().take_while(blank).count()
            ..loc.end_offset() + after.iter().take_while(blank).count()
    };
    let parens = modifier_position(node, cx.ancestors().find(|n| !transparent(n)));
    let (open, close) = if parens {
        ("(if ", "\nend)")
    } else {
        ("if ", "\nend")
    };
    let mut edits = vec![
        Edit::Before(span.clone(), open.into()),
        Edit::Replace(separator(ternary.then_keyword_loc()?), "\n".into()),
        Edit::Replace(
            separator(ternary.subsequent()?.as_else_node()?.else_keyword_loc()),
            "\nelse\n".into(),
        ),
        Edit::After(span.clone(), close.into()),
    ];
    if let Some(branch) = ternary.statements()?.body().first()?.as_parentheses_node() {
        for loc in [branch.opening_loc(), branch.closing_loc()] {
            edits.push(Edit::Replace(
                loc.start_offset()..loc.end_offset(),
                String::new(),
            ));
        }
    }
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop nested_ternary_operator_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    #[test]
    fn pinned_diagnostics_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/nested_ternary_operator_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 15);
        for case in cases {
            let source = case["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/NestedTernaryOperator")
                .collect();
            assert_eq!(
                serde_json::json!(found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>()),
                case["positions"],
                "{case}"
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                case["messages"],
                "{case}"
            );
            assert_eq!(
                crate::cops::testing::fix_until_stable(&NestedTernaryOperator, source),
                case["correction"].as_str().unwrap_or(source),
                "{case}"
            );
        }
    }
    #[test]
    fn rewrites_the_outer_ternary_first() {
        for (before, after) in [
            (
                "def f; super a ? (b ? 1 : 2) : 3; end\n",
                "def f; super (if a\nb ? 1 : 2\nelse\n3\nend); end\n",
            ),
            (
                "def f; yield a ? (b ? 1 : 2) : 3; end\n",
                "def f; yield (if a\nb ? 1 : 2\nelse\n3\nend); end\n",
            ),
            (
                "(a ? (b ? 1 : 2) : 3).inspect\n",
                "(if a\nb ? 1 : 2\nelse\n3\nend).inspect\n",
            ),
            (
                "a ? (b ? (c ? 1 : 2) : 3) : 4\n",
                "if a\nif b\nc ? 1 : 2\nelse\n3\nend\nelse\n4\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&NestedTernaryOperator, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn non_nested_lookalikes() {
        for source in [
            "a ? b : c\n",
            "if a\n b ? c : d\nelse\n e\nend\n",
            "a ? b : c; d ? e : f\n",
            "'a ? b ? c : d : e'\n",
        ] {
            assert!(
                crate::pipeline::lint_str_with(&[&NestedTernaryOperator], source).is_empty(),
                "{source}"
            );
        }
    }
}
