//! `Layout/MultilineBlockLayout` — a multi-line block's parameters sit on
//! the line of its opening `do`/`{`, and its body starts on a later line.
//!
//! A port of RuboCop's `on_block`/`on_numblock`/`on_itblock` (97f30c4, MIT)
//! over every parser block of the Prism translation (`parser_block`):
//! calls and `super` with a literal block and `->` lambdas, with written,
//! numbered or `it` parameters. A multi-line block whose written parameters
//! end on another line than `loc.begin` is reported at the parameters
//! (`Block argument expression is not on the same line as the block
//! start.`) unless joining them onto that line would exceed
//! `Layout/LineLength`'s `Max` (120, or the configured one;
//! `needed_length_for_args`, with `block_arg_string` and its trailing comma
//! rule), and a body starting on `loc.begin`'s line is reported at the body
//! (`Block body expression is on the same line as the block start.`).
//!
//! The correction is upstream's single `autocorrect` (the same for both
//! findings): the parameters are rewritten as ` |a, (b, c)|` right after
//! `loc.begin`, replacing the spaces after them too, and a body on the line
//! of `loc.begin` (or of the rewritten parameters) gets `"\n  "` and the
//! block's start column in spaces before it.
use std::ops::Range;

use ruby_prism::Node;

use super::parser_block::{ParserBlock, line_break};
use crate::{
    cops::{
        Companions, Cop, NodeContext,
        walk::{NodeVisitor, walk},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct MultilineBlockLayout {
    max_line_length: Option<usize>,
}

impl Default for MultilineBlockLayout {
    fn default() -> Self {
        Self {
            max_line_length: Some(120),
        }
    }
}

const MSG: &str = "Block body expression is on the same line as the block start.";
const ARG_MSG: &str = "Block argument expression is not on the same line as the block start.";

impl Cop for MultilineBlockLayout {
    fn name(&self) -> &'static str {
        "Layout/MultilineBlockLayout"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            max_line_length: companions.line_length_limit,
        }))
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
        // `node.single_line?`: rubocop-ast's `BlockNode` compares the lines
        // of `loc.begin` and `loc.end`, not the call's start.
        let begin_line = file.line_of(block.opening.start);
        if begin_line == file.line_of(block.closing.start) {
            return;
        }
        let arguments = block.arguments();
        let misplaced_args = arguments.as_ref().filter(|args| {
            file.last_line_of(args.location()) != begin_line
                && !self.line_break_necessary_in_args(&block, args, file)
        });
        if let Some(args) = misplaced_args {
            self.report(&block, range(args), ARG_MSG, cx, file, out);
        }
        if let Some(body) = block.body_range()
            && file.line_of(body.start) == begin_line
        {
            self.report(&block, body, MSG, cx, file, out);
        }
    }
}

fn range(node: &Node<'_>) -> Range<usize> {
    let location = node.location();
    location.start_offset()..location.end_offset()
}

impl MultilineBlockLayout {
    /// `line_break_necessary_in_args?`.
    fn line_break_necessary_in_args(
        &self,
        block: &ParserBlock<'_>,
        args: &Node<'_>,
        file: &SourceFile,
    ) -> bool {
        let Some(max) = self.max_line_length else {
            return false;
        };
        // `node.source.lines.first`, with its line break.
        let first_line_end = file.line_start(file.line_of(block.start) + 1);
        let first_line = &file.bytes[block.start..first_line_end.max(block.start)];
        let pipes = if first_line.ends_with(b"|\n") || first_line.ends_with(b"|\r\n") {
            1
        } else {
            3
        };
        let chomped = first_line
            .strip_suffix(b"\n")
            .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
            .or_else(|| first_line.strip_suffix(b"\r"))
            .unwrap_or(first_line);
        let column = file.line_col(block.start).1 as usize - 1;
        let needed =
            column + pipes + chars(chomped) + chars(ArgString::of(args, file).upstream.as_bytes());
        needed > max
    }

    fn report(
        &self,
        block: &ParserBlock<'_>,
        expression: Range<usize>,
        message: &str,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let correction = cx
            .corrections_requested()
            .then(|| correction(block, file))
            .flatten();
        let (line, col) = file.line_col(expression.start);
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: message.to_owned(),
            line,
            end_line: file.line_of(expression.end.saturating_sub(1).max(expression.start)),
            col,
        });
    }
}

/// The number of characters (UTF-8 scalar values; other bytes count one).
fn chars(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| b & 0xc0 != 0x80).count()
}

/// `block_arg_string` for the parameters: each parser argument's source
/// (block-local variables included), destructuring as `(...)`, joined by
/// `, `, with a `,` appended at every level by `include_trailing_comma?`.
struct ArgString {
    upstream: String,
    /// Upstream's `include_trailing_comma?`: exactly one argument-type
    /// descendant and a `,` anywhere in the parameters' source.
    trailing_comma: bool,
    /// A parameter source that is not UTF-8 (a BINARY or legacy byte): the
    /// `String` rewrite cannot copy it byte for byte.
    not_utf8: bool,
}

/// Counts upstream's `argument_type?` descendants.
#[derive(Default)]
struct Census {
    arguments: usize,
}

impl<'pr> NodeVisitor<'pr> for Census {
    fn enter(&mut self, node: Node<'pr>) {
        match node {
            Node::RequiredParameterNode { .. }
            | Node::OptionalParameterNode { .. }
            | Node::RestParameterNode { .. }
            | Node::RequiredKeywordParameterNode { .. }
            | Node::OptionalKeywordParameterNode { .. }
            | Node::KeywordRestParameterNode { .. }
            | Node::BlockParameterNode { .. }
            | Node::ForwardingParameterNode { .. }
            | Node::BlockLocalVariableNode { .. } => self.arguments += 1,
            // A destructuring splat is a parser `restarg`.
            Node::MultiTargetNode { .. } => {
                let target = node.as_multi_target_node().unwrap();
                if target.rest().is_some_and(|r| r.as_splat_node().is_some()) {
                    self.arguments += 1;
                }
            }
            _ => {}
        }
    }
}

impl ArgString {
    fn of(args: &Node<'_>, file: &SourceFile) -> Self {
        let mut census = Census::default();
        walk(&mut census, args);
        let source = &file.bytes[range(args)];
        let trailing_comma = census.arguments == 1 && source.contains(&b',');
        let mut this = Self {
            upstream: String::new(),
            trailing_comma,
            not_utf8: false,
        };
        let Some(params) = args.as_block_parameters_node() else {
            return this;
        };
        let mut children: Vec<Node<'_>> = Vec::new();
        if let Some(p) = params.parameters() {
            children.extend(p.requireds().iter());
            children.extend(p.optionals().iter());
            children.extend(p.rest());
            children.extend(p.posts().iter());
            children.extend(p.keywords().iter());
            children.extend(p.keyword_rest());
            children.extend(p.block().map(|b| b.as_node()));
        }
        children.extend(params.locals().iter());
        children.sort_by_key(|c| c.location().start_offset());
        this.upstream = this.join(&children, file);
        this
    }

    fn join(&mut self, children: &[Node<'_>], file: &SourceFile) -> String {
        let mut parts = Vec::new();
        for child in children {
            if let Some(target) = child.as_multi_target_node() {
                let mut inner: Vec<Node<'_>> = target.lefts().iter().collect();
                inner.extend(target.rest());
                inner.extend(target.rights().iter());
                inner.sort_by_key(|c| c.location().start_offset());
                parts.push(format!("({})", self.join(&inner, file)));
            } else if child.as_implicit_rest_node().is_none() {
                let bytes = &file.bytes[range(child)];
                // A lossy copy still measures `needed_length_for_args`.
                self.not_utf8 |= std::str::from_utf8(bytes).is_err();
                parts.push(String::from_utf8_lossy(bytes).into_owned());
            }
        }
        let mut joined = parts.join(", ");
        if self.trailing_comma {
            joined.push(',');
        }
        joined
    }
}

/// Upstream's `autocorrect`; it raises an error for a lambda's misplaced
/// parameters, which precede `loc.begin`.
fn correction(block: &ParserBlock<'_>, file: &SourceFile) -> Option<Correction> {
    let begin_line = file.line_of(block.opening.start);
    let mut edits = Vec::new();
    let mut before_body_line = begin_line;
    if let Some(args) = block.arguments()
        && file.last_line_of(args.location()) != begin_line
    {
        let string = ArgString::of(&args, file);
        if block.lambda || string.not_utf8 {
            return None;
        }
        let end = args.location().end_offset();
        let blanks = file.bytes[end..].iter();
        let end = end + blanks.take_while(|b| matches!(b, b' ' | b'\t')).count();
        edits.push(Edit::Replace(
            block.opening.end..end,
            format!(" |{}|", string.upstream),
        ));
        before_body_line = file.last_line_of(args.location());
    }
    if let Some(body) = block.body_range()
        && file.line_of(body.start) == before_body_line
    {
        let column = file.line_col(block.start).1 as usize - 1;
        let text = format!("{}  {}", line_break(file, body.start), " ".repeat(column));
        // Before the first statement, or before a body that starts with `(`.
        let first = block.body.as_ref().and_then(|b| b.as_statements_node());
        let first = first.and_then(|statements| statements.body().first());
        let first = first.filter(|_| file.bytes[body.start] != b'(');
        let first = first.map_or(body, |statement| {
            let location = statement.location();
            location.start_offset()..location.end_offset()
        });
        edits.push(Edit::Before(first, text));
    }
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests;
