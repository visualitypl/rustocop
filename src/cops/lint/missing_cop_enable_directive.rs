//! `Lint/MissingCopEnableDirective`: require final open disables to be closed.
//! Fixed MaxRangeSize is infinite; finite and self-closing ranges are acceptable.
use crate::{
    cops::Cop, directives::comments::DirectiveNames, offense::Offense, source::SourceFile,
};
use std::collections::HashSet;

pub struct MissingCopEnableDirective;
impl Cop for MissingCopEnableDirective {
    fn name(&self) -> &'static str {
        "Lint/MissingCopEnableDirective"
    }

    fn check_source(&self, file: &SourceFile, out: &mut Vec<Offense>) {
        let Some(directives) = file.read_directives() else {
            return;
        };
        let records = file.directive_records();
        let index = file.cop_index();
        let off = &file.directive_config().off;
        let mut reported = HashSet::new();
        for (cop, ranges) in directives.all_ranges() {
            // A name that no cop has disables nothing, and a cop that the
            // config turns off need not be enabled again.
            if !index.has_cop(cop) || off.contains(cop) {
                continue;
            }
            for range in ranges.iter().filter(|range| range.last == u32::MAX) {
                let Some(opening) = range.directive else {
                    continue;
                };
                // Base reports only the first finding of a comment.
                if !reported.insert(opening) {
                    continue;
                }
                let d = &records[opening];
                let (target, kind) = if DirectiveNames::new(d, index).in_department(cop) {
                    (cop.split('/').next().unwrap_or(cop), "department")
                } else {
                    (cop, "cop")
                };
                let closer = if d.mode == "push" { "pop" } else { "enable" };
                let (line, col) = file.line_col(d.range.start);
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message: format!(
                        "Re-enable {target} {kind} with `# rubocop:{closer}` after disabling it."
                    ),
                    line,
                    col,
                    end_line: file.line_of(d.range.end),
                    correction: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's lint/missing_cop_enable_directive_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Lint/MissingCopEnableDirective")
            .collect()
    }

    #[test]
    fn push_origins_and_restoration() {
        for (source, line, target, closer) in [
            (
                "# rubocop:push -Layout/SpaceAroundOperators\nx = 0\n",
                1,
                "Layout/SpaceAroundOperators cop",
                "pop",
            ),
            (
                "# rubocop:push\n# rubocop:disable Layout/SpaceAroundOperators\nx = 0\n",
                2,
                "Layout/SpaceAroundOperators cop",
                "enable",
            ),
            (
                "# rubocop:disable Layout/SpaceAroundOperators\n# rubocop:push +Layout/SpaceAroundOperators\nx = 0\n# rubocop:pop\n",
                1,
                "Layout/SpaceAroundOperators cop",
                "enable",
            ),
            (
                "# rubocop:push -Layout\nx = 0\n",
                1,
                "Layout/AccessModifierIndentation cop",
                "pop",
            ),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (line, 1), "{source}");
            assert_eq!(
                found[0].message,
                format!("Re-enable {target} with `# rubocop:{closer}` after disabling it.")
            );
        }
    }

    #[test]
    fn self_closing_next_and_matched_pushes_need_no_enable() {
        for prefix in ["rubocop", "rustocop"] {
            for source in [
                format!(
                    "# {prefix}:push\n# {prefix}:disable Layout/LineLength\nx\n# {prefix}:pop\ny\n"
                ),
                format!("# {prefix}:push -Layout/LineLength\nx\n# {prefix}:pop\n"),
                format!(
                    "# {prefix}:push -Layout/LineLength\n# {prefix}:push +Layout/LineLength\nx\n# {prefix}:pop\n# {prefix}:pop\n"
                ),
                format!("# {prefix}:disable-next Layout/LineLength\nx = [\n  1,\n  2\n]\n"),
                format!("# {prefix}:next -Layout/LineLength\nx = <<~TEXT\n  hello\nTEXT\n"),
                format!("# {prefix}:todo-next Layout/LineLength\n\nx\n"),
                format!("x # {prefix}:disable-next Layout/LineLength\n"),
                format!("# {prefix}:disable-next Layout/LineLength\n"),
            ] {
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
    }

    #[test]
    fn next_enables_preserve_original_opening_comment() {
        for prefix in ["rubocop", "rustocop"] {
            for mode in ["enable-next Layout/LineLength", "next +Layout/LineLength"] {
                let open = format!(
                    "# {prefix}:disable Layout/LineLength\nx\n# {prefix}:{mode}\ny = [\n  1\n]\nz\n"
                );
                let found = offenses(&open);
                assert_eq!(found.len(), 1, "{open}");
                assert_eq!((found[0].line, found[0].col), (1, 1));
                assert!(
                    offenses(&format!("{open}# {prefix}:enable Layout/LineLength\n")).is_empty()
                );
            }
        }
    }

    #[test]
    fn departments_aliases_lists_and_last_disable_attribution() {
        for (source, line, target) in [
            ("# rubocop:disable Layout\nx\n", 1, "Layout department"),
            ("# rubocop:todo LineLength\nx\n", 1, "Layout/LineLength cop"),
            (
                "# rubocop:disable Layout/SpaceAroundOperators, Layout/LineLength\nx\n",
                1,
                "Layout/SpaceAroundOperators cop",
            ),
            (
                "# rubocop:disable Layout/LineLength\n# rubocop:disable Layout/LineLength\nx\n",
                2,
                "Layout/LineLength cop",
            ),
            (
                "# rubocop:disable Layout/LineLength, Layout\nx\n",
                1,
                "Layout department",
            ),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (line, 1));
            assert_eq!(
                found[0].message,
                format!("Re-enable {target} with `# rubocop:enable` after disabling it.")
            );
        }
    }

    #[test]
    fn finite_ranges_and_non_directive_lookalikes() {
        for source in [
            "# rubocop:disable Layout/LineLength\nx\n# rubocop:enable Layout/LineLength\n",
            "# rubocop:disable Layout\nx\n# rubocop:enable all\n",
            "x # rubocop:disable Layout/LineLength\ny\n",
            "# note # rubocop:disable Layout/LineLength\nx\n",
            "# # rubocop:disable Layout/LineLength\nx\n",
            "# rubocop:disable Unknown/Cop, Wrong/LineLength, Lint/Syntax\nx\n",
            "\"# rubocop:disable Layout/LineLength\"\n",
            "x = <<~TEXT\n# rubocop:disable Layout/LineLength\nTEXT\n",
            "__END__\n# rubocop:disable Layout/LineLength\n",
            "=begin\n# rubocop:disable Layout/LineLength\n=end\nx\n",
            "# rubocop:disable Style/DocumentationMethod\nx\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn reports_the_opening_comment_with_exact_message() {
        let found = offenses("  # rubocop:disable Layout/SpaceAroundOperators -- reason\nx = 0\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 3, 1));
        assert_eq!(
            found[0].message,
            "Re-enable Layout/SpaceAroundOperators cop with `# rubocop:enable` after disabling it."
        );
        assert!(found[0].correction.is_none());
    }
}
