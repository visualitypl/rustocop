//! `Style/RescueStandardError`, with `EnforcedStyle` `explicit` (the
//! default: name the error class) or `implicit` (omit a lone
//! `StandardError`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{self, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Default)]
pub struct RescueStandardError {
    implicit: bool,
}
impl Cop for RescueStandardError {
    fn name(&self) -> &'static str {
        "Style/RescueStandardError"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: settings::Kind::Choice(&["explicit", "implicit"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(RescueStandardError {
            implicit: values
                .choice("enforced_style")
                .map_or(self.implicit, |style| style == "implicit"),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_rescue_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(rescue) = node.as_rescue_node() else {
            return;
        };
        let keyword = rescue.keyword_loc();
        if self.implicit {
            // `(resbody $(array (const {nil? cbase} :StandardError)) _ _)`
            let exceptions = rescue.exceptions();
            let [error] = &exceptions.iter().collect::<Vec<_>>()[..] else {
                return;
            };
            let standard_error = match error {
                Node::ConstantReadNode { .. } => error
                    .as_constant_read_node()
                    .is_some_and(|c| c.name().as_slice() == b"StandardError"),
                Node::ConstantPathNode { .. } => error.as_constant_path_node().is_some_and(|c| {
                    c.parent().is_none()
                        && c.name().is_some_and(|n| n.as_slice() == b"StandardError")
                }),
                _ => false,
            };
            if !standard_error {
                return;
            }
            let end = error.location().end_offset();
            let (line, col) = file.line_col(keyword.start_offset());
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(end - 1),
                message: "Omit the error class when rescuing `StandardError` by itself.".into(),
                correction: cx
                    .corrections_requested()
                    .then(|| crate::offense::Correction {
                        range: keyword.end_offset()..end,
                        replacement: String::new(),
                    }),
            });
            return;
        }
        if !rescue.exceptions().is_empty() {
            return;
        }
        let (line, col) = file.line_col(keyword.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: "Avoid rescuing without specifying an error class.".into(),
            correction: cx
                .corrections_requested()
                .then(|| correction(keyword.end_offset()))
                .flatten(),
        });
    }
}

/// RuboCop's corrector for the explicit style.
fn correction(offset: usize) -> Option<crate::offense::Correction> {
    Some(crate::offense::Correction {
        range: offset..offset,
        replacement: " StandardError".into(),
    })
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/rescue_standard_error_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn every_applicable_pinned_diagnostic_and_correction() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/rescue_standard_error_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 17);
        let mut fixes = 0;
        for case in cases {
            let source = case["source"].as_str().unwrap();
            let found: Vec<_> = crate::pipeline::lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Style/RescueStandardError")
                .collect();
            let expected: Vec<Vec<u32>> = crate::fixture::value(&case["positions"]);
            assert_eq!(
                found
                    .iter()
                    .map(|o| vec![o.line, o.col])
                    .collect::<Vec<_>>(),
                expected,
                "{source}"
            );
            let messages: Vec<String> = crate::fixture::value(&case["messages"]);
            assert_eq!(
                found.iter().map(|o| o.message.clone()).collect::<Vec<_>>(),
                messages,
                "{source}"
            );
            if let Some(after) = case["correction"].as_str() {
                assert_correction(&RescueStandardError::default(), source, after);
                fixes += 1;
            }
        }
        assert_eq!(fixes, 4);
    }

    #[test]
    fn blocks_lambdas_rescue_chains_empty_bodies_and_inline_comments() {
        for (before, after) in [
            (
                "foo do; work; rescue; end",
                "foo do; work; rescue StandardError; end",
            ),
            (
                "-> do; work; rescue => e; e; end",
                "-> do; work; rescue StandardError => e; e; end",
            ),
            (
                "begin; work; rescue Error; a; rescue; b; ensure; cleanup; end",
                "begin; work; rescue Error; a; rescue StandardError; b; ensure; cleanup; end",
            ),
            (
                "begin\nrescue # keep\nend",
                "begin\nrescue StandardError # keep\nend",
            ),
        ] {
            assert_correction(&RescueStandardError::default(), before, after);
        }
    }

    #[test]
    fn insertion_preserves_bom_crlf_line_values_comments_and_data_bytes() {
        for before in [
            "\u{feff}begin; work; rescue => e; e; end\r\np __LINE__\r\n__END__\r\npayload",
            "# coding: UTF-8\n# frozen_string_literal: true\nbegin\n  'é'\nrescue # retained\n  'fallback'\nensure\n  cleanup\nend\n",
        ] {
            assert_correction(
                &RescueStandardError::default(),
                before,
                &before.replacen("rescue", "rescue StandardError", 1),
            );
        }
    }

    #[test]
    fn lookalikes_are_not_implicit_rescues() {
        for source in [
            "foo rescue 42",
            "object.rescue",
            "begin; rescue *classes; end",
            "begin; rescue ::StandardError; end",
            "begin; rescue Namespace::StandardError; end",
            "begin; rescue Error, StandardError => e; end",
        ] {
            assert!(
                correction_offenses(&RescueStandardError::default(), source).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn implicit_style_omits_a_lone_standard_error() {
        let cop = RescueStandardError { implicit: true };
        let found = |source: &str| {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect::<Vec<_>>()
        };
        let msg = "Omit the error class when rescuing `StandardError` by itself.".to_string();
        assert_eq!(
            found(
                "begin
rescue StandardError
end
"
            ),
            [(2, 1, msg.clone())]
        );
        assert_eq!(
            found(
                "begin
rescue ::StandardError => e
end
"
            ),
            [(2, 1, msg)]
        );
        for source in [
            "begin
rescue
end
",
            "begin
rescue StandardError, Foo
end
",
            "begin
rescue A::StandardError
end
",
            "foo rescue StandardError
",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
        assert_correction(
            &cop,
            "begin
  foo
rescue StandardError => e
  bar
end
",
            "begin
  foo
rescue => e
  bar
end
",
        );
    }
}
