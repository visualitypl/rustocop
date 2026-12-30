//! `Style/RedundantSort` — `min`/`max` for sort-then-select.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{CallNode, Location, Node};
pub struct RedundantSort;
impl Cop for RedundantSort {
    fn name(&self) -> &'static str {
        "Style/RedundantSort"
    }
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
        let Some(access) = node.as_call_node() else {
            return;
        };
        let Some(min) = endpoint(&access) else { return };
        let Some(receiver) = access.receiver() else {
            return;
        };
        let Some(sort) = receiver.as_call_node() else {
            return;
        };
        let sorter = sort.name();
        let sorter = sorter.as_slice();
        if !matches!(sorter, b"sort" | b"sort_by") {
            return;
        }
        let args = ast::call_arguments(&sort);
        let literal_block = sort.block().is_some_and(|b| b.as_block_node().is_some());
        let valid_arguments = if literal_block || sorter == b"sort" {
            args.is_empty()
        } else {
            args.len() == 1
        };
        if !valid_arguments {
            return;
        }
        // At the pin only the nonliteral sort_by/index branch requires send
        // rather than call: retain its safe-navigation exemption.
        if sorter == b"sort_by"
            && !literal_block
            && !matches!(access.name().as_slice(), b"first" | b"last")
            && (sort.is_safe_navigation() || access.is_safe_navigation())
        {
            return;
        }
        let Some(selector) = sort.message_loc() else {
            return;
        };
        let Some(access_selector) = access.message_loc() else {
            return;
        };
        // Without a literal block, which stays and is RuboCop's parent of the
        // call.
        let end = ast::source_end(node);
        let operator = cx
            .parent()
            .filter(|_| !ast::has_literal_block(node))
            .and_then(operator_loc);
        if operator.is_none() && kept_apart(&access, file, end) {
            return;
        }
        let (line, col) = file.line_col(selector.start_offset());
        let suggestion = format!(
            "{}{}",
            if min { "min" } else { "max" },
            if sorter == b"sort_by" { "_by" } else { "" }
        );
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1)),
            message: format!(
                "Use `{suggestion}` instead of `{}...{}`.",
                file.reference_source(sorter),
                file.reference_source(&file.bytes[access_selector.start_offset()..end])
            ),
            correction: cx
                .corrections_requested()
                .then(|| correction(&access, &selector, &suggestion, end, operator, file))
                .flatten(),
        });
    }
}
/// The operator of an `&&`, `||`, `and` or `or`.
fn operator_loc<'pr>(node: &Node<'pr>) -> Option<Location<'pr>> {
    (node.as_and_node().map(|and| and.operator_loc()))
        .or_else(|| node.as_or_node().map(|or| or.operator_loc()))
}

/// Rename the sorter and remove the accessor (`remove_accessor`).
fn correction(
    access: &CallNode<'_>,
    selector: &Location<'_>,
    suggestion: &str,
    end: usize,
    operator: Option<Location<'_>>,
    file: &SourceFile,
) -> Option<Correction> {
    let receiver_end = access.receiver()?.location().end_offset();
    let accessor_start = access
        .call_operator_loc()
        .or_else(|| access.message_loc())?
        .start_offset();
    let mut edits = vec![(
        selector.start_offset()..selector.end_offset(),
        suggestion.to_owned(),
    )];
    let before = &file.bytes[receiver_end..accessor_start];
    if before.contains(&b'\n') && before.iter().all(u8::is_ascii_whitespace) {
        edits.push((receiver_end..end, String::new()));
    } else {
        edits.push((accessor_start..end, String::new()));
        if let Some(operator) = operator {
            edits.push((
                receiver_end..receiver_end,
                format!(" {}", String::from_utf8_lossy(operator.as_slice())),
            ));
            edits.push((
                operator.start_offset()..operator.end_offset(),
                String::new(),
            ));
        }
    }
    Correction::from_edits(file, edits)
}

fn endpoint(call: &CallNode<'_>) -> Option<bool> {
    let arguments = || ast::call_arguments(call);
    match call.name().as_slice() {
        b"first" if arguments().is_empty() => Some(true),
        b"last" if arguments().is_empty() => Some(false),
        b"[]" | b"at" | b"slice" => {
            let arguments = arguments();
            let [arg] = arguments.as_slice() else {
                return None;
            };
            let n = integer_literal_value(arg)?;
            match n {
                0 => Some(true),
                -1 => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}
/// Prism keeps spaced unary negation as calls; the pinned AST folds it into
/// the integer literal. Do not fold explicit method calls or grouped operands.
fn integer_literal_value(node: &Node<'_>) -> Option<i32> {
    if let Some(integer) = node.as_integer_node() {
        return integer.value().try_into().ok();
    }
    let call = node.as_call_node()?;
    if call.name().as_slice() != b"-@"
        || call.message_loc()?.as_slice() != b"-"
        || call.call_operator_loc().is_some()
        || call.arguments().is_some()
        || call.block().is_some()
    {
        return None;
    }
    integer_literal_value(&call.receiver()?)?.checked_neg()
}
/// Match the pinned exception for comments/heredocs separating an accessor
/// from a trailing modifier/operator. Only inspect this call's trivia and line.
fn kept_apart(call: &CallNode<'_>, file: &SourceFile, end: usize) -> bool {
    let receiver_end = call.receiver().unwrap().location().end_offset();
    let dot = call
        .call_operator_loc()
        .or_else(|| call.message_loc())
        .unwrap()
        .start_offset();
    let before = &file.bytes[receiver_end..dot];
    if !before.contains(&b'\n') || before.iter().all(u8::is_ascii_whitespace) {
        return false;
    }
    let rest = &file.bytes[end..];
    let rest = &rest[..rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len())];
    let rest = rest.trim_ascii();
    !rest.is_empty()
        && !matches!(rest[0], b'#' | b'.' | b')' | b']' | b'}' | b',')
        && !rest.starts_with(b"&.")
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/redundant_sort_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(s)
            .into_iter()
            .filter(|o| o.cop == RedundantSort.name())
            .collect()
    }
    #[test]
    fn endpoints_blocks_and_navigation() {
        for (sort, suffix) in [
            ("sort", ""),
            ("sort { |a,b| b <=> a }", ""),
            ("sort { _2 <=> _1 }", ""),
            ("sort_by { |x| x.key }", "_by"),
            ("sort_by { _1.key }", "_by"),
            ("sort_by(&:key)", "_by"),
        ] {
            for (access, min) in [
                ("first", true),
                ("last", false),
                ("at(0)", true),
                ("slice(-1)", false),
                ("[](0)", true),
            ] {
                let s = format!("\n  xs.{sort}.{access}");
                let o = offenses(&s);
                assert_eq!(o.len(), 1, "{s}");
                assert_eq!((o[0].line, o[0].col), (2, 6));
                let sorter = if suffix.is_empty() { "sort" } else { "sort_by" };
                assert_eq!(
                    o[0].message,
                    format!(
                        "Use `{}{suffix}` instead of `{sorter}...{access}`.",
                        if min { "min" } else { "max" }
                    )
                );
                let rest = sort.strip_prefix(sorter).unwrap();
                assert_eq!(
                    crate::cops::testing::fix_until_stable(&RedundantSort, &s),
                    format!("\n  xs.{}{suffix}{rest}", if min { "min" } else { "max" })
                );
            }
        }
    }
    #[test]
    fn a_block_of_the_accessor_stays() {
        for (source, expected) in [
            ("a.sort.first { |x| x }", "a.min { |x| x }"),
            ("a.sort\n  .at(-1) { 1 } || b", "a.max { 1 } || b"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&RedundantSort, source),
                expected
            );
        }
        // The block is the code after the accessor.
        assert!(offenses("a.sort # c\n  .first { 1 } || b").is_empty());
    }
    #[test]
    fn spaced_negative_endpoint_literals() {
        for (source, suggestion, accessor, sorter) in [
            ("xs.sort.at(- 1)", "max", "at(- 1)", "sort"),
            ("xs.sort_by(&:key)[- 1]", "max_by", "[- 1]", "sort_by"),
            ("xs.sort.slice(- 0)", "min", "slice(- 0)", "sort"),
            ("xs.sort { |a,b| a <=> b }[- 0x1]", "max", "[- 0x1]", "sort"),
            ("xs.sort.at(- - -1)", "max", "at(- - -1)", "sort"),
        ] {
            let o = offenses(source);
            assert_eq!(o.len(), 1, "{source}");
            assert_eq!((o[0].line, o[0].col), (1, 4));
            assert_eq!(
                o[0].message,
                format!("Use `{suggestion}` instead of `{sorter}...{accessor}`.")
            );
            assert!(o[0].correction.is_none());
        }
        for index in [
            "- 2",
            "- 1.0",
            "+ 0",
            "-(1)",
            "1.-@",
            "1.-@()",
            "- -1",
            "- variable",
        ] {
            let source = format!("xs.sort.at({index})");
            assert!(offenses(&source).is_empty(), "{source}");
        }
    }
    #[test]
    fn pinned_block_pass_index_navigation_exception() {
        for s in [
            "xs&.sort_by(&:key)[0]",
            "xs&.sort_by(&b).at(-1)",
            "xs.sort_by(&:key)&.slice(0)",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        for s in [
            "xs&.sort_by(&:key).first",
            "xs.sort_by(&:key)&.last",
            "xs&.sort_by { it }&.at(0)",
            "xs&.sort&.slice(-1)",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }
    #[test]
    fn rejects_counts_mutators_enumerators_and_separated_trailing_code() {
        for s in [
            "xs.sort.first(1)",
            "xs.sort(1).first",
            "xs.sort(&cmp).first",
            "xs.sort!.first",
            "xs.sort_by!(&:key).last",
            "xs.sort_by.first",
            "xs.sort_by { it }",
            "xs.first.sort",
            "xs.sort[1]",
            "xs.sort_by(&:key).at(-2)",
            "xs.sort # comment\n .first if ok",
            "xs.sort\n # comment\n .first + 1",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        for s in [
            "xs.sort # comment\n .first",
            "xs.sort # comment\n .first || []",
            "xs.sort\n .first if ok",
            "xs.sort_by { |x| x.key || other }.last",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }
}
