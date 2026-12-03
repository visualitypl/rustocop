//! `Performance/Detect`: `select { ... }.first` (and `find_all`, `filter`;
//! `last`, `[0]`, `[-1]`), for which `detect { ... }` (or
//! `reverse.detect`) stops at the first match. The method is
//! Style/CollectionMethods' preferred one for `detect`, `find` by default.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Companions, Cop, NodeContext, ast, style::correction},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct Detect {
    /// `config.for_cop('Style/CollectionMethods')['PreferredMethods']['detect']`.
    preferred: String,
}

impl Default for Detect {
    fn default() -> Self {
        Detect {
            preferred: "find".to_owned(),
        }
    }
}

/// The call on `select`: `first`, `last`, `[0]` or `[-1]`.
#[derive(Clone, Copy, PartialEq)]
enum Second {
    First,
    Last,
    Index(i32),
}

impl Cop for Detect {
    fn name(&self) -> &'static str {
        "Performance/Detect"
    }

    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(Detect {
            preferred: companions.collection_detect_method.clone(),
        }))
    }

    // `SafeAutoCorrect: false`: the receiver may be a Hash or an ActiveRecord
    // relation.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::CallOperatorWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::CallAndWriteNode { .. }
                | Node::IndexOperatorWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send $(block (call _ {select find_all filter}) ...) {first last})`,
        // `(send $(block (send _ ...) ...) :[] (int {0 -1}))`, and the same on
        // the call without a literal block (`select(&:x).first`), any
        // arguments; `first` and `last` without arguments.
        // Also the getter of a compound assignment (`select { }.first ||= x`,
        // `select { }[0] += 1`), which Prism fuses into the write.
        let (receiver, second, selector_end) = if let Some(call) = node.as_call_node() {
            if call.is_safe_navigation() {
                return;
            }
            let args = ast::call_arguments(&call);
            let (second, end) = match (call.name().as_slice(), &args[..]) {
                (b"first", []) => (Second::First, call.message_loc().map(|l| l.end_offset())),
                (b"last", []) => (Second::Last, call.message_loc().map(|l| l.end_offset())),
                // The selector of `x[0]` is `[0]`; that of `x.[](0)`, `[]`.
                (b"[]", [index]) => match int(index) {
                    Some(index @ (0 | -1)) => (
                        Second::Index(index),
                        if call.call_operator_loc().is_some() {
                            call.message_loc().map(|l| l.end_offset())
                        } else {
                            call.closing_loc().map(|l| l.end_offset())
                        },
                    ),
                    _ => return,
                },
                _ => return,
            };
            (call.receiver(), second, end)
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let second = match getter.name.as_slice() {
                b"first" => Second::First,
                b"last" => Second::Last,
                _ => return,
            };
            if getter.safe_navigation {
                return;
            }
            (
                getter.receiver,
                second,
                getter.message_loc.map(|l| l.end_offset()),
            )
        } else if let Some(getter) = ast::compound_index_getter(node) {
            let [index] = &getter.arguments[..] else {
                return;
            };
            let Some(index @ (0 | -1)) = int(index) else {
                return;
            };
            if getter.safe_navigation {
                return;
            }
            (
                Some(getter.receiver),
                Second::Index(index),
                Some(getter.closing_end),
            )
        } else {
            return;
        };
        let Some(selector_end) = selector_end else {
            return;
        };
        let Some(select) = receiver.and_then(|r| r.as_call_node()) else {
            return;
        };
        let first_method = select.name().as_slice();
        if !matches!(first_method, b"select" | b"find_all" | b"filter")
            // `[]` wants a `send`; `first` and `last` a `call`.
            || (matches!(second, Second::Index(_)) && select.is_safe_navigation())
        {
            return;
        }
        let body = match select.block() {
            Some(block @ Node::BlockNode { .. }) => {
                let block = block.as_block_node().unwrap();
                // A numbered or `it` block is no `block`; the call in a
                // block has no arguments.
                if matches!(
                    block.parameters(),
                    Some(Node::NumberedParametersNode { .. } | Node::ItParametersNode { .. })
                ) || select.arguments().is_some()
                {
                    return;
                }
                block.body()
            }
            _ => None,
        };
        // `accept_first_call?`: without a block body, only a first argument
        // that is a block pass counts; and `x.lazy.select` is lazy.
        let select_args = ast::call_arguments(&select);
        if body.is_none()
            && select_args
                .first()
                .is_none_or(|arg| arg.as_block_argument_node().is_none())
        {
            return;
        }
        let lazy = select
            .receiver()
            .and_then(|r| r.as_call_node())
            .is_some_and(|caller| {
                caller.name().as_slice() == b"lazy"
                    && caller.receiver().is_some()
                    && caller.block().is_none_or(|b| b.as_block_node().is_none())
            });
        if lazy {
            return;
        }
        let Some(select_selector) = select.message_loc() else {
            return;
        };
        let first_method = String::from_utf8_lossy(first_method);
        let preferred = &self.preferred;
        let message = match second {
            Second::First => format!("Use `{preferred}` instead of `{first_method}.first`."),
            Second::Last => {
                format!("Use `reverse.{preferred}` instead of `{first_method}.last`.")
            }
            Second::Index(0) => format!("Use `{preferred}` instead of `{first_method}[0]`."),
            Second::Index(index) => {
                format!("Use `reverse.{preferred}` instead of `{first_method}[{index}]`.")
            }
        };
        let replacement = match second {
            Second::Last | Second::Index(-1) => format!("reverse.{preferred}"),
            _ => preferred.clone(),
        };
        // Drop `.first` (or `[0]`) from the end of the receiver on, and rename
        // the selector.
        let correction = cx.corrections_requested().then(|| {
            correction::combine(
                file,
                vec![
                    Correction {
                        range: select_selector.start_offset()..select_selector.end_offset(),
                        replacement,
                    },
                    Correction {
                        range: select.location().end_offset()..selector_end,
                        replacement: String::new(),
                    },
                ],
            )
        });
        let (line, col) = file.line_col(select_selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(selector_end - 1),
            message,
            correction: correction.flatten(),
        });
    }
}

/// `(int $_)`: an integer literal, or one that a prefix minus negates (`- 1`),
/// which RuboCop's AST folds into the literal; `None` past `i32`.
fn int(node: &Node<'_>) -> Option<i32> {
    if let Some(int) = node.as_integer_node() {
        return int.value().try_into().ok();
    }
    let literal = ast::negated_numeric_literal(node)?.as_integer_node()?;
    let value: i32 = literal.value().try_into().ok()?;
    value.checked_neg()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(cop: &Detect, source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn finds_the_first_match_instead() {
        // Ported from rubocop-performance's detect_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        let cop = Detect::default();
        for method in ["select", "find_all", "filter"] {
            for (second, after, message) in [
                (
                    ".first",
                    "[1, 2, 3].find { |i| i % 2 == 0 }",
                    format!("Use `find` instead of `{method}.first`."),
                ),
                (
                    ".last",
                    "[1, 2, 3].reverse.find { |i| i % 2 == 0 }",
                    format!("Use `reverse.find` instead of `{method}.last`."),
                ),
                (
                    "[0]",
                    "[1, 2, 3].find { |i| i % 2 == 0 }",
                    format!("Use `find` instead of `{method}[0]`."),
                ),
                (
                    "[-1]",
                    "[1, 2, 3].reverse.find { |i| i % 2 == 0 }",
                    format!("Use `reverse.find` instead of `{method}[-1]`."),
                ),
            ] {
                let source = format!("[1, 2, 3].{method} {{ |i| i % 2 == 0 }}{second}\n");
                assert_eq!(found(&cop, &source), [(1, 11, message)], "{source}");
                assert_correction(&cop, &source, &format!("{after}\n"));
            }
            let source = format!("[1, 2, 3].{method}(&:even?).first\n");
            assert_correction(&cop, &source, "[1, 2, 3].find(&:even?)\n");
        }
        let detect = Detect {
            preferred: "detect".to_owned(),
        };
        assert_eq!(
            found(&detect, "[1, 2, 3].select { |i| i % 2 == 0 }.first\n"),
            [(1, 11, "Use `detect` instead of `select.first`.".to_owned())]
        );
        assert_correction(
            &cop,
            "adapter\n  .select { |x| x }\n  .first\n",
            "adapter\n  .find { |x| x }\n",
        );
    }

    #[test]
    fn an_explicit_index_call_ends_at_its_selector() {
        let cop = Detect::default();
        assert_eq!(
            found(&cop, "x.select { |i| i }.[] 0\n"),
            [(1, 3, "Use `find` instead of `select[0]`.".to_owned())]
        );
        let offenses = correction_offenses(&cop, "x.select(&:a).[](0)\n");
        assert_eq!(
            offenses[0]
                .correction
                .as_ref()
                .map(|c| c.replacement.as_str()),
            Some("find(&:a)")
        );
    }

    #[test]
    fn reports_the_getter_of_a_compound_assignment() {
        let cop = Detect::default();
        for (source, message) in [
            (
                "x.select { |i| i }.first ||= 1\n",
                "Use `find` instead of `select.first`.",
            ),
            (
                "x.select(&:a).last += 1\n",
                "Use `reverse.find` instead of `select.last`.",
            ),
            (
                "x.filter { |i| i }[0] &&= 1\n",
                "Use `find` instead of `filter[0]`.",
            ),
            (
                "x.select { |i| i }[-1] += 1\n",
                "Use `reverse.find` instead of `select[-1]`.",
            ),
        ] {
            assert_eq!(
                found(&cop, source),
                [(1, 3, message.to_owned())],
                "{source}"
            );
        }
        for source in [
            "x.select { |i| i }&.first ||= 1\n",
            "x.select { |i| i }[1] += 1\n",
        ] {
            assert!(found(&cop, source).is_empty(), "{source}");
        }
    }

    #[test]
    fn leaves_other_chains_alone() {
        let cop = Detect::default();
        // Partly ported from rubocop-performance's detect_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "[1, 2, 3].select { |i| i % 2 == 0 }.first(2)",
            "[1, 2, 3].select { |i| i % 2 == 0 }[1]",
            "[1, 2, 3].select { |i| i % 2 == 0 }&.first",
            "[1, 2, 3]&.select { |i| i % 2 == 0 }[0]",
            "[1, 2, 3].select { }.first",
            "[1, 2, 3].select { _1 % 2 == 0 }.first",
            "[1, 2, 3].select { it % 2 == 0 }.first",
            "[1, 2, 3].select(1).first",
            "[1, 2, 3].select(1, &:even?).first",
            "[1, 2, 3].select.first",
            "values.lazy.select { |x| x }.first",
            "values.select { |x| x }.map(&:y).first",
            "[1, 2, 3].map { |i| i }.first",
            "[1, 2, 3].select { |i| i % 2 == 0 }.uniq",
        ] {
            assert!(found(&cop, &format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
