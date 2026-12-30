//! `Layout/BeginEndAlignment` — align the `end` of `begin` with the start of
//! the line holding `begin` (`enforced_style_align_with = "start_of_line"`,
//! the default) or with `begin` itself (`"begin"`).

use ruby_prism::Node;

use super::alignment::{column, misaligned_end, start_line_range};
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct BeginEndAlignment {
    /// `enforced_style_align_with = "begin"`.
    with_begin: bool,
}

impl Cop for BeginEndAlignment {
    fn name(&self) -> &'static str {
        "Layout/BeginEndAlignment"
    }

    fn settings(&self) -> &'static [Setting] {
        const ALIGN_WITH: Setting = Setting {
            name: "enforced_style_align_with",
            kind: Kind::Choice(&["start_of_line", "begin"]),
        };
        &[ALIGN_WITH]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(BeginEndAlignment {
            with_begin: values
                .choice("enforced_style_align_with")
                .map_or(self.with_begin, |style| style == "begin"),
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_begin_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // Only explicit `begin` (kwbegin); Prism also uses BeginNode for the
        // implicit bodies of `def ... rescue`, which have no keyword.
        let Some(begin) = node.as_begin_node() else {
            return;
        };
        let (Some(keyword), Some(end)) = (begin.begin_keyword_loc(), begin.end_keyword_loc())
        else {
            return;
        };
        let anchor = if self.with_begin {
            keyword.start_offset()..keyword.end_offset()
        } else {
            start_line_range(file, keyword.start_offset())
        };
        let Some(message) = misaligned_end(file, &anchor, end.start_offset()) else {
            return;
        };
        let (line, col) = file.line_col(end.start_offset());
        let correct = || {
            let indentation = " ".repeat(column(file, anchor.start));
            super::alignment::align_end(file, end.start_offset(), &indentation)
        };
        let correction = cx.corrections_requested().then(correct).flatten();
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

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/layout/begin_end_alignment_spec.rb`
    //! and `spec/support/alignment_examples.rb` at 97f30c4
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov). Every example is
    //! replayed at the fixed `start_of_line` style, including the ones the
    //! spec declares for the `begin` style (their fixed results are recorded
    //! in the pinned RuboCop reference run).

    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        offense::Severity,
        pipeline::lint_str,
    };

    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Layout/BeginEndAlignment")
            .collect()
    }

    fn positions(source: &str) -> Vec<(u32, u32, String)> {
        offenses(source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn pinned_start_of_line_examples() {
        // aligned 'puts 1; begin', '', 'end' / aligned 'var = begin', '', 'end'
        for source in ["puts 1; begin \nend", "var = begin \nend", "begin \nend"] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        // misaligned "begin\n  end"
        let before = "begin\n  end\n";
        let found = offenses(before);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].end_line, found[0].col), (2, 2, 3));
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(
            found[0].message,
            "`end` at 2, 2 is not aligned with `begin` at 1, 0."
        );
        assert_correction(&BeginEndAlignment::default(), before, "begin\nend\n");
        // misaligned "var << begin\n       end"
        let before = "var << begin\n       end\n";
        assert_eq!(
            positions(before),
            [(
                2,
                8,
                "`end` at 2, 7 is not aligned with `var << begin` at 1, 0.".into()
            )]
        );
        assert_correction(&BeginEndAlignment::default(), before, "var << begin\nend\n");
    }

    #[test]
    fn begin_style_examples_replay_at_the_fixed_style() {
        // The spec's `begin`-style 'puts 1; begin ... end' with `end` under
        // `begin` is a start_of_line offense.
        let before = "puts 1; begin \n        end";
        assert_eq!(
            positions(before),
            [(
                2,
                9,
                "`end` at 2, 8 is not aligned with `puts 1; begin` at 1, 0.".into()
            )]
        );
        assert_correction(&BeginEndAlignment::default(), before, "puts 1; begin \nend");
    }

    #[test]
    fn anchors_on_the_whole_begin_line_and_compares_display_columns() {
        for source in [
            "  foo ||= begin\n    bar\n  end\n",
            "x = begin; y; end\n",
            "begin end\n",
            "foo(begin\n  1\nend)\n",
            "begin\n  x\nend while y\n",
            "\tx = begin\n\tend\n",
            "x = [1,\n  begin\n    2\n  end]\n",
            "h = { a: begin\n  1\nend }\n",
            "日本 = begin\n  1\nend\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        for (before, after, expected) in [
            (
                "foo ||= begin\n          bar\n        end\n",
                "foo ||= begin\n          bar\nend\n",
                (
                    3,
                    9,
                    "`end` at 3, 8 is not aligned with `foo ||= begin` at 1, 0.",
                ),
            ),
            (
                "  x = [1, begin   # note\n    2\n    end]\n",
                "  x = [1, begin   # note\n    2\n  end]\n",
                (
                    3,
                    5,
                    "`end` at 3, 4 is not aligned with `x = [1, begin   # note` at 1, 2.",
                ),
            ),
            (
                "def f\n  begin\n    x\n  rescue\n    y\n    end\nend\n",
                "def f\n  begin\n    x\n  rescue\n    y\n  end\nend\n",
                (6, 5, "`end` at 6, 4 is not aligned with `begin` at 2, 2."),
            ),
        ] {
            let found = offenses(before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].message.as_str()),
                expected
            );
            assert_correction(&BeginEndAlignment::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
    }

    #[test]
    fn implicit_bodies_and_other_ends_are_not_owned() {
        for source in [
            "def f\n  x\nrescue\n  y\n    end\n",
            "def f\n  x\n  ensure\n  y\n    end\n",
            "if a\n  end\n",
            "foo do\n  end\n",
            "x = \"begin\n  end\"\n",
            "x = <<~H\n  begin\n    end\nH\n",
            "# begin\n  # end\n",
            "BEGIN {\n  }\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn both_directive_spellings_disable_the_finding() {
        for prefix in ["rustocop", "rubocop"] {
            for target in ["Layout/BeginEndAlignment", "Layout", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\nbegin\n  end\n"),
                    format!("begin\n  end # {prefix}:disable {target}\n"),
                ] {
                    assert!(offenses(&source).is_empty(), "{source}");
                    assert!(correction_offenses(&BeginEndAlignment::default(), &source).is_empty());
                }
            }
        }
    }

    #[test]
    fn begin_style_aligns_end_with_begin() {
        let cop = BeginEndAlignment { with_begin: true };
        let found = |source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        assert_eq!(
            found(
                "x = begin
      a
    end
"
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            found(
                "x = begin
  a
end
"
            ),
            ["`end` at 3, 0 is not aligned with `begin` at 1, 4."]
        );
        assert_correction(
            &cop,
            "x = begin
  a
end
",
            "x = begin
  a
    end
",
        );
    }
}
