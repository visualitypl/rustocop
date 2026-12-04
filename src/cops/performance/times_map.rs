//! `Performance/TimesMap`: `n.times.map { … }` (or `collect`, or with a
//! block argument) builds an array that `Array.new(n) { … }` builds
//! directly. Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct TimesMap;

impl Cop for TimesMap {
    fn name(&self) -> &'static str {
        "Performance/TimesMap"
    }

    // `SafeAutoCorrect: false`: `Array.new` raises on a negative count.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::CallNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(any_block $(call (call $!nil? :times) {:map :collect}) ...)`,
        // reported on the block, or `$(call (call $!nil? :times) {:map
        // :collect} (block_pass ...))`.
        let Some(map) = node.as_call_node() else {
            return;
        };
        let method = match map.name().as_slice() {
            b"map" => "map",
            b"collect" => "collect",
            _ => return,
        };
        match map.block() {
            Some(Node::BlockNode { .. }) if map.arguments().is_none() => {}
            Some(Node::BlockArgumentNode { .. }) if map.arguments().is_none() => {}
            _ => return,
        }
        let Some(times) = map.receiver() else {
            return;
        };
        let Some(times_call) = times.as_call_node() else {
            return;
        };
        if times_call.name().as_slice() != b"times"
            || !ast::call_arguments(&times_call).is_empty()
            || ast::has_literal_block(&times)
        {
            return;
        }
        let Some(count) = times_call.receiver() else {
            return;
        };
        // `handleable_receiver?`: an `int` or `float` count, or `.times`.
        // `__LINE__` is an `int` too.
        let numeric = |n: &Node<'_>| {
            matches!(
                n,
                Node::IntegerNode { .. } | Node::FloatNode { .. } | Node::SourceLineNode { .. }
            )
        };
        let negated = ast::negated_numeric_literal(&count);
        let number = numeric(&count) || negated.as_ref().is_some_and(numeric);
        if !number
            && !times_call
                .call_operator_loc()
                .is_some_and(|dot| dot.as_slice() == b".")
        {
            return;
        }
        let count_source =
            &file.bytes[count.location().start_offset()..count.location().end_offset()];
        let literal = ast::is_literal(&count) || negated.is_some();
        let message = format!(
            "Use `Array.new({})` with a block instead of `.times.{method}`{}.",
            file.reference_source(count_source),
            if literal {
                String::new()
            } else {
                format!(
                    " only if `{}` is always 0 or more",
                    file.reference_source(count_source)
                )
            }
        );
        // The send, without a literal block, is replaced.
        let send_end = ast::source_end(node);
        let correction = cx
            .corrections_requested()
            .then(|| {
                let text = |n: &Node<'_>| {
                    std::str::from_utf8(
                        &file.bytes[n.location().start_offset()..n.location().end_offset()],
                    )
                    .ok()
                };
                let mut replacement = format!("Array.new({}", text(&count)?);
                for argument in ast::call_arguments(&map) {
                    replacement.push_str(", ");
                    replacement.push_str(text(&argument)?);
                }
                replacement.push(')');
                Some(Correction {
                    range: node.location().start_offset()..send_end,
                    replacement,
                })
            })
            .flatten();
        let range = node.location();
        let (line, col) = file.line_col(range.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(
                range
                    .end_offset()
                    .saturating_sub(1)
                    .max(range.start_offset()),
            ),
            message,
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, u32, String)> {
        correction_offenses(&TimesMap, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect()
    }

    #[test]
    fn rewrites_times_map_as_array_new() {
        // Ported from rubocop-performance's times_map_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for method in ["map", "collect"] {
            let message = |count: &str| {
                format!("Use `Array.new({count})` with a block instead of `.times.{method}`.")
            };
            for (before, after, count) in [
                (
                    "4.times.M { |i| i.to_s }",
                    "Array.new(4) { |i| i.to_s }",
                    "4",
                ),
                (
                    "4&.times&.M { |i| i.to_s }",
                    "Array.new(4) { |i| i.to_s }",
                    "4",
                ),
                (
                    "4.times.M(&method(:foo))",
                    "Array.new(4, &method(:foo))",
                    "4",
                ),
                (
                    "4&.times&.M(&method(:foo))",
                    "Array.new(4, &method(:foo))",
                    "4",
                ),
                ("4.times.M { _1.to_s }", "Array.new(4) { _1.to_s }", "4"),
                ("4.times.M { it.to_s }", "Array.new(4) { it.to_s }", "4"),
                ("4.2&.times&.M { |i| i }", "Array.new(4.2) { |i| i }", "4.2"),
            ] {
                let before = format!("{}\n", before.replace(".M", &format!(".{method}")));
                assert_eq!(found(&before), [(1, 1, 1, message(count))], "{before}");
                assert_correction(&TimesMap, &before, &format!("{after}\n"));
            }
            let before = format!("n.times.{method} {{ |i| i.to_s }}\n");
            assert_eq!(
                found(&before),
                [(
                    1,
                    1,
                    1,
                    format!(
                        "Use `Array.new(n)` with a block instead of `.times.{method}` only if `n` is always 0 or more."
                    )
                )]
            );
            assert_correction(&TimesMap, &before, "Array.new(n) { |i| i.to_s }\n");
            for source in [
                "nil&.times&.M { |i| i.to_s }",
                "nullable&.times&.M { |i| i.to_s }",
                "@nullable&.times&.M { |i| i.to_s }",
                "4.times.M",
                "times.M { |i| i.to_s }",
                // Also: an argument, `::times`, a block on `times`.
                "4.times.M(1) { }",
                "n::times.M { }",
                "n.times { }.M { }",
                "__FILE__&.times&.M { }",
            ] {
                let source = format!("{}\n", source.replace(".M", &format!(".{method}")));
                assert!(found(&source).is_empty(), "{source}");
            }
        }
        assert_eq!(found("4.times.map do |i|\n  i\nend\n")[0].2, 3);
        assert_eq!(found("__LINE__&.times&.map { |i| i }\n").len(), 1);
    }
}
