//! `Performance/Sum`: `inject(:+)`, `reduce(1) { |a, b| a + b }` and
//! `map { … }.sum` are a `sum`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use std::ops::Range;

use ruby_prism::{CallNode, Node};

use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::is_basic_literal,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Sum {
    /// `OnlySumOrWithInitialValue`: leave `inject(:+)` alone.
    only_sum_or_with_initial_value: bool,
    /// `SafeAutoCorrect`: whether the corrections are safe ones, without
    /// those of `inject` without an initial value.
    safe_auto_correct: bool,
}

impl Cop for Sum {
    fn name(&self) -> &'static str {
        "Performance/Sum"
    }

    // `SafeAutoCorrect: false`: the `sum` of no elements, or of strings, is
    // not that of `inject(:+)`.
    fn safe_fixes(&self) -> bool {
        self.safe_auto_correct
    }

    fn unsafe_fixes(&self) -> bool {
        !self.safe_auto_correct
    }

    fn settings(&self) -> &'static [Setting] {
        &[
            Setting {
                name: "only_sum_or_with_initial_value",
                kind: Kind::Flag,
            },
            Setting {
                name: "safe_auto_correct",
                kind: Kind::Flag,
            },
        ]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let flag = |name, default| values.flag(name).unwrap_or(default);
        Some(Box::new(Sum {
            only_sum_or_with_initial_value: flag(
                "only_sum_or_with_initial_value",
                self.only_sum_or_with_initial_value,
            ),
            safe_auto_correct: flag("safe_auto_correct", self.safe_auto_correct),
        }))
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        ast::is_call_or_getter(node)
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let mut found = Vec::new();
        if let Some(call) = node.as_call_node()
            && matches!(call.name().as_slice(), b"inject" | b"reduce")
        {
            // `inject(:+) { |a, b| a + b }` is both, and RuboCop comes to the
            // block first.
            found.extend(self.sum_with_block(&call, file));
            found.extend(self.sum_with_symbol(&call, file));
        } else {
            found.extend(sum_of_map(node, file));
        }
        for Found {
            range,
            message,
            edits,
        } in found
        {
            let (line, col) = file.line_col(range.start);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(range.end - 1),
                message,
                correction: edits
                    .filter(|_| cx.corrections_requested())
                    .and_then(|edits| Correction::from_edits(file, edits)),
            });
        }
    }
}

struct Found {
    range: Range<usize>,
    message: String,
    edits: Option<Vec<(Range<usize>, String)>>,
}

impl Sum {
    /// `(call _ ${:inject :reduce} $_init ? ${(sym :+) (block_pass (sym :+))})`.
    fn sum_with_symbol(&self, call: &CallNode<'_>, file: &SourceFile) -> Option<Found> {
        let mut arguments = ast::call_arguments(call);
        let operation = match arguments.pop()? {
            block @ Node::BlockArgumentNode { .. } => {
                is_plus(&block.as_block_argument_node()?.expression()?, file).then_some("&:+")
            }
            symbol => is_plus(&symbol, file).then_some(":+"),
        }?;
        let init = arguments.pop();
        let array = call.receiver().and_then(|r| r.as_array_node());
        if !arguments.is_empty()
            || init.is_none() && self.only_sum_or_with_initial_value
            || array.as_ref().is_some_and(|a| a.elements().is_empty())
        {
            return None;
        }
        let good = shown_sum(init.as_ref(), file);
        let given = init.as_ref().map(|init| shown(init, file) + ", ");
        let bad = format!(
            "{}({}{operation})",
            String::from_utf8_lossy(call.name().as_slice()),
            given.unwrap_or_default()
        );
        let mut message = format!("Use `{good}` instead of `{bad}`");
        if init.is_none() && array.is_none() {
            message += &format!(", unless calling `{bad}` on an empty array");
        }
        let end = ast::source_end(&call.as_node());
        self.found(call, end, message + ".", init.as_ref(), file)
    }

    /// `(block $(call _ {:inject :reduce} $_init ?) (args (arg $_acc) (arg
    /// $_elem)) $send)`, where the body adds the two.
    fn sum_with_block(&self, call: &CallNode<'_>, file: &SourceFile) -> Option<Found> {
        let block = call.block()?.as_block_node()?;
        let mut arguments = ast::call_arguments(call);
        let init = arguments.pop();
        if !arguments.is_empty() {
            return None;
        }
        let (acc, elem) = ast::two_block_parameters(&block)?;
        let (acc, elem) = (acc.name().as_slice(), elem.name().as_slice());
        let body = ast::only_statement(&block)?;
        if !ast::is_operation_on(&body, acc, b"+", elem)
            && !ast::is_operation_on(&body, elem, b"+", acc)
        {
            return None;
        }
        let given = init.as_ref().map(|init| format!("({})", shown(init, file)));
        let message = format!(
            "Use `{}` instead of `{}{} {{ |{}, {}| {} }}`.",
            shown_sum(init.as_ref(), file),
            String::from_utf8_lossy(call.name().as_slice()),
            given.unwrap_or_default(),
            file.reference_source(acc),
            file.reference_source(elem),
            shown(&body, file),
        );
        let end = block.closing_loc().end_offset();
        self.found(call, end, message, init.as_ref(), file)
    }

    /// An offense from the name of `call` to `end`, which `sum` replaces.
    fn found(
        &self,
        call: &CallNode<'_>,
        end: usize,
        message: String,
        init: Option<&Node<'_>>,
        file: &SourceFile,
    ) -> Option<Found> {
        let range = call.message_loc()?.start_offset()..end;
        Some(Found {
            range: range.clone(),
            message,
            edits: (init.is_some() || !self.safe_auto_correct)
                .then(|| written_sum(init, None, file))
                .flatten()
                .map(|good| vec![(range, good)]),
        })
    }
}

/// `(call {(block $(call _ {:map :collect}) …) $(call _ {:map :collect}
/// (block_pass _))} :sum $_init ?)`, where `sum` has no block.
fn sum_of_map(node: &Node<'_>, file: &SourceFile) -> Option<Found> {
    let sum = ast::call_or_getter(node)?;
    if sum.name.as_slice() != b"sum" || ast::has_literal_block(node) {
        return None;
    }
    let map_node = sum.receiver?;
    let map = map_node.as_call_node()?;
    if !matches!(map.name().as_slice(), b"map" | b"collect") || map.arguments().is_some() {
        return None;
    }
    let block = map.block()?;
    let block_pass = match &block {
        Node::BlockNode { .. } => {
            ast::plain_block_parameters(block.as_block_node()?.parameters()).then_some(None)
        }
        block => Some(Some(block)),
    }?;
    let arguments = node
        .as_call_node()
        .map(|call| ast::call_arguments(&call))
        .unwrap_or_default();
    let init = match &arguments[..] {
        [] => None,
        [Node::BlockArgumentNode { .. }] => return None,
        [init] => Some(init),
        _ => return None,
    };

    let dot = map.call_operator_loc();
    let dot = dot
        .as_ref()
        .map(|dot| String::from_utf8_lossy(dot.as_slice()));
    let good = shown_sum(init, file);
    let message = format!(
        "Use `{good} {{ ... }}` instead of `{} {{ ... }}{}{good}`.",
        String::from_utf8_lossy(map.name().as_slice()),
        dot.as_deref().unwrap_or("."),
    );
    let end = ast::call_or_getter_end(node);
    // From the end of each call's receiver, with the dot and what surrounds it.
    let map_start = map
        .receiver()
        .map_or(map_node.location().start_offset(), |r| {
            r.location().end_offset()
        });
    let edits = written_sum(init, block_pass, file).map(|good| {
        vec![
            (map_node.location().end_offset()..end, String::new()),
            (
                map_start..ast::source_end(&map_node),
                dot.unwrap_or_default().into_owned() + &good,
            ),
        ]
    });
    Some(Found {
        range: map.message_loc()?.start_offset()..end,
        message,
        edits,
    })
}

/// `(sym :+)`.
fn is_plus(node: &Node<'_>, file: &SourceFile) -> bool {
    node.as_symbol_node().is_some_and(|s| s.unescaped() == b"+") && is_basic_literal(node, file)
}

/// The source of `node` in a message.
fn shown(node: &Node<'_>, file: &SourceFile) -> String {
    file.reference_source(node.location().as_slice())
}

/// `sum` with the initial value, unless that is 0, in a message.
fn shown_sum(init: Option<&Node<'_>>, file: &SourceFile) -> String {
    match init.filter(|init| !ast::is_integer_zero(init)) {
        Some(init) => format!("sum({})", shown(init, file)),
        None => "sum".to_owned(),
    }
}

/// `sum` as the correction has it, with the block argument of `map`. `None`
/// when an argument is not UTF-8.
fn written_sum(
    init: Option<&Node<'_>>,
    block_pass: Option<&Node<'_>>,
    file: &SourceFile,
) -> Option<String> {
    let init = init.filter(|init| !ast::is_integer_zero(init));
    let arguments = init
        .into_iter()
        .chain(block_pass)
        .map(|argument| file.node_text(argument))
        .collect::<Option<Vec<_>>>()?;
    Some(if arguments.is_empty() {
        "sum".to_owned()
    } else {
        format!("sum({})", arguments.join(", "))
    })
}

#[cfg(test)]
mod tests;
