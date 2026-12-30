//! `Performance/MapMethodChain`: `map(&:foo).map(&:bar)` (or `collect`) is
//! one `map { |x| x.foo.bar }`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::{CallNode, Node};

use crate::{
    cops::{Cop, NodeContext, basic_literal::is_basic_literal},
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct MapMethodChain;

impl Cop for MapMethodChain {
    fn name(&self) -> &'static str {
        "Performance/MapMethodChain"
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
        let Some((first, methods)) = map_chain(node, file) else {
            return;
        };
        // `part_of_ignored_node?`: inside a chain that is reported, also as
        // an argument or in a block of it.
        let location = node.location();
        if cx.ancestors().any(|a| {
            a.location().start_offset() <= location.start_offset()
                && location.end_offset() <= a.location().end_offset()
                && map_chain(a, file).is_some()
        }) {
            return;
        }
        let Some(selector) = first.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        let method = String::from_utf8_lossy(first.name().as_slice());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(location),
            message: format!(
                "Use `{method} {{ |x| x.{} }}` instead of `{method}` method chain.",
                methods.join(".")
            ),
            correction: None,
        });
    }
}

/// The first of the `map(&:foo)` calls that end in `node`, a `send` (the
/// others may be `csend`s), and their symbols. `None` for a single one, and
/// when they follow another method with such an argument: RuboCop goes on to
/// that, and gives up there.
fn map_chain<'pr>(node: &Node<'pr>, file: &SourceFile) -> Option<(CallNode<'pr>, Vec<String>)> {
    let mut first = node.as_call_node().filter(|c| !c.is_safe_navigation())?;
    let mut methods = vec![symbol_argument(&first, file).filter(|_| is_map(&first))?];
    loop {
        let previous = first.receiver().and_then(|r| r.as_call_node());
        let symbol = previous.as_ref().and_then(|c| symbol_argument(c, file));
        let (Some(previous), Some(symbol)) = (previous, symbol) else {
            break;
        };
        if !is_map(&previous) {
            return None;
        }
        methods.push(symbol);
        first = previous;
    }
    methods.reverse();
    (methods.len() > 1).then_some((first, methods))
}

fn is_map(call: &CallNode<'_>) -> bool {
    matches!(call.name().as_slice(), b"map" | b"collect")
}

/// `(block_pass (sym $_))` as the first argument.
fn symbol_argument(call: &CallNode<'_>, file: &SourceFile) -> Option<String> {
    if call.arguments().is_some() {
        return None;
    }
    let symbol = call.block()?.as_block_argument_node()?.expression()?;
    let name = file.reference_source(symbol.as_symbol_node()?.unescaped());
    is_basic_literal(&symbol, file).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::correction_offenses;

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&MapMethodChain, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn reports_a_chain_of_maps() {
        // Ported from rubocop-performance's map_method_chain_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, method, methods) in [
            ("array.map(&:foo).map(&:bar)", "map", "foo.bar"),
            ("array.collect(&:foo).collect(&:bar)", "collect", "foo.bar"),
            ("array.map(&:foo).collect(&:bar)", "map", "foo.bar"),
            (
                "array.map(&:foo).map(&:bar).map(&:baz)",
                "map",
                "foo.bar.baz",
            ),
            (
                "array&.map(&:foo).map(&:bar).map(&:baz)",
                "map",
                "foo.bar.baz",
            ),
            ("map(&:foo).map(&:bar)", "map", "foo.bar"),
            // Also: other symbols, a method before that takes no symbol, and
            // chains inside the reported one, which are not reported.
            ("array.x(1).map(&:+).map &:'a b'", "map", "+.a b"),
            (
                "array.x(y.collect(&:a).collect(&:b)).map(&:foo).map(&:bar)",
                "map",
                "foo.bar",
            ),
            ("array.map(&:foo).map(&:bar)&.map(&:baz)", "map", "foo.bar"),
        ] {
            let first = methods.split('.').next().unwrap();
            let first = source.find(&format!("{method}(&:{first})")).unwrap();
            let col = first as u32 + 1;
            let message =
                format!("Use `{method} {{ |x| x.{methods} }}` instead of `{method}` method chain.");
            assert_eq!(
                found(&format!("{source}\n")),
                [(1, col, message)],
                "{source}"
            );
        }
    }

    #[test]
    fn accepts_other_chains() {
        // Ported from rubocop-performance's map_method_chain_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "array.do_something(&:foo).do_something(&:bar)",
            "array.map(&:foo).do_something.map(&:bar)",
            "array.flat_map(&:foo).map(&:bar)",
            "array.map(&:foo).join(', ')",
            // Also: a safe navigation at the end, a method with a symbol
            // before the chain, and other arguments.
            "array.map(&:foo)&.map(&:bar)",
            "array.flat_map(&:foo).map(&:bar).map(&:baz)",
            "array.map(&foo).map(&:bar)",
            "array.map(1, &:foo).map(&:bar)",
            "array.map(&:\"a#{b}\").map(&:bar)",
            "array.map { |x| x.foo }.map(&:bar)",
            "(array.map(&:foo)).map(&:bar)",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
