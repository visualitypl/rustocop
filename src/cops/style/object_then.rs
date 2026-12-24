//! `Style/ObjectThen` — prefer `then` for block-bearing `yield_self` calls.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct ObjectThen;
impl Cop for ObjectThen {
    fn name(&self) -> &'static str {
        "Style/ObjectThen"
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
        _: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"yield_self" {
            return;
        }
        let Some(block) = call.block() else { return };
        // Prism stores &expr separately from positional arguments. Literal
        // blocks are checked even with arguments, matching upstream on_block.
        if block.as_block_node().is_none() && call.arguments().is_some() {
            return;
        }
        let Some(selector) = call.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: "Prefer `then` over `yield_self`.".into(),
            correction: Some(Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: if call.receiver().is_some() {
                    "then"
                } else {
                    "self.then"
                }
                .into(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/object_then_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    #[test]
    fn minimum_ruby_and_multiline_selector_locations() {
        use crate::{
            config::ResolvedConfig,
            cops::{Registry, policy::RubyVersion, select_active_for_version},
            pipeline::lint_str_with,
        };
        let registry = Registry::new();
        let config = ResolvedConfig::default();
        for (version, count) in [
            (RubyVersion(2, 5), 0),
            (RubyVersion(2, 6), 1),
            (RubyVersion(3, 4), 1),
        ] {
            let active = select_active_for_version(
                &registry,
                &config,
                &["Style/ObjectThen".into()],
                &[],
                version,
            );
            assert_eq!(
                lint_str_with(&active, "obj.yield_self { |e| e }").len(),
                count
            );
        }
        let source = "obj.\n  yield_self do |x|\n    x\n  end\n";
        let found = correction_offenses(&ObjectThen, source);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 2));
        assert_correction(&ObjectThen, source, "obj.\n  then do |x|\n    x\n  end\n");
    }

    #[test]
    fn literal_block_arguments_and_captures_remain_verbatim() {
        // Literal blocks are checked irrespective of arity upstream; no argument
        // or block-signature inference, deletion, or enumerator rewrite.
        for (before, after) in [
            (
                "obj.yield_self(1) { |x, y| [x, y] }",
                "obj.then(1) { |x, y| [x, y] }",
            ),
            (
                "n = 0; obj.yield_self { |x; local| n += 1; local = x; local }",
                "n = 0; obj.then { |x; local| n += 1; local = x; local }",
            ),
            ("obj.yield_self { next :done }", "obj.then { next :done }"),
            ("obj.yield_self { break :done }", "obj.then { break :done }"),
        ] {
            assert_correction(&ObjectThen, before, after);
        }
    }

    #[test]
    fn corrects_where_the_file_defines_the_methods() {
        assert_correction(
            &ObjectThen,
            "def then; 1; end\nobj.yield_self { it }\nyield_self(&x)\n",
            "def then; 1; end\nobj.then { it }\nself.then(&x)\n",
        );
    }
    #[test]
    fn no_block_and_lookalikes_are_unchanged() {
        for source in [
            "obj.map { |x| x.foo }",
            "obj.then { it }",
            "obj.yield_self",
            "obj&.yield_self",
            "obj.yield_self(other, &:test)",
            "obj&.yield_self(other, &:test)",
            "yield_self = 1; yield_self",
            "def yield_self; end",
            "obj.yield_self(1)",
        ] {
            assert!(
                correction_offenses(&ObjectThen, source).is_empty(),
                "{source}"
            );
        }
    }
}
