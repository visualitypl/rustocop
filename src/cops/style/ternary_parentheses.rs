//! `Style/TernaryParentheses`, with `EnforcedStyle` `require_no_parentheses`
//! (the default), `require_parentheses` or
//! `require_parentheses_when_complex`.
use crate::{
    cops::{
        Cop, NodeContext, ast, reparse,
        settings::{self, Setting, Values},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    NoParentheses,
    Parentheses,
    ParenthesesWhenComplex,
}

#[derive(Default)]
pub struct TernaryParentheses {
    style: Style,
    /// `AllowSafeAssignment: false`.
    no_safe_assignment: bool,
}
impl Cop for TernaryParentheses {
    fn name(&self) -> &'static str {
        "Style/TernaryParentheses"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: settings::Kind::Choice(&[
                "require_no_parentheses",
                "require_parentheses",
                "require_parentheses_when_complex",
            ]),
        };
        const ALLOW_SAFE_ASSIGNMENT: Setting = Setting {
            name: "allow_safe_assignment",
            kind: settings::Kind::Flag,
        };
        &[ENFORCED_STYLE, ALLOW_SAFE_ASSIGNMENT]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let style = match values.choice("enforced_style") {
            Some("require_parentheses") => Style::Parentheses,
            Some("require_parentheses_when_complex") => Style::ParenthesesWhenComplex,
            Some(_) => Style::NoParentheses,
            None => self.style,
        };
        Some(Box::new(TernaryParentheses {
            style,
            no_safe_assignment: values
                .flag("allow_safe_assignment")
                .map_or(self.no_safe_assignment, |allow| !allow),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(n) = node.as_if_node().filter(|n| n.if_keyword_loc().is_none()) else {
            return;
        };
        let condition = n.predicate();
        let loc = condition.location();
        // Query the cached line index rather than splitting every nested predicate.
        let last_start = file
            .line_start(file.last_line_of(condition.location()))
            .max(loc.start_offset());
        if &file.bytes[last_start..loc.end_offset()] == b")" {
            return;
        }
        let parens = condition.as_parentheses_node();
        let body = parens
            .as_ref()
            .and_then(|p| p.body())
            .and_then(|b| b.as_statements_node());
        let first = body.as_ref().and_then(|b| b.body().first());
        if first.as_ref().is_some_and(|first| {
            first
                .as_if_node()
                .is_some_and(|n| n.if_keyword_loc().is_some() && n.end_keyword_loc().is_none())
                || first
                    .as_unless_node()
                    .is_some_and(|n| n.end_keyword_loc().is_none())
                || first.as_match_predicate_node().is_some()
        }) {
            return;
        }
        // `safe_assignment?`: reported only when not allowed, and never
        // corrected.
        let safe = first.as_ref().is_some_and(|first| {
            body.as_ref().is_some_and(|b| b.body().len() == 1) && safe_assignment(first)
        });
        if safe && !self.no_safe_assignment {
            return;
        }
        let offense = safe
            || match self.style {
                Style::NoParentheses => parens.is_some(),
                Style::Parentheses => parens.is_none(),
                Style::ParenthesesWhenComplex => complex_condition(&condition) == parens.is_none(),
            };
        if !offense {
            return;
        }
        let message = match self.style {
            Style::NoParentheses => "Omit parentheses for ternary conditions.",
            Style::Parentheses => "Use parentheses for ternary conditions.",
            Style::ParenthesesWhenComplex if parens.is_some() => {
                "Only use parentheses for ternary expressions with complex conditions."
            }
            Style::ParenthesesWhenComplex => {
                "Use parentheses for ternary expressions with complex conditions."
            }
        };
        let correction = (cx.corrections_requested() && !safe)
            .then(|| {
                if parens.is_none() {
                    // `corrector.wrap(condition, '(', ')')`
                    return super::correction::combine(
                        file,
                        vec![
                            Correction {
                                range: loc.start_offset()..loc.start_offset(),
                                replacement: "(".into(),
                            },
                            Correction {
                                range: loc.end_offset()..loc.end_offset(),
                                replacement: ")".into(),
                            },
                        ],
                    );
                }
                without_parentheses(&condition, cx, file)
            })
            .flatten();
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(node.location()),
            message: message.into(),
            correction,
        });
    }
}

/// RuboCop's `complex_condition?`: parentheses hold a complex statement, or
/// the condition is not a variable, constant, `defined?`, `yield` or a call
/// of a method other than an operator (`[]` aside).
fn complex_condition(condition: &Node<'_>) -> bool {
    if let Some(parens) = condition.as_parentheses_node() {
        return match parens.body() {
            None => false,
            Some(body) => match body.as_statements_node() {
                Some(statements) => statements.body().iter().any(|n| complex_condition(&n)),
                None => complex_condition(&body),
            },
        };
    }
    let non_complex = match condition {
        Node::LocalVariableReadNode { .. }
        | Node::ItLocalVariableReadNode { .. }
        | Node::InstanceVariableReadNode { .. }
        | Node::ClassVariableReadNode { .. }
        | Node::GlobalVariableReadNode { .. }
        | Node::ConstantReadNode { .. }
        | Node::ConstantPathNode { .. }
        | Node::DefinedNode { .. }
        | Node::YieldNode { .. } => true,
        // A call with a literal block is a `block` node.
        Node::CallNode { .. } => condition.as_call_node().is_some_and(|call| {
            call.block().is_none_or(|b| b.as_block_node().is_none())
                && (!ast::is_operator_method(call.name().as_slice())
                    || call.name().as_slice() == b"[]")
        }),
        _ => false,
    };
    !non_complex
}

fn safe_assignment(n: &Node<'_>) -> bool {
    matches!(
        n,
        Node::LocalVariableWriteNode { .. }
            | Node::InstanceVariableWriteNode { .. }
            | Node::ClassVariableWriteNode { .. }
            | Node::GlobalVariableWriteNode { .. }
            | Node::ConstantWriteNode { .. }
            | Node::ConstantPathWriteNode { .. }
            | Node::MultiWriteNode { .. }
    ) || n.as_call_node().is_some_and(|c| c.equal_loc().is_some())
}

/// The correction that removes the condition's parentheses, when a new parse
/// of the source with it differs only in grouping.
fn without_parentheses(
    condition: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Correction> {
    let statements = condition
        .as_parentheses_node()?
        .body()?
        .as_statements_node()?
        .body();
    // `unsafe_autocorrect?`
    if statements.iter().any(|n| {
        n.as_and_node()
            .is_some_and(|n| n.operator_loc().as_slice() == b"and")
            || n.as_or_node()
                .is_some_and(|n| n.operator_loc().as_slice() == b"or")
            || n.as_call_node()
                .is_some_and(|c| c.message_loc().is_some_and(|l| l.as_slice() == b"not"))
    }) {
        return None;
    }
    let loc = condition.location();
    let span = loc.start_offset()..loc.end_offset();
    let space_after = file
        .bytes
        .get(span.end)
        .is_some_and(u8::is_ascii_whitespace);
    let mut edits = vec![
        Edit::Replace(span.start..span.start + 1, String::new()),
        Edit::Replace(span.end - 1..span.end, String::new()),
    ];
    if !space_after {
        edits.push(Edit::After(span.end - 1..span.end, " ".into()));
    }
    if let Some((opening, last)) = statements.last().and_then(|n| bare_arguments(&n)) {
        edits.push(Edit::Replace(opening, "(".into()));
        edits.push(Edit::After(last, ")".into()));
    }
    let correction = Correction::from_edits(file, edits)?;
    let apply = |fragment: &[u8], start: usize, _: &[usize]| {
        let mut corrected = fragment.to_vec();
        corrected.splice(
            correction.range.start - start..correction.range.end - start,
            correction.replacement.bytes(),
        );
        Some(corrected)
    };
    let verified = reparse::verified(
        file,
        cx.ancestors().next_back()?,
        &[span],
        &apply,
        &reparse::Equivalence {
            fingerprint: ast::fingerprint_ignoring_grouping,
            preprocess: reparse::unchanged,
        },
    );
    (!verified.is_empty()).then_some(correction)
}

/// `node_args_need_parens?`: the range from the selector to the arguments of
/// a call or `defined?` without parentheses, and the last argument.
fn bare_arguments(node: &Node<'_>) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let range = |n: &Node<'_>| n.location().start_offset()..n.location().end_offset();
    if let Some(defined) = node.as_defined_node() {
        let value = range(&defined.value());
        return defined
            .lparen_loc()
            .is_none()
            .then(|| (defined.keyword_loc().end_offset()..value.start, value));
    }
    let call = node.as_call_node()?;
    let arguments = ast::call_arguments(&call);
    let (first, last) = (range(arguments.first()?), range(arguments.last()?));
    let bare = call.block().is_none_or(|b| b.as_block_node().is_none())
        && call.closing_loc().is_none_or(|l| l.as_slice() != b")")
        && (call.call_operator_loc().is_some() || call.name().as_slice()[0].is_ascii_alphabetic());
    bare.then_some((call.message_loc()?.end_offset()..first.start, last))
}

#[cfg(test)]
mod tests {
    //! RuboCop ternary_parentheses_spec.rb examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/TernaryParentheses")
            .collect()
    }

    #[test]
    fn pinned_detection_and_canonical_corrections() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/ternary_parentheses_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.as_array().unwrap().len(), 45);
        let mut corrections = 0;
        for case in cases.as_array().unwrap() {
            let source = case["source"].as_str().unwrap();
            let found = offenses(source);
            let positions: Vec<_> = case["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p[0].as_u64().unwrap() as u32, p[1].as_u64().unwrap() as u32))
                .collect();
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{case}"
            );
            for (o, msg) in found.iter().zip(case["messages"].as_array().unwrap()) {
                assert_eq!(o.message, msg.as_str().unwrap());
            }
            if let Some(after) = case["correction"].as_str() {
                corrections += 1;
                assert_correction(&TernaryParentheses::default(), source, after);
            } else {
                assert!(
                    correction_offenses(&TernaryParentheses::default(), source)
                        .iter()
                        .all(|o| o.correction.is_none()),
                    "{case}"
                );
            }
        }
        assert_eq!(corrections, 27);
    }

    #[test]
    fn accepts_assignments_modifiers_patterns_and_lookalikes() {
        for source in [
            "(x = work) ? x : fallback",
            "(@x = work) ? @x : fallback",
            "(X = work) ? a : b",
            "(obj.x = work) ? a : b",
            "(obj[0] = work) ? a : b",
            "(a,b = work) ? a : b",
            "(work if ready) ? a : b",
            "(work unless ready) ? a : b",
            "(object.value=(value)) ? a : b",
            "(obj in Integer) ? a : b",
            "begin; work; end ? a : b",
            "work ? (a) : (b)",
            "if (ready); a; else; b; end",
            "(foo..bar).include?(baz) ? a : b",
            "(\n  ready\n) ? a : b",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn synthetic_corrections_preserve_the_normalized_main_ast() {
        let mut corrected = 0;
        for predicate in [
            "foo",
            "foo?",
            "foo bar",
            "foo *bar",
            "foo bar: 1",
            "obj&.foo bar, baz",
            "obj.< 10",
            "foo(bar)",
            "(foo bar)",
            "foo && bar",
            "foo || bar = 1",
            "foo and bar",
            "foo or bar",
            "not foo",
            "!foo bar",
            "defined? foo",
            "defined?(foo)",
            "yield",
            "yield 1",
            "yield(1)",
            "super",
            "super 1",
            "a = 1",
            "a += 1",
            "a ||= 1",
            "a &&= 1",
            "foo; bar",
            ";foo",
            "foo;",
            "foo rescue bar",
            "foo ? bar : baz",
            "foo if bar",
            "foo unless bar",
            "foo while bar",
            "begin; foo; rescue; bar; ensure; baz; end",
            "foo { bar }",
            "-> { foo }",
            "[foo]",
            "{a: foo}",
            "'foo'",
            "1..2",
            "1..",
            "foo in Integer",
            "__LINE__",
            "__ENCODING__",
            "nil",
            "true",
            "false",
            "self",
            "@a",
            "A::B",
            "foo ||\n bar",
            "\nfoo",
            "foo\n  ",
            "foo # keep\n  ",
            "foo &bar",
        ] {
            for template in [
                format!("def f; a = ({predicate}) ? x : y; end\n"),
                format!("def f; consume(({predicate}) ? x : y); end\n"),
                format!("def f; ({predicate})? x : (guard ? y : z); end\n"),
                format!("def f; return({predicate}) ? x : y; end\n"),
                format!("def f; loop {{ next({predicate}) ? x : y }}; end\n"),
                format!("def f; loop {{ break({predicate}) ? x : y }}; end\n"),
                format!("def f; not({predicate}) ? x : y; end\n"),
                format!("def f; defined?({predicate}) ? x : y; end\n"),
            ] {
                let parsed = ruby_prism::parse(template.as_bytes());
                if parsed.errors().count() != 0 {
                    continue;
                }
                let found = correction_offenses(&TernaryParentheses::default(), &template);
                let applied = crate::corrections::apply(template.as_bytes(), &found).unwrap();
                if applied.bytes == template.as_bytes() {
                    continue;
                }
                corrected += 1;
                let reparsed = ruby_prism::parse(&applied.bytes);
                assert_eq!(
                    reparsed.errors().count(),
                    0,
                    "{template} -> {}",
                    String::from_utf8_lossy(&applied.bytes)
                );
                assert_eq!(
                    ast::fingerprint_ignoring_grouping(&parsed.node(), template.as_bytes()),
                    ast::fingerprint_ignoring_grouping(&reparsed.node(), &applied.bytes),
                    "{template} -> {}",
                    String::from_utf8_lossy(&applied.bytes)
                );
            }
        }
        assert!(corrected >= 75, "{corrected}");
    }

    #[test]
    fn only_the_parentheses_of_the_condition_go() {
        for (source, after) in [
            (
                "if guard\n  (check) ? first : second\nelsif other\n  work\nelse\n  fallback\nend\n",
                "if guard\n  check ? first : second\nelsif other\n  work\nelse\n  fallback\nend\n",
            ),
            (
                "def f; (check) ? (return first) : (return second); end\n",
                "def f; check ? (return first) : (return second); end\n",
            ),
            (
                "begin; (check) ? first : second; rescue; recover; ensure; cleanup; end\n",
                "begin; check ? first : second; rescue; recover; ensure; cleanup; end\n",
            ),
            (
                "(check) ? (nested) ? first : second : fallback\n",
                "check ? nested ? first : second : fallback\n",
            ),
            ("(foo { work }) ? a : b", "foo { work } ? a : b"),
            ("(1..2) ? a : b", "1..2 ? a : b"),
            (
                "((value = work)) ? value : fallback\n",
                "(value = work) ? value : fallback\n",
            ),
        ] {
            assert_correction(&TernaryParentheses::default(), source, after);
        }
    }

    #[test]
    fn explicit_setter_calls_are_not_safe_assignment_syntax() {
        let found = offenses("(object.[]=(0, value)) ? a : b");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 1));
        assert_eq!(found[0].message, "Omit parentheses for ternary conditions.");
    }

    #[test]
    fn removes_parentheses_that_ruby_does_not_need() {
        for (before, after) in [
            (
                "(check) ? (nested) ? first : second : fallback\n",
                "check ? nested ? first : second : fallback\n",
            ),
            (
                "((value = work)) ? value : fallback\n",
                "(value = work) ? value : fallback\n",
            ),
            (
                "(begin; check; rescue; recover; end) ? a : b",
                "begin; check; rescue; recover; end ? a : b",
            ),
            ("(foo { work }) ? a : b", "foo { work } ? a : b"),
            ("(1..2) ? a : b", "1..2 ? a : b"),
            ("(\nfoo) ? x : y", "\nfoo ? x : y"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&TernaryParentheses::default(), before),
                after,
                "{before}"
            );
        }
    }

    #[test]
    fn styles_that_require_parentheses() {
        let found = |style: Style, source: &str| {
            crate::pipeline::lint_str_with(
                &[&TernaryParentheses {
                    style,
                    ..TernaryParentheses::default()
                }],
                source,
            )
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect::<Vec<_>>()
        };
        let require = Style::Parentheses;
        assert_eq!(
            found(require, "x = a ? b : c\n"),
            [(1, 5, "Use parentheses for ternary conditions.".into())]
        );
        assert!(found(require, "x = (a) ? b : c\n").is_empty());
        assert!(found(require, "x = (a = b) ? a : c\n").is_empty());
        assert_correction(
            &TernaryParentheses {
                style: require,
                ..TernaryParentheses::default()
            },
            "x = a && b ? c : d\n",
            "x = (a && b) ? c : d\n",
        );
        let complex = Style::ParenthesesWhenComplex;
        assert_eq!(
            found(complex, "x = a && b ? c : d\n"),
            [(
                1,
                5,
                "Use parentheses for ternary expressions with complex conditions.".into()
            )]
        );
        assert_eq!(
            found(complex, "x = (a.b) ? c : d\n"),
            [(
                1,
                5,
                "Only use parentheses for ternary expressions with complex conditions.".into()
            )]
        );
        for source in [
            "x = a ? b : c\n",
            "x = @a ? b : c\n",
            "x = A::B ? b : c\n",
            "x = a.b(1) ? b : c\n",
            "x = a[1] ? b : c\n",
            "x = defined?(a) ? b : c\n",
            "x = (a == b) ? c : d\n",
            "x = (!a) ? c : d\n",
        ] {
            assert!(found(complex, source).is_empty(), "{source}");
        }
        for source in [
            "x = !a ? b : c\n",
            "x = a == 1 ? b : c\n",
            "x = true ? b : c\n",
            "x = self ? b : c\n",
            "x = a { 1 } ? b : c\n",
        ] {
            assert_eq!(found(complex, source).len(), 1, "{source}");
        }
        assert_correction(
            &TernaryParentheses {
                style: complex,
                ..TernaryParentheses::default()
            },
            "x = (a.b) ? c : d\n",
            "x = a.b ? c : d\n",
        );
        // RuboCop's `yield` examples, which are only valid in a method.
        assert_correction(
            &TernaryParentheses {
                style: require,
                ..TernaryParentheses::default()
            },
            "def f\n  foo = yield ? a : b\nend\n",
            "def f\n  foo = (yield) ? a : b\nend\n",
        );
        assert_eq!(
            found(complex, "def f\n  foo = (yield) ? a : b\nend\n"),
            [(
                2,
                9,
                "Only use parentheses for ternary expressions with complex conditions.".into()
            )]
        );
        assert_correction(
            &TernaryParentheses {
                style: complex,
                ..TernaryParentheses::default()
            },
            "def f\n  foo = (yield) ? a : b\nend\n",
            "def f\n  foo = yield ? a : b\nend\n",
        );
    }

    #[test]
    fn safe_assignment_can_be_disallowed() {
        let cop = TernaryParentheses {
            no_safe_assignment: true,
            ..TernaryParentheses::default()
        };
        let found = crate::cops::testing::correction_offenses(&cop, "foo = (bar = baz) ? a : b\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].message, "Omit parentheses for ternary conditions.");
        assert!(found[0].correction.is_none());
        assert!(
            crate::pipeline::lint_str_with(
                &[&TernaryParentheses::default()],
                "foo = (bar = baz) ? a : b\n"
            )
            .is_empty()
        );
    }
}
