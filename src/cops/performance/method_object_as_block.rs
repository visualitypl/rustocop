//! `Performance/MethodObjectAsBlock`: `map(&method(:foo))` is slower than a
//! block that calls the method. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_basic_literal},
    offense::Offense,
    source::SourceFile,
};

const MSG: &str = "Use block explicitly instead of block-passing a method object.";

#[derive(Default)]
pub struct MethodObjectAsBlock;

impl Cop for MethodObjectAsBlock {
    fn name(&self) -> &'static str {
        "Performance/MethodObjectAsBlock"
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::BlockArgumentNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(^send (send _ :method sym))`: the call that takes the block is no
        // `super` and no `&.`.
        if !cx.parent().is_some_and(|p| ast::is_send_parent(p, node)) {
            return;
        }
        let Some(method) = node
            .as_block_argument_node()
            .and_then(|block| block.expression())
            .and_then(|expression| expression.as_call_node())
        else {
            return;
        };
        if method.name().as_slice() != b"method"
            || method.is_safe_navigation()
            || method.block().is_some()
        {
            return;
        }
        let [name] = &ast::call_arguments(&method)[..] else {
            return;
        };
        if name.as_symbol_node().is_none() || !is_basic_literal(name, file) {
            return;
        }
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(node.location()),
            message: MSG.to_owned(),
            correction: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::correction_offenses;

    #[test]
    fn reports_a_method_object_passed_as_a_block() {
        // Ported from rubocop-performance's method_object_as_block_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, col) in [
            ("array.map(&method(:do_something))", Some(11)),
            ("array.map(&foo.method(:do_something))", Some(11)),
            ("array.detect(-> { 10 }, &method(:do_something))", Some(25)),
            ("array.map(method(:do_something))", None),
            ("array.map { |e| do_something(e) }", None),
            // Also: other calls and other arguments of `method`.
            ("map &method(:foo)", Some(5)),
            ("a[&method(:foo)]", Some(3)),
            ("array.map(&method(:\"a b\"))", Some(11)),
            ("array&.map(&method(:foo))", None),
            ("super(&method(:foo))", None),
            ("array.map(&foo&.method(:bar))", None),
            ("array.map(&method(:foo, 1))", None),
            ("array.map(&method(:foo) { })", None),
            ("array.map(&method('foo'))", None),
            ("array.map(&method(:\"a#{b}\"))", None),
            ("array.map(&method(foo))", None),
            ("array.map(&(method(:foo)))", None),
            ("array.map(&:foo)", None),
        ] {
            let found: Vec<_> = correction_offenses(&MethodObjectAsBlock, &format!("{source}\n"))
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect();
            let expected: Vec<_> = col.map(|c| (1, c, MSG.to_owned())).into_iter().collect();
            assert_eq!(found, expected, "{source}");
        }
    }
}
