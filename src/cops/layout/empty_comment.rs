//! `Layout/EmptyComment` — a comment with no text.
//!
//! Fixed `AllowBorderComment: true` and `AllowMarginComment: true`: Prism's
//! comment tokens are chunked like upstream's `chunk_while` (each comment
//! starts on the line after the previous one, at the same character column),
//! and every comment of a chunk whose stripped texts are all exactly `#` is
//! reported. A chunk holding any text, a `##` border or an `=begin` document
//! is accepted.
//!
//! The correction is upstream's: an inline comment (code before it on its
//! line, including a heredoc opener) is removed with the spaces and tabs
//! around it; an own-line comment is removed with its whole line and line
//! break.
use std::ops::Range;

use crate::{
    cops::Cop,
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct EmptyComment;

struct Comment {
    range: Range<usize>,
    line: u32,
    col: u32,
    empty: bool,
}

/// Ruby's `String#strip` set: whitespace and NUL.
fn strippable(byte: u8) -> bool {
    matches!(
        byte,
        b'\0' | b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r'
    )
}

impl Cop for EmptyComment {
    fn name(&self) -> &'static str {
        "Layout/EmptyComment"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn check_parse(
        &self,
        result: &ruby_prism::ParseResult<'_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let comments: Vec<Comment> = result
            .comments()
            .map(|comment| {
                let location = comment.location();
                let range = text_range(file, location.start_offset(), location.end_offset());
                let text = &file.bytes[range.clone()];
                let kept = text.len() - text.iter().rev().take_while(|&&b| strippable(b)).count();
                let (line, col) = file.line_col(range.start);
                Comment {
                    empty: &text[..kept] == b"#",
                    range,
                    line,
                    col,
                }
            })
            .collect();
        let chunks: Vec<&[Comment]> = comments
            .chunk_by(|a, b| a.line + 1 == b.line && a.col == b.col)
            .filter(|chunk| chunk.iter().all(|comment| comment.empty))
            .collect();
        for chunk in chunks {
            for comment in chunk {
                out.push(Offense {
                    correction: Some(correction(file, comment)),
                    cop: self.name(),
                    severity: self.severity(),
                    message: "Source code comment is empty.".into(),
                    line: comment.line,
                    end_line: comment.line,
                    col: comment.col,
                });
            }
        }
    }
}

/// The comment's own bytes, without a line break Prism may include.
fn text_range(file: &SourceFile, start: usize, mut end: usize) -> Range<usize> {
    if end > start && file.bytes[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && file.bytes[end - 1] == b'\r' && file.bytes.get(end) == Some(&b'\n') {
        end -= 1;
    }
    start..end
}

/// Whether something precedes the comment on its line, a leading BOM too.
fn inline(file: &SourceFile, comment: &Comment) -> bool {
    file.bytes[file.line_start(comment.line)..comment.range.start]
        .iter()
        .any(|&b| !strippable(b))
}

fn correction(file: &SourceFile, comment: &Comment) -> Correction {
    let line_start = file.line_start(comment.line);
    let start = comment.range.start;
    let range = if inline(file, comment) {
        let space = |b: &u8| matches!(b, b' ' | b'\t');
        let before = file.bytes[line_start..start]
            .iter()
            .rev()
            .take_while(|b| space(b))
            .count();
        let after = file.bytes[comment.range.end..]
            .iter()
            .take_while(|b| space(b))
            .count();
        start - before..comment.range.end + after
    } else {
        line_start..file.line_start(comment.line + 1)
    };
    Correction {
        range,
        replacement: String::new(),
    }
}

#[cfg(test)]
mod tests;
