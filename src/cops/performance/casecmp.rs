//! `Performance/Casecmp`: `str.downcase == 'string'` (`upcase`, `!=`,
//! `eql?`, on either side), which `str.casecmp('string').zero?` does without
//! a copy. Ported from rubocop-performance (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov).
use ruby_prism::{CallNode, Node};

use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_str},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct Casecmp;

impl Cop for Casecmp {
    fn name(&self) -> &'static str {
        "Performance/Casecmp"
    }

    // `Safe: false`: `casecmp` only folds ASCII, and is nil for other
    // encodings.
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
        let bang = match call.name().as_slice() {
            b"==" | b"eql?" => "",
            b"!=" => "!",
            _ => return,
        };
        if call.is_safe_navigation() {
            return;
        }
        let Some(left) = call.receiver() else {
            return;
        };
        let mut arguments = ast::call_arguments(&call);
        if arguments.len() != 1 {
            return;
        }
        let right = arguments.remove(0);
        // `(send $(send _ ${:downcase :upcase}) ${:== :eql? :!=} ${str (send _
        // {:downcase :upcase} ...) (begin str)})`, or the sides swapped. Of
        // two calls without arguments, the right one is dropped too.
        let (left_call, right_call) = (case_call(&left), case_call(&right));
        let bare = |call: &Option<CallNode<'pr>>| {
            call.as_ref()
                .is_some_and(|call| ast::call_arguments(call).is_empty())
        };
        let (variable, argument) = if bare(&left_call) {
            let argument = if bare(&right_call) {
                right_call.and_then(|call| call.receiver())
            } else if right_call.is_some() || string(&right, file) {
                Some(right)
            } else {
                return;
            };
            (left_call.and_then(|call| call.receiver()), argument)
        } else if bare(&right_call) && (left_call.is_some() || string(&left, file)) {
            (right_call.and_then(|call| call.receiver()), Some(left))
        } else {
            return;
        };
        // RuboCop raises on `downcase` without a receiver.
        let (Some(variable), Some(argument)) = (variable, argument) else {
            return;
        };
        let range = node.location().start_offset()..ast::source_end(node);
        let source = |node: &Node<'pr>| node.location().as_slice();
        let (open, close) = if !ast::is_send(&argument) && ends_with_parenthesis(&argument) {
            ("", "")
        } else {
            ("(", ")")
        };
        let good = [
            bang.as_bytes(),
            source(&variable),
            b".casecmp",
            open.as_bytes(),
            source(&argument),
            close.as_bytes(),
            b".zero?",
        ]
        .concat();
        let message = format!(
            "Use `{}` instead of `{}`.",
            file.reference_source(&good),
            file.reference_source(&file.bytes[range.clone()])
        );
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message,
            // `None` where the source is not UTF-8.
            correction: String::from_utf8(good)
                .ok()
                .filter(|_| cx.corrections_requested())
                .map(|replacement| Correction { range, replacement }),
        });
    }
}

/// `(send _ {:downcase :upcase} ...)`.
fn case_call<'pr>(node: &Node<'pr>) -> Option<CallNode<'pr>> {
    node.as_call_node().filter(|call| {
        matches!(call.name().as_slice(), b"downcase" | b"upcase") && ast::is_send(node)
    })
}

/// `{str (begin str)}`.
fn string(node: &Node<'_>, file: &SourceFile) -> bool {
    if let Some(parentheses) = node.as_parentheses_node() {
        return parentheses
            .body()
            .and_then(|body| body.as_statements_node())
            .is_some_and(|statements| {
                let body = statements.body();
                body.len() == 1 && body.first().is_some_and(|node| is_str(&node, file))
            });
    }
    is_str(node, file)
}

/// `parentheses?(arg)`: the `end` of the node's location is a `)`, which also
/// closes `a&.b(1)`, `super(1)`, `%q(a)` or `%r(a)i`. RuboCop writes such an
/// argument right after `casecmp`.
fn ends_with_parenthesis(node: &Node<'_>) -> bool {
    if let Some(regexp) = node.as_regular_expression_node() {
        return regexp.closing_loc().as_slice().starts_with(b")");
    }
    if let Some(regexp) = node.as_interpolated_regular_expression_node() {
        return regexp.closing_loc().as_slice().starts_with(b")");
    }
    let source = node.location().as_slice();
    source.ends_with(b")") && source != b"?)"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&Casecmp, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_casecmp_instead_of_a_changed_case() {
        // Ported from rubocop-performance's casecmp_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            ("str.CASE == 'string'", "str.casecmp('string').zero?"),
            ("str.CASE == ('string')", "str.casecmp('string').zero?"),
            ("str.CASE != 'string'", "!str.casecmp('string').zero?"),
            ("str.CASE != ('string')", "!str.casecmp('string').zero?"),
            ("str.CASE.eql? 'string'", "str.casecmp('string').zero?"),
            ("str.CASE.eql?('string')", "str.casecmp('string').zero?"),
            (
                "str.CASE.eql? ( 'string' )",
                "str.casecmp( 'string' ).zero?",
            ),
            ("'string' == str.CASE", "str.casecmp('string').zero?"),
            ("('string') == str.CASE", "str.casecmp('string').zero?"),
            ("'string' != str.CASE", "!str.casecmp('string').zero?"),
            (
                "( 'string' ).eql? str.CASE",
                "str.casecmp( 'string' ).zero?",
            ),
            ("'string'.eql? str.CASE", "str.casecmp('string').zero?"),
            ("'string'.eql?(str.CASE)", "str.casecmp('string').zero?"),
            ("obj.CASE == str.CASE", "obj.casecmp(str).zero?"),
            ("obj.CASE.eql? str.CASE", "obj.casecmp(str).zero?"),
            // Also: a call with arguments stays an argument, and parentheses
            // are dropped with the call around them.
            (
                "a.CASE == b.CASE(:ascii)",
                "a.casecmp(b.CASE(:ascii)).zero?",
            ),
            (
                "a.CASE(:ascii) == b.CASE",
                "b.casecmp(a.CASE(:ascii)).zero?",
            ),
            ("a.CASE == b(1).CASE", "a.casecmp(b(1)).zero?"),
            ("a.CASE == (b + c).CASE", "a.casecmp(b + c).zero?"),
            ("a.CASE == ?)", "a.casecmp(?)).zero?"),
        ] {
            for case in ["upcase", "downcase"] {
                let before = before.replace("CASE", case);
                let after = after.replace("CASE", case);
                let message = format!("Use `{after}` instead of `{before}`.");
                let source = format!("{before}\n");
                assert_eq!(found(&source), [(1, 1, message)], "{before}");
                assert_correction(&Casecmp, &source, &format!("{after}\n"));
            }
        }
        // RuboCop takes any closing `)` for parentheses.
        for (source, good) in [
            ("a.downcase == %q(b)\n", "a.casecmp%q(b).zero?"),
            ("a.downcase == b&.c(1).upcase\n", "a.casecmpb&.c(1).zero?"),
            ("a.downcase == %r(b)i.upcase\n", "a.casecmp%r(b)i.zero?"),
        ] {
            assert_eq!(
                found(source)[0].2,
                format!("Use `{good}` instead of `{}`.", source.trim_end())
            );
        }
        // Messages quote the source with its line breaks as `\n`.
        assert_eq!(
            found("a.downcase ==\r\n  'b'\r\n")[0].2,
            "Use `a.casecmp('b').zero?` instead of `a.downcase ==\n  'b'`."
        );
    }

    #[test]
    fn leaves_other_comparisons_alone() {
        // Ported from rubocop-performance's casecmp_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "var = 'a'\nvar == str.upcase",
            "var = 'a'\nstr.downcase == var",
            "obj.method == str.upcase",
            "str.downcase == obj.method",
            // Also: other strings, `&.`, arguments, blocks, and a `downcase`
            // without a receiver, which RuboCop raises on.
            "str.downcase == \"a#{b}\"",
            "str.downcase == (a; 'b')",
            "str&.downcase == 'a'",
            "str.downcase&.eql?('a')",
            "str.downcase(:ascii) == 'a'",
            "str.downcase.eql?('a', 1)",
            "str.downcase { } == 'a'",
            "downcase == 'a'",
            "'a' == downcase",
            "str.downcase == downcase",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
