//! Small fixed-default projection shared by the alignment consumers.
//! Anchors are display columns; diagnostics and edits retain original byte ranges.
use crate::{
    cops::{
        naming::heredoc::Heredoc,
        walk::{NodeVisitor, walk},
    },
    offense::Correction,
    source::{Fact, SourceFile},
};
use ruby_prism::Node;
use std::ops::Range;
mod display_width;

pub(super) const INDENT: usize = 2;

fn prefix(file: &SourceFile, offset: usize) -> &[u8] {
    let start = file.line_start(file.line_of(offset));
    let prefix = &file.bytes[start..offset];
    if start == 0 {
        prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix)
    } else {
        prefix
    }
}

pub(super) fn effective_column(file: &SourceFile, offset: usize) -> usize {
    let projected = file.match_pattern_source(prefix(file, offset));
    std::str::from_utf8(&projected).map_or(projected.len(), |s| s.chars().count())
}

pub(super) fn display_column(file: &SourceFile, offset: usize) -> usize {
    let prefix = prefix(file, offset);
    // The existing bounded reference-buffer projection handles legacy encodings
    // and UTF8-MAC without transcoding offsets or changing diagnostic columns.
    let projected = file.match_pattern_source(prefix);
    std::str::from_utf8(&projected).map_or(projected.len(), display_width::width)
}

pub(super) fn starts_line(file: &SourceFile, offset: usize) -> bool {
    // Ruby's /\s/ includes vertical tab, unlike Rust's ASCII whitespace set.
    prefix(file, offset)
        .iter()
        .all(|b| b.is_ascii_whitespace() || *b == b'\x0b')
}

/// Port of `EndKeywordAlignment#check_end_kw_alignment` for one fixed style:
/// `end` is aligned when it is on the anchor's first line or at the anchor's
/// display column. Otherwise returns the upstream message, whose columns are
/// 0-based characters.
pub(super) fn misaligned_end(
    file: &SourceFile,
    anchor: &Range<usize>,
    end: usize,
) -> Option<String> {
    let (align_line, align_col) = file.line_col(anchor.start);
    let (line, col) = file.line_col(end);
    if line == align_line || display_column(file, anchor.start) == display_column(file, end) {
        return None;
    }
    Some(format!(
        "`end` at {line}, {} is not aligned with `{}` at {align_line}, {}.",
        col - 1,
        String::from_utf8_lossy(&file.bytes[anchor.clone()]).replace("\r\n", "\n"),
        align_col - 1,
    ))
}

/// `EndKeywordAlignment#start_line_range`: the line holding `offset`, from its
/// first to its last non-whitespace character (Ruby's `\s`).
pub(super) fn start_line_range(file: &SourceFile, offset: usize) -> Range<usize> {
    let line = file.line_of(offset);
    let mut start = file.line_start(line);
    let mut text = file.line_text(line);
    if line == 1
        && let Some(rest) = text.strip_prefix(b"\xef\xbb\xbf")
    {
        start += 3;
        text = rest;
    }
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r');
    let first = text.iter().position(|b| !blank(b)).unwrap_or(0);
    let last = text
        .iter()
        .rposition(|b| !blank(b))
        .map_or(first, |i| i + 1);
    start + first..start + last.max(first)
}

/// RuboCop's `AlignmentCorrector.align_end`: the whitespace before `end`
/// becomes `indentation`, or `end` moves to its own, indented line.
pub(super) fn align_end(file: &SourceFile, end: usize, indentation: &str) -> Correction {
    reindent(file, end, indentation).unwrap_or_else(|| Correction {
        range: end..end,
        replacement: format!("\n{indentation}"),
    })
}

/// The replacement of a keyword's `whitespace_range`, all that precedes it on
/// its line, by `indentation`; `None` when there is code in it.
pub(super) fn reindent(file: &SourceFile, end: usize, indentation: &str) -> Option<Correction> {
    let line = file.line_of(end);
    let mut start = file.line_start(line);
    if line == 1 && file.bytes.starts_with(b"\xef\xbb\xbf") {
        start = start.max(3);
    }
    super::element_indentation::blank(&file.bytes[start..end]).then(|| Correction {
        range: start..end,
        replacement: indentation.to_owned(),
    })
}

pub(super) struct Alignment {
    pub expression: Range<usize>,
    pub delta: i64,
}
impl Alignment {
    pub fn new(file: &SourceFile, expression: Range<usize>, expected: usize) -> Option<Self> {
        let delta = expected as i64 - display_column(file, expression.start) as i64;
        (delta != 0).then_some(Self { expression, delta })
    }

    /// `AlignmentCorrector.correct` of an AST node with this expression.
    pub fn correction(&self, file: &SourceFile, root: &Node<'_>) -> Option<Correction> {
        Correction::from_edits(&file.bytes, self.node_edits(file, root))
    }

    fn node_edits(&self, file: &SourceFile, root: &Node<'_>) -> Vec<(Range<usize>, String)> {
        let strings = &strings(file, root).nodes;
        let first = strings.partition_point(|s| s.0 < self.expression.start);
        let end = strings.partition_point(|s| s.0 < self.expression.end);
        self.edits(file, &insides(&strings[first..end]))
    }

    /// `AlignmentCorrector.correct` of a source range, which spares the
    /// strings around it too.
    pub fn range_correction(&self, file: &SourceFile, root: &Node<'_>) -> Option<Correction> {
        Correction::from_edits(&file.bytes, self.edits(file, &strings(file, root).insides))
    }

    /// `autocorrect_line` for the expression's start and each of its further
    /// lines, except inside the strings of `insides`.
    fn edits(&self, file: &SourceFile, insides: &[Range<usize>]) -> Vec<(Range<usize>, String)> {
        let Range { start, end } = self.expression.clone();
        let comments = file.comments();
        let index = comments.partition_point(|c| c.start < start);
        if comments[index..]
            .iter()
            .take_while(|c| c.end <= end)
            .any(|c| file.bytes[c.clone()].starts_with(b"=begin"))
        {
            return Vec::new();
        }
        let in_string = |range: &Range<usize>| {
            let after = insides.partition_point(|inside| inside.start <= range.start);
            after > 0 && insides[after - 1].end >= range.end
        };
        let width = self.delta.unsigned_abs() as usize;
        let mut edits = Vec::new();
        let first = file.line_of(start);
        for line in first..=file.line_of(end.saturating_sub(1).max(start)) {
            let at = if line == first {
                start
            } else {
                file.line_start(line)
            };
            let range = if self.delta > 0 {
                at..at
            } else if file.bytes.get(at) == Some(&b' ') {
                at..(at + width).min(file.bytes.len())
            } else {
                match at.checked_sub(width) {
                    Some(start) => start..at,
                    None => continue,
                }
            };
            if in_string(&range) {
                continue;
            }
            if self.delta > 0 {
                let rest = &file.bytes[at..];
                if !rest.starts_with(b"\n") && !rest.starts_with(b"\r\n") {
                    edits.push((range, " ".repeat(width)));
                }
            } else if file.bytes[range.clone()]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t'))
            {
                edits.push((range, String::new()));
            }
        }
        edits
    }
}

/// `AlignmentCorrector.correct` of the source range of each of `lines`.
pub(super) fn shift_lines(
    file: &SourceFile,
    root: &Node<'_>,
    lines: impl IntoIterator<Item = u32>,
    delta: i64,
) -> Option<Correction> {
    let ranges = lines.into_iter().map(|line| {
        let start = file.line_start(line);
        start..start + file.line_text(line).len()
    });
    shift_ranges(file, root, ranges, delta)
}

/// `AlignmentCorrector.correct` of each of `ranges`.
pub(super) fn shift_ranges(
    file: &SourceFile,
    root: &Node<'_>,
    ranges: impl IntoIterator<Item = Range<usize>>,
    delta: i64,
) -> Option<Correction> {
    let insides = &strings(file, root).insides;
    let edits = ranges
        .into_iter()
        .flat_map(|expression| Alignment { expression, delta }.edits(file, insides));
    Correction::from_edits(&file.bytes, edits.collect())
}

/// `AlignmentCorrector.correct` of the AST nodes with these expressions.
pub(super) fn shift_nodes(
    file: &SourceFile,
    root: &Node<'_>,
    expressions: impl IntoIterator<Item = Range<usize>>,
    delta: i64,
) -> Option<Correction> {
    let edits = expressions
        .into_iter()
        .flat_map(|expression| Alignment { expression, delta }.node_edits(file, root));
    Correction::from_edits(&file.bytes, edits.collect())
}

/// `AlignmentCorrector.string_ranges` of the whole file.
struct Strings {
    /// The start of each heredoc or delimited string, by offset, and its
    /// inside.
    nodes: Vec<(usize, Range<usize>)>,
    /// The insides, as [`insides`] gives them.
    insides: Vec<Range<usize>>,
}

/// The insides of `strings` by start, each with the furthest end so far, for
/// one binary search per range.
fn insides(strings: &[(usize, Range<usize>)]) -> Vec<Range<usize>> {
    let mut insides: Vec<Range<usize>> = strings.iter().map(|s| s.1.clone()).collect();
    insides.sort_by_key(|inside| inside.start);
    let mut furthest = 0;
    for inside in &mut insides {
        furthest = furthest.max(inside.end);
        inside.end = furthest;
    }
    insides
}

fn strings<'f>(file: &'f SourceFile, root: &Node<'_>) -> &'f Strings {
    static STRINGS: Fact<Strings> = Fact::new();
    struct Found<'f>(Vec<(usize, Range<usize>)>, &'f SourceFile);
    impl<'pr> NodeVisitor<'pr> for Found<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            if let Some(heredoc) = Heredoc::of(&node, self.1) {
                let closing = heredoc.closing.as_slice();
                let end = heredoc.closing.start_offset() + closing.trim_ascii_end().len();
                self.0
                    .push((heredoc.opening.start_offset(), heredoc.body.start..end));
                return;
            }
            let (opening, closing) = match &node {
                Node::StringNode { .. } => node
                    .as_string_node()
                    .map(|s| (s.opening_loc(), s.closing_loc())),
                Node::InterpolatedStringNode { .. } => node
                    .as_interpolated_string_node()
                    .map(|s| (s.opening_loc(), s.closing_loc())),
                Node::XStringNode { .. } => node
                    .as_x_string_node()
                    .map(|s| (Some(s.opening_loc()), Some(s.closing_loc()))),
                Node::InterpolatedXStringNode { .. } => node
                    .as_interpolated_x_string_node()
                    .map(|s| (Some(s.opening_loc()), Some(s.closing_loc()))),
                _ => None,
            }
            .unwrap_or_default();
            if let (Some(opening), Some(closing)) = (opening, closing) {
                self.0.push((
                    opening.start_offset(),
                    opening.end_offset()..closing.start_offset(),
                ));
            }
        }
    }
    STRINGS.get(file, || {
        let mut found = Found(Vec::new(), file);
        walk(&mut found, root);
        found.0.sort_by_key(|string| string.0);
        Strings {
            insides: insides(&found.0),
            nodes: found.0,
        }
    })
}

/// `Layout/EndAlignment`'s `EnforcedStyleAlignWith`, which
/// `Layout/ElseAlignment` and `Layout/IndentationWidth` read too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EndAlignWith {
    #[default]
    Keyword,
    Variable,
    StartOfLine,
}

impl EndAlignWith {
    /// The style a `rustocop.toml` names.
    pub fn parse(name: &str) -> Self {
        match name {
            "variable" => EndAlignWith::Variable,
            "start_of_line" => EndAlignWith::StartOfLine,
            _ => EndAlignWith::Keyword,
        }
    }

    /// `EndKeywordAlignment#variable_alignment?`: whether a construct on the
    /// right of `owner` (see [`assignment_owner`]) takes the owner as its
    /// base: in a style other than `keyword`, when the construct starts on
    /// the owner's first line.
    pub(super) fn aligns_with_owner(
        self,
        file: &SourceFile,
        owner: &Node<'_>,
        rhs: &Node<'_>,
    ) -> bool {
        self != EndAlignWith::Keyword
            && file.line_of(rhs.location().start_offset())
                <= file.line_of(owner.location().start_offset())
    }
}

fn span(node: &Node<'_>) -> (usize, usize) {
    (node.location().start_offset(), node.location().end_offset())
}

/// RuboCop's `CheckAssignment`, from the right-hand side: the assignment,
/// or the call with arguments, whose `extract_rhs` (the value, or the last
/// argument) leads to `node` through `first_part_of_call_chain` (receivers
/// of calls). With `leading`, as `EndAlignment#leading_node`, the way then
/// goes on through `(…)`, `||` and `&&` (their first child). A call with
/// `&.` counts only with `csend` (a cop that also registers `on_csend`).
/// `ancestors` are innermost first.
pub(super) fn assignment_owner<'a, 'pr: 'a>(
    node: &Node<'pr>,
    ancestors: impl Iterator<Item = &'a Node<'pr>>,
    leading: bool,
    csend: bool,
) -> Option<&'a Node<'pr>> {
    let ancestors: Vec<&Node<'pr>> = ancestors.collect();
    let mut current = span(node);
    let mut i = 0;
    while leading && let Some(ancestor) = ancestors.get(i) {
        let first_statement = ancestor
            .as_statements_node()
            .and_then(|statements| statements.body().iter().next());
        if first_statement.is_some_and(|first| span(&first) == current)
            && let Some(parentheses) = ancestors
                .get(i + 1)
                .filter(|p| p.as_parentheses_node().is_some())
        {
            current = span(parentheses);
            i += 2;
        } else if ancestor
            .as_or_node()
            .is_some_and(|or| span(&or.left()) == current)
            || ancestor
                .as_and_node()
                .is_some_and(|and| span(&and.left()) == current)
        {
            current = span(ancestor);
            i += 1;
        } else {
            break;
        }
    }
    while let Some(call) = ancestors.get(i).and_then(|n| n.as_call_node())
        && call
            .receiver()
            .is_some_and(|receiver| span(&receiver) == current)
    {
        current = span(ancestors[i]);
        i += 1;
    }
    let parent = ancestors.get(i)?;
    if crate::cops::ast::is_assignment(parent) {
        let value = super::multiline_expression::assignment_value(parent)?;
        return (span(&value) == current).then_some(*parent);
    }
    let last = parent.as_arguments_node()?.arguments().iter().last()?;
    let owner = ancestors.get(i + 1)?;
    let call = owner.as_call_node()?;
    let block_pass = call
        .block()
        .is_some_and(|b| b.as_block_argument_node().is_some());
    (span(&last) == current && !block_pass && (csend || !call.is_safe_navigation()))
        .then_some(*owner)
}

#[cfg(test)]
mod tests {
    use crate::cops::{
        Cop,
        layout::{AccessModifierIndentation, ArgumentAlignment, AssignmentIndentation},
        testing::assert_correction,
    };

    #[test]
    fn out_of_scope_readers_and_observer_lookalikes_allow_every_consumer() {
        for (cop, stem, fixed) in [
            (
                &AssignmentIndentation as &dyn Cop,
                "value =\n1\n",
                "value =\n  1\n",
            ),
            (
                &AccessModifierIndentation::default(),
                "class C\nprivate\n  def f; end\nend\n",
                "class C\n  private\n  def f; end\nend\n",
            ),
            (&ArgumentAlignment::default(), "f(1,\n2)\n", "f(1,\n  2)\n"),
        ] {
            for reader in [
                "p File.read('example.rb')",
                "F = File; p F.read(path)",
                "p STDIN.read",
                "p input.read",
                "system('cat example.rb')",
                "p `cat example.rb`",
                "for line in STDIN; p line; end",
                "p [*STDIN]",
                "p STDIN.tell",
                "p STDIN.eof?",
                "C.new",
                "p DATA",
                "p 'Object.const_get(:DATA)'\n__END__\npayload",
                "# __FILE__ __dir__ $0 $PROGRAM_NAME caller caller_locations source_location SCRIPT_LINES__ DATA\np 'caller __FILE__ SCRIPT_LINES__'",
                "__END__\n__FILE__ __dir__ DATA $0 $PROGRAM_NAME caller caller_locations source_location SCRIPT_LINES__",
            ] {
                assert_correction(
                    cop,
                    &format!("{stem}{reader}\n"),
                    &format!("{fixed}{reader}\n"),
                );
            }
        }
    }
}
