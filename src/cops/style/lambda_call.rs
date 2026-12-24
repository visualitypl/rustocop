//! `Style/LambdaCall` — fixed explicit `call` spelling.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct LambdaCall;
impl Cop for LambdaCall {
    fn name(&self) -> &'static str {
        "Style/LambdaCall"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        if !implicit_call(node) {
            return;
        }
        let start = call.location().start_offset();
        let end = ast::source_end(node);
        let range = start..end;
        // Match upstream's deliberate comment/heredoc detection exemptions.
        if super::correction::contains_comment(file, range.clone()) {
            return;
        }
        let Some(root) = cx.ancestors().next_back() else {
            return;
        };
        let arguments = ast::call_arguments(&call);
        if arguments.iter().any(|arg| file.contains_heredoc(root, arg)) {
            return;
        }
        let (Some(receiver), Some(dot)) = (call.receiver(), call.call_operator_loc()) else {
            return;
        };
        // RuboCop's `prefer`.
        let mut bytes = receiver.location().as_slice().to_vec();
        bytes.extend_from_slice(dot.as_slice());
        bytes.extend_from_slice(b"call");
        if !arguments.is_empty() {
            let sources: Vec<_> = arguments.iter().map(|a| a.location().as_slice()).collect();
            bytes.push(b'(');
            bytes.extend_from_slice(&sources.join(&b", "[..]));
            bytes.push(b')');
        }
        let replacement = String::from_utf8_lossy(&bytes).into_owned();
        let (line, col) = file.line_col(start);
        let edit = Correction { range, replacement };
        let end_line = file.line_of(end.saturating_sub(1));
        let mut ignored = IGNORED.get(file, Default::default).lock().unwrap();
        let nested = ignored.start <= start && end <= ignored.end;
        let correction = (cx.corrections_requested()
            && std::str::from_utf8(&bytes).is_ok()
            && !nested
            && file.cop_enabled_for_lines(self.name(), line, end_line))
        .then_some(edit);
        if correction.is_some() {
            *ignored = start..end;
        }
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line,
            message: format!(
                "Prefer the use of `{}` over `{}`.",
                file.reference_source(&bytes),
                file.reference_source(&file.bytes[start..end])
            ),
            correction,
        });
    }
}
fn implicit_call(node: &Node<'_>) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.receiver().is_some()
            && call.name().as_slice() == b"call"
            && call.message_loc().is_none()
    })
}

/// The last corrected call, whose nested calls RuboCop leaves to the next
/// pass (`part_of_ignored_node?`): they follow it in the walk.
static IGNORED: crate::source::Fact<std::sync::Mutex<std::ops::Range<usize>>> =
    crate::source::Fact::new();

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/lambda_call_spec.rb.
    //! MIT License, Copyright (c) 2012-26 Bozhidar Batsov.
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn pinned_diagnostics_and_corrections() {
        for (before, after) in [
            ("x.(a, b)\n", "x.call(a, b)\n"),
            ("x&.(a, b)\n", "x&.call(a, b)\n"),
            ("x.(a, b).(c)\n", "x.(a, b).call(c)\n"),
            ("x&.(a, b)&.(c)\n", "x&.(a, b)&.call(c)\n"),
            ("x.()\n", "x.call\n"),
            ("x.call(a, b)\nx.(a, b)\n", "x.call(a, b)\nx.call(a, b)\n"),
            (
                "x&.call(a, b)\nx&.(a, b)\n",
                "x&.call(a, b)\nx&.call(a, b)\n",
            ),
            (
                "x.call(a, b)\nx.(a, b)\nx.(a, b)\n",
                "x.call(a, b)\nx.call(a, b)\nx.call(a, b)\n",
            ),
            (
                "x&.call(a, b)\nx&.(a, b)\nx&.(a, b)\n",
                "x&.call(a, b)\nx&.call(a, b)\nx&.call(a, b)\n",
            ),
        ] {
            assert_correction(&LambdaCall, before, after);
        }
        let found: Vec<_> = lint_str("\n  x.(a, b)\n")
            .into_iter()
            .filter(|o| o.cop == LambdaCall.name())
            .collect();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 2));
        assert_eq!(
            found[0].message,
            "Prefer the use of `x.call(a, b)` over `x.(a, b)`."
        );
        assert!(found[0].correction.is_none());
    }
    #[test]
    fn pinned_negatives_and_dispatch_lookalikes() {
        for source in [
            "x.(<<~TEXT)\n text\nTEXT\n",
            "x.(a: <<~TEXT.chomp)\n text\nTEXT\n",
            "x.(\n a, # keep\n b\n)",
            "x.call(a, b)",
            "x&.call",
            "call(a, b)",
            "x[a, b]",
            "x.[](a)",
            "Proc.new { 1 }",
            "'x.()' # x.()",
        ] {
            assert!(
                !lint_str(source).iter().any(|o| o.cop == LambdaCall.name()),
                "{source}"
            );
        }
    }
    #[test]
    fn rebuilds_the_call_from_the_sources_of_its_parts() {
        for (before, after) in [
            ("x.( 1,2 )\n", "x.call(1, 2)\n"),
            ("x.(1,)\n", "x.call(1)\n"),
            ("x.(&b)\n", "x.call(&b)\n"),
            ("x\n  .(1,\n    k: 2)\n", "x.call(1, k: 2)\n"),
            ("x.() +2\n", "x.call +2\n"),
            ("x.()and true\n", "x.calland true\n"),
        ] {
            assert_correction(&LambdaCall, before, after);
        }
        let found = lint_str("x.(1,\n   2)\n");
        let found = found.iter().find(|o| o.cop == LambdaCall.name()).unwrap();
        assert_eq!(
            found.message,
            "Prefer the use of `x.call(1, 2)` over `x.(1,\n   2)`."
        );
    }

    #[test]
    fn nested_ownership_excludes_literal_block_bodies_and_is_single_pass() {
        for (before, after) in [
            ("x.() { y.() }", "x.call { y.call }"),
            ("x.(y.())", "x.call(y.())"),
            ("x.(a: y.())", "x.call(a: y.())"),
            ("(x.() { y.() }).()", "(x.() { y.() }).call"),
            // A call that is not reported ignores no nested one.
            ("x.(y.(), # keep\n z)", "x.(y.call, # keep\n z)"),
            (
                "x.(\n  y.()\n) # rubocop:disable Style/LambdaCall\n",
                "x.(\n  y.call\n) # rubocop:disable Style/LambdaCall\n",
            ),
        ] {
            assert_correction(&LambdaCall, before, after);
        }
    }
}
