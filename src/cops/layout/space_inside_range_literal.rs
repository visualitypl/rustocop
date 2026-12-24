//! `Layout/SpaceInsideRangeLiteral` — no blank around the operator of a
//! range literal.
//!
//! A port of RuboCop's cop (97f30c4, MIT). `on_irange`/`on_erange` are
//! Prism's `RangeNode` (inclusive and exclusive, beginless and endless
//! included; a flip-flop is a `FlipFlopNode` and is not checked). Upstream
//! tests the node's source text: the first operator directly followed by a
//! line break has that break and the whitespace after it removed (a
//! multi-line range written `0..` + line break is accepted), then the text
//! is reported (`Space inside range literal.`, at the whole node) when any
//! occurrence of the operator is preceded or followed by Ruby `\s`. The
//! test is textual, as upstream: an operator spelled inside an operand
//! (`'a .. b'..'z'`, the `...` of a nested range) counts too.
//!
//! The correction rewrites that text the same way: the line break after the
//! first operator that has one, the blanks before the first operator with one
//! and the blanks after the first operator with one are removed.
use std::sync::LazyLock;

use regex::bytes::Regex;
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct SpaceInsideRangeLiteral;

const MSG: &str = "Space inside range literal.";

/// The patterns of RuboCop's textual steps for `..` and `...`: the operator
/// before a line break, a blank next to it, before it and after it.
static PATTERNS: LazyLock<[[Regex; 4]; 2]> = LazyLock::new(|| {
    [r"\.\.", r"\.\.\."].map(|op| {
        [
            format!(r"(?-u)({op})\r?\n\s*"),
            format!(r"(?-u)\s{op}|{op}\s"),
            format!(r"(?-u)\s+({op})"),
            format!(r"(?-u)({op})\s+"),
        ]
        .map(|pattern| Regex::new(&pattern).expect("a valid pattern"))
    })
});

/// The corrected source of a range literal, `None` when it has no offense.
/// Every step works on the first match, even one inside an operand.
fn corrected(text: &[u8], op: &[u8]) -> Option<Vec<u8>> {
    let [line_break, blank, before, after] = &PATTERNS[usize::from(op == b"...")];
    let text = line_break.replace(text, &b"$1"[..]);
    if !blank.is_match(&text) {
        return None;
    }
    let text = before.replace(&text, &b"$1"[..]);
    Some(after.replace(&text, &b"$1"[..]).into_owned())
}

impl Cop for SpaceInsideRangeLiteral {
    fn name(&self) -> &'static str {
        "Layout/SpaceInsideRangeLiteral"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_range_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(range) = node.as_range_node() else {
            return;
        };
        let location = node.location();
        let operator = range.operator_loc();
        let Some(replacement) = corrected(location.as_slice(), operator.as_slice()) else {
            return;
        };
        let correction = cx
            .corrections_requested()
            .then(|| {
                let range = location.start_offset()..location.end_offset();
                Correction::replacing(&file.bytes, range, replacement)
            })
            .flatten();
        let (line, col) = file.line_col(location.start_offset());
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: MSG.into(),
            line,
            end_line: file.last_line_of(location),
            col,
        });
    }
}

#[cfg(test)]
mod tests;
