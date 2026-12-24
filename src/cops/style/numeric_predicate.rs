//! `Style/NumericPredicate`: numeric predicates (`x.zero?`, the default
//! `predicate` style) or comparisons with 0 (`x == 0`, `comparison`); unsafe
//! correction.
use crate::{
    cops::{
        Companions, Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Clone, Copy)]
pub struct NumericPredicate {
    /// `EnforcedStyle: comparison`.
    comparison: bool,
    /// Style/BitwisePredicate is enabled (by default, also under `--only`).
    bitwise_enabled: bool,
}

impl Default for NumericPredicate {
    fn default() -> Self {
        NumericPredicate {
            comparison: false,
            bitwise_enabled: true,
        }
    }
}

impl Cop for NumericPredicate {
    fn name(&self) -> &'static str {
        "Style/NumericPredicate"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["predicate", "comparison"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(NumericPredicate {
            comparison: values
                .choice("enforced_style")
                .map_or(self.comparison, |style| style == "comparison"),
            ..*self
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(NumericPredicate {
            bitwise_enabled: companions.bitwise_predicate,
            ..*self
        }))
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if self.comparison {
            check_predicate(node, cx, file, out, self.bitwise_enabled);
        } else {
            check(
                node,
                file,
                out,
                self.bitwise_enabled,
                cx.corrections_requested(),
            );
        }
    }
}

/// Whether `node` is a `&` send, or one grouped in parentheses: RuboCop's
/// `bitwise_predicate_candidate?` receiver. The fixed Ruby 3.4 target
/// supports BitwisePredicate (introduced in 2.5).
fn bitwise(node: Node<'_>) -> bool {
    super::even_odd::single_group(node)
        .and_then(|n| n.as_call_node())
        .is_some_and(|n| {
            n.name().as_slice() == b"&"
                && !n.is_safe_navigation()
                && n.receiver().is_some()
                && n.block().is_none()
                && ast::call_arguments(&n).len() == 1
        })
}

/// The `comparison` style: `(send $(...) ${:zero? :positive? :negative?})`
/// becomes a comparison with 0, in parentheses when the call is the receiver
/// of another, or an operand of an operator other than `[]` and `[]=`.
fn check_predicate(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
    bitwise_enabled: bool,
) {
    let Some(call) = node.as_call_node() else {
        return;
    };
    let operator = match call.name().as_slice() {
        b"zero?" => "==",
        b"positive?" => ">",
        b"negative?" => "<",
        _ => return,
    };
    let Some(numeric) = call.receiver() else {
        return;
    };
    if call.is_safe_navigation()
        || call.arguments().is_some()
        || call
            .block()
            .is_some_and(|b| b.as_block_argument_node().is_some())
    {
        return;
    }
    if bitwise_enabled && operator != "<" && bitwise(call.receiver().unwrap()) {
        return;
    }
    let numeric = String::from_utf8_lossy(numeric.location().as_slice()).into_owned();
    let start = node.location().start_offset();
    let end = ast::source_end(node);
    let literal_block = call.block().is_some_and(|b| b.as_block_node().is_some());
    // `comparison_requires_parentheses?`: the parser parent is a call (not
    // the block of a literal block) that has this call as its receiver, or
    // an operator other than `[]`/`[]=`.
    let mut ancestors = cx.ancestors();
    let parenthesized = !literal_block
        && match ancestors.next() {
            Some(parent @ Node::CallNode { .. }) => parent
                .as_call_node()
                .and_then(|p| p.receiver())
                .is_some_and(|r| {
                    r.location().start_offset() == start
                        && r.location().end_offset() == node.location().end_offset()
                }),
            Some(Node::ArgumentsNode { .. }) => ancestors
                .next()
                .and_then(|p| p.as_call_node())
                .is_some_and(|p| {
                    let name = p.name();
                    let name = name.as_slice();
                    ast::is_operator_method(name) && name != b"[]" && name != b"[]="
                }),
            _ => false,
        };
    let replacement = if parenthesized {
        format!("({numeric} {operator} 0)")
    } else {
        format!("{numeric} {operator} 0")
    };
    let current = file.reference_source(&file.bytes[start..end]);
    let (line, col) = file.line_col(start);
    out.push(Offense {
        cop: "Style/NumericPredicate",
        severity: crate::offense::Severity::Convention,
        line,
        col,
        end_line: file.line_of(end.saturating_sub(1)),
        message: format!(
            "Use `{}` instead of `{current}`.",
            file.reference_source(replacement.as_bytes())
        ),
        correction: cx
            .corrections_requested()
            .then_some(crate::offense::Correction {
                range: start..end,
                replacement,
            }),
    });
}

fn check(
    node: &Node<'_>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
    bitwise_enabled: bool,
    fix: bool,
) {
    let Some(call) = node.as_call_node() else {
        return;
    };
    if call.is_safe_navigation() {
        return;
    }
    let op = call.name();
    let op = op.as_slice();
    if !matches!(op, b"==" | b">" | b"<") {
        return;
    }
    let Some(receiver) = call.receiver() else {
        return;
    };
    let args = ast::call_arguments(&call);
    let [argument] = args.as_slice() else { return };
    let zero = |n: &Node<'_>| super::even_odd::integer(n, Some(file)) == Some(0);
    let (numeric, method) = if zero(argument) && receiver.as_global_variable_read_node().is_none() {
        (
            &receiver,
            match op {
                b">" => "positive?",
                b"<" => "negative?",
                _ => "zero?",
            },
        )
    } else if zero(&receiver) && argument.as_global_variable_read_node().is_none() {
        (
            argument,
            match op {
                b">" => "negative?",
                b"<" => "positive?",
                _ => "zero?",
            },
        )
    } else {
        return;
    };
    // Upstream delegates only forward ==/> comparisons on one grouped or
    // ungrouped bitwise send. Inversions and < remain this cop's responsibility.
    if bitwise_enabled
        && matches!(op, b"==" | b">")
        && zero(argument)
        && bitwise(call.receiver().unwrap())
    {
        return;
    }
    let preferred = file.reference_source(numeric.location().as_slice());
    let parentheses = numeric.as_call_node().is_some_and(|n| {
        !n.is_safe_navigation()
            && !n
                .block()
                .is_some_and(|block| block.as_block_node().is_some())
            && ast::is_operator_method(n.name().as_slice())
            && !n.closing_loc().is_some_and(|loc| loc.as_slice() == b")")
            && ast::negated_numeric_literal(numeric).is_none()
    });
    let preferred = if parentheses {
        format!("({preferred})")
    } else {
        preferred
    };
    let start = node.location().start_offset();
    let end = ast::source_end(node);
    let correction = fix.then(|| {
        let source = String::from_utf8_lossy(numeric.location().as_slice());
        crate::offense::Correction {
            range: start..node.location().end_offset(),
            replacement: if parentheses {
                format!("({source}).{method}")
            } else {
                format!("{source}.{method}")
            },
        }
    });
    let current = file.reference_source(&file.bytes[start..end]);
    let (line, col) = file.line_col(start);
    out.push(Offense {
        cop: "Style/NumericPredicate",
        severity: crate::offense::Severity::Convention,
        line,
        col,
        end_line: file.line_of(end.saturating_sub(1)),
        message: format!("Use `{preferred}.{method}` instead of `{current}`."),
        correction,
    });
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop style/numeric_predicate_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == "Style/NumericPredicate")
            .collect()
    }
    #[test]
    fn pinned_comparisons_in_both_directions() {
        for (op, inverse, method) in [
            ("==", "==", "zero"),
            (">", "<", "positive"),
            ("<", ">", "negative"),
        ] {
            for (operand, preferred) in [
                ("number", "number"),
                ("foo - 1", "(foo - 1)"),
                ("-foo", "(-foo)"),
                ("~foo", "(~foo)"),
            ] {
                for expression in [
                    format!("{operand} {op} 0"),
                    format!("0 {inverse} {operand}"),
                ] {
                    let found = offenses(&format!("# header\n  {expression}\n"));
                    assert_eq!(found.len(), 1, "{expression}");
                    assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 2));
                    assert_eq!(
                        found[0].message,
                        format!("Use `{preferred}.{method}?` instead of `{expression}`.")
                    );
                    assert!(found[0].correction.is_none());
                }
            }
        }
    }
    #[test]
    fn literal_zero_values_and_unary_folding() {
        for zero in [
            "0", "00", "0x0", "0b0", "0o0", "0d0", "0_0", "+0", "-0", "- 0", "-\n0", "- -0", "- +0",
        ] {
            for s in [format!("number == {zero}"), format!("{zero} < number")] {
                assert_eq!(offenses(&s).len(), 1, "{s}");
            }
        }
        for value in [
            "1",
            "-1",
            "0x10",
            "999999999999999999999999999",
            "0.0",
            "-0.0",
            "0r",
            "0i",
            "0.0r",
            "0ri",
            "(0)",
            "+ 0",
            "- - 0",
            "0.-@",
            "__LINE__",
        ] {
            for s in [format!("number == {value}"), format!("{value} < number")] {
                assert!(offenses(&s).is_empty(), "{s}");
            }
        }
    }
    #[test]
    fn no_type_assumptions_or_nonzero_predicate() {
        for receiver in [
            "object", "@value", "@@value", "NUMBER", "self", "nil", "false", "1.0", "1r", "1i",
            "-1", "value[0]", "foo&.bar",
        ] {
            assert_eq!(offenses(&format!("{receiver} == 0")).len(), 1, "{receiver}");
        }
        for s in [
            "$CHILD_STATUS == 0",
            "0 == $CHILD_STATUS",
            "$x < 0",
            "0 > $x",
            "number != 0",
            "0 != number",
            "foo - 1 != 0",
            "number >= 0",
            "number <= 0",
            "number.zero?",
            "number.positive?",
            "number.negative?",
            "number.nonzero?",
            "foo&.==(0)",
            "foo.==(0, 1)",
            "foo == [0]",
            "foo === 0",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn scopes_and_default_empty_allowlists() {
        for (s, line, col) in [
            ("def m(foo)\n  foo == 0\nend", 2, 3),
            ("def m(foo)\n  foo - 1 == 0\nend", 2, 3),
            ("exclude(number > 0)", 1, 9),
            ("exclude { number < 0 }", 1, 11),
            ("where { _1 > 0 }", 1, 9),
            ("where { it < 0 }", 1, 9),
            ("order(Sequel[:number] > 0)", 1, 7),
        ] {
            let found = offenses(s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!((found[0].line, found[0].col), (line, col), "{s}");
        }
    }
    #[test]
    fn source_aware_operator_receiver_suggestions() {
        for (s, preferred) in [
            ("(a + b) == 0", "(a + b).zero?"),
            ("a.+(b) == 0", "a.+(b).zero?"),
            ("a[0] == 0", "(a[0]).zero?"),
            ("-1 == 0", "-1.zero?"),
            ("__LINE__ > 0", "__LINE__.positive?"),
            ("-__LINE__ == 0", "(-__LINE__).zero?"),
            ("- __LINE__ == 0", "(- __LINE__).zero?"),
            ("foo.! == 0", "(foo.!).zero?"),
            ("(foo; bar) > 0", "(foo; bar).positive?"),
        ] {
            let found = offenses(s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!(
                found[0].message,
                format!("Use `{preferred}` instead of `{s}`.")
            );
        }
    }
    #[test]
    fn literal_blocks_and_multiline_sends_keep_source_boundaries() {
        for (s, preferred, current, end_line) in [
            ("foo.==(0) { work }", "foo.zero?", "foo.==(0)", 1),
            ("foo.==(0, &block)", "", "", 1),
            (
                "a.&(b) { c } == 0",
                "a.&(b) { c }.zero?",
                "a.&(b) { c } == 0",
                1,
            ),
            (
                "foo - #keep\n1 == 0",
                "(foo - #keep\n1).zero?",
                "foo - #keep\n1 == 0",
                2,
            ),
        ] {
            let found = offenses(s);
            if preferred.is_empty() {
                assert!(found.is_empty(), "{s}");
            } else {
                assert_eq!(found.len(), 1, "{s}");
                assert_eq!(
                    (found[0].line, found[0].col, found[0].end_line),
                    (1, 1, end_line)
                );
                assert_eq!(
                    found[0].message,
                    format!("Use `{preferred}` instead of `{current}`.")
                );
                assert!(found[0].correction.is_none());
            }
        }
    }
    #[test]
    fn literal_block_is_not_a_bitwise_send_receiver() {
        // A literal block wraps the send in RuboCop's AST; delegation must
        // not silently discard this NumericPredicate finding.
        for op in ["==", ">"] {
            let expression = format!("(a.&(b) {{ c }}) {op} 0");
            let found = offenses(&expression);
            assert_eq!(found.len(), 1, "{expression}");
            assert_eq!((found[0].line, found[0].col), (1, 1));
            assert_eq!(
                found[0].message,
                format!(
                    "Use `(a.&(b) {{ c }}).{}?` instead of `{expression}`.",
                    if op == "==" { "zero" } else { "positive" }
                )
            );
            assert!(found[0].correction.is_none());
        }
    }
    #[test]
    fn bitwise_delegation_is_directional_and_one_group_only() {
        for s in ["x & flags == 0", "(x & flags) > 0", "(x & flags).zero?"] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        for s in [
            "0 == x & flags",
            "0 < (x & flags)",
            "(x & flags) < 0",
            "((x & flags)) == 0",
            "(x | flags) == 0",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }

    #[test]
    fn comparison_style_flags_predicates() {
        let cop = super::NumericPredicate {
            comparison: true,
            ..super::NumericPredicate::default()
        };
        let found = |source: &str| -> Vec<(u32, u32, String)> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        assert_eq!(
            found("foo.positive?\n"),
            [(1, 1, "Use `foo > 0` instead of `foo.positive?`.".to_owned())]
        );
        assert_eq!(found("foo == 0\n"), []);
        assert_eq!(
            found("!foo.zero?\n"),
            [(1, 2, "Use `(foo == 0)` instead of `foo.zero?`.".to_owned())]
        );
        assert_eq!(
            found("bar(foo.negative?)\n")[0].2,
            "Use `foo < 0` instead of `foo.negative?`."
        );
        // BitwisePredicate's.
        assert_eq!(found("(a & b).zero?\n"), []);
        assert_eq!(found("(a & b).negative?\n").len(), 1);
    }
}
