//! `Style/ComparableClamp` — comparison and nested min/max clamp idioms.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

pub struct ComparableClamp;
impl Cop for ComparableClamp {
    fn name(&self) -> &'static str {
        "Style/ComparableClamp"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let (message, correction) = if array_clamp(node) {
            ("Use `Comparable#clamp` instead.".into(), None)
        } else if let Some((x, low, high)) = conditional_clamp(node, file) {
            let source = |n: &Node<'_>| file.reference_source(n.location().as_slice());
            let receiver = if needs_parentheses(&x) {
                format!("({})", source(&x))
            } else {
                source(&x)
            };
            let prefer = format!("{receiver}.clamp({}, {})", source(&low), source(&high));
            (
                format!("Use `{prefer}` instead of `if/elsif/else`."),
                correct(node, &x, prefer, file),
            )
        } else {
            return;
        };
        let loc = node.location();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(ast::source_end(node).saturating_sub(1)),
            message,
            correction,
        });
    }
}

fn single(statements: Option<ruby_prism::StatementsNode<'_>>) -> Option<Node<'_>> {
    let s = statements?;
    (s.body().len() == 1)
        .then(|| s.body().iter().next())
        .flatten()
}
fn parts<'pr>(node: &Node<'pr>) -> Option<(Node<'pr>, Node<'pr>, Node<'pr>)> {
    let n = node.as_if_node()?;
    let no = n.subsequent()?;
    let no = match no.as_else_node() {
        Some(e) => single(e.statements())?,
        None => no,
    };
    Some((n.predicate(), single(n.statements())?, no))
}
fn is_elsif(node: &Node<'_>) -> bool {
    node.as_if_node()
        .and_then(|n| n.if_keyword_loc())
        .is_some_and(|l| l.as_slice() == b"elsif")
}
fn comparison<'pr>(node: &Node<'pr>) -> Option<(Node<'pr>, Node<'pr>, bool)> {
    let call = node.as_call_node()?;
    if call.is_safe_navigation() || call.block().is_some() {
        return None;
    }
    let less = match call.name().as_slice() {
        b"<" => true,
        b">" => false,
        _ => return None,
    };
    let mut args = ast::call_arguments(&call).into_iter();
    let rhs = args.next()?;
    if args.next().is_some() {
        return None;
    }
    Some((call.receiver()?, rhs, less))
}
fn conditional_clamp<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
) -> Option<(Node<'pr>, Node<'pr>, Node<'pr>)> {
    // Upstream raises an error where the branches are not an `elsif` chain.
    let (c1, a, rest) = parts(node)?;
    if !is_elsif(&rest) {
        return None;
    }
    let (c2, b, x) = parts(&rest)?;
    let (l1, r1, less1) = comparison(&c1)?;
    let (l2, r2, less2) = comparison(&c2)?;
    let eq = |a: &Node<'_>, b: &Node<'_>| {
        ast::fingerprint_with_source_lines(a, file) == ast::fingerprint_with_source_lines(b, file)
    };
    // `x < low` / `low > x`, followed by either upper-bound orientation;
    // or the same two comparisons in the opposite branch order.
    let first_low = (less1 && eq(&l1, &x) && eq(&r1, &a)) || (!less1 && eq(&r1, &x) && eq(&l1, &a));
    let first_high =
        (less1 && eq(&r1, &x) && eq(&l1, &a)) || (!less1 && eq(&l1, &x) && eq(&r1, &a));
    let second_low =
        (less2 && eq(&l2, &x) && eq(&r2, &b)) || (!less2 && eq(&r2, &x) && eq(&l2, &b));
    let second_high =
        (less2 && eq(&r2, &x) && eq(&l2, &b)) || (!less2 && eq(&l2, &x) && eq(&r2, &b));
    if !(first_low && second_high || first_high && second_low) {
        return None;
    }
    // RuboCop's `min_condition?`, which compares source.
    let is_x = |n: &Node<'_>| n.location().as_slice() == x.location().as_slice();
    Some(if less1 && is_x(&l1) || !less1 && is_x(&r1) {
        (x, a, b)
    } else {
        (x, b, a)
    })
}
fn array_clamp(node: &Node<'_>) -> bool {
    fn pair<'pr>(node: &Node<'pr>, method: &[u8], outer: bool) -> Option<Vec<Node<'pr>>> {
        let call = node.as_call_node()?;
        if call.name().as_slice() != method
            || call.is_safe_navigation()
            || call
                .block()
                .is_some_and(|b| !outer || b.as_block_node().is_none())
            || !ast::call_arguments(&call).is_empty()
        {
            return None;
        }
        let a = call.receiver()?.as_array_node()?;
        (a.elements().len() == 2).then(|| a.elements().iter().collect())
    }
    for (outer, inner) in [(b"min".as_slice(), b"max".as_slice()), (b"max", b"min")] {
        // A literal block wraps the outer send in RuboCop, but wraps an
        // inner send *inside* the Array, where the pattern no longer matches.
        if pair(node, outer, true)
            .is_some_and(|elements| elements.iter().any(|n| pair(n, inner, false).is_some()))
        {
            return true;
        }
    }
    false
}
/// RuboCop's `parenthesize_if_needed`.
fn needs_parentheses(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::AndNode { .. }
            | Node::OrNode { .. }
            | Node::IfNode { .. }
            | Node::UnlessNode { .. }
            | Node::RangeNode { .. }
    ) || ast::is_assignment(node)
        || node.as_call_node().is_some_and(|c| {
            !c.is_safe_navigation() && ast::is_operator_method(c.name().as_slice())
        })
}
fn correct(
    node: &Node<'_>,
    else_body: &Node<'_>,
    prefer: String,
    file: &SourceFile,
) -> Option<Correction> {
    let loc = node.location();
    std::str::from_utf8(loc.as_slice()).ok()?;
    let start = loc.start_offset();
    Some(if is_elsif(node) {
        let (_, col) = file.line_col(start);
        Correction {
            range: start..else_body.location().end_offset(),
            replacement: format!("else\n{}{prefer}", " ".repeat(col as usize + 1)),
        }
    } else {
        Correction {
            range: start..loc.end_offset(),
            replacement: prefer,
        }
    })
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/comparable_clamp_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(s)
            .into_iter()
            .filter(|o| o.cop == ComparableClamp.name())
            .collect()
    }
    pub(super) fn conditional(first: &str, a: &str, second: &str, b: &str, x: &str) -> String {
        format!("if {first}\n  {a}\nelsif {second}\n  {b}\nelse\n  {x}\nend\n")
    }
    #[test]
    fn eight_comparison_orders_and_nested_elsif() {
        for (first, a, second, b) in [
            ("x < low", "low", "high < x", "high"),
            ("low > x", "low", "high < x", "high"),
            ("x < low", "low", "x > high", "high"),
            ("low > x", "low", "x > high", "high"),
            ("high < x", "high", "x < low", "low"),
            ("x > high", "high", "x < low", "low"),
            ("high < x", "high", "low > x", "low"),
            ("x > high", "high", "low > x", "low"),
        ] {
            let s = conditional(first, a, second, b, "x");
            for (s, line, after) in [
                (s.clone(), 1, "x.clamp(low, high)\n"),
                (
                    format!("if condition\n  work\nels{s}"),
                    3,
                    "if condition\n  work\nelse\n  x.clamp(low, high)\nend\n",
                ),
            ] {
                let o = offenses(&s);
                assert_eq!(o.len(), 1, "{s}");
                assert_eq!((o[0].line, o[0].col), (line, 1));
                assert_eq!(
                    o[0].message,
                    "Use `x.clamp(low, high)` instead of `if/elsif/else`."
                );
                assert_correction(&ComparableClamp, &s, after);
            }
        }
    }
    #[test]
    fn eight_min_max_orders_are_detection_only() {
        for s in [
            "[[x, low].max, high].min",
            "[[low, x].max, high].min",
            "[high, [x, low].max].min",
            "[high, [low, x].max].min",
            "[[x, high].min, low].max",
            "[[high, x].min, low].max",
            "[low, [x, high].min].max",
            "[low, [high, x].min].max",
        ] {
            let o = offenses(&format!("\n  {s}\n"));
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (2, 3));
            assert_eq!(o[0].message, "Use `Comparable#clamp` instead.");
            assert!(
                correction_offenses(&ComparableClamp, s)[0]
                    .correction
                    .is_none()
            );
        }
    }
    #[test]
    fn operator_receiver_is_parenthesized() {
        let s = conditional("a + b < low", "low", "high < a + b", "high", "a + b");
        assert_eq!(
            offenses(&s)[0].message,
            "Use `(a + b).clamp(low, high)` instead of `if/elsif/else`."
        );
    }
    #[test]
    fn rejects_lookalikes() {
        for s in [
            "[low, high].min",
            "[[x, low].max, high].max",
            "[[x, low, y].max, high].min",
            "[[x, low].max, high, y].min",
            "[[x, low].max(2), high].min",
            "[[x, low].max { |a,b| a <=> b }, high].min",
            "[[x, low].max, high]&.min",
            "[[x, low]&.max, high].min",
            "if x < low; x; elsif high < x; x; else; x; end",
            "if x <= low; low; elsif high < x; high; else; x; end",
            "if x < low; low; log; elsif high < x; high; else; x; end",
            "if x < low; low; elsif high < x; high; else; y; end",
            "if x&.<(low); low; elsif high < x; high; else; x; end",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn outer_comparator_blocks_still_report_the_send_without_a_fix() {
        let s = "[[x, low].max, high].min do |a,b|\n  b <=> a\nend\n";
        let o = offenses(s);
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].line, o[0].col, o[0].end_line), (1, 1, 1));
        assert_eq!(o[0].message, "Use `Comparable#clamp` instead.");
        assert!(
            correction_offenses(&ComparableClamp, s)[0]
                .correction
                .is_none()
        );
    }
    #[test]
    fn grouped_conditions_do_not_match_the_pinned_send_pattern() {
        assert!(offenses("if (x < low); low; elsif (high < x); high; else; x; end").is_empty());
    }
    #[test]
    fn receivers_get_parentheses_as_upstream_adds_them() {
        for (x, receiver) in [
            ("-2", "-2"),
            ("a + b", "(a + b)"),
            ("!a", "(!a)"),
            ("a[1]", "(a[1])"),
            ("a.b(1)", "a.b(1)"),
        ] {
            assert_correction(
                &ComparableClamp,
                &conditional(
                    &format!("{x} < low"),
                    "low",
                    &format!("high < {x}"),
                    "high",
                    x,
                ),
                &format!("{receiver}.clamp(low, high)\n"),
            );
        }
    }
    #[test]
    fn only_elsif_chains_match() {
        for s in [
            "2 < 1 ? 1 : 3 < 2 ? 3 : 2\n",
            "if 2 < 1; 1; else; if 3 < 2; 3; else; 2; end; end\n",
            "unless 2 < 1; if 3 < 2; 3; else; 2; end; else; 1; end\n",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn source_line_equality_uses_the_evaluated_line() {
        assert_eq!(
            offenses("if __LINE__ < low; low; elsif high < __LINE__; high; else; __LINE__; end")
                .len(),
            1
        );
        assert!(
            offenses("if __LINE__ < low\n low\nelsif high < __LINE__\n high\nelse\n __LINE__\nend")
                .is_empty()
        );
    }
    #[test]
    fn canonical_integer_corrections() {
        assert_correction(
            &ComparableClamp,
            "if 2 < 1; 1; elsif 3 < 2; 3; else; 2; end\n",
            "2.clamp(1, 3)\n",
        );
        assert_correction(
            &ComparableClamp,
            "if 0 < 1\n  1\nelsif 3 < 0\n  3\nelse\n  0\nend\n",
            "0.clamp(1, 3)\n",
        );
    }
}
