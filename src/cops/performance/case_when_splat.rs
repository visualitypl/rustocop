//! `Performance/CaseWhenSplat`: a `when *list` before other conditions
//! allocates its list each time the `case` runs, where one at the end of the
//! branches does so only when it is reached. Ported from rubocop-performance
//! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use std::{collections::HashMap, ops::Range};

use ruby_prism::{Node, WhenNode};

use crate::{
    cops::{Cop, NodeContext, ast},
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Reordering `when` conditions with a splat to the end of the `when` branches can improve performance.";

#[derive(Default)]
pub struct CaseWhenSplat;

impl Cop for CaseWhenSplat {
    fn name(&self) -> &'static str {
        "Performance/CaseWhenSplat"
    }

    // `SafeAutoCorrect: false`: a later branch may match first.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::CaseNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(case) = node.as_case_node() else {
            return;
        };
        let nodes: Vec<_> = case.conditions().iter().collect();
        let branches: Vec<_> = nodes.iter().filter_map(|n| n.as_when_node()).collect();
        // The last branch with a condition that is no splat.
        let Some(last) =
            (branches.iter()).rposition(|branch| branch.conditions().iter().any(|c| non_splat(&c)))
        else {
            return;
        };
        // The first of each group of equal branches, among those seen so far.
        let mut first_equal = HashMap::new();
        let mut seen = 0;
        for (index, branch) in branches[..=last].iter().enumerate() {
            // A branch has one offense, for its first splat with a condition
            // that is no splat somewhere after it.
            let conditions: Vec<_> = branch.conditions().iter().collect();
            let Some(splat) = conditions.iter().position(|c| !non_splat(c)) else {
                continue;
            };
            if index == last && !conditions[splat..].iter().any(non_splat) {
                continue;
            }
            // `branch_index` finds the first of equal branches: the branch
            // after that one ends the text that a later one removes.
            let mut first = index;
            for (i, node) in nodes.iter().enumerate().take(index + 1).skip(seen) {
                let key = ast::fingerprint_for_detection(node, file);
                first = *first_equal.entry(key).or_insert(i);
            }
            seen = index + 1;
            let start = branch.location().start_offset();
            let next = (first < last).then(|| branches[first + 1].location().start_offset());
            let (line, col) = file.line_col(start);
            let end_line = file.last_line_of(conditions[splat].location());
            // With `next` before the branch the correction raises, which ends
            // the check of the `case` where the cop is enabled.
            let raises = next.is_some_and(|next| next < start);
            if raises && file.cop_enabled_for_lines(self.name(), line, end_line) {
                return;
            }
            let correct = || {
                let sorted = splats_last(&conditions, file)?;
                let Some(next) = next else {
                    // Splats of array literals can be in order already. RuboCop
                    // then replaces the conditions by the same, with what other
                    // cops remove inside them.
                    let start = conditions.first()?.location().start_offset();
                    let end = conditions.last()?.location().end_offset();
                    return Correction::from_edits(file, vec![(start..end, sorted)]);
                };
                // The right sibling's line ends the lines whose comments move.
                let sibling = match (branches.get(index + 1), case.else_clause()) {
                    (Some(when), _) => when.location().start_offset(),
                    (None, Some(clause)) if clause.statements().is_some() => {
                        clause.statements()?.location().start_offset()
                    }
                    _ => case.end_keyword_loc().start_offset(),
                };
                let text = moved_branch(branch, &sorted, sibling, file)?;
                let edits = vec![
                    if next > start {
                        Edit::Replace(start..next, String::new())
                    } else {
                        // Nothing goes. The keyword stands in for the empty
                        // range, for the corrections to keep the order of
                        // their branches.
                        let keyword = branch.keyword_loc();
                        Edit::Replace(start..keyword.end_offset(), "when".to_owned())
                    },
                    Edit::After(source_range(branches.last()?), text),
                ];
                Correction::from_edits(file, edits)
            };
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line,
                message: MSG.to_owned(),
                correction: (cx.corrections_requested() && !raises)
                    .then(correct)
                    .flatten(),
            });
        }
    }
}

/// `non_splat?`: a splat of an array literal counts as none.
fn non_splat(condition: &Node<'_>) -> bool {
    condition.as_splat_node().is_none_or(|splat| {
        splat
            .expression()
            .is_some_and(|e| e.as_array_node().is_some())
    })
}

/// The conditions with the splats, of array literals too, at the end.
fn splats_last(conditions: &[Node<'_>], file: &SourceFile) -> Option<String> {
    let (splats, others): (Vec<_>, Vec<_>) =
        (conditions.iter()).partition(|c| c.as_splat_node().is_some());
    let sources: Option<Vec<_>> = (others.into_iter().chain(splats))
        .map(|condition| file.node_text(condition))
        .collect();
    Some(sources?.join(", "))
}

/// A `when` in RuboCop's AST ends with its body, or without one with its last
/// condition, not with a `then`.
fn source_range(branch: &WhenNode<'_>) -> Range<usize> {
    let end = match branch.statements() {
        Some(body) => Some(body.location().end_offset()),
        None => (branch.conditions().iter().last()).map(|c| c.location().end_offset()),
    };
    let location = branch.location();
    location.start_offset()..end.unwrap_or(location.end_offset())
}

/// `reordering_correction`: the branch as it is written after the last one.
/// The comments on its lines, up to that of `sibling`, follow it on its last
/// line, those inside its body a second time.
fn moved_branch(
    branch: &WhenNode<'_>,
    conditions: &str,
    sibling: usize,
    file: &SourceFile,
) -> Option<String> {
    let start = branch.location().start_offset();
    let indent = |offset: usize| " ".repeat(file.line_col(offset).1 as usize - 1);
    let mut text = format!("\n{}when {conditions}", indent(start));
    match branch.statements().map(|body| body.location()) {
        Some(body) => {
            let source = file.text(body.start_offset()..body.end_offset())?;
            if file.line_of(body.start_offset()) == file.line_of(start) {
                text.push_str(" then ");
            } else {
                text.push('\n');
                text.push_str(&indent(body.start_offset()));
            }
            text.push_str(source);
        }
        None => text.push('\n'),
    }
    let lines = file.line_of(start)..file.line_of(sibling);
    let comments: Option<Vec<_>> = file
        .comments_in_lines(lines)
        .iter()
        .map(|comment| {
            let source = file.text(comment.clone())?;
            Some(format!("{}{source}", indent(comment.start)))
        })
        .collect();
    text.push_str(&comments?.join("\n"));
    Some(text)
}

#[cfg(test)]
mod tests;
