//! `Layout/ConditionPosition` — the condition of a non-modifier `if`,
//! `unless`, `elsif`, `while` or `until` starts on the keyword's line.
//!
//! Port of RuboCop's `on_if` (never a ternary), `on_while` and `on_until`:
//! modifier forms (including `begin ... end while`) and pattern guards (not
//! parser `if` nodes) are skipped.
use ruby_prism::{Location, Node};

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct ConditionPosition;

impl Cop for ConditionPosition {
    fn name(&self) -> &'static str {
        "Layout/ConditionPosition"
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
        let Some(conditional) = Conditional::of(node) else {
            return;
        };
        let keyword_line = file.line_of(conditional.keyword.start_offset());
        let condition = conditional.condition.location();
        // `single_line_condition?`
        if file.line_of(condition.start_offset()) == keyword_line {
            return;
        }
        let correction = cx
            .corrections_requested()
            .then(|| correction(&conditional, file))
            .flatten();
        let (line, col) = file.line_col(condition.start_offset());
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Place the condition on the same line as `{}`.",
                String::from_utf8_lossy(conditional.keyword.as_slice())
            ),
            line,
            end_line: file.last_line_of(condition),
            col,
        });
    }
}

/// A non-modifier, non-ternary parser `if`/`while`/`until` node.
struct Conditional<'pr> {
    keyword: Location<'pr>,
    condition: Node<'pr>,
    /// Upstream's normalized `body`: the statements run when the condition
    /// holds (`unless` included), or the loop body.
    body: Option<Location<'pr>>,
}

impl<'pr> Conditional<'pr> {
    fn of(node: &Node<'pr>) -> Option<Self> {
        let (keyword, condition, statements, modifier) = match node {
            Node::IfNode { .. } => {
                let branch = node.as_if_node()?;
                // A ternary has no keyword.
                let keyword = branch.if_keyword_loc()?;
                let statements = branch.statements();
                // Modifier forms and pattern guards put the statements first.
                let modifier = statements
                    .as_ref()
                    .is_some_and(|s| s.location().start_offset() < keyword.start_offset());
                (
                    keyword,
                    branch.predicate(),
                    statements.map(|s| s.location()),
                    modifier,
                )
            }
            Node::UnlessNode { .. } => {
                let branch = node.as_unless_node()?;
                let keyword = branch.keyword_loc();
                let statements = branch.statements();
                let modifier = statements
                    .as_ref()
                    .is_some_and(|s| s.location().start_offset() < keyword.start_offset());
                (
                    keyword,
                    branch.predicate(),
                    statements.map(|s| s.location()),
                    modifier,
                )
            }
            Node::WhileNode { .. } => {
                let loop_node = node.as_while_node()?;
                (
                    loop_node.keyword_loc(),
                    loop_node.predicate(),
                    loop_node.statements().map(|s| s.location()),
                    loop_node.closing_loc().is_none(),
                )
            }
            Node::UntilNode { .. } => {
                let loop_node = node.as_until_node()?;
                (
                    loop_node.keyword_loc(),
                    loop_node.predicate(),
                    loop_node.statements().map(|s| s.location()),
                    loop_node.closing_loc().is_none(),
                )
            }
            _ => return None,
        };
        (!modifier).then_some(Self {
            keyword,
            condition,
            body: statements,
        })
    }
}

/// Upstream's two actions as one edit: insert `" #{condition.source}"` after
/// the keyword and remove the condition's whole lines, or (with a body
/// statement on its last line) the condition up to that statement.
fn correction(conditional: &Conditional<'_>, file: &SourceFile) -> Option<Correction> {
    let keyword_end = conditional.keyword.end_offset();
    let condition = conditional.condition.location();
    let (start, end) = (condition.start_offset(), condition.end_offset());
    let last_line = file.line_of(end);
    let removal = match &conditional.body {
        Some(body) if file.line_of(body.start_offset()) == last_line => start..body.start_offset(),
        _ => file.line_start(file.line_of(start))..file.line_start(last_line + 1),
    };
    let source = std::str::from_utf8(condition.as_slice()).ok()?;
    Correction::from_edits(
        &file.bytes,
        vec![
            (keyword_end..keyword_end, format!(" {source}")),
            (removal, String::new()),
        ],
    )
}

#[cfg(test)]
mod tests;
