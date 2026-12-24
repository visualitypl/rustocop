//! `Style/MultilineInPatternThen` — omit unnecessary multiline pattern delimiters.
use super::correction::spaces_start;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct MultilineInPatternThen;
impl Cop for MultilineInPatternThen {
    fn name(&self) -> &'static str {
        "Style/MultilineInPatternThen"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_in_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(n) = node.as_in_node() else { return };
        let Some(then) = n.then_loc() else { return };
        let pattern = super::in_pattern_then::pattern(&n);
        if file.line_of(pattern.location().start_offset()) != file.last_line_of(pattern.location())
            || n.statements().is_some_and(|b| {
                file.line_of(n.in_loc().start_offset()) == file.line_of(b.location().start_offset())
            })
            || super::multiline_if_then::ends_with_open_range(&pattern)
        {
            return;
        }
        let (line, col) = file.line_col(then.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: "Do not use `then` for multiline `in` statement.".into(),
            correction: cx.corrections_requested().then(|| Correction {
                range: spaces_start(&file.bytes, then.start_offset())..then.end_offset(),
                replacement: String::new(),
            }),
        });
    }
}
#[cfg(test)]
mod tests {
    //! Ported RuboCop multiline_in_pattern_then_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn removes_then_after_guards() {
        for (before, after) in [
            (
                "case value\nin x if 1.. then\n work\nend\n",
                "case value\nin x if 1..\n work\nend\n",
            ),
            (
                "case 1\nin x if\n true then -1\nend\n",
                "case 1\nin x if\n true -1\nend\n",
            ),
            (
                "case 1\nin x if true \\\n then -1\nend\n",
                "case 1\nin x if true \\\n -1\nend\n",
            ),
            (
                "case value\nin x    then\n work\nend\n",
                "case value\nin x\n work\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&MultilineInPatternThen, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn guards_pins_and_comments_preserve_pattern_binding_and_lines() {
        let source = "\u{feff}# coding: utf-8\r\npin = 1\r\ncase value\r\nin [x, ^pin] if x > 0 then # keep\r\n [x, __LINE__, \"é\"]\r\nin {key: y} unless y.nil?\r\n  then [y, __LINE__]\r\nend\r\n__END__\r\npayload\x00\r\n";
        assert_correction(
            &MultilineInPatternThen,
            source,
            &source.replace(" then #", " #").replace("  then [", " ["),
        );
    }

    #[test]
    fn required_range_and_multiline_pattern_delimiters_are_retained() {
        for source in [
            "case x\nin 1.. then\n work\nend",
            "case x\nin 1... then\nend",
            "case x\nin [a,\n b] then\n work\nend",
            "case x\nin a,\n b then work\nend",
            "case x\nin a then [\n 1\n]\nend",
            "case x\nin a then work\n other\nend",
            "case x\nwhen a then\n work\nend",
            "x in [a]; work",
            // Even a guarded endless pattern gets the upstream pattern exemption.
            "case x\nin 1.. if ready then\n work\nend",
        ] {
            assert!(
                correction_offenses(&MultilineInPatternThen, source).is_empty(),
                "{source}"
            );
        }
        assert_correction(
            &MultilineInPatternThen,
            "case x\nin (1..) then\n work\nend",
            "case x\nin (1..)\n work\nend",
        );
    }

    #[test]
    fn all_pinned_diagnostics_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/multiline_in_pattern_then_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 14);
        for c in cases {
            let source = c["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/MultilineInPatternThen")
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
                assert_correction(&MultilineInPatternThen, source, after);
            }
        }
    }
}
