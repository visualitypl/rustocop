//! `Style/CombinableDefined` — redundant immediate namespaces in defined? chains.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
use std::collections::HashSet;
pub struct CombinableDefined;
/// `remove_term`: the first redundant term, with its operator.
fn removal(
    and: &ruby_prism::AndNode<'_>,
    term: usize,
    file: &SourceFile,
) -> Option<std::ops::Range<usize>> {
    let (left, right) = (and.left(), and.right());
    let operator = and.operator_loc();
    let start = |n: &Node<'_>| n.location().start_offset();
    let (from, to) = if right.as_defined_node().is_some() && start(&right) == term {
        (operator.start_offset() - 1, right.location().end_offset())
    } else if left.as_defined_node().is_some() && start(&left) == term {
        (term, operator.end_offset())
    } else {
        let inside = if term < operator.start_offset() {
            left
        } else {
            right
        };
        return removal(&inside.as_and_node()?, term, file);
    };
    Some(from..super::correction::spaces_end(&file.bytes, to))
}
impl Cop for CombinableDefined {
    fn name(&self) -> &'static str {
        "Style/CombinableDefined"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_and_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(and) = node.as_and_node() else {
            return;
        };
        let mut terms = Vec::new();
        if !and_terms(node, &mut terms) {
            return;
        }
        let subjects: Vec<_> = terms
            .iter()
            .map(|n| (n, n.as_defined_node().unwrap().value()))
            .filter(|(_, n)| {
                ast::is_const(n)
                    || n.as_call_node().is_some() && ast::negated_numeric_literal(n).is_none()
            })
            .collect();
        let namespaces: HashSet<_> = subjects
            .iter()
            .filter_map(|(_, subject)| namespace(subject))
            .map(|n| ast::fingerprint_for_detection(&n, file))
            .collect();
        let Some((term, _)) = subjects.iter().find(|(_, subject)| {
            namespaces.contains(&ast::fingerprint_for_detection(subject, file))
        }) else {
            return;
        };
        let loc = node.location();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(loc.end_offset() - 1),
            message: "Combine nested `defined?` calls.".into(),
            // The other redundant terms wait for the next pass: RuboCop adds one
            // offense at a node.
            correction: cx
                .corrections_requested()
                .then(|| {
                    Some(Correction {
                        range: removal(&and, term.location().start_offset(), file)?,
                        replacement: String::new(),
                    })
                })
                .flatten(),
        });
    }
}
fn and_terms<'pr>(node: &Node<'pr>, out: &mut Vec<Node<'pr>>) -> bool {
    struct Terms<'a, 'pr> {
        out: &'a mut Vec<Node<'pr>>,
        and_stack: Vec<bool>,
        valid: bool,
    }
    impl<'pr> crate::cops::walk::NodeVisitor<'pr> for Terms<'_, 'pr> {
        fn enter(&mut self, node: Node<'pr>) {
            let is_and = node.as_and_node().is_some();
            if self.and_stack.last() == Some(&true) && !is_and {
                if let Some(n) = node.as_defined_node() {
                    self.out.push(n.as_node());
                } else {
                    self.valid = false;
                }
            }
            self.and_stack.push(is_and);
        }
        fn leave(&mut self) {
            self.and_stack.pop();
        }
    }
    let mut terms = Terms {
        out,
        and_stack: Vec::new(),
        valid: true,
    };
    crate::cops::walk::walk(&mut terms, node);
    terms.valid
}
fn namespace<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
    if let Some(n) = node.as_constant_path_node() {
        n.parent()
    } else {
        node.as_call_node().and_then(|n| n.receiver())
    }
}

#[cfg(test)]
mod tests {
    //! Ported/adapted RuboCop style/combinable_defined_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::correction_offenses;
    #[test]
    fn removes_every_redundant_term() {
        for (before, after) in [
            ("defined?(Foo) && defined?(Foo::Bar)", "defined?(Foo::Bar)"),
            ("defined?(Foo::Bar) and defined?(Foo)", "defined?(Foo::Bar)"),
            (
                "defined?(::Foo) && defined?(::Foo::Bar)",
                "defined?(::Foo::Bar)",
            ),
            (
                "defined?(Foo) && defined?(Foo::Bar) and defined?(Foo::Bar::Baz)",
                "defined?(Foo::Bar::Baz)",
            ),
            (
                "defined?(Foo) && defined?(Foo::Bar) and defined?(Foo::Quux)",
                "defined?(Foo::Bar) and defined?(Foo::Quux)",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&CombinableDefined, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn nested_conjunctions_inside_subjects_participate_in_the_upstream_term_filter() {
        let s = "defined?(foo(a && b)) && defined?(foo(a && b).bar)";
        assert!(correction_offenses(&CombinableDefined, s).is_empty());
    }
    #[test]
    fn namespace_shape_and_non_defined_terms_are_not_conflated() {
        for s in [
            "defined?(Foo)",
            "defined?(Foo) && defined?(::Foo)",
            "defined?(Foo) && defined?(Foo::Bar::Baz)",
            "defined?(Foo::Bar) && defined?(Foo::Baz)",
            "defined?(Foo) && !defined?(Foo::Bar)",
            "defined?(Foo) && other && defined?(Foo::Bar)",
            "foo=1; defined?(foo) && defined?(foo.bar)",
        ] {
            assert!(correction_offenses(&CombinableDefined, s).is_empty(), "{s}");
        }
    }
}
