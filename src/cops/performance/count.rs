//! `Performance/Count`: `select { ... }.size` (and `filter`, `find_all`,
//! `reject`; `count`, `length`), for which `count { ... }` builds no array.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, layout::parser_block, style::correction},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Count;

impl Cop for Count {
    fn name(&self) -> &'static str {
        "Performance/Count"
    }

    // `SafeAutoCorrect: false`: ActiveRecord's `count` ignores a block.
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
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(call (block $(call _ $selector) ...) $counter)` or
        // `(call $(call _ $selector (block_pass _)) $counter)`, either
        // `send` or `csend`.
        // The counter is a call, or the getter of a compound assignment
        // (`x.select { }.size += 1`), whose parser parent is the `op_asgn`.
        let (receiver, counter, dot, end) = if let Some(call) = node.as_call_node() {
            if !ast::call_arguments(&call).is_empty() {
                return;
            }
            // `node.parent&.block_type?`: the call of a block, or a block's
            // whole body. A numbered or `it` block is no `block`; a call that
            // carries one is that block's child, not the outer block's.
            let parent_is_block = match call.block() {
                Some(block) => block
                    .as_block_node()
                    .is_some_and(|block| plain(block.parameters())),
                None => sole_body_of_block(cx),
            };
            if parent_is_block {
                return;
            }
            (
                call.receiver(),
                call.name(),
                call.call_operator_loc(),
                ast::source_end(node),
            )
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            (
                getter.receiver,
                getter.name,
                getter.call_operator_loc,
                selector.end_offset(),
            )
        } else {
            return;
        };
        let counter = counter.as_slice();
        if !matches!(counter, b"count" | b"length" | b"size") {
            return;
        }
        let Some(select) = receiver.and_then(|r| r.as_call_node()) else {
            return;
        };
        let selector = select.name().as_slice();
        if !matches!(selector, b"select" | b"filter" | b"find_all" | b"reject")
            || select.arguments().is_some()
        {
            return;
        }
        let reject = selector == b"reject";
        // The negated predicate of `reject`, where RuboCop can write one: its
        // correction raises on `reject(&)` and on an empty `()` body, and the
        // offense is lost with it, where the cop is enabled (a disabled line
        // runs no correction, and its offense counts for the directive).
        let mut lost = false;
        // A negation whose text is not UTF-8 is not written, rather than
        // written with replacement characters.
        let mut writable = true;
        let mut text = |bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).ok();
            writable &= text.is_some();
            text.unwrap_or_default().to_owned()
        };
        let negation = 'negation: {
            match select.block() {
                Some(Node::BlockNode { .. }) => {
                    let block = select.block().unwrap();
                    let block = block.as_block_node().unwrap();
                    if !plain(block.parameters()) {
                        return;
                    }
                    // `node.receiver.body`: an empty block is not counted.
                    let Some(body) = block.body() else {
                        return;
                    };
                    if !reject {
                        None
                    } else {
                        let Some(target) = negated_body(&body) else {
                            lost = true;
                            break 'negation None;
                        };
                        let source = text(&file.bytes[target.clone()]);
                        Some(Correction {
                            range: target,
                            replacement: format!("!({source})"),
                        })
                    }
                }
                Some(Node::BlockArgumentNode { .. }) => {
                    if !reject {
                        None
                    } else {
                        let pass = select.block().unwrap();
                        let (Some(value), Some(opening)) = (
                            pass.as_block_argument_node().unwrap().expression(),
                            select.opening_loc(),
                        ) else {
                            lost = true;
                            break 'negation None;
                        };
                        let inline = match value.as_symbol_node() {
                            Some(symbol) => {
                                format!(" {{ |element| !element.{} }}", text(symbol.unescaped()))
                            }
                            None => format!(" {{ !{}.call }}", text(value.location().as_slice())),
                        };
                        Some(Correction {
                            range: opening.start_offset()..ast::source_end(&select.as_node()),
                            replacement: inline,
                        })
                    }
                }
                _ => return,
            }
        };
        let Some(selector_loc) = select.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(selector_loc.start_offset());
        // `enabled_lines?`: every line of the offense.
        if lost && file.cop_enabled_for_lines(self.name(), line, file.line_of(end - 1)) {
            return;
        }
        let start = selector_loc.start_offset();
        let correction = cx.corrections_requested().then(|| {
            // Drop `.size` with the blanks and line breaks before it, rename
            // the selector, and negate `reject`'s predicate.
            if !writable || lost {
                return None;
            }
            let dot = dot?.start_offset();
            let mut edits = vec![
                Correction {
                    range: correction::blank_start(&file.bytes, dot)..end,
                    replacement: String::new(),
                },
                Correction {
                    range: start..selector_loc.end_offset(),
                    replacement: "count".to_owned(),
                },
            ];
            edits.extend(negation);
            correction::combine(file, edits)
        });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end - 1),
            message: format!(
                "Use `count` instead of `{}...{}`.",
                String::from_utf8_lossy(selector),
                String::from_utf8_lossy(counter)
            ),
            correction: correction.flatten(),
        });
    }
}

/// A parser `block`: neither numbered parameters nor `it`.
fn plain(parameters: Option<Node<'_>>) -> bool {
    !matches!(
        parameters,
        Some(Node::NumberedParametersNode { .. } | Node::ItParametersNode { .. })
    )
}

/// Whether the node is the whole body of a parser `block` (or `->`): the one
/// statement of its body.
fn sole_body_of_block(cx: &NodeContext<'_, '_>) -> bool {
    let mut ancestors = cx.ancestors();
    let Some(statements) = ancestors.next().and_then(|n| n.as_statements_node()) else {
        return false;
    };
    if statements.body().iter().count() != 1 {
        return false;
    }
    match ancestors.next() {
        Some(node @ Node::BlockNode { .. }) => plain(node.as_block_node().unwrap().parameters()),
        Some(node @ Node::LambdaNode { .. }) => plain(node.as_lambda_node().unwrap().parameters()),
        _ => false,
    }
}

/// RuboCop's target to negate in a `reject` block's `body`: the last
/// statement of a `begin` (several statements, or parentheses), else the
/// body. `None` for empty parentheses, where RuboCop raises.
fn negated_body(body: &Node<'_>) -> Option<std::ops::Range<usize>> {
    let range = |node: &Node<'_>| node.location().start_offset()..node.location().end_offset();
    let Some(statements) = body.as_statements_node() else {
        // An implicit `begin` with `rescue`/`ensure` clauses.
        return parser_block::body_range(body);
    };
    let statements: Vec<Node<'_>> = statements.body().iter().collect();
    let last = statements.last()?;
    if statements.len() > 1 {
        return Some(range(last));
    }
    let Some(parentheses) = last.as_parentheses_node() else {
        return Some(range(last));
    };
    let inner = parentheses.body()?;
    match inner.as_statements_node() {
        Some(inner) => inner.body().iter().last().map(|n| range(&n)),
        None => Some(range(&inner)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&Count, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn counts_with_the_selectors_block() {
        // Ported from rubocop-performance's count_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after, message) in [
            (
                "[1, 2, 3].select { |e| e.even? }.size\n",
                "[1, 2, 3].count { |e| e.even? }\n",
                "Use `count` instead of `select...size`.",
            ),
            (
                "[1, 2, 3]&.reject { |e| e.even? }&.size\n",
                "[1, 2, 3]&.count { |e| !(e.even?) }\n",
                "Use `count` instead of `reject...size`.",
            ),
            (
                "[1, 2, 3].find_all { |e| e.even? }.length\n",
                "[1, 2, 3].count { |e| e.even? }\n",
                "Use `count` instead of `find_all...length`.",
            ),
            (
                "[1, 2, 3].filter { |e| e.even? }.count\n",
                "[1, 2, 3].count { |e| e.even? }\n",
                "Use `count` instead of `filter...count`.",
            ),
            (
                "foo.reject(&:something).count\n",
                "foo.count { |element| !element.something }\n",
                "Use `count` instead of `reject...count`.",
            ),
            (
                "foo&.select(&:something)&.count\n",
                "foo&.count(&:something)\n",
                "Use `count` instead of `select...count`.",
            ),
            // Not from the spec.
            (
                "x.reject(&blk).count\n",
                "x.count { !blk.call }\n",
                "Use `count` instead of `reject...count`.",
            ),
            (
                "x.reject { |e| a; e > 2 }.size\n",
                "x.count { |e| a; !(e > 2) }\n",
                "Use `count` instead of `reject...size`.",
            ),
            (
                "x.reject { |e| (a; e > 2) }.size\n",
                "x.count { |e| (a; !(e > 2)) }\n",
                "Use `count` instead of `reject...size`.",
            ),
            (
                "x.reject { |e| e > 2 rescue false }.size\n",
                "x.count { |e| !(e > 2 rescue false) }\n",
                "Use `count` instead of `reject...size`.",
            ),
            (
                "x.select do |e|\n  e > 2\nend\n  .size\n",
                "x.count do |e|\n  e > 2\nend\n",
                "Use `count` instead of `select...size`.",
            ),
            (
                "x.select { |e| e }::size\n",
                "x.count { |e| e }\n",
                "Use `count` instead of `select...size`.",
            ),
            (
                "foo { _1.select { |e| e }.size }\n",
                "foo { _1.count { |e| e } }\n",
                "Use `count` instead of `select...size`.",
            ),
            (
                "foo { x.select { |e| e }.size; 1 }\n",
                "foo { x.count { |e| e }; 1 }\n",
                "Use `count` instead of `select...size`.",
            ),
        ] {
            // The selector's column, 1-based.
            let dot = ["select", "reject", "find_all", "filter"]
                .iter()
                .filter_map(|selector| before.find(&format!(".{selector}")))
                .min()
                .unwrap();
            let col = dot as u32 + 2;
            assert_eq!(found(before), [(1, col, message.to_owned())], "{before}");
            assert_correction(&Count, before, after);
        }
    }

    #[test]
    fn negates_a_rescue_body_whole() {
        // RuboCop negates the parser's `rescue` node, which then does not
        // parse; the pipeline leaves such an edit out.
        let source = "x.reject do |e|\n  e > 2\nrescue\n  false\nend.size\n";
        let offenses = correction_offenses(&Count, source);
        let [offense] = &offenses[..] else {
            panic!("{offenses:?}")
        };
        assert_eq!(
            offense.correction.as_ref().map(|c| c.replacement.as_str()),
            Some("count do |e|\n  !(e > 2\nrescue\n  false)\nend")
        );
    }

    #[test]
    fn reports_the_getter_of_a_compound_assignment_and_numbered_blocks() {
        for source in [
            "x.select { |e| e }.size += 1\n",
            "x&.select { |e| e }&.size ||= 1\n",
            "x&.reject(&:a)&.count &&= 1\n",
            "foo { x.select { |e| e }.size += 1 }\n",
            "foo { x.select { |e| e }.count { _1 } }\n",
            "-> { x.reject(&:a).count { it } }\n",
        ] {
            assert_eq!(found(source).len(), 1, "{source}");
        }
    }

    #[test]
    fn leaves_other_counts_alone() {
        for source in [
            // Ported from rubocop-performance's count_spec.rb (MIT License,
            // Copyright (c) 2012-26 Bozhidar Batsov).
            "[1, 2, 3].select { |e| e.odd? }.count { |e| e > 2 }",
            "[1, 2, 3].select { |e| e.even? }",
            "[1, 2, 3].select! { |e| e.odd? }.size",
            "Model.select('field AS field_one').count",
            "Model.select(:field, :other_field).count",
            "[1, 2, 3].map { |e| e + 1 }.size",
            "puts array.select(&:value).uniq.count",
            // Not from the spec.
            "x.select { }.size",
            "x.select { _1 > 2 }.size",
            "x.select { it > 2 }.size",
            "x.select(1) { |e| e }.size",
            "x.select { |e| e }.count(1)",
            "x.select.size",
            "foo { x.select { |e| e }.size }",
            "foo do x.select { |e| e }.size end",
            "-> { x.select { |e| e }.size }",
            "def m(&) = x.reject(&).count",
            "x.reject { |e| () }.size",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
