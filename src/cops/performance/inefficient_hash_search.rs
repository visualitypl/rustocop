//! `Performance/InefficientHashSearch`: `hash.keys.include?(k)` is
//! `hash.key?(k)` and `hash.values.include?(v)` is `hash.value?(v)`, without
//! building an array. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

/// RuboCop's `use_long_method?` (`has_key?`, `has_value?`) compares
/// Style/PreferredHashMethods' style with `long`, which is not one of its
/// styles (`short`, `verbose`): a valid config always gets `key?`, `value?`.
pub struct InefficientHashSearch;

impl Cop for InefficientHashSearch {
    fn name(&self) -> &'static str {
        "Performance/InefficientHashSearch"
    }

    // `Safe: false`: the receiver may not be a Hash.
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
        // `(call (call $!nil? {:keys :values}) :include? _)`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"include?" {
            return;
        }
        let [argument] = &ast::call_arguments(&call)[..] else {
            return;
        };
        let Some(search) = call.receiver().and_then(|r| r.as_call_node()) else {
            return;
        };
        let (current, method) = match search.name().as_slice() {
            b"keys" => ("keys", "key?"),
            b"values" => ("values", "value?"),
            _ => return,
        };
        if search.arguments().is_some() || search.block().is_some() {
            return;
        }
        let (Some(hash), Some(dot)) = (search.receiver(), search.call_operator_loc()) else {
            return;
        };
        let range = node.location().start_offset()..ast::source_end(node);
        let (line, col) = file.line_col(range.start);
        let text = |range: std::ops::Range<usize>| std::str::from_utf8(&file.bytes[range]).ok();
        let source =
            |node: &Node<'_>| text(node.location().start_offset()..node.location().end_offset());
        let correction = if cx.corrections_requested()
            && let (Some(hash), Some(dot), Some(argument)) = (
                source(&hash),
                text(dot.start_offset()..dot.end_offset()),
                source(argument),
            ) {
            Some(Correction {
                range: range.clone(),
                replacement: format!("{hash}{dot}{method}({argument})"),
            })
        } else {
            None
        };
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message: format!("Use `#{method}` instead of `#{current}.include?`."),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&InefficientHashSearch, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_keys_and_values_include() {
        // Ported from rubocop-performance's inefficient_hash_search_spec.rb
        // (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
        {
            let (key, value) = ("key?", "value?");
            let keys = format!("Use `#{key}` instead of `#keys.include?`.");
            let values = format!("Use `#{value}` instead of `#values.include?`.");
            for (source, col, message) in [
                ("{ a: 1 }.keys.include? 1\n", 1, &keys),
                ("{ a: 1 }&.keys&.include? 1\n", 1, &keys),
                ("h = { a: 1 }; h.keys.include? 1\n", 15, &keys),
                ("{ a: 1 }.values.include? 1\n", 1, &values),
                ("h = { a: 1 }; h.values.include? 1\n", 15, &values),
            ] {
                assert_eq!(found(source), [(1, col, message.clone())], "{source}");
            }
            for source in [
                "h = { a: 1 }; keys = h.keys ; keys.include? 1\n",
                "h = { a: 1 }; values = h.values ; values.include? 1\n",
                "def my_include?(key)\n  keys.include?(key)\nend\n",
            ] {
                assert!(found(source).is_empty(), "{source}");
            }
            for (before, after) in [
                (
                    "{ a: 1 }.keys.include?(1)\n",
                    format!("{{ a: 1 }}.{key}(1)\n"),
                ),
                (
                    "h = { a: 1 }; h.keys.include?(1)\n",
                    format!("h = {{ a: 1 }}; h.{key}(1)\n"),
                ),
                (
                    "{ a: 1 }.  keys.\ninclude?  1\n",
                    format!("{{ a: 1 }}.{key}(1)\n"),
                ),
                (
                    "{ a: 1 }.values.include?(1)\n",
                    format!("{{ a: 1 }}.{value}(1)\n"),
                ),
                (
                    "{ a: 1 }.  values.\ninclude?  1\n",
                    format!("{{ a: 1 }}.{value}(1)\n"),
                ),
                ("hash&.keys.include? 1\n", format!("hash&.{key}(1)\n")),
                ("hash&.values.include? 1\n", format!("hash&.{value}(1)\n")),
                // The search's operator stays, the include's goes; a block
                // argument is the argument; a literal block stays.
                ("h&.keys&.include?(1)\n", format!("h&.{key}(1)\n")),
                ("h::keys.include?(1)\n", format!("h::{key}(1)\n")),
                ("h.keys.include?(&b)\n", format!("h.{key}(&b)\n")),
                ("h.keys.include?(1) { }\n", format!("h.{key}(1) {{ }}\n")),
            ] {
                assert_correction(&InefficientHashSearch, before, &after);
            }
        }
    }

    #[test]
    fn other_shapes_are_left_alone() {
        for source in [
            "keys.include?(1)\n",
            "h.keys.include?\n",
            "h.keys.include?(1, 2)\n",
            "h.keys(1).include?(1)\n",
            "h.keys { }.include?(1)\n",
            "h.keys(&b).include?(1)\n",
            "(h.keys).include?(1)\n",
            "h.key.include?(1)\n",
            "h.keys.member?(1)\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
