//! `Performance/Caller`: `caller[n]` and `caller.first`, for which
//! `caller(n..n).first` builds one frame instead of the whole backtrace (and
//! `caller_locations` likewise). Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::{CallNode, Node};

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Caller;

impl Cop for Caller {
    fn name(&self) -> &'static str {
        "Performance/Caller"
    }

    fn safe_fixes(&self) -> bool {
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
        // `(send #slow_caller? :first)` or `(send #slow_caller? :[] int)`;
        // also the getter of a compound assignment (`caller[1] += 1`), which
        // Prism fuses into the write.
        let (receiver, index, end) = if let Some(call) = node.as_call_node() {
            if call.is_safe_navigation() {
                return;
            }
            let args = ast::call_arguments(&call);
            let index = match (call.name().as_slice(), &args[..]) {
                (b"first", []) => None,
                (b"[]", [index]) => Some(int_value(index, file)),
                _ => return,
            };
            (call.receiver(), index, ast::source_end(node))
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            if getter.safe_navigation || getter.name.as_slice() != b"first" {
                return;
            }
            (getter.receiver, None, selector.end_offset())
        } else if let Some(getter) = ast::compound_index_getter(node) {
            let [index] = &getter.arguments[..] else {
                return;
            };
            if getter.safe_navigation {
                return;
            }
            (
                Some(getter.receiver),
                Some(int_value(index, file)),
                getter.closing_end,
            )
        } else {
            return;
        };
        let Some((method, start)) = receiver.and_then(|r| slow_caller(r.as_call_node()?, file))
        else {
            return;
        };
        let n = match index {
            None => start,
            Some(Some(index)) => add(start, index),
            Some(None) => return,
        };
        let n = decimal(&n);
        let preferred = format!("{method}({n}..{n}).first");
        // The send, not a literal block of it.
        let range = node.location().start_offset()..end;
        let current = file.reference_source(&file.bytes[range.clone()]);
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message: format!("Use `{preferred}` instead of `{current}`."),
            correction: cx.corrections_requested().then(|| Correction {
                range,
                replacement: preferred.clone(),
            }),
        });
    }
}

/// A signed integer: whether it is negative, and its magnitude's base-2^32
/// limbs, least significant first.
type Int = (bool, Vec<u32>);

/// `(send nil? {:caller :caller_locations})`, or with one `int` argument:
/// the method and the frame it starts at, 1 without the argument.
fn slow_caller(call: CallNode<'_>, file: &SourceFile) -> Option<(&'static str, Int)> {
    if call.receiver().is_some() {
        return None;
    }
    let method = match call.name().as_slice() {
        b"caller" => "caller",
        b"caller_locations" => "caller_locations",
        _ => return None,
    };
    // A literal block wraps the send in RuboCop's AST.
    if call.block().is_some() {
        return None;
    }
    match &ast::call_arguments(&call)[..] {
        [] => Some((method, (false, vec![1]))),
        [arg] => Some((method, int_value(arg, file)?)),
        _ => None,
    }
}

/// An `int` of RuboCop's AST: an integer literal, one that a prefix minus
/// negates (`- 1`), which its AST folds into the literal, or `__LINE__`.
fn int_value(node: &Node<'_>, file: &SourceFile) -> Option<Int> {
    if let Some(int) = node.as_integer_node() {
        return Some(digits(int.value()));
    }
    if node.as_source_line_node().is_some() {
        return Some((false, vec![file.line_of(node.location().start_offset())]));
    }
    let (negative, magnitude) = digits(
        ast::negated_numeric_literal(node)?
            .as_integer_node()?
            .value(),
    );
    Some((!negative, magnitude))
}

fn digits(value: ruby_prism::Integer<'_>) -> Int {
    let (negative, digits) = value.to_u32_digits();
    (negative, digits.to_vec())
}

/// `a + b`, of any size, as Ruby adds them.
fn add((a_neg, a): Int, (b_neg, b): Int) -> Int {
    if a_neg == b_neg {
        return (a_neg, add_magnitudes(&a, &b));
    }
    match compare(&a, &b) {
        std::cmp::Ordering::Less => (b_neg, sub_magnitudes(&b, &a)),
        _ => (a_neg, sub_magnitudes(&a, &b)),
    }
}

fn add_magnitudes(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u64;
    for i in 0..a.len().max(b.len()) {
        let sum = u64::from(a.get(i).copied().unwrap_or(0))
            + u64::from(b.get(i).copied().unwrap_or(0))
            + carry;
        out.push(sum as u32);
        carry = sum >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

/// `a - b` for `a >= b`.
fn sub_magnitudes(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &digit) in a.iter().enumerate() {
        let mut diff = i64::from(digit) - i64::from(b.get(i).copied().unwrap_or(0)) - borrow;
        borrow = i64::from(diff < 0);
        if diff < 0 {
            diff += 1 << 32;
        }
        out.push(diff as u32);
    }
    out
}

fn compare(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let trim = |x: &[u32]| x.len() - x.iter().rev().take_while(|&&d| d == 0).count();
    let (a, b) = (&a[..trim(a)], &b[..trim(b)]);
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn decimal((negative, digits): &Int) -> String {
    let magnitude = ast::unsigned_integer_decimal(digits);
    if *negative && magnitude != "0" {
        format!("-{magnitude}")
    } else {
        magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&Caller, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_one_frame_of_the_backtrace() {
        // Ported from rubocop-performance's caller_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("caller.first", "caller(1..1).first"),
            ("caller(1).first", "caller(1..1).first"),
            ("caller(2).first", "caller(2..2).first"),
            ("caller[1]", "caller(2..2).first"),
            ("caller(1)[1]", "caller(2..2).first"),
            ("caller(2)[1]", "caller(3..3).first"),
            ("caller_locations.first", "caller_locations(1..1).first"),
            ("caller_locations[1]", "caller_locations(2..2).first"),
            // Not from the spec.
            ("caller().first", "caller(1..1).first"),
            ("caller[-1]", "caller(0..0).first"),
            ("caller(-3)[1]", "caller(-2..-2).first"),
            ("caller(- 1)[- 2]", "caller(-3..-3).first"),
            ("caller(- -1)[- 0]", "caller(1..1).first"),
            ("caller(0x10)[1_0]", "caller(26..26).first"),
            ("caller.[](1)", "caller(2..2).first"),
            (
                "caller(4294967295)[1]",
                "caller(4294967296..4294967296).first",
            ),
            ("caller(-4294967296)[4294967295]", "caller(-1..-1).first"),
            (
                "caller(99999999999999999999999999999999999999999)[1]",
                "caller(100000000000000000000000000000000000000000..100000000000000000000000000000000000000000).first",
            ),
        ] {
            let source = format!("{before}\n");
            let message = format!("Use `{after}` instead of `{before}`.");
            assert_eq!(found(&source), [(1, 1, message)], "{before}");
            assert_correction(&Caller, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn rewrites_the_getter_of_a_compound_assignment() {
        for (before, after) in [
            ("caller.first ||= 1", "caller(1..1).first ||= 1"),
            ("caller.first += 1", "caller(1..1).first += 1"),
            ("caller[1] += 1", "caller(2..2).first += 1"),
            ("caller[1] ||= 1", "caller(2..2).first ||= 1"),
            ("caller(2)[1] &&= 1", "caller(3..3).first &&= 1"),
        ] {
            let current = before.split(' ').next().unwrap();
            let message = format!(
                "Use `{}` instead of `{current}`.",
                after.split(' ').next().unwrap()
            );
            let source = format!("{before}\n");
            assert_eq!(found(&source), [(1, 1, message)], "{before}");
            assert_correction(&Caller, &source, &format!("{after}\n"));
        }
        for source in [
            "caller&.first ||= 1\n",
            "caller[1, 2] += 1\n",
            "caller.last += 1\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn keeps_a_literal_block_and_reports_multiline_sends_whole() {
        assert_correction(&Caller, "caller.first { }\n", "caller(1..1).first { }\n");
        assert_eq!(
            found("caller\n  .first\n"),
            [(
                1,
                1,
                "Use `caller(1..1).first` instead of `caller\n  .first`.".to_owned()
            )]
        );
    }

    #[test]
    fn reads_line_as_an_integer_and_quotes_the_send_as_rubocop_does() {
        assert_correction(
            &Caller,
            "x = 1\ncaller(__LINE__).first\ncaller[__LINE__] += 1\n",
            "x = 1\ncaller(2..2).first\ncaller(4..4).first += 1\n",
        );
        assert_eq!(
            found("caller\r\n  .first\r\n"),
            [(
                1,
                1,
                "Use `caller(1..1).first` instead of `caller\n  .first`.".to_owned()
            )]
        );
    }

    #[test]
    fn leaves_other_calls_alone() {
        for source in [
            // Ported from rubocop-performance's caller_spec.rb (MIT License,
            // Copyright (c) 2012-26 Bozhidar Batsov).
            "caller",
            "caller(1, 1).first",
            "caller_locations",
            // Not from the spec.
            "caller&.first",
            "caller.first(1)",
            "caller.first(&b)",
            "caller[1, 2]",
            "caller[i]",
            "caller[1..2]",
            "caller[1] = 2",
            "caller(i).first",
            "caller(1r).first",
            "caller((1)).first",
            "caller(&b).first",
            "caller { }.first",
            "self.caller.first",
            "foo.caller[1]",
            "caller = []; caller[1]",
            "backtrace.first",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
