//! `Style/Dir` — canonical current-file directory idioms (Ruby >= 2.0).
use super::file_api::{argument, send};
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct Dir;
impl Cop for Dir {
    fn name(&self) -> &'static str {
        "Style/Dir"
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
        let Some(call) = node.as_call_node().filter(|n| !n.is_safe_navigation()) else {
            return;
        };
        let inner_method: &[u8] = match call.name().as_slice() {
            b"expand_path" => b"dirname",
            b"dirname" => b"realpath",
            _ => return,
        };
        if !call
            .receiver()
            .is_some_and(|n| ast::is_global_const(&n, &["File"]))
        {
            return;
        }
        let Some(inner) = argument(&call).and_then(|n| send(&n)) else {
            return;
        };
        if inner.name().as_slice() != inner_method
            || !inner
                .receiver()
                .is_some_and(|n| ast::is_global_const(&n, &["File"]))
            || !argument(&inner).is_some_and(|n| n.as_source_file_node().is_some())
        {
            return;
        }
        let (start, end) = (node.location().start_offset(), ast::source_end(node));
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Use `__dir__` to get an absolute path to the current file's directory."
                .into(),
            line,
            col,
            end_line: file.line_of(end - 1),
            correction: cx.corrections_requested().then(|| Correction {
                range: start..end,
                replacement: "__dir__".into(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/dir_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn corrects_whatever_else_the_file_defines() {
        for before in [
            "File.dirname(File.realpath(__FILE__))",
            "File.expand_path(File.dirname(__FILE__))",
        ] {
            assert_correction(
                &Dir,
                &format!("def __dir__; end\n{before} +1\n"),
                "def __dir__; end\n__dir__ +1\n",
            );
        }
    }

    #[test]
    fn ignores_receiver_argument_and_keyword_lookalikes() {
        for source in [
            "Other::File.expand_path(File.dirname(__FILE__))",
            "File.expand_path(Other::File.dirname(__FILE__))",
            "file.expand_path(File.dirname(__FILE__))",
            "File.expand_path(File.dirname('__FILE__'))",
            "File.expand_path(File.dirname(path))",
            "File.expand_path(File.dirname(__FILE__), base)",
            "File.dirname(File.realpath(__FILE__, base))",
            "File.expand_path(File.dirname(__FILE__, 2))",
            "File.expand_path(File.dirname(__FILE__), &b)",
            "File.expand_path(File.dirname(__FILE__, &b))",
            "File.expand_path(File.dirname(__FILE__) { side_effect })",
            "File.expand_path(File&.dirname(__FILE__))",
            "File&.expand_path(File.dirname(__FILE__))",
            "File.dirname(__FILE__)",
            "__dir__",
            "File.expand_path(File.dirname(file: __FILE__))",
        ] {
            assert!(correction_offenses(&Dir, source).is_empty(), "{source}");
        }
    }
}
