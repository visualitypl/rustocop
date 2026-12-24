//! `Style/WhileUntilDo` — redundant `do` on multiline loops.
use super::while_until_modifier::Loop;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct WhileUntilDo;
impl Cop for WhileUntilDo {
    fn name(&self) -> &'static str {
        "Style/WhileUntilDo"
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
        let Some(c) = Loop::of(node) else { return };
        let Some(do_keyword) = c.do_keyword.as_ref() else {
            return;
        };
        let (line, col) = file.line_col(do_keyword.start_offset());
        if file.line_of(node.location().start_offset()) == file.last_line_of(node.location())
            || c.body
                .as_ref()
                .is_some_and(|b| file.line_of(b.location().start_offset()) == line)
        {
            return;
        }
        let range = c.predicate.location().end_offset()..do_keyword.end_offset();
        let correction = cx.corrections_requested().then(|| Correction {
            range,
            replacement: String::new(),
        });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: format!("Do not use `do` with multi-line `{}`.", c.word()),
            correction,
        });
    }
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop while_until_do_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn multiline_do_positions_messages_and_corrections() {
        for word in ["while", "until"] {
            for body in ["", "  work\n"] {
                let source = format!("{word} cond do\n{body}end\n");
                let o: Vec<_> = lint_str(&source)
                    .into_iter()
                    .filter(|o| o.cop == "Style/WhileUntilDo")
                    .collect();
                assert_eq!(o.len(), 1, "{source}");
                assert_eq!((o[0].line, o[0].col, o[0].end_line), (1, 12, 1));
                assert_eq!(
                    o[0].message,
                    format!("Do not use `do` with multi-line `{word}`.")
                );
                assert_correction(&WhileUntilDo, &source, &format!("{word} cond\n{body}end\n"));
            }
        }
    }
    #[test]
    fn closed_range_wrappers_and_finite_ranges_still_correct() {
        for word in ["while", "until"] {
            for dots in ["..", "..."] {
                for predicate in [
                    format!("(false{dots})"),
                    format!("!(false{dots})"),
                    format!("true && (false{dots})"),
                    format!("(flag = false{dots})"),
                    format!("consume(false{dots})"),
                    format!("false{dots}true"),
                ] {
                    assert_correction(
                        &WhileUntilDo,
                        &format!("{word} {predicate} do\n work\n break\nend\n"),
                        &format!("{word} {predicate}\n work\n break\nend\n"),
                    );
                }
            }
        }
    }
    #[test]
    fn removes_do_after_ranges_and_continuations() {
        for (before, after) in [
            (
                "while true \\\n  do\n -1\n break\nend\n",
                "while true\n -1\n break\nend\n",
            ),
            (
                "while (true && \\\n true) do\n work\nend\n",
                "while (true && \\\n true)\n work\nend\n",
            ),
            (
                "while false.. do\n work\nend\n",
                "while false..\n work\nend\n",
            ),
            (
                "until flag = false... do\n work\nend\n",
                "until flag = false...\n work\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&WhileUntilDo, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn same_line_body_or_no_do_are_accepted() {
        for s in [
            "while cond do work end",
            "until cond do work end",
            "while cond do work\nend",
            "until cond do work\nend",
            "while a ||\n b do work\nend",
            "while cond\nend",
            "until cond\nend",
            "work while cond",
        ] {
            assert!(
                lint_str(s).iter().all(|o| o.cop != "Style/WhileUntilDo"),
                "{s}"
            );
        }
    }
}
