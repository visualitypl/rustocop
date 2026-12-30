//! `Performance/DoubleStartEndWith`: `str.start_with?(a) ||
//! str.start_with?(b)` (and `end_with?`, and `!… && !…`), which one call
//! with all the arguments does: `str.start_with?(a, b)`. With
//! `IncludeActiveSupportAliases`, `starts_with?` and `ends_with?` too.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::{CallNode, Node};

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct DoubleStartEndWith {
    /// `IncludeActiveSupportAliases`.
    active_support: bool,
}

impl Cop for DoubleStartEndWith {
    fn name(&self) -> &'static str {
        "Performance/DoubleStartEndWith"
    }

    fn settings(&self) -> &'static [Setting] {
        const ACTIVE_SUPPORT: Setting = Setting {
            name: "include_active_support_aliases",
            kind: Kind::Flag,
        };
        &[ACTIVE_SUPPORT]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(DoubleStartEndWith {
            active_support: values
                .flag("include_active_support_aliases")
                .unwrap_or(self.active_support),
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::OrNode { .. } | Node::AndNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(or (call $_recv [%methods $_method] $...) (call _recv _method
        // $...))`, or `(and (send (call …) :!) (send (call …) :!))`.
        let (first, second, bang) = if let Some(or) = node.as_or_node() {
            let (Some(first), Some(second)) = (or.left().as_call_node(), or.right().as_call_node())
            else {
                return;
            };
            (first, second, false)
        } else if let Some(and) = node.as_and_node() {
            let (Some(first), Some(second)) = (negated(&and.left()), negated(&and.right())) else {
                return;
            };
            // `grandparent.prefix_bang?`: `!x`, not `not x`.
            let bang = and
                .left()
                .as_call_node()
                .and_then(|not| not.message_loc())
                .is_some_and(|selector| selector.as_slice() == b"!");
            (first, second, bang)
        } else {
            return;
        };
        let method = first.name().as_slice();
        let methods: &[&[u8]] = if self.active_support {
            &[b"start_with?", b"starts_with?", b"end_with?", b"ends_with?"]
        } else {
            &[b"start_with?", b"end_with?"]
        };
        if !methods.contains(&method)
            || second.name().as_slice() != method
            || [&first, &second]
                .iter()
                .any(|call| call.block().is_some_and(|b| b.as_block_node().is_some()))
        {
            return;
        }
        // `_recv` unifies the receivers, which must be there.
        let (Some(receiver), Some(other)) = (first.receiver(), second.receiver()) else {
            return;
        };
        if ast::fingerprint_for_detection(&receiver, file)
            != ast::fingerprint_for_detection(&other, file)
        {
            return;
        }
        let (first_args, second_args) = (ast::call_arguments(&first), ast::call_arguments(&second));
        if !second_args.iter().all(ast::is_pure) {
            return;
        }
        // RuboCop's correction raises without arguments on either call, and
        // the offense is lost; but only where the cop is enabled, since a
        // disabled line runs no correction.
        let location = node.location();
        let (line, col) = file.line_col(location.start_offset());
        let bounds = first_args.first().zip(second_args.last());
        // `enabled_lines?`: every line of the offense.
        let last = file.line_of(location.end_offset() - 1);
        if bounds.is_none() && file.cop_enabled_for_lines(self.name(), line, last) {
            return;
        }
        let args = || first_args.iter().chain(&second_args);
        let quoted: Vec<String> = args()
            .map(|arg| file.reference_source(arg.location().as_slice()))
            .collect();
        let dot = if first.is_safe_navigation() {
            "&."
        } else {
            "."
        };
        let message = format!(
            "Use `{}{}{dot}{}({})` instead of `{}`.",
            if bang { "!" } else { "" },
            file.reference_source(receiver.location().as_slice()),
            String::from_utf8_lossy(method),
            quoted.join(", "),
            file.reference_source(node.location().as_slice()),
        );
        let correction = bounds
            .filter(|_| cx.corrections_requested())
            .and_then(|(first, last)| {
                // Text that is not UTF-8 is not rewritten, rather than
                // written with replacement characters.
                let raw = args()
                    .map(|arg| std::str::from_utf8(arg.location().as_slice()).ok())
                    .collect::<Option<Vec<&str>>>()?;
                Some(Correction {
                    range: first.location().start_offset()..last.location().end_offset(),
                    replacement: raw.join(", "),
                })
            });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(location.end_offset() - 1),
            message,
            correction,
        });
    }
}

/// `(send $(call …) :!)`: the call that a `!` or `not` negates.
fn negated<'pr>(node: &Node<'pr>) -> Option<CallNode<'pr>> {
    let not = node.as_call_node()?;
    if not.name().as_slice() != b"!"
        || not.is_safe_navigation()
        || not.arguments().is_some()
        || not.block().is_some()
    {
        return None;
    }
    not.receiver()?.as_call_node()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(cop: &DoubleStartEndWith, source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn combines_the_arguments() {
        // Ported from rubocop-performance's double_start_end_with_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        let cop = DoubleStartEndWith::default();
        for (before, after, replacement) in [
            (
                "x.start_with?(a, b) || x.start_with?(\"c\")",
                "x.start_with?(a, b, \"c\")",
                "x.start_with?(a, b, \"c\")",
            ),
            (
                "(a ? b : c).start_with?(a) || (if a then b else c end).start_with?(B)",
                "(a ? b : c).start_with?(a, B)",
                "(a ? b : c).start_with?(a, B)",
            ),
            (
                "x.end_with?(a, b) || x.end_with?(\"c\")",
                "x.end_with?(a, b, \"c\")",
                "x.end_with?(a, b, \"c\")",
            ),
            (
                "x.start_with?(a, \"b\") || x.start_with?(C, D)",
                "x.start_with?(a, \"b\", C, D)",
                "x.start_with?(a, \"b\", C, D)",
            ),
            (
                "!x.start_with?(a) && !x.start_with?(@b)",
                "!x.start_with?(a, @b)",
                "!x.start_with?(a, @b)",
            ),
            (
                "x&.start_with?(a) || x&.start_with?(B)",
                "x&.start_with?(a, B)",
                "x&.start_with?(a, B)",
            ),
            // Not from the spec.
            (
                "x.start_with? a or x.start_with? :b",
                "x.start_with? a, :b",
                "x.start_with?(a, :b)",
            ),
            (
                "!x.end_with?(a) and not x.end_with?(\"b\")",
                "!x.end_with?(a, \"b\")",
                "!x.end_with?(a, \"b\")",
            ),
        ] {
            let message = format!("Use `{replacement}` instead of `{before}`.");
            let source = format!("{before}\n");
            assert_eq!(found(&cop, &source), [(1, 1, message)], "{before}");
            assert_correction(&cop, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn needs_one_receiver_one_method_and_pure_second_arguments() {
        let cop = DoubleStartEndWith::default();
        for source in [
            "x.start_with?(a) || x.start_with?(b)",
            "x.start_with?(a) || y.start_with?(@b)",
            "x.start_with?(a) || x.end_with?(@b)",
            "x.start_with?(a) || x.start_with?(@b.c)",
            "x.start_with?(a) || x.start_with?(*b)",
            "start_with?(a) || start_with?(@b)",
            "x.start_with? || x.start_with?(@b)",
            "x.start_with?(a) || x.start_with?",
            "x.start_with?(a) && x.start_with?(@b)",
            "!x.start_with?(a) || !x.start_with?(@b)",
            "x.starts_with?(a) || x.starts_with?(@b)",
            "x.start_with?(a) { } || x.start_with?(@b)",
            "(x.start_with?(a)) || x.start_with?(@b)",
        ] {
            assert!(found(&cop, &format!("{source}\n")).is_empty(), "{source}");
        }
        let aliases = DoubleStartEndWith {
            active_support: true,
        };
        assert_correction(
            &aliases,
            "x.ends_with?(a) || x.ends_with?(@b)\n",
            "x.ends_with?(a, @b)\n",
        );
    }
}
