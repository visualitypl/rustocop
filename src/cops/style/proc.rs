//! `Style/Proc` — prefer `proc` for literal-block `Proc.new`.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct Proc;
impl Cop for Proc {
    fn name(&self) -> &'static str {
        "Style/Proc"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if !proc_new(node) {
            return;
        }
        let start = node.location().start_offset();
        let end = ast::source_end(node);
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1)),
            message: "Use `proc` instead of `Proc.new`.".into(),
            correction: Some(Correction {
                range: start..end,
                replacement: "proc".into(),
            }),
        });
    }
}
fn proc_new(node: &Node<'_>) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.name().as_slice() == b"new"
            && !call.is_safe_navigation()
            && call.arguments().is_none()
            && call
                .receiver()
                .is_some_and(|r| ast::is_global_const(&r, &["Proc"]))
            && call.block().is_some_and(|b| b.as_block_node().is_some())
    })
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/proc_spec.rb.
    //! MIT License, Copyright (c) 2012-26 Bozhidar Batsov.
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn all_pinned_diagnostics_and_corrections() {
        for (before, after) in [
            ("f = Proc.new { |x| puts x }\n", "f = proc { |x| puts x }\n"),
            (
                "f = ::Proc.new { |x| puts x }\n",
                "f = proc { |x| puts x }\n",
            ),
            ("f = Proc.new { puts _1 }\n", "f = proc { puts _1 }\n"),
            ("f = Proc.new { puts it }\n", "f = proc { puts it }\n"),
        ] {
            let found: Vec<_> = lint_str(before)
                .into_iter()
                .filter(|o| o.cop == Proc.name())
                .collect();
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 5, 1));
            assert_eq!(found[0].message, "Use `proc` instead of `Proc.new`.");
            assert!(found[0].correction.is_none());
            assert_correction(&Proc, before, after);
        }
    }
    #[test]
    fn no_block_or_wrong_dispatch_is_not_a_match() {
        for source in [
            "p = Proc.new",
            "p = ::Proc.new",
            "Proc.new(&block)",
            "Proc.new(1) { 1 }",
            "Other::Proc.new { 1 }",
            "proc.new { 1 }",
            "Proc&.new { 1 }",
            "Proc.allocate { 1 }",
            "proc { _1 }",
            "-> { it }",
            "'Proc.new {}' # Proc.new {}",
        ] {
            assert!(
                !lint_str(source).iter().any(|o| o.cop == Proc.name()),
                "{source}"
            );
        }
        assert_correction(&Proc, "f = Proc.new() { || 1 }", "f = proc { || 1 }");
    }
    #[test]
    fn corrects_wherever_it_reports() {
        for (before, after) in [
            (
                "def proc(&b); b; end\nf = Proc.new { |x| x }\n",
                "def proc(&b); b; end\nf = proc { |x| x }\n",
            ),
            (
                "class C < Parent; def f; Proc.new { 1 }; end; end",
                "class C < Parent; def f; proc { 1 }; end; end",
            ),
            (
                "f = Proc.new { Proc.new { it } }",
                "f = proc { proc { it } }",
            ),
        ] {
            assert_correction(&Proc, before, after);
        }
    }
    #[test]
    fn horizontal_selector_only_leaves_comments_literals_and_heredocs_in_place() {
        for (before, after) in [
            (
                "f = Proc.new do |a = __LINE__| # keep\n [a, <<~TEXT]\n literal } | #\nTEXT\nend",
                "f = proc do |a = __LINE__| # keep\n [a, <<~TEXT]\n literal } | #\nTEXT\nend",
            ),
            (
                "f = Proc . new { |x; y| y=x; [y, 'Proc.new'] }",
                "f = proc { |x; y| y=x; [y, 'Proc.new'] }",
            ),
            ("f = Proc. # keep\nnew { 1 }", "f = proc { 1 }"),
            ("f = Proc.\nnew { 1 }", "f = proc { 1 }"),
        ] {
            assert_correction(&Proc, before, after);
        }
    }
}
