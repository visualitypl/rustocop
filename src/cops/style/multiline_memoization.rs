//! `Style/MultilineMemoization` — fixed `keyword` wrapping for memoization.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct MultilineMemoization;
impl Cop for MultilineMemoization {
    fn name(&self) -> &'static str {
        "Style/MultilineMemoization"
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
        let value = match node {
            Node::LocalVariableOrWriteNode { .. } => {
                node.as_local_variable_or_write_node().unwrap().value()
            }
            Node::InstanceVariableOrWriteNode { .. } => {
                node.as_instance_variable_or_write_node().unwrap().value()
            }
            Node::ClassVariableOrWriteNode { .. } => {
                node.as_class_variable_or_write_node().unwrap().value()
            }
            Node::GlobalVariableOrWriteNode { .. } => {
                node.as_global_variable_or_write_node().unwrap().value()
            }
            Node::ConstantOrWriteNode { .. } => node.as_constant_or_write_node().unwrap().value(),
            Node::ConstantPathOrWriteNode { .. } => {
                node.as_constant_path_or_write_node().unwrap().value()
            }
            Node::CallOrWriteNode { .. } => node.as_call_or_write_node().unwrap().value(),
            Node::IndexOrWriteNode { .. } => node.as_index_or_write_node().unwrap().value(),
            _ => return,
        };
        let Some(group) = value.as_parentheses_node() else {
            return;
        };
        if file.line_of(value.location().start_offset()) == file.last_line_of(value.location()) {
            return;
        }
        let correction = cx
            .corrections_requested()
            .then(|| {
                let (opening, closing) = (group.opening_loc(), group.closing_loc());
                let column = file.line_col(opening.start_offset()).1 as usize - 1;
                let begin = if matches!(file.bytes.get(opening.end_offset()), Some(b'\n' | b'\r')) {
                    "begin".into()
                } else {
                    format!("begin\n{}", " ".repeat(column + 2))
                };
                let end = if file
                    .line_text(file.line_of(closing.start_offset()))
                    .iter()
                    .any(|b| !super::is_ruby_whitespace(*b) && *b != b')')
                {
                    format!("\n{}end", " ".repeat(column))
                } else {
                    "end".into()
                };
                Correction::from_edits(
                    file,
                    vec![
                        (opening.start_offset()..opening.end_offset(), begin),
                        (closing.start_offset()..closing.end_offset(), end),
                    ],
                )
            })
            .flatten();
        super::negated_if::report(
            self,
            node,
            file,
            "Wrap multiline memoization blocks in `begin` and `end`.".into(),
            correction,
            out,
        );
    }
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/multiline_memoization_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn every_pinned_keyword_example_has_exact_diagnostics() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/multiline_memoization_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 9);
        for c in cases {
            let source = c["source"].as_str().unwrap();
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == MultilineMemoization.name())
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
    #[test]
    fn pinned_keyword_corrections_and_positions() {
        for (before, after) in [
            (
                "foo ||= (\n  bar\n  baz\n)\n",
                "foo ||= begin\n  bar\n  baz\nend\n",
            ),
            (
                "foo ||=\n  (\n    bar\n    baz\n  )\n",
                "foo ||=\n  begin\n    bar\n    baz\n  end\n",
            ),
            (
                "foo ||= (bar ||\n          baz)\n",
                "foo ||= begin\n          bar ||\n          baz\n        end\n",
            ),
        ] {
            let found: Vec<_> = lint_str(before)
                .into_iter()
                .filter(|o| o.cop == MultilineMemoization.name())
                .collect();
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!((found[0].line, found[0].col), (1, 1));
            assert_eq!(
                found[0].message,
                "Wrap multiline memoization blocks in `begin` and `end`."
            );
            assert_correction(&MultilineMemoization, before, after);
        }
    }
    #[test]
    fn all_or_write_shapes_preserve_lhs_and_only_change_wrappers() {
        for target in [
            "foo",
            "@foo",
            "@@foo",
            "$foo",
            "CONST",
            "A::CONST",
            "::CONST",
            "object.value",
            "object&.value",
            "object[index]",
            "factory()[index()]",
        ] {
            assert_correction(
                &MultilineMemoization,
                &format!("{target} ||= (\n  work\n)"),
                &format!("{target} ||= begin\n  work\nend"),
            );
        }
    }
    #[test]
    fn nested_parentheses_comments_and_crlf_are_preserved() {
        for (before, after) in [
            (
                "foo ||= (\n  (bar) # keep\n)\n",
                "foo ||= begin\n  (bar) # keep\nend\n",
            ),
            (
                "consume(foo ||= (\n  bar\n))\n",
                "consume(foo ||= begin\n  bar\nend)\n",
            ),
            (
                "foo ||= (\r\n  bar\r\n)\r\n",
                "foo ||= begin\r\n  bar\r\nend\r\n",
            ),
            (
                "foo ||= (# keep\n bar)\n",
                "foo ||= begin\n          # keep\n bar\n        end\n",
            ),
        ] {
            assert_correction(&MultilineMemoization, before, after);
        }
    }
    #[test]
    fn pinned_no_offense_lookalikes() {
        for source in [
            "foo ||= bar",
            "foo ||=\n  bar",
            "foo ||= (bar)",
            "foo ||= bar.each do |b|\n b.baz\n b.bax\nend",
            "foo ||=\n bar.each do |b|\n b.baz\n b.bax\nend",
            "foo ||= if bar\n baz\nelse\n bax\nend",
            "foo ||=\n if bar\n baz\nelse\n bax\nend",
            "foo ||= begin\n bar\n baz\nend",
            "foo ||= begin\n bar\nrescue\n baz\nend",
            "foo ||= begin\n bar\nensure\n baz\nend",
            "foo &&= (\n bar\n baz\n)",
            "foo = (\n bar\n baz\n)",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == MultilineMemoization.name()),
                "{source}"
            );
        }
    }
}
