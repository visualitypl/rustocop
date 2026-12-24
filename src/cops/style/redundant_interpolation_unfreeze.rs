//! `Style/RedundantInterpolationUnfreeze` — Ruby >=3.0 (fixed target 3.4).
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct RedundantInterpolationUnfreeze;
impl Cop for RedundantInterpolationUnfreeze {
    fn name(&self) -> &'static str {
        "Style/RedundantInterpolationUnfreeze"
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
        let Some((string, new)) = unfreeze(node) else {
            return;
        };
        let call = node.as_call_node().unwrap();
        let Some(selector) = call.message_loc() else {
            return;
        };
        let start = if new {
            node.location().start_offset()
        } else {
            selector.start_offset()
        };
        let (line, col) = file.line_col(start);
        // Upstream removes what surrounds the string. A block stays.
        let deleted = [
            node.location().start_offset()..string.location().start_offset(),
            string.location().end_offset()..ast::source_end(node),
        ];
        let correction = super::correction::combine(
            file,
            deleted
                .into_iter()
                .filter(|range| !range.is_empty())
                .map(|range| Correction {
                    range,
                    replacement: String::new(),
                })
                .collect(),
        );
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Don't unfreeze interpolated strings as they are already unfrozen.".into(),
            line,
            col,
            end_line: file.line_of(selector.end_offset().saturating_sub(1)),
            correction,
        });
    }
}
/// Exact pinned matcher, intentionally excluding ::String and argument-bearing dup.
fn unfreeze<'pr>(n: &Node<'pr>) -> Option<(Node<'pr>, bool)> {
    let call = n.as_call_node()?;
    if call.is_safe_navigation() {
        return None;
    }
    let receiver = call.receiver()?;
    let mut args = ast::call_arguments(&call);
    let new = call.name().as_slice() == b"new"
        && receiver
            .as_constant_read_node()
            .is_some_and(|c| c.name().as_slice() == b"String");
    let string = if new {
        if args.len() != 1 {
            return None;
        }
        args.pop()?
    } else {
        if !matches!(call.name().as_slice(), b"+@" | b"dup") || !args.is_empty() {
            return None;
        }
        receiver
    };
    let s = string.as_interpolated_string_node()?;
    // Implicit concatenation alone is not interpolation.
    if !s.parts().iter().any(|p| {
        p.as_embedded_statements_node().is_some()
            || p.as_embedded_variable_node().is_some_and(|e| {
                matches!(
                    e.variable(),
                    Node::InstanceVariableReadNode { .. }
                        | Node::ClassVariableReadNode { .. }
                        | Node::GlobalVariableReadNode { .. }
                )
            })
            || p.as_interpolated_string_node().is_some()
    }) {
        return None;
    }
    Some((string, new))
}

#[cfg(test)]
mod tests {
    //! RuboCop redundant_interpolation_unfreeze_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == RedundantInterpolationUnfreeze.name())
            .collect()
    }
    #[test]
    fn pinned_positions_and_message() {
        for (s, col) in [
            (r##"+"#{foo} bar""##, 1),
            (r##""#{foo} bar".+@"##, 14),
            (r##""#{foo} bar".dup"##, 14),
            ("foo(+<<~MSG)\n  foo #{bar}\n  baz\nMSG\n", 5),
            ("foo(<<~MSG.dup)\n  foo #{bar}\n  baz\nMSG\n", 12),
            (r##"+"#$var""##, 1),
            (r##"+"#@var""##, 1),
            (r##"+"#@@var""##, 1),
            (r##"String.new("#{1}")"##, 1),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, col), "{s}");
            assert_eq!(
                o[0].message,
                "Don't unfreeze interpolated strings as they are already unfrozen."
            );
        }
    }
    #[test]
    fn pinned_and_semantic_lookalikes() {
        for s in [
            "foo(+<<~'MSG')\n  foo #{bar}\nMSG\n",
            "\"foo\".dup",
            "local.dup",
            r##""#{foo} bar".dup(baz)"##,
            "+'foo' \\\n'bar'",
            "dup",
            r##"String.new("#{1}", encoding: Encoding::US_ASCII)"##,
            r##"::String.new("#{1}")"##,
            r##"Other::String.new("#{1}")"##,
            "`#{foo}`.dup",
            "%W[#{foo}].dup",
            r##""#{foo}"&.dup"##,
            r##"String&.new("#{1}")"##,
            r##"+"#$1""##,
            r##"+"#$+""##,
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn pinned_corrections() {
        for (before, after, count) in [
            (r##"+"#{foo} bar""##, r##""#{foo} bar""##, 1),
            (r##""#{foo} bar".+@"##, r##""#{foo} bar""##, 1),
            (r##""#{foo} bar".dup"##, r##""#{foo} bar""##, 1),
            (
                "foo(+<<~MSG)\n  foo #{bar}\n  baz\nMSG\n",
                "foo(<<~MSG)\n  foo #{bar}\n  baz\nMSG\n",
                1,
            ),
            (r##"+"#$var""##, r##""#$var""##, 1),
            (r##"+"#@var""##, r##""#@var""##, 1),
            (r##"+"#@@var""##, r##""#@@var""##, 1),
            (
                "foo(<<~MSG.dup)\n  foo #{bar}\n  baz\nMSG\n",
                "foo(<<~MSG)\n  foo #{bar}\n  baz\nMSG\n",
                1,
            ),
            (
                r##"+"#{String.new("#{foo}")} #{"#{bar}".dup}""##,
                r##""#{"#{foo}"} #{"#{bar}"}""##,
                3,
            ),
        ] {
            let o = correction_offenses(&RedundantInterpolationUnfreeze, before);
            assert_eq!(o.len(), count, "{before}");
            assert_correction(&RedundantInterpolationUnfreeze, before, after);
        }
    }
    #[test]
    fn closed_heredoc_header_keeps_deferred_body_and_sibling_ownership() {
        for (before, after) in [
            ("p(+<<~MSG)\n  #{1}\nMSG\n", "p(<<~MSG)\n  #{1}\nMSG\n"),
            ("p(<<~MSG.dup)\n  #{1}\nMSG\n", "p(<<~MSG)\n  #{1}\nMSG\n"),
            (
                "p(String.new(<<~MSG), <<~OTHER)\n  #{1}\nMSG\n  other\nOTHER\n",
                "p(<<~MSG, <<~OTHER)\n  #{1}\nMSG\n  other\nOTHER\n",
            ),
        ] {
            assert_correction(&RedundantInterpolationUnfreeze, before, after);
        }
    }
}
