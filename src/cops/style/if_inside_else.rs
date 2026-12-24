//! `Style/IfInsideElse` — flatten an else-only nested if (modifiers included).

use crate::{
    cops::{Cop, NodeContext, node_comments::range_with_comments},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{IfNode, Location, Node};
use std::ops::Range;

pub struct IfInsideElse;

impl Cop for IfInsideElse {
    fn name(&self) -> &'static str {
        "Style/IfInsideElse"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_if_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(Nested { inner, other }) = nested(node, file) else {
            return;
        };
        let keyword = inner.if_keyword_loc().unwrap();
        let (line, col) = file.line_col(keyword.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Convert `if` nested inside `else` to `elsif`.".into(),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| correction(node, &inner, other, cx, file))
                .flatten(),
        });
    }
}

/// An `if` alone in the `else` of another.
struct Nested<'pr> {
    inner: IfNode<'pr>,
    /// The `else` keyword.
    other: Location<'pr>,
}

fn nested<'pr>(node: &Node<'pr>, file: &SourceFile) -> Option<Nested<'pr>> {
    let outer = node.as_if_node()?;
    outer.if_keyword_loc()?;
    let other = outer.subsequent()?.as_else_node()?;
    let statements = other.statements()?;
    let body = statements.body();
    if body.len() != 1 {
        return None;
    }
    let inner = body.first()?.as_if_node()?;
    let keyword = inner.if_keyword_loc()?;
    let other = other.else_keyword_loc();
    if inner.end_keyword_loc().is_some() {
        // `comments_between_else_and_if?` compares comment starts strictly
        // after the end of `else`; an attached `else# comment` is not between.
        let comments = file.comments();
        let first = comments.partition_point(|c| c.start <= other.end_offset());
        if comments
            .get(first)
            .is_some_and(|c| c.start < keyword.start_offset())
        {
            return None;
        }
    }
    Some(Nested { inner, other })
}

fn range(loc: Location<'_>) -> Range<usize> {
    loc.start_offset()..loc.end_offset()
}

/// `ends_its_line?`: a comment may follow.
fn ends_its_line(file: &SourceFile, offset: usize) -> bool {
    file.bytes[offset..file.line_start(file.line_of(offset) + 1)]
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_none_or(|b| *b == b'#')
}

/// The branch's statements: a node, or a `begin` of several.
fn branch<'pr>(node: &IfNode<'pr>) -> Option<Node<'pr>> {
    let statements = node.statements()?;
    if statements.body().len() == 1 {
        return statements.body().first();
    }
    Some(statements.as_node())
}

/// `if_condition_range`.
fn header(inner: &IfNode<'_>) -> Option<Range<usize>> {
    Some(inner.if_keyword_loc()?.start_offset()..inner.predicate().location().end_offset())
}

fn shares_lines_with_other_code(inner: &IfNode<'_>, root: &Node<'_>, file: &SourceFile) -> bool {
    let begins = |offset| super::correction::begins_its_line(file, offset);
    let Some(end) = inner.end_keyword_loc() else {
        return !begins(inner.location().start_offset());
    };
    if inner.then_keyword_loc().is_some() {
        return false;
    }
    header(inner)
        .into_iter()
        .chain([range(end)])
        .chain(branch(inner).map(|branch| range_with_comments(root, &branch, file)))
        .any(|range| !begins(range.start) || !ends_its_line(file, range.end))
}

/// RuboCop's corrector. It leaves an offense inside an `if` that it corrected
/// (`part_of_ignored_node?`) to the next pass.
fn correction<'pr>(
    node: &Node<'pr>,
    inner: &IfNode<'pr>,
    other: Location<'pr>,
    cx: &NodeContext<'_, 'pr>,
    file: &SourceFile,
) -> Option<Correction> {
    let root = cx.ancestors().next_back().unwrap_or(node);
    let corrected = |node: &Node<'_>| {
        nested(node, file).is_some_and(|Nested { inner, .. }| {
            let line = file.line_of(inner.location().start_offset());
            file.cop_enabled_for_lines("Style/IfInsideElse", line, line)
                && !shares_lines_with_other_code(&inner, root, file)
        })
    };
    if cx.ancestors().any(corrected) || shares_lines_with_other_code(inner, root, file) {
        return None;
    }
    if inner.then_keyword_loc().is_some() {
        return Some(Correction {
            range: range(inner.location()),
            replacement: if_then(inner, file)?,
        });
    }
    let source = |range: Range<usize>| std::str::from_utf8(&file.bytes[range]).ok();
    let condition = range(inner.predicate().location());
    let mut edits = vec![(
        range(other),
        format!("elsif {}", source(condition.clone())?),
    )];
    let Some(end) = inner.end_keyword_loc() else {
        // `correct_to_elsif_from_modifier_form`
        let body = branch(inner)?.location().end_offset();
        edits.push((body..condition.end, String::new()));
        return Correction::from_edits(&file.bytes, edits);
    };
    // `correct_to_elsif_from_if_inside_else_form`
    let whole_lines = |range| super::correction::whole_lines(file, range);
    let header = header(inner)?;
    if let Some(branch) = branch(inner) {
        let body = range_with_comments(root, &branch, file);
        edits.push((header, source(body.clone())?.to_owned()));
        edits.push((whole_lines(body), String::new()));
    } else {
        edits.push((whole_lines(header), String::new()));
    }
    edits.push((whole_lines(range(end)), String::new()));
    Correction::from_edits(&file.bytes, edits)
}

/// RuboCop's `IfThenCorrector` without an indentation of the branches.
fn if_then(node: &IfNode<'_>, file: &SourceFile) -> Option<String> {
    let source = |loc: Location<'_>| std::str::from_utf8(&file.bytes[range(loc)]).ok();
    let indentation = " ".repeat(file.line_col(node.location().start_offset()).1 as usize - 1);
    let mut out = String::new();
    let mut current = Some(node.as_node());
    while let Some(branch) = current.as_ref().and_then(|n| n.as_if_node()) {
        if !out.is_empty() {
            out.push_str(&indentation);
        }
        out.push_str(&format!(
            "{} {}\n{indentation}{}\n",
            source(branch.if_keyword_loc()?)?,
            source(branch.predicate().location())?,
            match branch.statements() {
                Some(statements) => source(statements.location())?,
                None => "nil",
            },
        ));
        current = branch.subsequent();
    }
    let other = current
        .and_then(|n| n.as_else_node())
        .and_then(|other| other.statements());
    match other {
        Some(statements) => out.push_str(&format!(
            "{indentation}else\n{indentation}{}\n{indentation}end",
            source(statements.location())?
        )),
        None => out.push_str("end"),
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `style/if_inside_else_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    use serde::Deserialize;
    #[derive(Deserialize)]
    struct Case {
        spec_line: u32,
        source: String,
        positions: Vec<(u32, u32)>,
        messages: Vec<String>,
        correction: Option<String>,
    }
    #[test]
    fn all_pinned_fixed_policy_diagnostics() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/if_inside_else_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 29);
        for c in cases {
            let found: Vec<_> = crate::pipeline::lint_str(&c.source)
                .into_iter()
                .filter(|o| o.cop == "Style/IfInsideElse")
                .collect();
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                c.positions,
                "spec {}",
                c.spec_line
            );
            assert_eq!(
                found.iter().map(|o| o.message.clone()).collect::<Vec<_>>(),
                c.messages,
                "spec {}",
                c.spec_line
            );
            assert!(
                found
                    .iter()
                    .all(|o| o.end_line == o.line && o.correction.is_none())
            );
        }
    }
    #[test]
    fn canonical_multiline_and_modifier_corrections() {
        // Pinned upstream tests comments strictly after the else token end.
        assert_correction(
            &IfInsideElse,
            "if a\nelse# attached\n  if b\n    work\n  end\nend\n",
            "if a\nelsif b# attached\n  work\nend\n",
        );
        assert_correction(
            &IfInsideElse,
            "if a\n  blah\nelse\n  if b\n    foo\n  end\nend\n",
            "if a\n  blah\nelsif b\n  foo\nend\n",
        );
        assert_correction(
            &IfInsideElse,
            "if a\n  blah\nelse\n  foo if b\nend\n",
            "if a\n  blah\nelsif b\n  foo\nend\n",
        );
    }
    #[test]
    fn no_offense_lookalikes_preserve_else_association_and_begin_boundaries() {
        for source in [
            "unless a\nelse\n  if b\n    work\n  end\nend\n",
            "if a\nelse\n  begin\n    if b\n      work\n    end\n  end\nend\n",
            "if a\nelse\n  (if b\n    work\n  end)\nend\n",
            "if a\nelse # comment\n  if b\n    work\n  end\nend\n",
            "if a\nelse\n  work unless b\nend\n",
        ] {
            assert!(
                correction_offenses(&IfInsideElse, source).is_empty(),
                "{source}"
            );
        }
    }
    #[test]
    fn preserves_crlf_bom_encoding_and_unread_data_payload() {
        assert_correction(
            &IfInsideElse,
            "\u{feff}# encoding: UTF-8\r\nif a\r\nelse\r\n  if b\r\n    work\r\n  end\r\nend\r\n__END__\r\nraw if b\r\n",
            "\u{feff}# encoding: UTF-8\r\nif a\r\nelsif b\r\n  work\r\nend\r\n__END__\r\nraw if b\r\n",
        );
    }
    #[test]
    fn every_pinned_correction() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/if_inside_else_pinned.json"
        ))
        .unwrap();
        for c in cases {
            if let Some(after) = c.correction {
                // A spec keeps the ignored nodes of one pass for the next, a
                // RuboCop run does not and corrects these further.
                let after = match c.spec_line {
                    165 => "if x\n  'x'\nelsif y\n  'y'\nend\n",
                    207 => "if x\n  'x'\nelsif y\n  'y'\n  elsif z\n  'z'\nend\n",
                    253 => "if x\n  'x'\nelsif y\n  'y'\n  elsif z\n  'z'\n  else\n  'a'\nend\n",
                    280 => {
                        "if cond\nelsif nested_one\n  elsif c\n    if d\n      elsif e\n      end\nend\n"
                    }
                    _ => &after,
                };
                assert_eq!(
                    crate::cops::testing::fix_until_stable(&IfInsideElse, &c.source),
                    after,
                    "spec {}",
                    c.spec_line
                );
            } else if !c.positions.is_empty() {
                assert!(
                    correction_offenses(&IfInsideElse, &c.source)
                        .iter()
                        .all(|o| o.correction.is_none()),
                    "spec {}",
                    c.spec_line
                );
            }
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "if a\nelse\n  # one\n  if b # two\n    # three\n    work # four\n    # five\n  end # six\nend\n",
                "if a\nelse\n  # one\n  if b # two\n    # three\n    work # four\n    # five\n  end # six\nend\n",
            ),
            (
                "if a\nelse\n  if b\n    <<~TEXT\n      hello\n    TEXT\n  end\nend\n",
                "if a\nelsif b\n  <<~TEXT\n      hello\n    TEXT\nend\n",
            ),
            (
                "if a\nelse\n  if b then c elsif d then e else f end\nend\n",
                "if a\nelsif b\n  c\n  elsif d\n  e\n  else\n  f\nend\n",
            ),
            (
                "if a\nelse\n  if b\n    # nothing\n  else\n    c\n  end\nend\n",
                "if a\nelsif b\n    # nothing\n  else\n    c\nend\n",
            ),
            ("if a\nelse c if d\nend\n", "if a\nelse c if d\nend\n"),
            (
                "if a\nelse\n  if b\n    c\n  else\n    if d\n      e\n    end\n  end\nend\n",
                "if a\nelsif b\n  c\n  elsif d\n    e\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::IfInsideElse, before),
                after,
                "{before}"
            );
        }
    }
}
