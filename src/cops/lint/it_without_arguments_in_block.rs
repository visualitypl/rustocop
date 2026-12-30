//! `Lint/ItWithoutArgumentsInBlock` — legacy bare `it` calls in blocks.
//! The maximum Ruby 3.3 gate is mandatory: Ruby 3.4's implicit `it` is valid.

use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};

/// The legacy `Lint/ItWithoutArgumentsInBlock` cop.
pub struct ItWithoutArgumentsInBlock;

impl Cop for ItWithoutArgumentsInBlock {
    fn name(&self) -> &'static str {
        "Lint/ItWithoutArgumentsInBlock"
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // Ruby 3.4 reads the other uses of a bare `it` as a parameter.
        let bare_it = node.as_call_node().is_some_and(|call| {
            call.name().as_slice() == b"it"
                && call.receiver().is_none()
                && call.arguments().is_none()
                && call.opening_loc().is_none()
                && call.block().is_none()
        });
        if !bare_it {
            return;
        }
        // RuboCop wraps a send AND its arguments in :block, whereas Prism
        // makes the attached block a sibling of the arguments. Include that
        // wrapper even when `it` is in the receiver/arguments, not its body.
        // :block includes lambdas but not blocks with numbered parameters or
        // `it`.
        let Some(parameters) = cx.ancestors().find_map(|ancestor| {
            let parameters = if let Some(block) = ancestor.as_block_node() {
                block.parameters()
            } else if let Some(call) = ancestor.as_call_node() {
                call.block()?.as_block_node()?.parameters()
            } else {
                ancestor.as_lambda_node()?.parameters()
            };
            if parameters.as_ref().is_some_and(|p| {
                p.as_numbered_parameters_node().is_some() || p.as_it_parameters_node().is_some()
            }) {
                return None;
            }
            Some(parameters)
        }) else {
            return;
        };
        if parameters.is_some() {
            return;
        }
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message:
                "`it` calls without arguments will refer to the first block param in Ruby 3.4; \
                      use `it()` or `self.it`."
                    .into(),
            line,
            col,
            end_line: line,
            correction: None,
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's it_without_arguments_in_block_spec.rb.
    //! MIT License, Copyright (c) 2012-26 Bozhidar Batsov.
    use super::*;
    use crate::cops::run_cops;

    fn offenses(source: &str) -> Vec<Offense> {
        let parsed = crate::parser::parse(source.as_bytes());
        let file = SourceFile::new("example.rb".into(), source.as_bytes().to_vec());
        let mut out = vec![];
        assert!(run_cops(&[&ItWithoutArgumentsInBlock], &parsed, &file, &mut out).is_empty());
        out
    }

    #[test]
    fn call_attached_block_ancestry() {
        let out = offenses("consume(it) {}");
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].line, out[0].col), (1, 9));
        assert_eq!(
            out[0].message,
            "`it` calls without arguments will refer to the first block param in Ruby 3.4; use `it()` or `self.it`."
        );
        assert!(offenses("outer { consume(it) { |x| } }").is_empty());
    }

    #[test]
    fn all_pinned_no_offense_lookalikes() {
        for source in [
            "0.times { it(42) }",
            "0.times { it { do_something } }",
            "0.times { it() }",
            "0.times { self.it }",
            "0.times do\n it(42)\n it = 1\n it\nend",
            "0.times do\n it { do_something }\n it = 1\n it\nend",
            "0.times do\n it()\n it = 1\n it\nend",
            "0.times do\n self.it\n it = 1\n it\nend",
            "if false\n it\nend",
            "def foo\n it\nend",
            "0.times { || it }",
            "0.times { |_n| it }",
            "0.times do\n it = 1\n it\nend",
            "it = 1\n0.times { it }",
            "0.times {}",
            "outer { inner { |x| it } }",
            "outer { |x| inner { || it } }",
            "->() { it }",
            "it",
            "object.it",
            "0.times { it(&block) }",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn accepts_the_block_parameter_of_ruby34() {
        for source in [
            "0.times { it }",
            "0.times do\n it\n it = 1\n it\nend",
            "0.times { consume(it) }",
            "-> { it }",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
