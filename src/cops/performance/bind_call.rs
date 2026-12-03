//! `Performance/BindCall`: `bind(obj).call(args, ...)`, which
//! `bind_call(obj, args, ...)` does faster (Ruby 2.7 and newer). Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct BindCall;

impl Cop for BindCall {
    fn name(&self) -> &'static str {
        "Performance/BindCall"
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
        // `(send $(send _ :bind $(...)) :call $...)`: a `call`, not `&.call`,
        // on a `bind` of exactly one argument, `&blk` counting as one. The
        // getter of `x.call += 1` (`||=`, `&&=`) is such a send too.
        let (receiver, call_args, end) = if let Some(call) = node.as_call_node() {
            if call.is_safe_navigation() || call.name().as_slice() != b"call" {
                return;
            }
            (
                call.receiver(),
                ast::call_arguments(&call),
                ast::source_end(node),
            )
        } else {
            let Some(getter) = ast::compound_call_getter(node) else {
                return;
            };
            let Some(selector) = getter.message_loc else {
                return;
            };
            if getter.safe_navigation || getter.name.as_slice() != b"call" {
                return;
            }
            (getter.receiver, Vec::new(), selector.end_offset())
        };
        let Some(bind) = receiver.and_then(|receiver| receiver.as_call_node()) else {
            return;
        };
        if bind.is_safe_navigation()
            || bind.name().as_slice() != b"bind"
            || bind
                .block()
                .is_some_and(|block| block.as_block_node().is_some())
        {
            return;
        }
        let bind_args = ast::call_arguments(&bind);
        let [bind_arg] = &bind_args[..] else {
            return;
        };
        let Some(selector) = bind.message_loc() else {
            return;
        };
        // The message quotes the arguments as RuboCop's buffer has them; the
        // correction keeps the file's bytes.
        let join = |text: &dyn Fn(&Node<'_>) -> String| {
            let args: Vec<String> = call_args.iter().map(text).collect();
            let args = args.join(", ");
            let comma = if args.is_empty() { "" } else { ", " };
            format!("{}{comma}{args}", text(bind_arg))
        };
        let quoted = |node: &Node<'_>| file.reference_source(node.location().as_slice());
        let raw =
            |node: &Node<'_>| String::from_utf8_lossy(node.location().as_slice()).into_owned();
        let message_args: Vec<String> = call_args.iter().map(quoted).collect();
        let message = format!(
            "Use `bind_call({})` instead of `bind({}).call({})`.",
            join(&quoted),
            quoted(bind_arg),
            message_args.join(", ")
        );
        // From the `bind` selector to the end of the send, not its block.
        let range = selector.start_offset()..end;
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message,
            // Text that is not UTF-8 is not rewritten, rather than written
            // with replacement characters.
            correction: (cx.corrections_requested()
                && std::iter::once(bind_arg)
                    .chain(&call_args)
                    .all(|arg| std::str::from_utf8(arg.location().as_slice()).is_ok()))
            .then(|| Correction {
                range,
                replacement: format!("bind_call({})", join(&raw)),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&BindCall, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_bind_then_call() {
        // Ported from rubocop-performance's bind_call_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after, message) in [
            (
                "umethod.bind(obj).call(foo, bar)\n",
                "umethod.bind_call(obj, foo, bar)\n",
                "Use `bind_call(obj, foo, bar)` instead of `bind(obj).call(foo, bar)`.",
            ),
            (
                "Foo.do_something.bind(obj).call\n",
                "Foo.do_something.bind_call(obj)\n",
                "Use `bind_call(obj)` instead of `bind(obj).call()`.",
            ),
            (
                "umethod.bind(obj).()\n",
                "umethod.bind_call(obj)\n",
                "Use `bind_call(obj)` instead of `bind(obj).call()`.",
            ),
            (
                "umethod.bind('obj').call(foo, bar)\n",
                "umethod.bind_call('obj', foo, bar)\n",
                "Use `bind_call('obj', foo, bar)` instead of `bind('obj').call(foo, bar)`.",
            ),
            // A literal block stays after the send; `&blk` is an argument.
            (
                "umethod.bind(obj).call(1) { 2 }\n",
                "umethod.bind_call(obj, 1) { 2 }\n",
                "Use `bind_call(obj, 1)` instead of `bind(obj).call(1)`.",
            ),
            (
                "umethod.bind(obj).call(*a, k: 1, &blk)\n",
                "umethod.bind_call(obj, *a, k: 1, &blk)\n",
                "Use `bind_call(obj, *a, k: 1, &blk)` instead of `bind(obj).call(*a, k: 1, &blk)`.",
            ),
            (
                "bind(&b).call\n",
                "bind_call(&b)\n",
                "Use `bind_call(&b)` instead of `bind(&b).call()`.",
            ),
        ] {
            let col = before.find("bind").unwrap() as u32 + 1;
            assert_eq!(found(before), [(1, col, message.to_owned())], "{before}");
            assert_correction(&BindCall, before, after);
        }
    }

    #[test]
    fn reports_the_getter_of_a_compound_assignment() {
        // RuboCop's correction, `x.bind_call(obj) += 1`, does not parse; the
        // pipeline leaves such an edit out.
        for op in ["+=", "||=", "&&="] {
            let source = format!("umethod.bind(obj).call {op} 1\n");
            assert_eq!(
                found(&source),
                [(
                    1,
                    9,
                    "Use `bind_call(obj)` instead of `bind(obj).call()`.".to_owned()
                )],
                "{source}"
            );
        }
    }

    #[test]
    fn leaves_other_calls_alone() {
        for source in [
            "umethod.bind_call(obj, foo, bar)\n",
            "umethod.bind(obj)&.call(foo)\n",
            "umethod&.bind(obj).call(foo)\n",
            "umethod.bind(a, b).call\n",
            "umethod.bind.call\n",
            "umethod.bind(a, &b).call\n",
            "umethod.bind(obj) { }.call\n",
            "(umethod.bind obj).call\n",
            "umethod.bind(obj).run(foo)\n",
            "umethod.bind(obj)&.call ||= 1\n",
            "umethod.bind(obj).run += 1\n",
            "umethod.bind(obj)[1] += 1\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
