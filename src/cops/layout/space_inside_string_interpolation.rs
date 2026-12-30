//! `Layout/SpaceInsideStringInterpolation` — no blank just inside the
//! delimiters of a string interpolation.
//!
//! A port of RuboCop's cop (97f30c4, MIT) at the fixed `EnforcedStyle:
//! no_space`. The inherited `Interpolation` callbacks (`on_dstr`,
//! `on_xstr`, `on_dsym`, `on_regexp`) call `on_interpolation` for every
//! `begin` child: Prism's `EmbeddedStatementsNode`, `#{...}` in a string,
//! heredoc, symbol, regexp (match-last-line included), backtick or `%x`
//! command, or `%W`/`%I` element (`#@a` is an embedded variable and is not
//! checked). An interpolation whose `#{` and `}` are on different lines is
//! accepted, as is an empty one (the parser-gem tokens `#{` and `}` are
//! adjacent: nothing but Ruby's layout whitespace between them). Otherwise
//! the spaces and tabs directly after `#{` and directly before `}` are
//! each reported (`Do not use space inside string interpolation.`) at their
//! range, as `SurroundingSpace#no_space_offenses`.
//!
//! The correction of the first offense of an interpolation removes the blanks
//! on both sides (`SpaceCorrector.remove_space`); the second has none.
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};

pub struct SpaceInsideStringInterpolation;

const MSG: &str = "Do not use space inside string interpolation.";

fn blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

impl Cop for SpaceInsideStringInterpolation {
    fn name(&self) -> &'static str {
        "Layout/SpaceInsideStringInterpolation"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_embedded_statements_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(interpolation) = node.as_embedded_statements_node() else {
            return;
        };
        let open = interpolation.opening_loc().end_offset();
        let close = interpolation.closing_loc().start_offset();
        if open > close || file.line_of(open) != file.line_of(close) {
            return;
        }
        let inside = &file.bytes[open..close];
        // Ruby's layout whitespace: the parser-gem tokens are adjacent.
        if inside
            .iter()
            .all(|b| matches!(b, b' ' | b'\t' | b'\x0b' | b'\x0c' | b'\r'))
        {
            return;
        }
        let left = inside.iter().take_while(|b| blank(**b)).count();
        let right = inside.iter().rev().take_while(|b| blank(**b)).count();
        let mut found = vec![open..open + left, close - right..close];
        found.retain(|range| !range.is_empty());
        let mut corrections =
            super::bracket_spacing::remove_spaces(self, cx, file, open..close, &found);
        for range in found {
            let (line, col) = file.line_col(range.start);
            out.push(Offense {
                correction: corrections.next().flatten(),
                cop: self.name(),
                severity: self.severity(),
                message: MSG.into(),
                line,
                end_line: line,
                col,
            });
        }
    }
}

#[cfg(test)]
mod tests;
