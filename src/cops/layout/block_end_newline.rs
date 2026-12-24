//! `Layout/BlockEndNewline` — the `end` or `}` of a multi-line block starts
//! its own line.
//!
//! A port of RuboCop's `on_block`/`on_numblock`/`on_itblock` (97f30c4, MIT)
//! over every parser block of the Prism translation (`parser_block`): a
//! multi-line block whose `loc.end` does not begin its line is reported
//! there (`Expression at L, C should be on its own line.`, with the 1-based
//! column), unless the text from the end of the block's last child (the
//! body, else the written parameters) to `loc.end` starts with `;` after
//! leading whitespace. Where the parser's last child is a location-less
//! `args` node (no parameters and no body) upstream raises, and nothing is
//! reported.
//!
//! The correction is upstream's: that text is replaced by a line break and
//! itself without its leading whitespace, or, when the body's call chain has
//! a heredoc argument (`last_heredoc_argument`: the last single-line-body
//! heredoc `str` argument of the body call, else of its receivers), the text
//! is removed and the line break and stripped text are inserted after that
//! heredoc's terminator.
use std::ops::Range;

use ruby_prism::Node;

use super::{
    heredoc::{call_type, ruby_space},
    parser_block::{ParserBlock, line_break},
};
use crate::{
    cops::{Cop, NodeContext, naming::heredoc::Heredoc},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct BlockEndNewline;

impl Cop for BlockEndNewline {
    fn name(&self) -> &'static str {
        "Layout/BlockEndNewline"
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
        let Some(block) = ParserBlock::of(node, cx) else {
            return;
        };
        let closing = block.closing.clone();
        // `node.single_line?`: rubocop-ast's `BlockNode` compares the lines
        // of `loc.begin` and `loc.end`, not the call's start.
        if file.line_of(block.opening.start) == file.line_of(closing.start) {
            return;
        }
        // `begins_its_line?(node.loc.end)`.
        let line_start = file.line_start(file.line_of(closing.start));
        if file.bytes[line_start..closing.start]
            .iter()
            .all(|&b| ruby_space(b))
        {
            return;
        }
        let Some(last_end) = block.last_child_end() else {
            return;
        };
        let offense_range = last_end..closing.end;
        let stripped = lstrip(&file.bytes[offense_range.clone()]);
        if stripped.starts_with(b";") {
            return;
        }
        let (line, col) = file.line_col(closing.start);
        let correction = cx
            .corrections_requested()
            .then(|| correction(&block, &offense_range, stripped, file))
            .flatten();
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: format!("Expression at {line}, {col} should be on its own line."),
            line,
            end_line: line,
            col,
        });
    }
}

/// Ruby's `String#lstrip`: leading whitespace and NULs.
fn lstrip(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&b| !(ruby_space(b) || b == 0))
        .unwrap_or(bytes.len());
    &bytes[start..]
}

/// The end of the terminator (the parser's `heredoc_end`) of a heredoc the
/// parser translation emits as a `str` (`str_type? && heredoc?`): a
/// `StringNode` whose body is exactly one line (an empty or multi-line body
/// is a `dstr`).
fn str_heredoc(file: &SourceFile, node: &Node<'_>) -> Option<usize> {
    let content = node.as_string_node()?.content_loc();
    let closing = Heredoc::of(node, file)?.closing;
    (!content.as_slice().is_empty()
        && file.line_of(closing.start_offset()) == file.line_of(content.start_offset()) + 1)
        .then(|| closing.start_offset() + closing.as_slice().trim_ascii_end().len())
}

/// `last_heredoc_argument(node.body)`: the last `str` heredoc argument of
/// the body when it is a single `send`/`csend`, else of its receiver,
/// recursively.
fn last_heredoc_argument(file: &SourceFile, body: &Node<'_>) -> Option<usize> {
    let statements = body.as_statements_node()?;
    let mut statements = statements.body().iter();
    let (Some(statement), None) = (statements.next(), statements.next()) else {
        return None;
    };
    let mut node = statement;
    loop {
        call_type(&node)?;
        let call = node.as_call_node()?;
        // A call with a literal block is a parser `block`, not a `send`.
        if call.block().is_some_and(|b| b.as_block_node().is_some()) {
            return None;
        }
        let found = call
            .arguments()
            .into_iter()
            .flat_map(|a| a.arguments().iter())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .find_map(|argument| str_heredoc(file, &argument));
        if found.is_some() {
            return found;
        }
        node = call.receiver()?;
    }
}

/// Upstream's edit: the text goes on its own line where it is, or after the
/// heredoc that the block's body ends with.
fn correction(
    block: &ParserBlock<'_>,
    offense_range: &Range<usize>,
    stripped: &[u8],
    file: &SourceFile,
) -> Option<Correction> {
    let heredoc = block
        .body
        .as_ref()
        .and_then(|body| last_heredoc_argument(file, body));
    let end = heredoc.unwrap_or(offense_range.end);
    let text = std::str::from_utf8(stripped).ok()?;
    let replacement = format!("{}{text}", line_break(file, end));
    let edits = match heredoc {
        Some(end) => vec![
            (offense_range.clone(), String::new()),
            (end..end, replacement),
        ],
        None => vec![(offense_range.clone(), replacement)],
    };
    Correction::from_edits(&file.bytes, edits)
}

#[cfg(test)]
mod tests;
