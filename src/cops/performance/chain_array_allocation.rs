//! `Performance/ChainArrayAllocation`: `array.compact.flatten` allocates an
//! array only to throw it away; `flatten!` would change it in place. Ported
//! from rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar
//! Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        walk::{NodeVisitor, walk},
    },
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct ChainArrayAllocation;

impl Cop for ChainArrayAllocation {
    fn name(&self) -> &'static str {
        "Performance/ChainArrayAllocation"
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        ast::is_call_or_getter(node)
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(second) = ast::call_or_getter(node) else {
            return;
        };
        if second.safe_navigation || !has_mutation_alternative(second.name.as_slice()) {
            return;
        }
        let (Some(receiver), Some(selector)) = (second.receiver, second.message_loc) else {
            return;
        };
        let Some(first) = new_array_method(&receiver) else {
            return;
        };
        // `select` with arguments is another method than Array's (Rails'
        // `QueryMethods#select`): only one with a block counts.
        if second.name.as_slice() == b"select" && !ast::has_literal_block(&receiver)
            || calls_lazy(node, &receiver)
        {
            return;
        }
        let (line, col) = file.line_col(selector.start_offset());
        let first = String::from_utf8_lossy(&first);
        let second = String::from_utf8_lossy(second.name.as_slice());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(ast::call_or_getter_end(node) - 1),
            message: format!(
                "Use unchained `{first}` and `{second}!` (followed by `return array` if required) instead of chaining `{first}...{second}`."
            ),
            correction: None,
        });
    }
}

/// The methods that have a `!` version.
fn has_mutation_alternative(name: &[u8]) -> bool {
    matches!(
        name,
        b"collect"
            | b"compact"
            | b"flatten"
            | b"map"
            | b"reject"
            | b"reverse"
            | b"rotate"
            | b"select"
            | b"shuffle"
            | b"sort"
            | b"uniq"
    )
}

/// The name of a `send` that returns a new array: always, only without a
/// block, or only with an argument.
fn new_array_method(node: &Node<'_>) -> Option<Vec<u8>> {
    let call = node.as_call_node().filter(|c| !c.is_safe_navigation())?;
    let name = call.name().as_slice();
    let block = ast::has_literal_block(node);
    let found = has_mutation_alternative(name)
        || matches!(
            name,
            b"*" | b"+"
                | b"-"
                | b"collect_concat"
                | b"drop"
                | b"drop_while"
                | b"filter_map"
                | b"flat_map"
                | b"take"
                | b"take_while"
                | b"transpose"
                | b"values_at"
                | b"|"
        );
    let found = match name {
        b"zip" | b"product" => !block,
        b"first" | b"last" | b"pop" | b"sample" | b"shift" => {
            !block && matches!(&ast::call_arguments(&call)[..], [n] if is_count(n))
        }
        // `(any_block (send _ $_) …)` has no arguments.
        _ => found && (!block || call.arguments().is_none()),
    };
    found.then(|| name.to_vec())
}

/// `{int lvar ivar cvar gvar send}`.
fn is_count(node: &Node<'_>) -> bool {
    match node {
        Node::LocalVariableReadNode { .. }
        | Node::ItLocalVariableReadNode { .. }
        | Node::InstanceVariableReadNode { .. }
        | Node::ClassVariableReadNode { .. }
        | Node::GlobalVariableReadNode { .. } => true,
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            !call.is_safe_navigation()
                && !ast::has_literal_block(node)
                && !ast::is_match_with_lvasgn(&call)
        }
        _ => ast::is_int(node),
    }
}

/// Whether a `send` below `node`, outside its own literal block, is `lazy`.
fn calls_lazy(node: &Node<'_>, receiver: &Node<'_>) -> bool {
    struct Lazy(bool);
    impl<'pr> NodeVisitor<'pr> for Lazy {
        fn enter(&mut self, node: Node<'pr>) {
            self.0 |= ast::call_or_getter(&node)
                .is_some_and(|c| c.name.as_slice() == b"lazy" && !c.safe_navigation);
        }
    }
    let mut lazy = Lazy(false);
    walk(&mut lazy, receiver);
    if let Some(call) = node.as_call_node() {
        for argument in ast::call_arguments(&call) {
            walk(&mut lazy, &argument);
        }
    }
    lazy.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::correction_offenses;

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&ChainArrayAllocation, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    /// The offense of `first...second`, at `second` in `line`, from the last
    /// `first`.
    fn offense(source: &str, line: u32, first: &str, second: &str) -> (u32, u32, String) {
        let text = source.lines().nth(line as usize - 1).unwrap();
        let col = text.find(first).unwrap() + first.len();
        let col = col + text[col..].find(&format!(".{second}")).unwrap() + 2;
        let message = format!(
            "Use unchained `{first}` and `{second}!` (followed by `return array` if required) instead of chaining `{first}...{second}`."
        );
        (line, col as u32, message)
    }

    #[test]
    fn reports_a_method_on_a_new_array() {
        // Ported from rubocop-performance's chain_array_allocation_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, first, second) in [
            ("[1, 2, 3, 4].first(10).uniq", "first", "uniq"),
            ("[1, 2, 3, 4].first(do_something).uniq", "first", "uniq"),
            ("[1, 2, 3, 4].zip {|f| }.zip.uniq", "zip", "uniq"),
            (
                "nodes.flat_map { |node| node.file_ids }.uniq",
                "flat_map",
                "uniq",
            ),
            ("nodes.filter_map(&:file_id).uniq", "filter_map", "uniq"),
            (
                "nodes.collect_concat(&:file_ids).uniq",
                "collect_concat",
                "uniq",
            ),
            (
                "model.select { |item| item.foo }.select { |item| item.bar }",
                "select",
                "select",
            ),
            (
                "model.select { _1.foo }.select { |item| item.bar }",
                "select",
                "select",
            ),
            (
                "model.select { it.foo }.select { |item| item.bar }",
                "select",
                "select",
            ),
            // Also: other counts, an operator called with a dot, any
            // arguments, the getter of a compound assignment, and `lazy`
            // where RuboCop does not see it.
            ("a.last(- 1).map { |x| x }", "last", "map"),
            ("a.pop(@n).sort", "pop", "sort"),
            ("a.pop(b[1]).sort", "pop", "sort"),
            ("a.product(b, &c).sort", "product", "sort"),
            ("a.+(b).uniq", "+", "uniq"),
            ("a.take(1, 2).rotate(3)", "take", "rotate"),
            ("a.compact.uniq += 1", "compact", "uniq"),
            ("a&.lazy.map(&b).compact", "map", "compact"),
            ("a.map(&b).reject { |x| x.lazy }", "map", "reject"),
        ] {
            assert_eq!(
                found(&format!("{source}\n")),
                [offense(source, 1, first, second)],
                "{source}"
            );
        }
        let source = "nodes.flat_map(&:file_ids).compact.uniq\n";
        let offenses = found(source);
        assert_eq!(offenses.len(), 2);
        assert!(offenses.contains(&offense(source, 1, "flat_map", "compact")));
        assert!(offenses.contains(&offense(source, 1, "compact", "uniq")));
        let source = "variable = 42\n[1, 2, 3, 4].first(variable).uniq\n";
        assert_eq!(found(source), [offense(source, 2, "first", "uniq")]);
    }

    #[test]
    fn accepts_other_chains() {
        // Ported from rubocop-performance's chain_array_allocation_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "[1, 2, 3, 4].first.uniq",
            "[1, 2, 3, 4].zip {|f| }.uniq",
            "nodes.flat_map(&:file_ids)",
            "some_array.lazy.map(&:some_obj_method).reject(&:nil?).first",
            "model.select(:foo, :bar).select { |item| item.do_something }",
            "model.select(:foo, :bar).select(:baz, :qux)",
            // Also: safe navigation, other counts, parentheses, a block with
            // arguments, and `lazy` anywhere below.
            "a.compact&.uniq",
            "a&.compact.uniq",
            "a.first(1.0).uniq",
            "a.first(b&.c).uniq",
            "a.first(b { }).uniq",
            "a.first(1, 2).uniq",
            "a.first(1) { }.uniq",
            "(a + b).uniq",
            "a.take(1) { }.uniq",
            "a.map(&b).select(&c)",
            "a.map { |x| x.lazy }.compact",
            "a.map(&b).rotate(c.lazy)",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
