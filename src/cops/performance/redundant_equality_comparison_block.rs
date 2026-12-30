//! `Performance/RedundantEqualityComparisonBlock`: `all?`, `any?`, `one?` or
//! `none?` with a block that compares its argument
//! (`items.all? { |item| item == other }`), for which the methods take the
//! pattern itself (`items.all?(other)`). Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct RedundantEqualityComparisonBlock {
    /// `AllowRegexpMatch`: leave `=~` and `match?` alone, as the pattern sets
    /// no `$~`.
    allow_regexp_match: bool,
}

impl Default for RedundantEqualityComparisonBlock {
    fn default() -> Self {
        RedundantEqualityComparisonBlock {
            allow_regexp_match: true,
        }
    }
}

impl Cop for RedundantEqualityComparisonBlock {
    fn name(&self) -> &'static str {
        "Performance/RedundantEqualityComparisonBlock"
    }

    fn settings(&self) -> &'static [Setting] {
        &[Setting {
            name: "allow_regexp_match",
            kind: Kind::Flag,
        }]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(RedundantEqualityComparisonBlock {
            allow_regexp_match: values
                .flag("allow_regexp_match")
                .unwrap_or(self.allow_regexp_match),
        }))
    }

    // `Safe: false`: the pattern's `===` may not be the block's comparison.
    fn unsafe_fixes(&self) -> bool {
        true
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
        let Some(call) = node.as_call_node() else {
            return;
        };
        let method = match call.name().as_slice() {
            b"all?" => "all?",
            b"any?" => "any?",
            b"one?" => "one?",
            b"none?" => "none?",
            _ => return,
        };
        let Some(block) = call.block().and_then(|b| b.as_block_node()) else {
            return;
        };
        let (Some(argument), Some(body), Some(selector)) = (
            only_argument(&block),
            block.body().and_then(|b| b.as_statements_node()),
            call.message_loc(),
        ) else {
            return;
        };
        let body = body.body();
        if body.len() != 1 {
            return;
        }
        let Some(pattern) = body.first().and_then(|b| self.pattern(&b, argument)) else {
            return;
        };
        let range = selector.start_offset()..node.location().end_offset();
        let prefer = [method.as_bytes(), b"(", pattern.location().as_slice(), b")"].concat();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: format!("Use `{}` instead of block.", file.reference_source(&prefer)),
            // `None` where the pattern is not UTF-8.
            correction: String::from_utf8(prefer)
                .ok()
                .filter(|_| cx.corrections_requested())
                .map(|replacement| Correction { range, replacement }),
        });
    }
}

impl RedundantEqualityComparisonBlock {
    /// `use_equality_comparison_block?`, `same_block_argument_and_is_a_argument?`
    /// and `new_argument`: what the block's body compares `argument` (the
    /// source of the block's argument) with.
    fn pattern<'pr>(&self, body: &Node<'pr>, argument: &[u8]) -> Option<Node<'pr>> {
        let call = body.as_call_node().filter(|_| ast::is_send(body))?;
        let source = |node: &Node<'pr>| node.location().as_slice();
        // RuboCop raises without a receiver or an argument.
        let left = call.receiver()?;
        let right = ast::call_arguments(&call).into_iter().next()?;
        let accepted = match call.name().as_slice() {
            b"===" => argument != source(&right),
            b"is_a?" | b"kind_of?" => argument == source(&right),
            name @ (b"==" | b"=~" | b"match?") => {
                (name != b"==" && self.allow_regexp_match)
                    || right
                        .as_call_node()
                        .and_then(|call| call.receiver())
                        .is_some_and(|receiver| source(&receiver) == source(&left))
            }
            _ => return None,
        };
        if accepted {
            return None;
        }
        let pattern = if argument == source(&left) {
            right
        } else if argument == source(&right) {
            left
        } else {
            return None;
        };
        (!passes_argument(&pattern, argument)).then_some(pattern)
    }
}

/// `one_block_argument?`: the source of the one argument of a `block`, whose
/// argument list has no comma (`|item,|`).
fn only_argument<'pr>(block: &ruby_prism::BlockNode<'pr>) -> Option<&'pr [u8]> {
    let list = block.parameters()?.as_block_parameters_node()?;
    let mut all = (list.parameters().into_iter())
        .flat_map(|parameters| {
            (parameters.requireds().iter())
                .chain(parameters.optionals().iter())
                .chain(parameters.rest())
                .chain(parameters.posts().iter())
                .chain(parameters.keywords().iter())
                .chain(parameters.keyword_rest())
                .chain(parameters.block().map(|block| block.as_node()))
        })
        .chain(list.locals().iter());
    let argument = all.next()?;
    (all.next().is_none() && !list.location().as_slice().contains(&b','))
        .then(|| argument.location().as_slice())
}

/// `use_block_argument_in_method_argument_of_operand?`: an argument of the
/// `send` is the block's argument, or reads it.
fn passes_argument(operand: &Node<'_>, argument: &[u8]) -> bool {
    struct Reads<'a> {
        name: &'a [u8],
        found: bool,
    }
    impl<'pr> NodeVisitor<'pr> for Reads<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            self.found |= node
                .as_local_variable_read_node()
                .is_some_and(|read| read.name().as_slice() == self.name);
        }
    }
    let Some(call) = operand.as_call_node().filter(|_| ast::is_send(operand)) else {
        return false;
    };
    ast::call_arguments(&call).iter().any(|passed| {
        let mut reads = Reads {
            name: argument,
            found: passed.location().as_slice() == argument,
        };
        walk(&mut reads, passed);
        reads.found
    })
}

#[cfg(test)]
mod tests;
