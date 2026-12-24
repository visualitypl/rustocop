//! `Style/RedundantAssignment` — local assignment immediately before a method's final read.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct RedundantAssignment;
impl Cop for RedundantAssignment {
    fn name(&self) -> &'static str {
        "Style/RedundantAssignment"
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
        let Some((assignment, reference)) = pair(node) else {
            return;
        };
        if !method_tail(node, cx) {
            return;
        }
        let correction = correction(&assignment, &reference, file);
        super::negated_if::report(
            self,
            &assignment,
            file,
            "Redundant assignment before returning detected.".into(),
            correction,
            out,
        );
    }
}
fn pair<'pr>(node: &Node<'pr>) -> Option<(Node<'pr>, Node<'pr>)> {
    let body = node.as_statements_node()?;
    let mut previous = None;
    let mut last = None;
    for n in body.body().iter() {
        previous = last;
        last = Some(n);
    }
    let (assignment, reference) = (previous?, last?);
    let write = assignment.as_local_variable_write_node()?;
    let read = reference.as_local_variable_read_node()?;
    (write.name().as_slice() == read.name().as_slice() && write.depth() == read.depth())
        .then_some((assignment, reference))
}
fn correction(
    assignment: &Node<'_>,
    reference: &Node<'_>,
    file: &SourceFile,
) -> Option<Correction> {
    let start = assignment.location().start_offset();
    let read = reference.location();
    // RuboCop's `comments_between_assignment_and_reference?`.
    let lines = file.line_start(file.line_of(start))
        ..file.line_start(file.line_of(read.start_offset()) + 1);
    if super::correction::contains_comment(file, lines) {
        return None;
    }
    let value = assignment.as_local_variable_write_node()?.value();
    let text = std::str::from_utf8(value.location().as_slice()).ok()?;
    super::correction::combine(
        file,
        vec![
            Correction {
                range: start..assignment.location().end_offset(),
                replacement: text.into(),
            },
            Correction {
                range: read.start_offset()..read.end_offset(),
                replacement: String::new(),
            },
        ],
    )
}
fn method_tail(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let mut child = node;
    for parent in cx.ancestors() {
        match parent {
            Node::DefNode { .. } => return true,
            Node::StatementsNode { .. } => {
                if !parent
                    .as_statements_node()
                    .unwrap()
                    .body()
                    .last()
                    .is_some_and(|n| n.location().start_offset() == child.location().start_offset())
                {
                    return false;
                }
            }
            Node::IfNode { .. } => {
                let n = parent.as_if_node().unwrap();
                if n.if_keyword_loc().is_none()
                    || n.end_keyword_loc().is_none()
                    || n.predicate().location().start_offset() == child.location().start_offset()
                {
                    return false;
                }
            }
            Node::UnlessNode { .. } => {
                let n = parent.as_unless_node().unwrap();
                if n.end_keyword_loc().is_none()
                    || n.predicate().location().start_offset() == child.location().start_offset()
                {
                    return false;
                }
            }
            Node::BeginNode { .. } => {
                if parent.as_begin_node().unwrap().ensure_clause().is_some()
                    && child.as_ensure_node().is_none()
                {
                    return false;
                }
            }
            Node::CaseNode { .. } | Node::CaseMatchNode { .. } => {
                if !matches!(
                    child,
                    Node::WhenNode { .. } | Node::InNode { .. } | Node::ElseNode { .. }
                ) {
                    return false;
                }
            }
            Node::WhenNode { .. } | Node::InNode { .. } | Node::RescueNode { .. } => {
                if !matches!(child, Node::StatementsNode { .. } | Node::RescueNode { .. }) {
                    return false;
                }
            }
            // Either operand supplies the terminal rescue expression's value.
            Node::RescueModifierNode { .. }
            | Node::ElseNode { .. }
            | Node::EnsureNode { .. }
            | Node::ParenthesesNode { .. } => {}
            _ => return false,
        }
        child = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/redundant_assignment_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::RedundantAssignment;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn only_method_tail_branches_not_predicates_loops_or_nonlocals() {
        for source in [
            "x = 1; x",
            "def f; x = 1; x; work; end",
            "def f; 1.times { x = 1; x }; end",
            "def f; while cond; x = 1; x; end; end",
            "def f; case (x = 1; x); when 1; work; end; end",
            "def f; case 1; when (x = 1; x); work; end; end",
            "def f; if (x = 1; x); work; end; end",
            "def f; @x = 1; @x; end",
            "def f; @@x = 1; @@x; end",
            "def f; $x = 1; $x; end",
            "def f; self.x = 1; x; end",
            "def f; a,b = 1,2; a; end",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == "Style/RedundantAssignment"),
                "{source}"
            );
        }
        for (source, after) in [
            ("def self.f; x = 1; x; end", "def self.f; 1; ; end"),
            ("def f; (x = 1; x); end", "def f; (1; ); end"),
            (
                "def f; unless cond; x = 1; x; end; end",
                "def f; unless cond; 1; ; end; end",
            ),
            (
                "def f; work; ensure; x = 1; x; end",
                "def f; work; ensure; 1; ; end",
            ),
        ] {
            assert_correction(&RedundantAssignment, source, after);
        }
    }
    #[test]
    fn terminal_rescue_modifiers_check_both_value_branches() {
        for (source, after, col) in [
            (
                "def f; work rescue (x = 1; x); end",
                "def f; work rescue (1; ); end",
                21,
            ),
            (
                "def f; (x = 1; x) rescue work; end",
                "def f; (1; ) rescue work; end",
                9,
            ),
            (
                "def f; work rescue (other rescue (x = 1; x)); end",
                "def f; work rescue (other rescue (1; )); end",
                35,
            ),
        ] {
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/RedundantAssignment")
                .collect();
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, col), "{source}");
            assert_eq!(
                found[0].message,
                "Redundant assignment before returning detected."
            );
            assert_correction(&RedundantAssignment, source, after);
        }
        for source in [
            "def f; work rescue (x = 1; x); more; end",
            "def f; consume(work rescue (x = 1; x)); end",
            "def f; work rescue (x = 1; x); ensure; cleanup; end",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == "Style/RedundantAssignment"),
                "{source}"
            );
        }
    }
    #[test]
    fn every_pinned_correction_is_canonical() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/redundant_assignment_pinned.json"
        ))
        .unwrap();
        for c in cases {
            if let Some(after) = c["correction"].as_str() {
                crate::cops::testing::assert_correction(
                    &super::RedundantAssignment,
                    c["source"].as_str().unwrap(),
                    after,
                );
            }
        }
    }
    #[test]
    fn every_pinned_example_has_exact_diagnostics() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/redundant_assignment_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 12);
        for c in cases {
            let source = c["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/RedundantAssignment")
                .collect();
            assert_eq!(
                serde_json::json!(found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>()),
                c["positions"],
                "{source}"
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                c["messages"],
                "{source}"
            );
        }
    }
}
