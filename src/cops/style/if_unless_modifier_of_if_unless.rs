//! `Style/IfUnlessModifierOfIfUnless` — modifiers on conditional bodies.
use crate::{
    cops::{Cop, NodeContext},
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{Location, Node};
pub struct IfUnlessModifierOfIfUnless;
impl Cop for IfUnlessModifierOfIfUnless {
    fn name(&self) -> &'static str {
        "Style/IfUnlessModifierOfIfUnless"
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
        let Some((keyword, _, _)) = candidate(node) else {
            return;
        };
        let (line, col) = file.line_col(keyword.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Avoid modifier `{}` after another conditional.",
                std::str::from_utf8(keyword.as_slice()).unwrap()
            ),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| correction(node, file))
                .flatten(),
        });
    }
}
fn candidate<'pr>(node: &Node<'pr>) -> Option<(Location<'pr>, Node<'pr>, Node<'pr>)> {
    let (keyword, predicate, statements) = if let Some(n) = node.as_if_node() {
        if n.end_keyword_loc().is_some() {
            return None;
        }
        (n.if_keyword_loc()?, n.predicate(), n.statements()?)
    } else {
        let n = node.as_unless_node()?;
        if n.end_keyword_loc().is_some() {
            return None;
        }
        (n.keyword_loc(), n.predicate(), n.statements()?)
    };
    if statements.body().len() != 1 {
        return None;
    }
    let body = statements.body().iter().next()?;
    (body.as_if_node().is_some() || body.as_unless_node().is_some())
        .then_some((keyword, predicate, body))
}
/// RuboCop's corrections of a chain of modifiers, which it makes together:
/// each offense of the chain has the edit of all of them.
fn correction(node: &Node<'_>, file: &SourceFile) -> Option<Correction> {
    let (keyword, condition, body) = candidate(node)?;
    let source = |bytes| std::str::from_utf8(bytes).ok();
    let (start, end) = (body.location().start_offset(), body.location().end_offset());
    let header = format!(
        "{} {}\n",
        source(keyword.as_slice())?,
        source(condition.location().as_slice())?
    );
    let edits = vec![
        Edit::Before(start..end, header),
        Edit::After(start..end, "\nend".into()),
        Edit::Replace(end..condition.location().end_offset(), String::new()),
    ];
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/if_unless_modifier_of_if_unless_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    fn found(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source}"
        );
        correction_offenses(&IfUnlessModifierOfIfUnless, source)
    }
    #[test]
    fn normal_nested_guards_and_parenthesized_bodies_are_not_modifiers_of_conditionals() {
        for source in [
            "if outer\n if inner\n work\n end\nend\n",
            "if outer\n work if inner\nend\n",
            "(a ? b : c) if guard\n",
            "begin; if a; b; end; end unless guard\n",
            "work if ready\n",
            "a ? b : (c if ready)\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn canonical_expansion_preserves_bom_crlf_literal_and_unread_payload_bytes() {
        assert_correction(
            &IfUnlessModifierOfIfUnless,
            "\u{feff}# encoding: UTF-8\r\na ? \"é\\nvalue\" : :none unless guard\r\n__END__\r\nraw payload\r\n",
            "\u{feff}# encoding: UTF-8\r\nunless guard\na ? \"é\\nvalue\" : :none\nend\r\n__END__\r\nraw payload\r\n",
        );
        assert_correction(
            &IfUnlessModifierOfIfUnless,
            "(a ? b : c if ready)\n",
            "(if ready\na ? b : c\nend)\n",
        );
        assert_correction(
            &IfUnlessModifierOfIfUnless,
            "begin\n if a\n  work\n elsif b\n  more\n else\n  fallback\n end unless guard\nrescue\n recover\nensure\n cleanup\nend\n",
            "begin\n unless guard\nif a\n  work\n elsif b\n  more\n else\n  fallback\n end\nend\nrescue\n recover\nensure\n cleanup\nend\n",
        );
    }
    #[test]
    fn all_pinned_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/if_unless_modifier_of_if_unless_pinned.json"
        ))
        .unwrap();
        assert_eq!(
            cases.iter().filter(|c| c["correction"].is_string()).count(),
            5
        );
        for c in cases {
            if let Some(after) = c["correction"].as_str() {
                crate::cops::testing::assert_correction(
                    &IfUnlessModifierOfIfUnless,
                    c["source"].as_str().unwrap(),
                    after,
                );
            }
        }
    }
    #[test]
    fn all_pinned_diagnostics() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/if_unless_modifier_of_if_unless_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 7);
        for c in cases {
            let found: Vec<_> = crate::pipeline::lint_str(c["source"].as_str().unwrap())
                .into_iter()
                .filter(|o| o.cop == IfUnlessModifierOfIfUnless.name())
                .collect();
            assert_eq!(
                serde_json::json!(found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>()),
                c["positions"],
                "spec {}",
                c["spec_line"]
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                c["messages"],
                "spec {}",
                c["spec_line"]
            );
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            ("a ? b : c if d # e\n", "if d\na ? b : c\nend # e\n"),
            (
                "if a # b\n  c\nelse\n  <<~X\n    d\n  X\nend if e\n",
                "if e\nif a # b\n  c\nelse\n  <<~X\n    d\n  X\nend\nend\n",
            ),
            (
                "if a\n  b = 1\nend if b\n",
                "if b\nif a\n  b = 1\nend\nend\n",
            ),
            (
                "if a\n  b\nend if c unless d\n",
                "unless d\nif c\nif a\n  b\nend\nend\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::IfUnlessModifierOfIfUnless, before),
                after,
                "{before}"
            );
        }
    }
}
