//! `Style/MagicCommentFormat`: magic comment directives in `snake_case`
//! (the default) or `kebab_case`, in `directive_capitalization` (lowercase by
//! default, or uppercase), and their values in `value_capitalization` when
//! one is set.
use super::magic_comment::{MagicComment, directives, leading_end, trim_end, values};
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Lower,
    Upper,
}

impl Case {
    fn parse(name: &str) -> Self {
        if name == "uppercase" {
            Case::Upper
        } else {
            Case::Lower
        }
    }
    fn name(self) -> &'static str {
        match self {
            Case::Lower => "lowercase",
            Case::Upper => "uppercase",
        }
    }
    /// Ruby's `downcase`/`upcase` (ASCII only for bytes that are not UTF-8).
    fn apply(self, text: &[u8]) -> Vec<u8> {
        match (std::str::from_utf8(text), self) {
            (Ok(text), Case::Lower) => text.to_lowercase().into_bytes(),
            (Ok(text), Case::Upper) => text.to_uppercase().into_bytes(),
            (Err(_), Case::Lower) => text.to_ascii_lowercase(),
            (Err(_), Case::Upper) => text.to_ascii_uppercase(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct MagicCommentFormat {
    kebab: bool,
    directive: Case,
    value: Option<Case>,
}

impl Default for MagicCommentFormat {
    fn default() -> Self {
        MagicCommentFormat {
            kebab: false,
            directive: Case::Lower,
            value: None,
        }
    }
}

impl Cop for MagicCommentFormat {
    fn name(&self) -> &'static str {
        "Style/MagicCommentFormat"
    }
    fn settings(&self) -> &'static [Setting] {
        const CASES: Kind = Kind::Choice(&["lowercase", "uppercase"]);
        const SETTINGS: &[Setting] = &[
            Setting {
                name: "enforced_style",
                kind: Kind::Choice(&["snake_case", "kebab_case"]),
            },
            Setting {
                name: "directive_capitalization",
                kind: CASES,
            },
            Setting {
                name: "value_capitalization",
                kind: CASES,
            },
        ];
        SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(MagicCommentFormat {
            kebab: values
                .choice("enforced_style")
                .map_or(self.kebab, |style| style == "kebab_case"),
            directive: values
                .choice("directive_capitalization")
                .map_or(self.directive, Case::parse),
            value: values
                .choice("value_capitalization")
                .map(Case::parse)
                .or(self.value),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_program_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if node.as_program_node().is_none() {
            return;
        }
        // RuboCop requires an actual AST, not a comment-only source.
        if node
            .as_program_node()
            .unwrap()
            .statements()
            .body()
            .is_empty()
        {
            return;
        }
        let (wrong, right) = if self.kebab {
            (b'_', b'-')
        } else {
            (b'-', b'_')
        };
        let directive_message = format!(
            "Prefer {} {} case for magic comments.",
            match self.directive {
                Case::Lower => "lower",
                Case::Upper => "upper",
            },
            if self.kebab { "kebab" } else { "snake" }
        );
        let end = leading_end(file);
        let mut issues: Vec<(usize, Option<Correction>, String)> = Vec::new();
        for comment in file.comments().iter().take_while(|c| c.start < end) {
            let text = &file.bytes[comment.clone()];
            if !MagicComment::parse(text).valid {
                continue;
            }
            for range in directives(text) {
                let source = &text[range.clone()];
                let recased = self.directive.apply(source);
                if !source.contains(&wrong) && recased == source {
                    continue;
                }
                // Upstream's unanchored range regex can match inside a
                // value or editor metadata. Detect it, but only normalize
                // actual directive positions, never arbitrary value bytes.
                let prefix = trim_end(&text[..range.start]);
                let key_position =
                    prefix == b"#" || prefix.ends_with(b"-*-") || prefix.ends_with(b";");
                let suffix = &text[range.end..];
                let spaces = suffix
                    .iter()
                    .take_while(|b| super::is_ruby_whitespace(**b))
                    .count();
                let key_position = key_position && suffix[spaces..].starts_with(b":");
                let correction = (cx.corrections_requested() && key_position)
                    .then(|| {
                        let replacement: Vec<u8> = recased
                            .iter()
                            .map(|&b| if b == wrong { right } else { b })
                            .collect();
                        Some(Correction {
                            range: comment.start + range.start..comment.start + range.end,
                            replacement: String::from_utf8(replacement).ok()?,
                        })
                    })
                    .flatten();
                issues.push((
                    comment.start + range.start,
                    correction,
                    directive_message.clone(),
                ));
            }
            let Some(case) = self.value else {
                continue;
            };
            for range in values(text) {
                let source = &text[range.clone()];
                let recased = case.apply(source);
                if recased == source {
                    continue;
                }
                let correction = cx
                    .corrections_requested()
                    .then(|| {
                        Some(Correction {
                            range: comment.start + range.start..comment.start + range.end,
                            replacement: String::from_utf8(recased).ok()?,
                        })
                    })
                    .flatten();
                issues.push((
                    comment.start + range.start,
                    correction,
                    format!("Prefer {} for magic comment values.", case.name()),
                ));
            }
        }
        let positions = file.line_cols(issues.iter().map(|(start, ..)| *start));
        for ((_, correction, message), (line, col)) in issues.into_iter().zip(positions) {
            out.push(Offense {
                correction,
                cop: self.name(),
                severity: self.severity(),
                message,
                line,
                end_line: line,
                col,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/magic_comment_format_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov), at fixed snake/lowercase settings.
    use super::*;
    use crate::pipeline::lint_str_with;
    #[test]
    fn pinned_directive_ranges_and_message() {
        for (source, expected) in [
            (
                "# frozen-string-literal: true\n# encoding: utf-8\n# shareable-constant-value: literal\n# typed: ignore\nputs 1\n",
                vec![(1, 3), (3, 3)],
            ),
            ("# warn-indent: true\nputs 1\n", vec![(1, 3)]),
            (
                "# -*- encoding: ASCII-8BIT; frozen-string-literal: true -*-\nputs 1\n",
                vec![(1, 29)],
            ),
            ("# frozen-string_literal: true\nputs 1\n", vec![(1, 3)]),
            ("# eNcOdInG: utf-8\nputs 1\n", vec![(1, 3)]),
        ] {
            let found = lint_str_with(&[&MagicCommentFormat::default()], source);
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                expected,
                "{source}"
            );
            for o in found {
                assert_eq!(o.message, "Prefer lower snake case for magic comments.");
            }
        }
    }
    #[test]
    fn pinned_corrections_and_values_are_unchanged() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            (
                "# frozen-string-literal: true\n# shareable-constant-value: literal\nputs 1\n",
                "# frozen_string_literal: true\n# shareable_constant_value: literal\nputs 1\n",
            ),
            (
                "# warn-indent: true\nputs 1\n",
                "# warn_indent: true\nputs 1\n",
            ),
            (
                "# -*- encoding: ASCII-8BIT; frozen-string-literal: true -*-\nputs 1\n",
                "# -*- encoding: ASCII-8BIT; frozen_string_literal: true -*-\nputs 1\n",
            ),
            (
                "# frozen-string_literal: true\nputs 1\n",
                "# frozen_string_literal: true\nputs 1\n",
            ),
            ("# eNcOdInG: UtF-8\nputs 1\n", "# encoding: UtF-8\nputs 1\n"),
            (
                "\u{feff}# FROZEN-STRING-LITERAL: TRUE\r\np __LINE__\r\n__END__\r\n# FROZEN-STRING-LITERAL: true\r\n",
                "\u{feff}# frozen_string_literal: TRUE\r\np __LINE__\r\n__END__\r\n# FROZEN-STRING-LITERAL: true\r\n",
            ),
        ] {
            assert_correction(&MagicCommentFormat::default(), before, after);
        }
    }

    #[test]
    fn unanchored_upstream_ranges_in_values_are_reported_but_not_rewritten() {
        let source = "# typed: FROZEN-STRING-LITERAL\nx\n";
        let found =
            crate::cops::testing::correction_offenses(&MagicCommentFormat::default(), source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 10));
        assert!(found[0].correction.is_none());
    }

    #[test]
    fn editor_metadata_key_lookalikes_are_detected_but_not_corrected() {
        for source in [
            "# -*- encoding: UTF-8; FROZEN-STRING-LITERAL -*-\nx\n",
            "# -*- encoding: UTF-8; FROZEN-STRING-LITERALcustom: true -*-\nx\n",
        ] {
            let found =
                crate::cops::testing::correction_offenses(&MagicCommentFormat::default(), source);
            assert_eq!(found.len(), 1);
            assert!(found[0].correction.is_none());
        }
    }

    #[test]
    fn many_ranges_on_one_line_use_batched_positions_and_linear_prefix_checks() {
        let source =
            "# -*- ".to_owned() + &"frozen-string-literal: true; ".repeat(5000) + "-*-\nx\n";
        let found =
            crate::cops::testing::correction_offenses(&MagicCommentFormat::default(), &source);
        assert_eq!(found.len(), 5000);
        assert!(found.iter().all(|o| o.correction.is_some()));
        assert_eq!(found[4999].col, 7 + 29 * 4999);
        let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
        assert_eq!(
            applied.bytes,
            source
                .replace("frozen-string-literal", "frozen_string_literal")
                .as_bytes()
        );
    }

    #[test]
    fn vertical_tab_keys_and_first_code_line_comments() {
        for (before, after) in [
            (
                "#\u{b}FROZEN-STRING-LITERAL: true\nx\n",
                "#\u{b}frozen_string_literal: true\nx\n",
            ),
            (
                "# -*- \u{b}frozen-string-literal: true\u{b} -*-\nx\n",
                "# -*- \u{b}frozen_string_literal: true\u{b} -*-\nx\n",
            ),
            (
                "x # FROZEN-STRING-LITERAL: true\n",
                "x # frozen_string_literal: true\n",
            ),
        ] {
            crate::cops::testing::assert_correction(&MagicCommentFormat::default(), before, after);
        }
    }

    #[test]
    fn exact_validity_and_header_scope_not_keyword_substrings() {
        for source in [
            "# FROZEN-STRING-LITERAL: true\n", // no AST
            "# ENCODING:utf-8\nx\n",           // encoding requires colon-space
            "# ENCODING:  utf-8\nx\n",
            "# -*- FROZEN-STRING-LITERAL: true -*-\nx\n", // editor validity is case-sensitive
            "# rbs_inline: ENABLED\nx\n",
            "# vim: fileencoding=utf-8\nx\n", // Vim requires two tokens
        ] {
            assert!(
                lint_str_with(&[&MagicCommentFormat::default()], source).is_empty(),
                "{source}"
            );
        }
        let found = lint_str_with(
            &[&MagicCommentFormat::default()],
            "# ordinary\n\n  # FROZEN-STRING-LITERAL: true\nx\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (3, 5));
    }

    #[test]
    fn pinned_accepted_comments_and_lookalikes() {
        for source in [
            "",
            " ",
            "# frozen_string_literal: true\n# encoding: utf-8\n# shareable_constant_value: literal\n# typed: ignore\nputs 1\n",
            "# -*- encoding: ASCII-8BIT; frozen_string_literal: true -*-\nputs 1\n",
            "# foo-bar-baz ",
            "puts 1\n# frozen-string-literal: true\n",
            "# encoding: UtF-8\nputs 1\n",
            "x = <<~H\n# frozen-string-literal: true\nH\n",
            "__END__\n# frozen-string-literal: true\n",
        ] {
            assert!(
                lint_str_with(&[&MagicCommentFormat::default()], source).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn kebab_style_and_capitalizations() {
        use crate::cops::testing::assert_correction;
        let found = |cop: MagicCommentFormat, source: &str| -> Vec<(u32, u32, String)> {
            lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        let kebab = MagicCommentFormat {
            kebab: true,
            ..MagicCommentFormat::default()
        };
        assert_eq!(
            found(kebab, "# frozen_string_literal: true\nputs 1\n"),
            [(
                1,
                3,
                "Prefer lower kebab case for magic comments.".to_owned()
            )]
        );
        assert_correction(
            &kebab,
            "# frozen_string_literal: true\nputs 1\n",
            "# frozen-string-literal: true\nputs 1\n",
        );
        let values = MagicCommentFormat {
            value: Some(Case::Upper),
            ..MagicCommentFormat::default()
        };
        assert_eq!(
            found(values, "# encoding: utf-8\nputs 1\n"),
            [(
                1,
                13,
                "Prefer uppercase for magic comment values.".to_owned()
            )]
        );
        assert_correction(
            &values,
            "# encoding: utf-8\nputs 1\n",
            "# encoding: UTF-8\nputs 1\n",
        );
        let upper = MagicCommentFormat {
            directive: Case::Upper,
            ..MagicCommentFormat::default()
        };
        assert_eq!(
            found(upper, "# encoding: utf-8\nputs 1\n")[0].2,
            "Prefer upper snake case for magic comments."
        );
    }
}
