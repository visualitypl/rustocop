//! Brace offense construction.
use std::ops::Range;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

/// Ruby's `\s` includes vertical tabs, unlike Rust's ASCII whitespace predicate.
pub(super) fn is_ruby_whitespace(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == 0x0b
}

#[allow(clippy::too_many_arguments)]
pub(super) fn report(
    cop: &dyn Cop,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    highlight: Range<usize>,
    range: Range<usize>,
    replacement: &str,
    message: &str,
    out: &mut Vec<Offense>,
) {
    let correction = cx.corrections_requested().then(|| Correction {
        range,
        replacement: replacement.to_owned(),
    });
    let (line, col) = file.line_col(highlight.start);
    out.push(Offense {
        correction,
        cop: cop.name(),
        severity: cop.severity(),
        message: message.to_owned(),
        line,
        // Parser's `last_line` is the line of the end offset: a highlight
        // ending in a newline reaches the next line, so its directives count.
        end_line: file.line_of(highlight.end),
        col,
    });
}
