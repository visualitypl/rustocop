//! `Performance/OpenStruct`: `OpenStruct.new` defines methods as the program
//! runs, which `Struct` does once. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::Offense,
    source::SourceFile,
};

const MSG: &str = "Consider using `Struct` over `OpenStruct` to optimize the performance.";

#[derive(Default)]
pub struct OpenStruct;

impl Cop for OpenStruct {
    fn name(&self) -> &'static str {
        "Performance/OpenStruct"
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
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send (const {nil? cbase} :OpenStruct) :new ...)`; also the getter
        // of a compound assignment (`OpenStruct.new ||= x`), which Prism
        // fuses into the write.
        let (receiver, selector) = if let Some(call) = node.as_call_node() {
            if call.name().as_slice() != b"new" || call.is_safe_navigation() {
                return;
            }
            (call.receiver(), call.message_loc())
        } else if let Some(getter) = ast::compound_call_getter(node) {
            if getter.name.as_slice() != b"new" || getter.safe_navigation {
                return;
            }
            (getter.receiver, getter.message_loc)
        } else {
            return;
        };
        if !receiver.is_some_and(|r| ast::is_global_const(&r, &["OpenStruct"])) {
            return;
        }
        let Some(selector) = selector else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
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
    fn reports_open_struct_new() {
        // Ported from rubocop-performance's open_struct_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (source, col) in [
            ("OpenStruct.new(key: \"value\")", Some(12)),
            ("::OpenStruct.new(key: \"value\")", Some(14)),
            ("MyStruct = Struct.new(:key)\nMyStruct.new('value')", None),
            // Also: a block, no arguments, the getter of a compound
            // assignment, and other calls.
            ("OpenStruct.new { }", Some(12)),
            ("OpenStruct::new", Some(13)),
            ("OpenStruct.new ||= 1", Some(12)),
            ("OpenStruct&.new", None),
            ("OpenStruct&.new ||= 1", None),
            ("Foo::OpenStruct.new", None),
            ("OpenStruct.news", None),
            ("new", None),
        ] {
            let found: Vec<_> = correction_offenses(&OpenStruct, &format!("{source}\n"))
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect();
            let expected: Vec<_> = col.map(|c| (1, c, MSG.to_owned())).into_iter().collect();
            assert_eq!(found, expected, "{source}");
        }
    }
}
