//! `Performance/ReverseFirst`: `reverse.first` is `last`, and
//! `reverse.first(n)` is `last(n).reverse`. Ported from rubocop-performance
//! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct ReverseFirst;

impl Cop for ReverseFirst {
    fn name(&self) -> &'static str {
        "Performance/ReverseFirst"
    }

    fn safe_fixes(&self) -> bool {
        true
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
        if let Some((range, instead)) = reverse_first(node) {
            let (line, col) = file.line_col(range.start);
            let bad = file.reference_source(&file.bytes[range.clone()]);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(range.end - 1),
                message: format!("Use `{instead}` instead of `{bad}`."),
                correction: cx.corrections_requested().then_some(Correction {
                    range,
                    replacement: instead,
                }),
            });
        }
    }
}

/// `(call $(call _ :reverse) :first (int _)?)`: the range from `reverse`,
/// and what to write there.
fn reverse_first(node: &Node<'_>) -> Option<(std::ops::Range<usize>, String)> {
    let first = ast::call_or_getter(node)?;
    if first.name.as_slice() != b"first" {
        return None;
    }
    let reverse = first.receiver?;
    if ast::has_literal_block(&reverse) {
        return None;
    }
    let reverse = reverse.as_call_node()?;
    if reverse.name().as_slice() != b"reverse" || !ast::call_arguments(&reverse).is_empty() {
        return None;
    }
    let arguments = node
        .as_call_node()
        .map(|call| ast::call_arguments(&call))
        .unwrap_or_default();
    let instead = match &arguments[..] {
        [] => "last".to_owned(),
        [n] if ast::is_int(n) => format!(
            "last({}){}reverse",
            std::str::from_utf8(n.location().as_slice()).ok()?,
            std::str::from_utf8(first.call_operator_loc?.as_slice()).ok()?,
        ),
        _ => return None,
    };
    let start = reverse.message_loc()?.start_offset();
    Some((start..ast::call_or_getter_end(node), instead))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn rewrites_reverse_first() {
        // Ported from rubocop-performance's reverse_first_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (bad, good) in [
            ("array.[reverse.first(5)]", "last(5).reverse"),
            ("array.[reverse&.first(5)]", "last(5)&.reverse"),
            ("array&.[reverse&.first(5)]", "last(5)&.reverse"),
            ("array.[reverse.first]", "last"),
            ("array&.[reverse.first]", "last"),
            // Also: other integers and dots, no receiver, a block of
            // `first`, and the getter of a compound assignment.
            ("array.[reverse::first(- 1)]", "last(- 1)::reverse"),
            (
                "array.[reverse().first(__LINE__,)]",
                "last(__LINE__).reverse",
            ),
            ("[reverse.first()]", "last"),
            ("array.[reverse.first] { |x| x }", "last"),
            ("array.[reverse.first] += 1", "last"),
            ("array.[reverse # x\n  .first(2)]", "last(2).reverse"),
        ] {
            let (before, rest) = bad.split_once('[').unwrap();
            let (bad, after) = rest.split_once(']').unwrap();
            let source = format!("{before}{bad}{after}\n");
            let offenses = correction_offenses(&ReverseFirst, &source);
            let [offense] = &offenses[..] else {
                panic!("{source}: {offenses:?}");
            };
            assert_eq!(offense.col as usize, before.len() + 1, "{source}");
            assert_eq!(
                offense.message,
                format!("Use `{good}` instead of `{bad}`."),
                "{source}"
            );
            assert_correction(&ReverseFirst, &source, &format!("{before}{good}{after}\n"));
        }
    }

    #[test]
    fn accepts_other_chains() {
        // Ported from rubocop-performance's reverse_first_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "array.reverse",
            "array.reverse.last(5)",
            // Also: another argument, or any of `reverse`'s.
            "array.reverse.first(n)",
            "array.reverse.first(1.0)",
            "array.reverse.first(1, 2)",
            "array.reverse.first(&b)",
            "array.reverse(1).first",
            "array.reverse(&b).first",
            "array.reverse { }.first",
            "(array.reverse).first",
            "array.reverse.first = 1",
        ] {
            let offenses = correction_offenses(&ReverseFirst, &format!("{source}\n"));
            assert!(offenses.is_empty(), "{source}");
        }
    }
}
