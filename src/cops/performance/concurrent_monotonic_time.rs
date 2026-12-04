//! `Performance/ConcurrentMonotonicTime`: `Concurrent.monotonic_time` is
//! `Process.clock_gettime(Process::CLOCK_MONOTONIC)`. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct ConcurrentMonotonicTime;

impl Cop for ConcurrentMonotonicTime {
    fn name(&self) -> &'static str {
        "Performance/ConcurrentMonotonicTime"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::CallOperatorWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::CallAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send (const {nil? cbase} :Concurrent) :monotonic_time ...)`; also
        // the getter of a compound assignment, which Prism fuses into the
        // write.
        let (receiver, arguments, end) = if let Some(call) = node.as_call_node() {
            if call.name().as_slice() != b"monotonic_time" || call.is_safe_navigation() {
                return;
            }
            (
                call.receiver(),
                ast::call_arguments(&call),
                ast::source_end(node),
            )
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            if getter.name.as_slice() != b"monotonic_time" || getter.safe_navigation {
                return;
            }
            (getter.receiver, Vec::new(), selector.end_offset())
        } else {
            return;
        };
        let concurrent = receiver.is_some_and(|r| match &r {
            Node::ConstantReadNode { .. } => {
                r.as_constant_read_node().unwrap().name().as_slice() == b"Concurrent"
            }
            Node::ConstantPathNode { .. } => {
                let path = r.as_constant_path_node().unwrap();
                path.parent().is_none()
                    && path.name().is_some_and(|n| n.as_slice() == b"Concurrent")
            }
            _ => false,
        });
        if !concurrent {
            return;
        }
        let source =
            |n: &Node<'_>| &file.bytes[n.location().start_offset()..n.location().end_offset()];
        let unit = arguments.first().map(source);
        let prefer = |unit: Option<&str>| {
            format!(
                "Process.clock_gettime(Process::CLOCK_MONOTONIC{})",
                unit.map_or(String::new(), |u| format!(", {u}"))
            )
        };
        let range = node.location().start_offset()..end;
        let message = format!(
            "Use `{}` instead of `{}`.",
            prefer(unit.map(|u| file.reference_source(u)).as_deref()),
            file.reference_source(&file.bytes[range.clone()])
        );
        let correction = cx
            .corrections_requested()
            .then(|| {
                let unit = match unit {
                    Some(u) => Some(std::str::from_utf8(u).ok()?),
                    None => None,
                };
                Some(Correction {
                    range: range.clone(),
                    replacement: prefer(unit),
                })
            })
            .flatten();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message,
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&ConcurrentMonotonicTime, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_concurrent_monotonic_time() {
        // Ported from rubocop-performance's concurrent_monotonic_time_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after, current) in [
            (
                "Concurrent.monotonic_time\n",
                "Process.clock_gettime(Process::CLOCK_MONOTONIC)\n",
                "Concurrent.monotonic_time",
            ),
            (
                "::Concurrent.monotonic_time\n",
                "Process.clock_gettime(Process::CLOCK_MONOTONIC)\n",
                "::Concurrent.monotonic_time",
            ),
            (
                "Concurrent.monotonic_time(:float_second)\n",
                "Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_second)\n",
                "Concurrent.monotonic_time(:float_second)",
            ),
        ] {
            let prefer = after.trim_end();
            assert_eq!(
                found(before),
                [(1, 1, format!("Use `{prefer}` instead of `{current}`."))]
            );
            assert_correction(&ConcurrentMonotonicTime, before, after);
        }
        for source in [
            "Process.clock_gettime(Process::CLOCK_MONOTONIC)\n",
            "Concurrent&.monotonic_time\n",
            "Foo::Concurrent.monotonic_time\n",
            "concurrent.monotonic_time\n",
            "monotonic_time\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
        assert_eq!(found("Concurrent.monotonic_time += 1\n").len(), 1);
    }
}
