//! `Style/UnlessLogicalOperators` — mixed logical operators in unless
//! conditions (`forbid_mixed_logical_operators`, the default), or any
//! (`forbid_logical_operators`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Default)]
pub struct UnlessLogicalOperators {
    forbid_all: bool,
}
impl Cop for UnlessLogicalOperators {
    fn name(&self) -> &'static str {
        "Style/UnlessLogicalOperators"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["forbid_mixed_logical_operators", "forbid_logical_operators"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(UnlessLogicalOperators {
            forbid_all: values
                .choice("enforced_style")
                .map_or(self.forbid_all, |style| style == "forbid_logical_operators"),
        }))
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_unless_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(unless) = node.as_unless_node() else {
            return;
        };
        let condition = unless.predicate();
        if self.forbid_all {
            // `logical_operator?`: the condition is `and` or `or` itself.
            if matches!(condition, Node::AndNode { .. } | Node::OrNode { .. }) {
                let loc = node.location();
                let (line, col) = file.line_col(loc.start_offset());
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    line,
                    col,
                    end_line: file.last_line_of(loc),
                    message: "Do not use any logical operator in an `unless`.".into(),
                    correction: None,
                });
            }
            return;
        }
        let mut operators = Operators::default();
        crate::cops::walk::walk(&mut operators, &condition);
        let mixed_types = (condition.as_and_node().is_some() && operators.or != 0)
            || (condition.as_or_node().is_some() && operators.and != 0);
        if !mixed_types && operators.and != 3 && operators.or != 3 {
            return;
        }
        let loc = node.location();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(loc),
            message: "Do not use mixed logical operators in an `unless`.".into(),
            correction: None,
        });
    }
}

// One traversal of the predicate, never the unless body. RuboCop checks mixed
// AND/OR kinds only beneath a logical root, but mixed spellings at any depth.
#[derive(Default)]
struct Operators {
    and: u8,
    or: u8,
}
impl<'pr> crate::cops::walk::NodeVisitor<'pr> for Operators {
    fn enter(&mut self, node: Node<'pr>) {
        if let Some(n) = node.as_and_node() {
            self.and |= if n.operator_loc().as_slice() == b"&&" {
                1
            } else {
                2
            };
        } else if let Some(n) = node.as_or_node() {
            self.or |= if n.operator_loc().as_slice() == b"||" {
                1
            } else {
                2
            };
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/unless_logical_operators_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(source: &str) -> Vec<Offense> {
        let registry = crate::cops::Registry::new();
        let config = crate::config::ResolvedConfig::default();
        let active = crate::cops::select_active(
            &registry,
            &config,
            &["Style/UnlessLogicalOperators".into()],
            &[],
        );
        let result = crate::pipeline::lint_one(
            std::path::Path::new("a.rb"),
            std::path::Path::new("a.rb"),
            Some(source.as_bytes()),
            &active,
            &config,
        );
        assert!(
            result.errors.is_empty() && result.internal_errors.is_empty(),
            "{result:?}"
        );
        result.result.offenses
    }
    #[test]
    fn flags_all_mixed_operator_spellings() {
        for condition in [
            "a && b || c",
            "a || b && c",
            "a && b and c",
            "a and b && c",
            "a && b or c",
            "a or b && c",
            "a || b or c",
            "a or b || c",
            "a || b and c",
            "a and b || c",
            "a || (b && c) || d",
        ] {
            let s = format!("# condition\n  return unless {condition}\n");
            let o = offenses(&s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (2, 3));
            assert_eq!(
                o[0].message,
                "Do not use mixed logical operators in an `unless`."
            );
            assert!(o[0].correction.is_none());
        }
    }
    #[test]
    fn respects_condition_root_grouping_and_never_checks_the_body() {
        for s in [
            "work unless (a || b && c)",
            "work unless test(a || b && c)",
            "work unless (assigned = a || b && c)",
            "unless test; a || b && c; end",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        // Mixed spellings are checked at any predicate depth, even when mixed
        // AND/OR kinds alone would be accepted under a grouped/call root.
        for s in [
            "work unless (a && b and c)",
            "work unless test((a && b and c))",
            "unless a || test(b && c); work; end",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }

    #[test]
    fn accepts_homogeneous_conditions_and_other_contexts() {
        for s in [
            "return unless a && b && c",
            "return unless a || b || c",
            "return unless a and b and c",
            "return unless a or b or c",
            "return unless a?",
            "return if a || b && c || d",
            "def condition?; a or b && c || d; end",
            "unless condition; includes_or_in_the_name; foo || bar; end",
            "unless condition; includes_and_in_the_name; foo && bar; end",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }

    #[test]
    fn forbid_logical_operators_style() {
        let cop = UnlessLogicalOperators { forbid_all: true };
        let found = |source: &str| crate::pipeline::lint_str_with(&[&cop], source).len();
        assert_eq!(found("return unless a && b\n"), 1);
        assert_eq!(found("return unless a\n"), 0);
        assert_eq!(found("return unless (a || b)\n"), 0);
    }
}
