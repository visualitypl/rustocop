//! `Style/OneLineConditional` — prefer ternaries or multiline conditionals.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{Node, StatementsNode};
pub struct OneLineConditional;
impl Cop for OneLineConditional {
    fn name(&self) -> &'static str {
        "Style/OneLineConditional"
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
        let Some(p) = candidate(node, file) else {
            return;
        };
        let keyword = if p.unless { "unless" } else { "if" };
        let advice = if p.multiline {
            format!("multi-line `{keyword}`")
        } else {
            "the ternary operator (`?:`)".into()
        };
        let correction = cx
            .corrections_requested()
            .then(|| {
                // Outermost candidates own overlapping edits. Nested findings remain.
                if cx.ancestors().any(|n| candidate(n, file).is_some()) {
                    return None;
                }
                rewrite(node, &p, cx, file)
            })
            .flatten();
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(node.location()),
            message: format!(
                "Favor {advice} over single-line `{keyword}/then/else/end` constructs."
            ),
            correction,
        });
    }
}
struct Parts<'pr> {
    condition: Node<'pr>,
    body: Option<StatementsNode<'pr>>,
    other: Node<'pr>,
    unless: bool,
    multiline: bool,
}
fn begin_body(body: Option<&StatementsNode<'_>>) -> bool {
    body.is_some_and(|s| {
        s.body().len() > 1
            || s.body()
                .first()
                .is_some_and(|n| n.as_parentheses_node().is_some())
    })
}
fn candidate<'pr>(node: &Node<'pr>, file: &SourceFile) -> Option<Parts<'pr>> {
    let (condition, body, other, unless) = if let Some(n) = node.as_if_node() {
        if n.end_keyword_loc().is_none() || n.if_keyword_loc()?.as_slice() != b"if" {
            return None;
        }
        (n.predicate(), n.statements(), n.subsequent()?, false)
    } else {
        let n = node.as_unless_node()?;
        n.end_keyword_loc()?;
        (
            n.predicate(),
            n.statements(),
            n.else_clause()?.as_node(),
            true,
        )
    };
    let loc = node.location();
    if file.line_of(loc.start_offset()) != file.last_line_of(loc) || begin_body(body.as_ref()) {
        return None;
    }
    let multiline = if other.as_if_node().is_some() {
        true
    } else {
        let statements = other.as_else_node()?.statements()?;
        if statements.body().is_empty() {
            return None;
        }
        statements.body().len() > 1
            || statements.body().first().is_some_and(|n| {
                n.as_parentheses_node()
                    .and_then(|p| p.body())
                    .and_then(|b| b.as_statements_node())
                    .is_some_and(|s| s.body().len() > 1)
            })
    };
    Some(Parts {
        condition,
        body,
        other,
        unless,
        multiline,
    })
}
fn text<'a>(n: &Node<'a>) -> Option<&'a str> {
    std::str::from_utf8(n.location().as_slice()).ok()
}
/// RuboCop's `expr_replacement`. A call with a literal block is a `block`
/// node, which takes no parentheses.
fn operand(n: &Node<'_>) -> Option<String> {
    let block = |b: Option<Node<'_>>| b.is_some_and(|b| b.as_block_node().is_some());
    let grouping = ast::is_assignment(n)
        || match n {
            Node::AndNode { .. }
            | Node::OrNode { .. }
            | Node::IfNode { .. }
            | Node::UnlessNode { .. }
            | Node::WhileNode { .. }
            | Node::UntilNode { .. }
            | Node::RescueModifierNode { .. }
            | Node::MatchRequiredNode { .. }
            | Node::MatchPredicateNode { .. } => true,
            Node::CallNode { .. } => n.as_call_node().is_some_and(|c| {
                !block(c.block())
                    && (c.message_loc().is_some_and(|l| l.as_slice() == b"not")
                        || c.is_attribute_write()
                        || c.opening_loc().is_none()
                            && !ast::call_arguments(&c).is_empty()
                            && !ast::is_operator_method(c.name().as_slice()))
            }),
            Node::SuperNode { .. } => n
                .as_super_node()
                .is_some_and(|s| s.lparen_loc().is_none() && !block(s.block())),
            Node::DefinedNode { .. } => n
                .as_defined_node()
                .is_some_and(|d| d.lparen_loc().is_none()),
            Node::YieldNode { .. } => n
                .as_yield_node()
                .is_some_and(|y| y.arguments().is_some() && y.lparen_loc().is_none()),
            Node::ReturnNode { .. } => n.as_return_node().is_some_and(|r| r.arguments().is_some()),
            Node::BreakNode { .. } => n.as_break_node().is_some_and(|b| b.arguments().is_some()),
            Node::NextNode { .. } => n.as_next_node().is_some_and(|n| n.arguments().is_some()),
            Node::DefNode { .. } => n.as_def_node().is_some_and(|d| d.parameters().is_some()),
            _ => false,
        };
    Some(if grouping {
        format!("({})", text(n)?)
    } else {
        text(n)?.to_owned()
    })
}
fn branch(body: Option<&StatementsNode<'_>>) -> Option<String> {
    body.and_then(|s| s.body().first())
        .map_or_else(|| Some("nil".into()), |n| operand(&n))
}
fn tight_parent(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let Some(parent) = cx.ancestors().find(|n| n.as_arguments_node().is_none()) else {
        return false;
    };
    let same = |n: Node<'_>| n.location().start_offset() == node.location().start_offset();
    matches!(parent, Node::AndNode { .. } | Node::OrNode { .. })
        || parent.as_call_node().is_some_and(|c| {
            c.receiver().is_some_and(same)
                || !c.is_safe_navigation() && ast::is_operator_method(c.name().as_slice())
        })
        || parent
            .as_constant_path_node()
            .is_some_and(|c| c.parent().is_some_and(same))
        || parent
            .as_if_node()
            .is_some_and(|n| n.if_keyword_loc().is_none() && same(n.predicate()))
}
fn rewrite(
    node: &Node<'_>,
    p: &Parts<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Correction> {
    let range = node.location().start_offset()..node.location().end_offset();
    let replacement = if p.multiline {
        super::correction::if_then(node, 2, file)?
    } else {
        let mut yes = branch(p.body.as_ref())?;
        let mut no = branch(p.other.as_else_node()?.statements().as_ref())?;
        if p.unless {
            std::mem::swap(&mut yes, &mut no);
        }
        let result = format!("{} ? {yes} : {no}", operand(&p.condition)?);
        if tight_parent(node, cx) {
            format!("({result})")
        } else {
            result
        }
    };
    Some(Correction { range, replacement })
}
#[cfg(test)]
mod tests {
    //! RuboCop one_line_conditional_spec.rb examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    #[test]
    fn pinned_diagnostics() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/one_line_conditional_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 61);
        for c in cases {
            let source = c["source"].as_str().unwrap();
            let wrapped = source.contains("yield");
            let source = if wrapped {
                format!("def fixture\n{source}end\n")
            } else {
                source.to_owned()
            };
            let found: Vec<_> = crate::pipeline::lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == OneLineConditional.name())
                .collect();
            assert_eq!(
                serde_json::json!(
                    found
                        .iter()
                        .map(|o| (o.line - u32::from(wrapped), o.col))
                        .collect::<Vec<_>>()
                ),
                c["positions"],
                "{c}"
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                c["messages"],
                "{c}"
            );
        }
    }
    #[test]
    fn pinned_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/one_line_conditional_pinned.json"
        ))
        .unwrap();
        assert_eq!(
            cases.iter().filter(|c| c["correction"].is_string()).count(),
            56
        );
        for c in cases {
            let Some(after) = c["correction"].as_str() else {
                continue;
            };
            let before = c["source"].as_str().unwrap();
            let (before, after) = if before.contains("yield") {
                (
                    format!("def fixture\n{before}end\n"),
                    format!("def fixture\n{after}end\n"),
                )
            } else {
                (before.to_owned(), after.to_owned())
            };
            crate::cops::testing::assert_correction(&OneLineConditional, &before, &after);
        }
    }
    #[test]
    fn parenthesizes_operands_whose_precedence_changes() {
        for (before, after) in [
            (
                "if c then foo() do 1 end else 2 end\n",
                "c ? foo() do 1 end : 2\n",
            ),
            (
                "def f; if c then return 1 else return 2 end; end\n",
                "def f; c ? (return 1) : (return 2); end\n",
            ),
            (
                "loop { if c then break else 7 end }\n",
                "loop { c ? break : 7 }\n",
            ),
            ("p(1..if c then 2 else 3 end)\n", "p(1..c ? 2 : 3)\n"),
            (
                "  if a then 1 elsif b then 2 else 3 end\n",
                "  if a\n    1\n  elsif b\n    2\n  else\n    3\n  end\n",
            ),
            (
                "unless a then 1 else 2; 3 end\n",
                "unless a\n  1\nelse\n  2; 3\nend\n",
            ),
            (
                "if a then begin b rescue c ensure d end else e end\n",
                "a ? begin b rescue c ensure d end : e\n",
            ),
            (
                "if obj.value = true then :yes else :no end\n",
                "(obj.value = true) ? :yes : :no\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&OneLineConditional, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn canonical_ternary() {
        crate::cops::testing::assert_correction(
            &OneLineConditional,
            "if cond then run else dont end\n",
            "cond ? run : dont\n",
        );
    }
}
