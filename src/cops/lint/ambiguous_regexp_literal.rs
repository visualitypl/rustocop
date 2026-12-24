//! `Lint/AmbiguousRegexpLiteral` — flags a regexp literal passed as the
//! first argument of a call without parentheses (`p /pattern/`), which reads
//! like a division.
//!
//! The correction parenthesizes the call that takes the regexp or a chain of
//! calls on it, and wraps any other expression that starts with the regexp.
//!
//! Matches RuboCop's semantics, which are driven by the parser's own
//! diagnostic: every place Prism warns "ambiguous `/`" is reported, at the
//! opening `/`.

use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast, style::correction},
    offense::{Correction, Offense},
    source::SourceFile,
};

/// The `Lint/AmbiguousRegexpLiteral` cop.
pub struct AmbiguousRegexpLiteral;

/// Prism's warning for a `/` lexed as a regexp opening in argument position.
/// ruby-prism's Rust API exposes no warning ids, so it is matched by its
/// fixed message; the tests fail if an upgrade rewords it.
const AMBIGUOUS_SLASH: &str =
    "ambiguous `/`; wrap regexp in parentheses or add a space after `/` operator";

impl Cop for AmbiguousRegexpLiteral {
    fn name(&self) -> &'static str {
        "Lint/AmbiguousRegexpLiteral"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::RegularExpressionNode { .. }
                | Node::InterpolatedRegularExpressionNode { .. }
                | Node::MatchLastLineNode { .. }
                | Node::InterpolatedMatchLastLineNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if !self.wants_node(node) {
            return;
        }
        let start = node.location().start_offset();
        let warnings = file.warnings();
        let first = warnings.partition_point(|warning| warning.range.start < start);
        if !warnings[first..]
            .iter()
            .take_while(|warning| warning.range.start == start)
            .any(|warning| warning.message == AMBIGUOUS_SLASH)
        {
            return;
        }
        let correction = match offense_node(node, cx) {
            Target::Call(call) => correction::add_parentheses(call, file),
            Target::Wrap(range) => file.text(range.clone()).map(|text| Correction {
                replacement: format!("({text})"),
                range,
            }),
            Target::Block(end) => Some(Correction {
                range: end..end,
                replacement: "()".into(),
            }),
            // RuboCop fails there, and reports nothing.
            Target::Error => return,
        };
        let (line, col) = file.line_col(start);
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: "Ambiguous regexp literal. Parenthesize the method arguments if it's \
                      surely a regexp literal, or add a whitespace to the right of the `/` \
                      if it should be a division."
                .to_string(),
            line,
            end_line: line,
            col,
        });
    }
}

/// What RuboCop's `add_parentheses` gets.
enum Target<'a, 'pr> {
    /// A call, `super` or `yield`.
    Call(&'a Node<'pr>),
    /// The end of a block without parameters.
    Block(usize),
    /// A node that takes no arguments.
    Wrap(std::ops::Range<usize>),
    Error,
}

/// RuboCop's `find_offense_node`: from the regexp's parent, up through the
/// calls on it, to the first call that takes a regexp first or whose
/// receiver the chain is not.
fn offense_node<'a, 'pr>(regexp: &Node<'pr>, cx: &NodeContext<'a, 'pr>) -> Target<'a, 'pr> {
    let wrap = |node: &Node<'_>| {
        let location = node.location();
        Target::Wrap(location.start_offset()..location.end_offset())
    };
    // A regexp condition is a `match_current_line` in RuboCop's AST.
    if matches!(
        regexp,
        Node::MatchLastLineNode { .. } | Node::InterpolatedMatchLastLineNode { .. }
    ) {
        return wrap(regexp);
    }
    let mut ancestors = cx
        .ancestors()
        .filter(|node| node.as_arguments_node().is_none());
    let Some(mut node) = ancestors.next() else {
        return wrap(regexp);
    };
    if node.as_defined_node().is_some() {
        return Target::Error;
    }
    if node.as_super_node().is_some() || node.as_yield_node().is_some() {
        return Target::Call(node);
    }
    // `/re/ =~ x` is a `match_with_lvasgn`, not a `send`.
    if node.as_call_node().is_none()
        || !ast::is_send_parent(node, regexp) && !is_safe_navigation(node)
    {
        return wrap(node);
    }
    // `method_chain_to_regexp_receiver?` of a node whose parent has `receiver`.
    let chained = |receiver: Option<Node<'pr>>| {
        receiver
            .and_then(|receiver| receiver.as_call_node()?.receiver())
            .is_some_and(|receiver| ast::same_node(&receiver, regexp))
    };
    loop {
        let call = node.as_call_node().unwrap();
        let takes_regexp = !call.is_safe_navigation()
            && ast::call_arguments(&call).first().is_some_and(|argument| {
                matches!(
                    argument,
                    Node::RegularExpressionNode { .. }
                        | Node::InterpolatedRegularExpressionNode { .. }
                )
            });
        if takes_regexp {
            return Target::Call(node);
        }
        // The literal block is the call's parent in RuboCop's AST.
        let block = call.block().and_then(|block| block.as_block_node());
        if block.is_some() && !chained(call.receiver()) {
            return Target::Call(node);
        }
        let parent = ancestors
            .next()
            .and_then(|parent| Some((parent, parent.as_call_node()?)));
        match parent {
            Some((parent, outer))
                if call.receiver().is_some() && ast::is_send_parent(parent, node)
                    || chained(outer.receiver()) =>
            {
                node = parent;
            }
            _ => match block {
                None => return Target::Call(node),
                Some(block)
                    if block
                        .parameters()
                        .is_some_and(|p| p.as_block_parameters_node().is_some()) =>
                {
                    return Target::Error;
                }
                Some(block) => return Target::Block(block.location().end_offset()),
            },
        }
    }
}

fn is_safe_navigation(node: &Node<'_>) -> bool {
    node.as_call_node()
        .is_some_and(|call| call.is_safe_navigation())
}

#[cfg(test)]
mod tests {
    //! Offense and no-offense examples are ported from RuboCop's
    //! `spec/rubocop/cop/lint/ambiguous_regexp_literal_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).

    use super::*;
    use crate::pipeline::lint_str;

    fn offenses(source: &str) -> Vec<Offense> {
        let parsed = ruby_prism::parse(source.as_bytes());
        assert!(
            parsed.errors().next().is_none(),
            "fixture must parse: {source:?}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Lint/AmbiguousRegexpLiteral")
            .collect()
    }

    fn positions(source: &str) -> Vec<(u32, u32)> {
        offenses(source).iter().map(|o| (o.line, o.col)).collect()
    }

    #[test]
    fn flags_single_regexp_argument_with_message() {
        let found = offenses("p /pattern/\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 3));
        assert_eq!(
            found[0].message,
            "Ambiguous regexp literal. Parenthesize the method arguments if it's surely a \
             regexp literal, or add a whitespace to the right of the `/` if it should be a \
             division."
        );
    }

    #[test]
    fn flags_regexp_first_argument_shapes() {
        for source in [
            "p /pattern/, foo\n",
            "p /pattern/.do_something\n",
            "p /pattern/.do_something(42)\n",
            "p /pattern/.do_something.do_something\n",
            "p /pattern/, foo do |arg|\nend\n",
            "p /pat#{tern}/\n",
            "p /pattern/i\n",
        ] {
            assert_eq!(positions(source), vec![(1, 3)], "should flag {source:?}");
        }
    }

    #[test]
    fn flags_regexp_in_nested_structure() {
        let source =
            "class MyTest\n  test '#foo' do\n    assert_match /expected/, actual\n  end\nend\n";
        assert_eq!(positions(source), vec![(3, 18)]);
    }

    #[test]
    fn flags_regexp_argument_of_receiverless_call_in_chain() {
        assert_eq!(
            positions("expect('RuboCop').to(match /Cop/)\n"),
            vec![(1, 28)]
        );
        assert_eq!(
            positions("expect('RuboCop').to match /Robo/\n"),
            vec![(1, 28)]
        );
        assert_eq!(positions("puts line.grep /pattern/\n"), vec![(1, 16)]);
    }

    #[test]
    fn flags_each_nested_call() {
        assert_eq!(
            positions("p /pattern/ do\n  p /pattern/\nend\n"),
            vec![(1, 3), (2, 5)]
        );
    }

    #[test]
    fn flags_match_without_parentheses() {
        assert_eq!(
            positions("assert /some pattern/ =~ some_string\n"),
            vec![(1, 8)]
        );
    }

    #[test]
    fn ignores_unambiguous_regexps_and_divisions() {
        for source in [
            "p(/pattern/)\n",
            "assert(/some pattern/ =~ some_string)\n",
            "assert(/some pattern/) =~ some_string\n",
            "x = 4\nx /2\n",
            "a / b\n",
            "a/b\n",
            "foo / 2\n",
            "p x, /pattern/\n",
            "x = /pattern/\n",
            "foo.bar(/a/, /b/)\n",
            "foo /= 2\n",
        ] {
            assert!(offenses(source).is_empty(), "should not flag {source:?}");
        }
    }

    #[test]
    fn rubocop_corrections() {
        for (source, corrected) in [
            ("p /x/, foo do |a|\nend", "p(/x/, foo) do |a|\nend"),
            ("assert /x/ =~ s", "assert (/x/ =~ s)"),
            ("super /x/", "super(/x/)"),
            ("not /x/", "not (/x/)"),
            ("foo /x/ ? a : b", "foo (/x/) ? a : b"),
            ("foo /x/ && y", "foo (/x/ && y)"),
            ("foo /x/ + 1", "foo(/x/ + 1)"),
            ("foo&.bar /x/", "foo&.bar(/x/)"),
            ("foo /x/.a.b { |q| q }", "foo(/x/.a.b { |q| q })"),
            ("foo   /x/.a", "foo(  /x/.a)"),
            ("foo /x/.a = 1", "foo(/x/.a = 1)"),
        ] {
            crate::cops::testing::assert_correction(&AmbiguousRegexpLiteral, source, corrected);
        }
    }
}
