//! `Style/NestedFileDirname` — use Ruby 3.1's dirname level argument.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{CallNode, Node};
pub struct NestedFileDirname;
impl Cop for NestedFileDirname {
    fn name(&self) -> &'static str {
        "Style/NestedFileDirname"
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
        let Some(call) = node
            .as_call_node()
            .filter(|c| !c.is_safe_navigation() && c.name().as_slice() == b"dirname")
        else {
            return;
        };
        // Prism's ArgumentsNode is transparent in RuboCop's send ancestry.
        if cx
            .ancestors()
            .find(|n| n.as_arguments_node().is_none())
            .and_then(|n| n.as_call_node())
            .is_some_and(|p| dirname(&p))
        {
            return;
        }
        let Some(mut path) = ast::call_arguments(&call).into_iter().next() else {
            return;
        };
        let mut level = 1;
        while let Some(inner) = path.as_call_node().filter(dirname) {
            let Some(next) = ast::call_arguments(&inner).into_iter().next() else {
                return;
            };
            level += 1;
            path = next;
        }
        if level < 2 {
            return;
        }
        let path = path.location();
        let text = format!(
            "dirname({}, {level})",
            String::from_utf8_lossy(path.as_slice())
        );
        let start = call.message_loc().unwrap().start_offset();
        let (line, col) = file.line_col(start);
        let end = ast::source_end(node);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!("Use `{text}` instead."),
            line,
            col,
            end_line: file.line_of(end - 1),
            correction: cx
                .corrections_requested()
                .then(|| {
                    let path = std::str::from_utf8(path.as_slice()).ok()?;
                    Some(Correction {
                        range: start..end,
                        replacement: format!("dirname({path}, {level})"),
                    })
                })
                .flatten(),
        });
    }
}
fn dirname(call: &CallNode<'_>) -> bool {
    !call.is_safe_navigation()
        && call.name().as_slice() == b"dirname"
        && call
            .receiver()
            .is_some_and(|n| ast::is_global_const(&n, &["File"]))
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/nested_file_dirname_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};

    #[test]
    fn pinned_diagnostics_and_corrections() {
        for (expression, level) in [
            ("File.dirname(path)", 2),
            ("File.dirname(File.dirname(path))", 3),
        ] {
            let source = format!("# header\n  File.dirname({expression})\n");
            let found: Vec<_> = lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == "Style/NestedFileDirname")
                .collect();
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 8, 2));
            assert_eq!(
                found[0].message,
                format!("Use `dirname(path, {level})` instead.")
            );
            assert_correction(
                &NestedFileDirname,
                &source,
                &format!("# header\n  File.dirname(path, {level})\n"),
            );
        }
        for source in [
            "File.dirname(path)",
            "File.dirname(path, 2)",
            "Other.dirname(Other.dirname(path))",
            "File&.dirname(File.dirname(path))",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == "Style/NestedFileDirname"),
                "{source}"
            );
        }
    }
}
