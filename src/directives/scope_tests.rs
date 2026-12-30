//! Cases ported/adapted from RuboCop's spec/rubocop/comment_config_spec.rb
//! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
use super::{DirectiveConfig, Directives};
use crate::source::SourceFile;

fn directives_for(source: &[u8]) -> Directives {
    let file = SourceFile::new("test.rb".into(), source.to_vec());
    let result = ruby_prism::parse(&file.bytes);
    Directives::parse(&result, &file)
}
fn debugger_lines(source: &str) -> Vec<u32> {
    crate::pipeline::lint_str(source)
        .into_iter()
        .filter(|o| o.cop == "Lint/Debugger")
        .map(|o| o.line)
        .collect()
}
fn disabled_lines(d: &Directives, cop: &str, max: u32) -> Vec<u32> {
    (1..=max).filter(|&line| !d.is_enabled(cop, line)).collect()
}

#[test]
fn default_off_cops_are_enabled_only_in_the_requested_source_scope() {
    for prefix in ["rubocop", "rustocop"] {
        for (mode, expected) in [
            ("enable-next Style/AsciiComments", vec![(3, 10)]),
            ("next +AsciiComments", vec![(3, 10)]),
            // Without its department the name does not run the cop.
            ("enable-next AsciiComments", vec![]),
        ] {
            let source = format!("foo # café\n# {prefix}:{mode}\nfoo # café\nfoo # café\n");
            let positions: Vec<_> = crate::pipeline::lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == "Style/AsciiComments")
                .map(|o| (o.line, o.col))
                .collect();
            assert_eq!(positions, expected, "{source}");
        }
    }
}

#[test]
fn only_a_config_that_enables_the_ban_keeps_it_from_being_disabled() {
    let ban = super::comments::BAN;
    for prefix in ["rubocop", "rustocop"] {
        for (source, expected) in [
            (
                format!(
                    "# {prefix}:push +{ban}\n# {prefix}:disable all\nfoo\n# {prefix}:pop\n# {prefix}:disable Unknown/Cop\n"
                ),
                vec![1, 2, 3, 4, 5, 6],
            ),
            (
                format!(
                    "# {prefix}:enable {ban}\n# {prefix}:push -{ban}\n# {prefix}:todo-next all\nfoo\n# {prefix}:pop\n# {prefix}:disable {ban}\n"
                ),
                vec![1, 2, 3, 4, 6],
            ),
        ] {
            let file = SourceFile::new("test.rb".into(), source.as_bytes().to_vec());
            let result = ruby_prism::parse(&file.bytes);
            file.record_directive_config(DirectiveConfig::without(&[ban]).into());
            let d = Directives::parse(&result, &file);
            assert_eq!(disabled_lines(&d, ban, 6), expected, "{source}");
            let enforced = SourceFile::new("test.rb".into(), source.as_bytes().to_vec());
            enforced.record_directive_config(
                DirectiveConfig {
                    ban_enforced: true,
                    ..Default::default()
                }
                .into(),
            );
            let enforced = Directives::parse(&result, &enforced);
            assert!(disabled_lines(&enforced, ban, 6).is_empty(), "{source}");
            for first in 1..=6 {
                for last in first..=6 {
                    assert_eq!(
                        d.is_enabled_for_lines(ban, first, last),
                        (first..=last).all(|line| d.is_enabled(ban, line)),
                        "{source} {first}..{last}"
                    );
                }
            }
        }
    }
}

#[test]
fn signed_operations_follow_first_sign_group_order() {
    for prefix in ["rubocop", "rustocop"] {
        for (args, expected) in [
            ("+Debugger -Lint +Debugger", vec![5]),
            ("-Debugger +Lint -Debugger", vec![3, 5]),
        ] {
            let source = format!(
                "# {prefix}:push {args}\n# comment\nbinding.pry\n# {prefix}:pop\nbinding.pry\n"
            );
            assert_eq!(debugger_lines(&source), expected, "{source}");
        }
    }
}

#[test]
fn directives_in_block_comments_take_effect() {
    for prefix in ["rubocop", "rustocop"] {
        for (mode, close, expected) in [
            // On the comment's line only, as at the end of a line of code.
            ("disable Debugger", "enable Debugger", vec![4, 6]),
            ("todo Debugger", "enable Debugger", vec![4, 6]),
            ("push -Debugger", "pop", vec![6]),
            ("next -Debugger", "pop", vec![6]),
            ("disable-next Debugger", "enable Debugger", vec![6]),
            ("todo-next Debugger", "enable Debugger", vec![6]),
        ] {
            let source = format!(
                "=begin\n# {prefix}:{mode}\n=end\nbinding.pry\n# {prefix}:{close}\nbinding.pry\n"
            );
            assert_eq!(debugger_lines(&source), expected, "{source}");
        }
        for (mode, expected) in [
            // Runs the cop, whose range the config still disables.
            ("enable Style/AsciiComments", vec![]),
            ("enable-next Style", vec![4]),
            ("push +Style", vec![4, 5]),
            ("next +Style/AsciiComments", vec![4]),
        ] {
            let source = format!("=begin\n# {prefix}:{mode}\n=end\nwork # café\nwork # café\n");
            let lines: Vec<_> = crate::pipeline::lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == "Style/AsciiComments")
                .map(|o| o.line)
                .collect();
            assert_eq!(lines, expected, "{source}");
        }
    }
}

#[test]
fn signed_names_of_ordinary_modes_name_no_cop() {
    for prefix in ["rubocop", "rustocop"] {
        for source in [
            format!("# {prefix}:disable -Debugger\nbinding.pry\n"),
            format!("# {prefix}:enable +Debugger\nbinding.pry\n"),
        ] {
            assert_eq!(debugger_lines(&source), [2], "{source}");
        }
    }
}

#[test]
fn temporary_enables_suspend_only_open_disables() {
    for prefix in ["rubocop", "rustocop"] {
        for mode in ["enable-next Lint", "next +Debugger -Style/Not"] {
            let source = format!(
                "# {prefix}:disable Lint/Debugger\nbinding.pry\n# {prefix}:{mode}\nif ready\n  binding.pry\nend\nbinding.pry\n# {prefix}:enable Lint/Debugger\nbinding.pry\n"
            );
            assert_eq!(debugger_lines(&source), [5, 9], "{source}");
            assert_eq!(
                disabled_lines(&directives_for(source.as_bytes()), "Lint/Debugger", 9),
                [1, 2, 3, 7, 8]
            );
        }
    }
}

#[test]
fn push_pop_restores_nested_state_including_unmentioned_cops() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "# {prefix}:disable Lint/Debugger\n# {prefix}:push +Debugger -Lint/Void\nbinding.pry\n# {prefix}:push\n# {prefix}:disable Debugger\nbinding.pry\n# {prefix}:pop\nbinding.pry\n# {prefix}:pop\nbinding.pry\n"
        );
        assert_eq!(debugger_lines(&source), [3, 8]);
        let d = directives_for(source.as_bytes());
        assert_eq!(disabled_lines(&d, "Lint/Debugger", 10), [1, 2, 5, 6, 9, 10]);
        assert_eq!(disabled_lines(&d, "Lint/Void", 10), [2, 3, 4, 5, 6, 7, 8]);
    }
}

#[test]
fn detached_and_embedded_statement_forms_match_the_reference() {
    for prefix in ["rubocop", "rustocop"] {
        for mode in [
            "disable-next Debugger",
            "todo-next Debugger",
            "next -Debugger",
        ] {
            for source in [
                format!("# {prefix}:{mode}\n\nbinding.pry\n"),
                format!("work # {prefix}:{mode}\nbinding.pry\n"),
                format!("# # {prefix}:{mode}\nbinding.pry\n"),
            ] {
                assert_eq!(debugger_lines(&source).len(), 1, "{source}");
            }
            let source = format!("# note # {prefix}:{mode}\n# comment\nbinding.pry\nbinding.pry\n");
            assert_eq!(debugger_lines(&source), [4]);
        }
        for mode in ["enable-next Debugger", "next +Debugger"] {
            for middle in [
                format!("# {prefix}:{mode}\n\n"),
                format!("work # {prefix}:{mode}\n"),
            ] {
                let source = format!("# {prefix}:disable Debugger\n{middle}binding.pry\n");
                assert!(debugger_lines(&source).is_empty(), "{source}");
            }
        }
    }
}

#[test]
fn all_statement_forms_cover_heredocs_and_restore_after_the_terminator() {
    for prefix in ["rubocop", "rustocop"] {
        for (setup, mode, expected) in [
            ("", "disable-next Lint/EmptyInterpolation", vec![8]),
            ("", "todo-next Lint/EmptyInterpolation", vec![8]),
            ("", "next -Lint", vec![8]),
            (
                "disable Lint/EmptyInterpolation",
                "enable-next all",
                vec![4, 6],
            ),
            ("disable Lint", "next +EmptyInterpolation", vec![4, 6]),
        ] {
            let source = format!(
                "# {prefix}:{setup}\n# {prefix}:{mode}\nfoo(<<~A, <<~B)\n  #{{}}\nA\n  #{{}}\nB\n\"#{{}}\"\n"
            );
            let lines: Vec<_> = crate::pipeline::lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == "Lint/EmptyInterpolation")
                .map(|o| o.line)
                .collect();
            assert_eq!(lines, expected, "{source}");
        }
    }
}

#[test]
fn explicit_statement_disables_are_not_undone_by_temporary_enables() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "# {prefix}:disable Debugger\n# {prefix}:todo-next Debugger\n# {prefix}:next +Debugger\nbinding.pry\n"
        );
        assert!(debugger_lines(&source).is_empty());
        let source = format!(
            "# {prefix}:disable Debugger\n# {prefix}:enable-next Debugger\nbinding.pry # {prefix}:disable Debugger\n"
        );
        assert!(debugger_lines(&source).is_empty());
    }
}

#[test]
fn pop_closes_before_its_line_and_ignores_underflow() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "# {prefix}:pop\n# {prefix}:push -Debugger\nbinding.pry\nbinding.pry # {prefix}:pop\nbinding.pry\n"
        );
        assert_eq!(debugger_lines(&source), [4, 5]);
        let source = format!(
            "# {prefix}:push -Debugger\n# {prefix}:next +Debugger\nbinding.pry\n# {prefix}:pop\nbinding.pry\n"
        );
        assert_eq!(debugger_lines(&source), [3, 5]);
        assert_eq!(
            disabled_lines(&directives_for(source.as_bytes()), "Lint/Debugger", 5),
            [1, 2]
        );
    }
}

#[test]
fn signed_departments_expand_but_signed_all_is_not_a_wildcard() {
    for prefix in ["rubocop", "rustocop"] {
        for mode in ["next", "push"] {
            let source = format!("# {prefix}:{mode} -all\nbinding.pry\n# {prefix}:pop\n");
            assert_eq!(debugger_lines(&source), [2]);
            let source =
                format!("# {prefix}:{mode} -Lint\nbinding.pry\n# {prefix}:pop\nbinding.pry\n");
            assert_eq!(debugger_lines(&source), [4]);
        }
    }
}

#[test]
fn span_queries_match_line_queries_for_restoration_and_holes() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "# {prefix}:disable Lint\n# {prefix}:push +Debugger -Style/Not\n# {prefix}:push\n# {prefix}:disable Debugger\n# {prefix}:enable-next Debugger\nbinding.pry\n# {prefix}:pop\nbinding.pry\n# {prefix}:pop\nbinding.pry\n"
        );
        let d = directives_for(source.as_bytes());
        for cop in [
            "Lint/Debugger",
            "Lint/Void",
            "Style/Not",
            "Style/DisableCopsWithinSourceCodeDirective",
        ] {
            for first in 1..=12 {
                for last in first..=12 {
                    assert_eq!(
                        d.is_enabled_for_lines(cop, first, last),
                        (first..=last).all(|line| d.is_enabled(cop, line)),
                        "{source} {cop} {first}..{last}"
                    );
                }
            }
        }
    }
}

#[test]
fn bom_crlf_and_directive_text_in_heredocs_do_not_corrupt_the_stack() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "\u{feff}# {prefix}:push -Debugger\r\nvalue = <<~TEXT\r\n  # {prefix}:pop\r\nTEXT\r\nbinding.pry\r\n# {prefix}:pop\r\nbinding.pry\r\n"
        );
        assert_eq!(debugger_lines(&source), [7]);
    }
}

#[test]
fn deep_stacks_and_stacked_attachments_share_bounded_analysis() {
    let source = format!(
        "{}{}binding.pry\n{}binding.pry\n",
        "# rubocop:push\n".repeat(3000),
        "# rubocop:todo-next Debugger\n".repeat(3000),
        "# rubocop:pop\n".repeat(3000)
    );
    let d = directives_for(source.as_bytes());
    assert!(!d.is_enabled("Lint/Debugger", 6001));
    assert!(d.is_enabled("Lint/Debugger", 9002));
    assert!(!d.is_enabled_for_lines("Lint/Debugger", 1, u32::MAX));
}

#[test]
fn todo_next_is_a_statement_scoped_alias_in_both_spellings() {
    for prefix in ["rubocop", "rustocop"] {
        let source = format!(
            "# {prefix}:todo-next Debugger -- reviewed\nif ready\n  binding.pry\nend\nbinding.pry\n"
        );
        assert_eq!(debugger_lines(&source), [5]);
        assert_eq!(
            disabled_lines(&directives_for(source.as_bytes()), "Lint/Debugger", 5),
            [2, 3, 4]
        );
    }
}
