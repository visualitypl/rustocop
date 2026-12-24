//! `Style/AmbiguousEndlessMethodDefinition` — clarify outer low-precedence operations.
use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
pub struct AmbiguousEndlessMethodDefinition;
impl Cop for AmbiguousEndlessMethodDefinition {
    fn name(&self) -> &'static str {
        "Style/AmbiguousEndlessMethodDefinition"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_def_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(definition) = node.as_def_node() else {
            return;
        };
        if definition.equal_loc().is_none() {
            return;
        }
        // Prism's conditional/loop body has a transparent StatementsNode.
        // Parentheses, calls (including visibility sends), and other expressions
        // are real boundaries, not ancestors to search past.
        let Some(operation) = cx.ancestors().find(|n| n.as_statements_node().is_none()) else {
            return;
        };
        let Some(keyword) = outer_keyword(operation, node) else {
            return;
        };
        let location = operation.location();
        let (line, col) = file.line_col(location.start_offset());
        let correction = cx
            .corrections_requested()
            .then(|| super::correction::endless_to_multiline(&definition, file))
            .flatten();
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Avoid using `{}` statements with endless methods.",
                String::from_utf8_lossy(keyword.as_slice())
            ),
            line,
            col,
            end_line: file.last_line_of(location),
            correction,
        });
    }
}
/// Match only the direct definition operand/body, never a definition in the
/// predicate or the right operand of a boolean operation.
fn outer_keyword<'pr>(
    operation: &Node<'pr>,
    definition: &Node<'pr>,
) -> Option<ruby_prism::Location<'pr>> {
    let start = definition.location().start_offset();
    let keyword = match operation {
        Node::AndNode { .. } => {
            let n = operation.as_and_node()?;
            if n.left().location().start_offset() != start {
                return None;
            }
            n.operator_loc()
        }
        Node::OrNode { .. } => {
            let n = operation.as_or_node()?;
            if n.left().location().start_offset() != start {
                return None;
            }
            n.operator_loc()
        }
        Node::IfNode { .. } => operation.as_if_node()?.if_keyword_loc()?,
        Node::UnlessNode { .. } => operation.as_unless_node()?.keyword_loc(),
        Node::WhileNode { .. } => operation.as_while_node()?.keyword_loc(),
        Node::UntilNode { .. } => operation.as_until_node()?.keyword_loc(),
        _ => return None,
    };
    (keyword.start_offset() > start
        && matches!(
            keyword.as_slice(),
            b"and" | b"or" | b"if" | b"unless" | b"while" | b"until"
        ))
    .then_some(keyword)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/ambiguous_endless_method_definition_spec.rb.
    //! MIT License, Copyright (c) 2012-26 Bozhidar Batsov.
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/AmbiguousEndlessMethodDefinition")
            .collect()
    }
    #[test]
    fn pinned_six_operators_ordinary_and_singleton_corrections() {
        for keyword in ["and", "or", "if", "unless", "while", "until"] {
            for receiver in ["", "self."] {
                let source = format!("def {receiver}foo = true {keyword} bar\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 1, 1));
                assert_eq!(
                    found[0].message,
                    format!("Avoid using `{keyword}` statements with endless methods.")
                );
                assert!(found[0].correction.is_none());
                assert_correction(
                    &AmbiguousEndlessMethodDefinition,
                    &source,
                    &format!("def {receiver}foo\n  true\nend {keyword} bar\n"),
                );
            }
        }
    }
    #[test]
    fn rewrites_the_definition_only() {
        for (before, after) in [
            (
                "class C\n  def self.[](key) = (key.fetch(:a) rescue :fallback) and effect\nend\n",
                "class C\n  def self.[](key)\n    (key.fetch(:a) rescue :fallback)\n  end and effect\nend\n",
            ),
            (
                "def f(x = 1, key: 2, &block) = [x, key, block] if test # retain\n",
                "def f(x = 1, key: 2, &block)\n  [x, key, block]\nend if test # retain\n",
            ),
            (
                "def self.+(x) = \"café #{x}\" or effect\n",
                "def self.+(x)\n  \"café #{x}\"\nend or effect\n",
            ),
            (
                "    def f = true and effect; def f = true and effect; def f = true and effect\n",
                "    def f\n      true\n    end and effect; def f\n                               true\n                             end and effect; def f\n                                                        true\n                                                      end and effect\n",
            ),
            (
                "def f = risky and effect rescue fallback\n",
                "def f\n  risky\nend and effect rescue fallback\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&AmbiguousEndlessMethodDefinition, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn multiple_findings_use_main_parse_and_local_edits() {
        let source = "def f = true and effect\n".repeat(2000);
        let found = offenses(&source);
        assert_eq!(found.len(), 2000);
        assert!(found.iter().all(|o| o.correction.is_none()));
        let found =
            crate::cops::testing::correction_offenses(&AmbiguousEndlessMethodDefinition, &source);
        assert_eq!(found.len(), 2000);
        let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
        assert_eq!(
            applied.bytes,
            "def f\n  true\nend and effect\n".repeat(2000).as_bytes()
        );
    }
    #[test]
    fn exact_indented_position_and_ruby_applicability() {
        let found = offenses("module C\n  def foo = true if bar\nend\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 2));
        assert_eq!(
            found[0].message,
            "Avoid using `if` statements with endless methods."
        );
        let versions = AmbiguousEndlessMethodDefinition.ruby_versions();
        assert!(!versions.supports(crate::cops::policy::RubyVersion(2, 7)));
        assert!(versions.supports(crate::cops::policy::RubyVersion(3, 0)));
        assert!(versions.supports(crate::cops::policy::DEFAULT_RUBY_VERSION));
    }
    #[test]
    fn pinned_unambiguous_forms() {
        for keyword in ["and", "or", "if", "unless", "while", "until"] {
            for source in [
                format!("def foo\nend {keyword} bar\n"),
                format!("def foo = (true {keyword} bar)\n"),
                format!("(def foo = true) {keyword} bar\n"),
            ] {
                assert!(offenses(&source).is_empty(), "{source}");
            }
            if !["and", "or"].contains(&keyword) {
                let source = format!("{keyword} bar\n  def foo = true\nend\n");
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
        for source in [
            "def foo\nend\n",
            "def foo = true && bar",
            "def foo = true || bar",
            "def foo = true rescue false",
            "def foo = true rescue false and effect",
            "private def foo = true if bar",
            "if (def foo = true); bar; end",
            "while (def foo = true); break; end",
            "bar and def foo = true",
            "bar or def foo = true",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
