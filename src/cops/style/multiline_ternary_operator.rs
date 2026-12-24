//! `Style/MultilineTernaryOperator` — fixed-default multiline conditional style.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{Node, StatementsNode};
pub struct MultilineTernaryOperator;
const MSG_IF: &str = "Avoid multi-line ternary operators, use `if` or `unless` instead.";
const MSG_SINGLE: &str = "Avoid multi-line ternary operators, use single-line instead.";
impl Cop for MultilineTernaryOperator {
    fn name(&self) -> &'static str {
        "Style/MultilineTernaryOperator"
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
        if !node
            .as_if_node()
            .is_some_and(|n| n.if_keyword_loc().is_none())
        {
            return;
        }
        let single = single_line_parent(cx.ancestors());
        let Some(p) = parts(node, single, file) else {
            return;
        };
        let loc = node.location();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(loc),
            message: if single { MSG_SINGLE } else { MSG_IF }.into(),
            correction: cx
                .corrections_requested()
                .then(|| correction(node, &p, single, cx, file))
                .flatten(),
        });
    }
}
struct Parts<'pr> {
    condition: Node<'pr>,
    yes: Node<'pr>,
    no: Node<'pr>,
}
fn one<'pr>(body: StatementsNode<'pr>) -> Option<Node<'pr>> {
    (body.body().len() == 1)
        .then(|| body.body().iter().next())
        .flatten()
}
fn parts<'pr>(node: &Node<'pr>, single: bool, file: &SourceFile) -> Option<Parts<'pr>> {
    let n = node.as_if_node()?;
    if n.if_keyword_loc().is_some()
        || file.line_of(n.location().start_offset()) == file.last_line_of(n.location())
    {
        return None;
    }
    let p = Parts {
        condition: n.predicate(),
        yes: one(n.statements()?)?,
        no: one(n.subsequent()?.as_else_node()?.statements()?)?,
    };
    // Upstream exempts multiline *components* when joining only the operator
    // separators would be a no-op. Compare slices without allocating a source
    // replacement on the plain-lint path.
    if single {
        let c = p.condition.location();
        let y = p.yes.location();
        let n = p.no.location();
        if file.bytes.get(c.end_offset()..y.start_offset()) == Some(b" ? ")
            && file.bytes.get(y.end_offset()..n.start_offset()) == Some(b" : ")
        {
            return None;
        }
    }
    Some(p)
}
fn single_line_parent<'a, 'pr: 'a>(ancestors: impl Iterator<Item = &'a Node<'pr>>) -> bool {
    let mut ancestors = ancestors;
    let Some(parent) =
        ancestors.find(|n| n.as_statements_node().is_none() && n.as_arguments_node().is_none())
    else {
        return false;
    };
    if let Some(n) = parent.as_defined_node() {
        return n.lparen_loc().is_none();
    }
    if let Some(n) = parent.as_call_node() {
        return !n.is_attribute_write();
    }
    matches!(
        parent,
        Node::ReturnNode { .. }
            | Node::BreakNode { .. }
            | Node::NextNode { .. }
            | Node::YieldNode { .. }
            | Node::SuperNode { .. }
    )
}
/// RuboCop's corrector. It leaves a ternary inside one that it corrected
/// (`part_of_ignored_node?`) to the next pass.
fn correction(
    node: &Node<'_>,
    parts: &Parts<'_>,
    single: bool,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Correction> {
    let nested = cx
        .ancestors()
        .zip((1..).map(|depth| cx.ancestors().skip(depth)))
        .any(|(ancestor, above)| {
            ancestor
                .as_if_node()
                .is_some_and(|n| n.if_keyword_loc().is_none())
                && self::parts(ancestor, single_line_parent(above), file).is_some()
                && file.cop_enabled_for_lines(
                    "Style/MultilineTernaryOperator",
                    file.line_of(ancestor.location().start_offset()),
                    file.last_line_of(ancestor.location()),
                )
        });
    if nested {
        return None;
    }
    let source = |n: &Node<'_>| {
        std::str::from_utf8(n.location().as_slice())
            .ok()
            .map(str::to_owned)
    };
    let (condition, yes, no) = (
        source(&parts.condition)?,
        source(&parts.yes)?,
        source(&parts.no)?,
    );
    let replacement = if single {
        format!("{condition} ? {yes} : {no}")
    } else {
        format!("if {condition}\n  {yes}\nelse\n  {no}\nend")
    };
    let loc = node.location();
    let mut edits = vec![(loc.start_offset()..loc.end_offset(), replacement)];
    // `comments_in_condition`: those on the lines before the else branch.
    let lines = file.line_of(loc.start_offset())..file.line_of(parts.no.location().start_offset());
    let comments: String = file
        .comments()
        .iter()
        .filter(|c| lines.contains(&file.line_of(c.start)))
        .map(|c| {
            Some(format!(
                "{}\n",
                std::str::from_utf8(&file.bytes[c.clone()]).ok()?
            ))
        })
        .collect::<Option<_>>()?;
    if !comments.is_empty()
        && let Some(parent) = parent_start(cx)
    {
        edits.push((parent..parent, comments));
    }
    Correction::from_edits(&file.bytes, edits)
}

/// Where the node's parent in RuboCop's AST starts; `None` for its root.
fn parent_start(cx: &NodeContext<'_, '_>) -> Option<usize> {
    let mut ancestors = cx.ancestors().peekable();
    while let Some(ancestor) = ancestors.next() {
        match ancestor {
            Node::ProgramNode { .. } => return None,
            Node::ArgumentsNode { .. }
            | Node::ElseNode { .. }
            | Node::EnsureNode { .. }
            | Node::BlockNode { .. } => {}
            Node::StatementsNode { .. } => {
                let several = ancestor.as_statements_node()?.body().len() > 1;
                let owned = ancestors.peek().is_some_and(|parent| {
                    matches!(
                        parent,
                        Node::ParenthesesNode { .. } | Node::EmbeddedStatementsNode { .. }
                    ) || parent.as_begin_node().is_some_and(|begin| {
                        begin.rescue_clause().is_none() && begin.ensure_clause().is_none()
                    })
                });
                if several && !owned {
                    return Some(ancestor.location().start_offset());
                }
            }
            _ => return Some(ancestor.location().start_offset()),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's multiline_ternary_operator_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::assert_correction;
    #[test]
    fn parent_contexts_and_noop_multiline_components() {
        use crate::cops::testing::correction_offenses;
        for (source, message) in [
            ("def f; return cond ?\n yes : no; end\n", MSG_SINGLE),
            ("loop { break cond ?\n yes : no }\n", MSG_SINGLE),
            ("loop { next cond ?\n yes : no }\n", MSG_SINGLE),
            ("consume(cond ?\n yes : no)\n", MSG_SINGLE),
            ("obj&.consume(cond ?\n yes : no)\n", MSG_SINGLE),
            ("defined? cond ?\n yes : no\n", MSG_SINGLE),
            ("defined?(cond ?\n yes : no)\n", MSG_IF),
            ("object.value = cond ?\n yes : no\n", MSG_IF),
            ("object[:key] = cond ?\n yes : no\n", MSG_IF),
            ("(cond ?\n yes : no).inspect\n", MSG_IF),
        ] {
            let found = correction_offenses(&MultilineTernaryOperator, source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(found[0].message, message, "{source}");
            assert!(found[0].correction.is_some(), "{source}");
        }
        for source in [
            "a = cond ? yes : no\n",
            "consume(arg\n .ready? ? yes : no)\n",
            "consume(cond ? \"a\nb\" : no)\n",
        ] {
            assert!(
                correction_offenses(&MultilineTernaryOperator, source).is_empty(),
                "{source}"
            );
        }
    }
    #[test]
    fn literal_interiors_comments_and_crlf_are_verbatim() {
        assert_correction(
            &MultilineTernaryOperator,
            "\u{feff}# coding: utf-8\r\na = cond ?\r\n \"é\r\n  b\" : %q(c\r\n d) # tail\r\n__END__\r\npayload\x00\r\n",
            "\u{feff}# coding: utf-8\r\na = if cond\n  \"é\r\n  b\"\nelse\n  %q(c\r\n d)\nend # tail\r\n__END__\r\npayload\x00\r\n",
        );
        assert_correction(
            &MultilineTernaryOperator,
            "p __LINE__\ncond ?\n yes : no\n",
            "p __LINE__\nif cond\n  yes\nelse\n  no\nend\n",
        );
    }
    #[test]
    fn all_pinned_diagnostics_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/multiline_ternary_operator_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 19);
        for case in cases {
            let source = case["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/MultilineTernaryOperator")
                .collect();
            assert_eq!(
                serde_json::json!(found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>()),
                case["positions"],
                "{case}"
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                case["messages"],
                "{case}"
            );
            if let Some(after) = case["correction"].as_str() {
                assert_eq!(
                    crate::cops::testing::fix_until_stable(&MultilineTernaryOperator, source),
                    after
                );
            }
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "x = true.. ?\n  false : 2\n",
                "x = if true..\n  false\nelse\n  2\nend\n",
            ),
            (
                "def f\n  a\n  b ? # one\n    c : # two\n    d # three\nend\n",
                "def f\n  # one\n# two\na\n  if b\n  c\nelse\n  d\nend # three\nend\n",
            ),
            (
                "a ?\n  (b ?\n    c : d) :\n  e\n",
                "if a\n  (if b\n  c\nelse\n  d\nend)\nelse\n  e\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::MultilineTernaryOperator, before),
                after,
                "{before}"
            );
        }
    }
}
