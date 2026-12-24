//! `Layout/LineContinuationLeadingSpace` — in a string broken over lines by a
//! backslash, the blanks at a break belong at the end of the earlier part.
//!
//! A port of RuboCop's `on_dstr` (97f30c4, MIT) at the fixed
//! `EnforcedStyle: trailing`. Upstream walks consecutive raw source lines of a
//! parser `dstr`: a line ending in `\` + `\n` is a continuation unless a
//! multi-line child of the `dstr` covers it (the backslash then belongs to a
//! token spanning to the next line), and the next line is reported when it
//! matches `/\A\s*['"]\s+/`: the blanks right after its opening quote.
//!
//! Of the Prism nodes the pinned translator turns into a `dstr`, only an
//! implicit concatenation of adjacent string literals (an
//! `InterpolatedStringNode` without an opening) can have such a line: in a
//! delimited string or a multi-line literal every line but the last ends
//! inside a multi-line child (a string piece, which the translator splits
//! at newlines, or an interpolation), and a heredoc's `dstr` is its one-line
//! opener. The children are the concatenated parts. As upstream, a backslash
//! before `\r\n` is not a continuation.
//!
//! The correction moves the blanks before the closing quote of the earlier
//! part. RuboCop raises an error when that part ends with another delimiter
//! (`%q(a) \`): then nothing is reported.
use std::ops::Range;

use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct LineContinuationLeadingSpace;

const MSG: &str = "Move leading spaces to the end of the previous line.";

/// Ruby's regexp `\s`.
fn blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c')
}

fn quote(byte: u8) -> bool {
    matches!(byte, b'\'' | b'"')
}

/// `TRAILING_STYLE_OFFENSE` on a raw line: the range (relative to the line
/// start) of the blanks after the opening quote.
fn leading_spaces(line: &[u8]) -> Option<Range<usize>> {
    let indent = line.iter().take_while(|b| blank(**b)).count();
    if !quote(*line.get(indent)?) {
        return None;
    }
    let start = indent + 1;
    let blanks = line[start..].iter().take_while(|b| blank(**b)).count();
    (blanks > 0).then_some(start..start + blanks)
}

/// The offset of `LINE_1_ENDING`'s quote: the quote before the blanks before
/// the line's final `\` + `\n`.
fn closing_quote(file: &SourceFile, line_start: usize, next_line_start: usize) -> Option<usize> {
    let line = &file.bytes[line_start..next_line_start];
    let before = line.len().checked_sub(2)?;
    let blanks = line[..before]
        .iter()
        .rev()
        .take_while(|b| blank(**b))
        .count();
    let at = before.checked_sub(blanks + 1)?;
    quote(line[at]).then_some(line_start + at)
}

/// A part's line span, as parser's `first_line`/`last_line`.
fn lines(file: &SourceFile, part: &Node<'_>) -> (u32, u32) {
    let location = part.location();
    (
        file.line_of(location.start_offset()),
        file.last_line_of(location),
    )
}

impl Cop for LineContinuationLeadingSpace {
    fn name(&self) -> &'static str {
        "Layout/LineContinuationLeadingSpace"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_interpolated_string_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(dstr) = node.as_interpolated_string_node() else {
            return;
        };
        let location = dstr.location();
        if dstr.opening_loc().is_some() || !location.as_slice().contains(&b'\\') {
            return;
        }
        let parts: Vec<Node<'pr>> = dstr.parts().iter().collect();
        let first = file.line_of(location.start_offset());
        let last = file.last_line_of(location);
        // Lines a multi-line child covers (`first_line...last_line`).
        let mut covered = vec![false; (last - first) as usize];
        for part in &parts {
            let (from, to) = lines(file, part);
            for line in from..to {
                covered[(line - first) as usize] = true;
            }
        }
        for line in first..last {
            let one = file.line_start(line);
            let two = file.line_start(line + 1);
            let three = file.line_start(line + 2);
            if !file.bytes[one..two].ends_with(b"\\\n") || covered[(line - first) as usize] {
                continue;
            }
            let Some(blanks) = leading_spaces(&file.bytes[two..three]) else {
                continue;
            };
            let blanks = two + blanks.start..two + blanks.end;
            // RuboCop's cop fails there, on the lines after it too.
            let Some(closing) = closing_quote(file, one, two) else {
                return;
            };
            let (line_no, col) = file.line_col(blanks.start);
            let correction = cx
                .corrections_requested()
                .then(|| correction(file, closing, &blanks))
                .flatten();
            out.push(Offense {
                correction,
                cop: self.name(),
                severity: self.severity(),
                message: MSG.into(),
                line: line_no,
                end_line: file.line_of(blanks.end - 1),
                col,
            });
        }
    }
}

/// Remove the blanks and insert them at the closing quote of the line before.
fn correction(file: &SourceFile, closing: usize, blanks: &Range<usize>) -> Option<Correction> {
    let spaces = std::str::from_utf8(&file.bytes[blanks.clone()]).ok()?;
    Correction::from_edits(
        file,
        vec![
            (closing..closing, spaces.to_owned()),
            (blanks.clone(), String::new()),
        ],
    )
}

#[cfg(test)]
mod tests;
