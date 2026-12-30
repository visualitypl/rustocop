//! Shared bracket-adjacent gaps, using Prism delimiters rather than a lexer.
use std::ops::Range;

use ruby_prism::{Location, Node};

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::{Fact, SourceFile, tokens::Token},
};

/// `processed_source.sorted_tokens`: the indexes of the parser tokens, in a
/// stable sort by start.
static SORTED_TOKENS: Fact<Vec<usize>> = Fact::new();

/// `processed_source.tokens_within(start...end)`: the sorted tokens from the
/// first that starts at or after `start` to the first that ends at or after
/// `end`.
pub(super) fn tokens_within(file: &SourceFile, start: usize, end: usize) -> Vec<&Token> {
    let all = file.parser_tokens();
    let order = SORTED_TOKENS.get(file, || {
        let mut order: Vec<usize> = (0..all.len()).collect();
        order.sort_by_key(|&i| all[i].start);
        order
    });
    let first = order.partition_point(|&i| all[i].start < start);
    let last = order.partition_point(|&i| all[i].end < end);
    order
        .get(first..=last.min(order.len().saturating_sub(1)))
        .map_or_else(Vec::new, |tokens| tokens.iter().map(|&i| &all[i]).collect())
}

pub(super) fn offsets(
    delimiters: (Option<Location<'_>>, Option<Location<'_>>),
) -> Option<(usize, usize)> {
    let (Some(left), Some(right)) = delimiters else {
        return None;
    };
    (left.as_slice() == b"[" && right.as_slice() == b"]")
        .then(|| (left.start_offset(), right.start_offset()))
}

pub(super) enum Kind {
    /// `empty_space`: `EnforcedStyleForEmptyBrackets: space`, so empty
    /// brackets hold exactly one space.
    Array {
        skip_left: bool,
        skip_right: bool,
        empty_space: bool,
    },
    Reference,
}

pub(super) fn check(
    cop: &dyn Cop,
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    delimiters: Option<(usize, usize)>,
    kind: Kind,
    out: &mut Vec<Offense>,
) {
    let (reference, skip_left, skip_right, empty_space) = match kind {
        Kind::Array {
            skip_left,
            skip_right,
            empty_space,
        } => (false, skip_left, skip_right, empty_space),
        Kind::Reference => (true, false, false, false),
    };
    let Some((left, right)) = delimiters else {
        return;
    };
    let start = left + 1;
    let end = right;
    let inside = &file.bytes[start..end];
    let kind = if reference { "reference" } else { "array" };
    if empty_gap(inside) {
        if empty_space {
            if inside != b" " {
                report(
                    cop,
                    cx,
                    file,
                    left..right + 1,
                    (start..end, " "),
                    format!("Use one space inside empty {kind} brackets."),
                    out,
                );
            }
        } else if !inside.is_empty() {
            report(
                cop,
                cx,
                file,
                left..right + 1,
                (start..end, ""),
                format!("Do not use space inside empty {kind} brackets."),
                out,
            );
        }
        return;
    }
    // A plain setter's RHS belongs to its send, while compound/multiple
    // assignment RHSs do not. Literal blocks are outside the send as well.
    let send_end = if node.as_call_node().is_some() {
        crate::cops::ast::source_end(node)
    } else {
        right + 1
    };
    if reference
        && file.line_of(node.location().start_offset()) != file.line_of(send_end.saturating_sub(1))
    {
        return;
    }
    let mut found = Vec::new();
    let blanks = inside.iter().take_while(|b| matches!(b, b' ' | b'\t'));
    let first = start + blanks.count();
    // Unlike parentheses, array openings still report blanks before a newline.
    // A following comment token alone exempts this side in the pinned cop.
    let next = start + skip_gap(inside);
    let next_is_comment = file
        .comments()
        .binary_search_by_key(&next, |r| r.start)
        .is_ok();
    if !skip_left && first > start && !next_is_comment {
        found.push(start..first);
    }
    let blanks = inside.iter().rev();
    let last = end - blanks.take_while(|b| matches!(b, b' ' | b'\t')).count();
    // A closing bracket on its own line belongs to multiline indentation.
    if !skip_right && last < end && file.bytes[last - 1] != b'\n' {
        found.push(last..end);
    }
    let mut corrections = remove_spaces(cop, cx, file, start..end, &found);
    for highlight in found {
        push(
            cop,
            file,
            highlight,
            corrections.next().flatten(),
            format!("Do not use space inside {kind} brackets."),
            out,
        );
    }
}

/// The corrections of the offenses at the blanks `found` at the ends of
/// `inside`: the first one that no directive disables removes the blanks of
/// both ends. Each removes its own when the code between them is not UTF-8, which a replacement cannot
/// hold.
pub(super) fn remove_spaces(
    cop: &dyn Cop,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    inside: Range<usize>,
    found: &[Range<usize>],
) -> std::vec::IntoIter<Option<Correction>> {
    let corrections = if !cx.corrections_requested() {
        Vec::new()
    } else if let Some(both) = remove_space(file, inside.start, inside.end) {
        let enabled = |r: &Range<usize>| {
            let (first, last) = (file.line_of(r.start), file.line_of(r.end));
            file.cop_enabled_for_lines(cop.name(), first, last)
        };
        let mut corrections = vec![None; found.iter().take_while(|r| !enabled(r)).count()];
        corrections.push(Some(both));
        corrections
    } else {
        let own = found.iter().map(|range| {
            Some(Correction {
                range: range.clone(),
                replacement: String::new(),
            })
        });
        own.collect()
    };
    corrections.into_iter()
}

/// `SpaceCorrector.remove_space` between two tokens, the first of which ends
/// at `left` and the second of which starts at `right`: the spaces and tabs
/// next to each, a closing token's indentation too.
pub(super) fn remove_space(file: &SourceFile, left: usize, right: usize) -> Option<Correction> {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t');
    let inside = &file.bytes[left..right];
    let after = inside.iter().take_while(blank).count();
    let before = inside.iter().rev().take_while(blank).count();
    let edits = [left..left + after, right - before..right];
    Correction::from_edits(file, edits.map(|range| (range, String::new())).to_vec())
}

/// Line-continuation bytes are not tokens between otherwise empty brackets.
pub(super) fn empty_gap(bytes: &[u8]) -> bool {
    skip_gap(bytes) == bytes.len()
}

pub(super) fn skip_gap(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..].starts_with(b"\\\n") {
            i += 2;
        } else if bytes[i..].starts_with(b"\\\r\n") {
            i += 3;
        } else {
            break;
        }
    }
    i
}

fn report(
    cop: &dyn Cop,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    highlight: Range<usize>,
    (range, replacement): (Range<usize>, &str),
    message: String,
    out: &mut Vec<Offense>,
) {
    let correction = cx.corrections_requested().then(|| Correction {
        range,
        replacement: replacement.to_owned(),
    });
    push(cop, file, highlight, correction, message, out);
}

fn push(
    cop: &dyn Cop,
    file: &SourceFile,
    highlight: Range<usize>,
    correction: Option<Correction>,
    message: String,
    out: &mut Vec<Offense>,
) {
    let (line, col) = file.line_col(highlight.start);
    out.push(Offense {
        correction,
        cop: cop.name(),
        severity: cop.severity(),
        message,
        line,
        // Parser's `last_line`: a highlight ending in a newline reaches the next line.
        end_line: file.line_of(highlight.end),
        col,
    });
}
