//! `Style/MultilineIfThen` — fixed-default multiline conditional style.
use super::correction::blank_start;
use crate::{
    cops::{
        Cop, NodeContext,
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct MultilineIfThen;
impl Cop for MultilineIfThen {
    fn name(&self) -> &'static str {
        "Style/MultilineIfThen"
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
        let (keyword, then, body) = if let Some(n) = node.as_if_node() {
            let (Some(keyword), Some(then)) = (n.if_keyword_loc(), n.then_keyword_loc()) else {
                return;
            };
            (keyword, then, n.statements())
        } else if let Some(n) = node.as_unless_node() {
            let Some(then) = n.then_keyword_loc() else {
                return;
            };
            (n.keyword_loc(), then, n.statements())
        } else {
            return;
        };
        let loc = node.location();
        if then.as_slice() != b"then"
            || then.start_offset() < loc.start_offset()
            || file.line_of(loc.start_offset()) == file.last_line_of(loc)
            || body.is_some_and(|b| {
                file.line_of(b.location().start_offset()) == file.line_of(then.start_offset())
            })
        {
            return;
        }
        let (line, col) = file.line_col(then.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: format!(
                "Do not use `then` for multi-line `{}`.",
                String::from_utf8_lossy(keyword.as_slice())
            ),
            correction: cx.corrections_requested().then(|| Correction {
                range: blank_start(&file.bytes, then.start_offset())..then.end_offset(),
                replacement: String::new(),
            }),
        });
    }
}

/// Detect an unparenthesized trailing range without scanning unrelated source.
pub(super) fn ends_with_open_range(node: &Node<'_>) -> bool {
    struct OpenRange {
        end: usize,
        found: bool,
    }
    impl<'pr> NodeVisitor<'pr> for OpenRange {
        fn enter(&mut self, n: Node<'pr>) {
            self.found |= n.location().end_offset() == self.end
                && (n.as_range_node().is_some_and(|r| r.right().is_none())
                    || n.as_flip_flop_node().is_some_and(|r| r.right().is_none()));
        }
    }
    let mut check = OpenRange {
        end: node.location().end_offset(),
        found: false,
    };
    walk(&mut check, node);
    check.found
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's multiline_if_then_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::assert_correction;
    #[test]
    fn removes_then_after_ranges_comments_and_continuations() {
        for (before, after) in [
            ("if true \\\n  then\n -1\nend\n", "if true \\\n -1\nend\n"),
            ("if 1.. then\n  work\nend\n", "if 1..\n  work\nend\n"),
            (
                "if cond # first\n  then # second\nend\n",
                "if cond # first # second\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&MultilineIfThen, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn all_pinned_diagnostics_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/multiline_if_then_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 14);
        for case in cases {
            let source = case["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/MultilineIfThen")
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
                assert_correction(&MultilineIfThen, source, after);
            }
        }
    }
}
