//! `Layout/SpaceAfterNot` — no space between a prefix `!` and its operand.
//!
//! A port of RuboCop's cop (97f30c4, MIT). A `!` send whose selector is
//! `!` (never the `not` keyword) is reported when its receiver starts more
//! than one byte after the `!` (any whitespace, a line break or a
//! continuation between them), unless the receiver is a unary `~` send
//! (`! ~x`, where removing the gap would read `!~`). The whole send is
//! highlighted (`Do not leave space between `!` and its argument.`), from
//! the `!` to the end of the receiver.
//!
//! The correction removes everything between the `!` and the receiver.
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct SpaceAfterNot;

const MSG: &str = "Do not leave space between `!` and its argument.";

/// Whether `node` is a unary `~` send (`~x`, not `x.~`).
fn unary_tilde(node: &Node<'_>) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.name().as_slice() == b"~"
            && !call.is_safe_navigation()
            && call
                .message_loc()
                .is_some_and(|selector| selector.start_offset() == node.location().start_offset())
    })
}

impl Cop for SpaceAfterNot {
    fn name(&self) -> &'static str {
        "Layout/SpaceAfterNot"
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
        if call.name().as_slice() != b"!" {
            return;
        }
        let (Some(receiver), Some(selector)) = (call.receiver(), call.message_loc()) else {
            return;
        };
        if selector.as_slice() != b"!" {
            return;
        }
        let start = node.location().start_offset();
        let operand = receiver.location().start_offset();
        if operand <= start + 1 || unary_tilde(&receiver) {
            return;
        }
        let correction = cx.corrections_requested().then(|| Correction {
            range: selector.end_offset()..operand,
            replacement: String::new(),
        });
        let end = ast::source_end(node).max(start + 1);
        let (line, col) = file.line_col(start);
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: MSG.into(),
            line,
            end_line: file.line_of(end - 1),
            col,
        });
    }
}

#[cfg(test)]
mod tests;
