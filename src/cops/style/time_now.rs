//! `Style/TimeNow` — explicit retrieval of the current system time.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct TimeNow;
impl Cop for TimeNow {
    fn name(&self) -> &'static str {
        "Style/TimeNow"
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
        if call.name().as_slice() != b"new"
            || !ast::call_arguments(&call).is_empty()
            || !call
                .receiver()
                .is_some_and(|r| ast::is_global_const(&r, &["Time"]))
        {
            return;
        }
        let start = node.location().start_offset();
        let end = ast::source_end(node);
        let correction = call
            .message_loc()
            .filter(|_| cx.corrections_requested())
            .map(|selector| Correction {
                range: selector.start_offset()..end,
                replacement: "now".into(),
            });
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Prefer `Time.now` over `Time.new` to retrieve the current time.".into(),
            line,
            col,
            end_line: file.line_of(end - 1),
            correction,
        });
    }
}
#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/time_now_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    #[test]
    fn pinned_offenses_and_canonical_corrections() {
        for (before, after) in [
            ("Time.new", "Time.now"),
            ("Time.new()", "Time.now"),
            ("::Time.new", "::Time.now"),
            ("Time&.new", "Time&.now"),
            ("Time.new.year", "Time.now.year"),
        ] {
            let source = format!("# header\n  {before}\n");
            let found: Vec<_> = lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == TimeNow.name())
                .collect();
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (2, 3));
            assert_eq!(
                found[0].message,
                "Prefer `Time.now` over `Time.new` to retrieve the current time."
            );
            assert!(found[0].correction.is_none());
            assert_correction(&TimeNow, &source, &format!("# header\n  {after}\n"));
        }
    }
    #[test]
    fn corrects_whatever_follows_or_is_rebound() {
        for (before, after) in [
            ("Time.new() +1", "Time.now +1"),
            ("Time.new { x }", "Time.now { x }"),
            ("Time = Custom\nTime.new\n", "Time = Custom\nTime.now\n"),
        ] {
            assert_correction(&TimeNow, before, after);
        }
    }
    #[test]
    fn pinned_negatives_and_receiver_argument_lookalikes() {
        for source in [
            "Time.now",
            "Time.new(2026, 8, 19)",
            "Time.new(in: '+09:00')",
            "Foo::Time.new",
            "::Foo::Time.new",
            "Date.new",
            "new",
            "time.new",
            "Time.new(&block)",
            "Time.new(*args)",
            "Time.new(**opts)",
            "Time.new(...)",
            "time = object; time.new",
            "# Time.new\n'Time.new'",
        ] {
            // Forwarding requires a forwarding method definition.
            let source = if source == "Time.new(...)" {
                "def f(...); Time.new(...); end"
            } else {
                source
            };
            assert_eq!(
                ruby_prism::parse(source.as_bytes()).errors().count(),
                0,
                "{source}"
            );
            assert!(correction_offenses(&TimeNow, source).is_empty(), "{source}");
        }
    }
}
