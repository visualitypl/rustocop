//! `Style/UnlessElse` — put the positive branch first.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct UnlessElse;
impl Cop for UnlessElse {
    fn name(&self) -> &'static str {
        "Style/UnlessElse"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_unless_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(n) = node.as_unless_node() else {
            return;
        };
        let Some(e) = n.else_clause() else { return };
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(node.location()),
            message: "Do not use `unless` with `else`. Rewrite these with the positive case first."
                .into(),
            correction: cx
                .corrections_requested()
                .then(|| correct(&n, &e, cx, file))
                .flatten(),
        });
    }
}
/// RuboCop's corrector: `if`, with the branches swapped. It leaves an
/// `unless` inside another one with an `else` to the next pass.
fn correct(
    n: &ruby_prism::UnlessNode<'_>,
    e: &ruby_prism::ElseNode<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Correction> {
    if cx.ancestors().any(|a| {
        a.as_unless_node()
            .is_some_and(|u| u.else_clause().is_some())
    }) {
        return None;
    }
    let mut start = n
        .then_keyword_loc()
        .map_or(n.predicate().location().end_offset(), |l| l.end_offset());
    if n.then_keyword_loc().is_none() {
        // Parser takes a `;` after the condition for a `then`.
        let rest = file.bytes[start..].trim_ascii_start();
        if rest.starts_with(b";") {
            start = file.bytes.len() - rest.len() + 1;
        }
    }
    let other = e.else_keyword_loc();
    let body = start..other.start_offset();
    let other = other.end_offset()..n.end_keyword_loc()?.start_offset();
    let source = |range: &std::ops::Range<usize>| {
        std::str::from_utf8(&file.bytes[range.clone()])
            .ok()
            .map(str::to_owned)
    };
    let keyword = n.keyword_loc();
    let (body_source, other_source) = (source(&body)?, source(&other)?);
    Correction::from_edits(
        &file.bytes,
        vec![
            (
                keyword.start_offset()..keyword.end_offset(),
                "if".to_owned(),
            ),
            (body, other_source),
            (other, body_source),
        ],
    )
}

#[cfg(test)]
mod tests {
    //! RuboCop unless_else_spec.rb examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    #[test]
    fn all_pinned_diagnostics_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/unless_else_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 5);
        for c in cases {
            let source = c["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/UnlessElse")
                .collect();
            assert_eq!(
                serde_json::json!(found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>()),
                c["positions"],
                "{c}"
            );
            assert_eq!(
                serde_json::json!(found.iter().map(|o| &o.message).collect::<Vec<_>>()),
                c["messages"],
                "{c}"
            );
            if let Some(after) = c["correction"].as_str() {
                assert_correction(&UnlessElse, source, after);
            }
        }
    }
    #[test]
    fn canonical_then_inline_comments_empty_and_source_envelopes() {
        for (before, after) in [
            ("unless x then a else b end", "if x then b else a end"),
            ("unless x; a; else b; end", "if x; b; else a; end"),
            ("unless x\nelse\n b\nend", "if x\n b\nelse\nend"),
            ("unless x\n a\nelse\nend", "if x\nelse\n a\nend"),
            (
                "\u{feff}# coding: utf-8\r\nunless x # A\r\n \"é\"\r\nelse # B\r\n :b\r\nend\r\np __LINE__\r\n__END__\r\npayload\x00\r\n",
                "\u{feff}# coding: utf-8\r\nif x # B\r\n :b\r\nelse # A\r\n \"é\"\r\nend\r\np __LINE__\r\n__END__\r\npayload\x00\r\n",
            ),
        ] {
            assert_correction(&UnlessElse, before, after);
        }
    }
    #[test]
    fn lookalikes_and_empty_branches() {
        for s in [
            "x unless ready",
            "unless ready; work; end",
            "if ready; a; else b; end",
            "'unless ready; else; end'",
            "# unless ready\n",
        ] {
            assert!(correction_offenses(&UnlessElse, s).is_empty(), "{s}");
        }
        assert_correction(&UnlessElse, "unless x\nelse\nend", "if x\nelse\nend");
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "unless a\n  unless b\n    c\n  else\n    d\n  end\nelse\n  <<~X\n    e\n  X\nend\n",
                "if a\n  <<~X\n    e\n  X\nelse\n  if b\n    d\n  else\n    c\n  end\nend\n",
            ),
            (
                "unless a ; # one\n  x = 1\nelse\n  x = 2\nend\n",
                "if a ;\n  x = 2\nelse # one\n  x = 1\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::UnlessElse, before),
                after,
                "{before}"
            );
        }
    }
}
