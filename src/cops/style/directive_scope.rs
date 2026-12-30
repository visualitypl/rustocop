//! `Style/DirectiveScope`: prefer statement-scoped directives; unsafe correction.
use crate::{
    cops::{Cop, NodeContext},
    directives::{Directives, comments::DirectiveComment, statement_ends},
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
use std::collections::{BTreeSet, HashMap};
pub struct DirectiveScope;
impl Cop for DirectiveScope {
    fn name(&self) -> &'static str {
        "Style/DirectiveScope"
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_program_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if node.as_program_node().is_none() {
            return;
        }
        let records = file.directive_records();
        let Some(directives) = file.read_directives() else {
            return;
        };
        // Ordinary files do no secondary AST/range analysis at all.
        if !records.iter().any(|d| {
            d.standalone
                && (d.disabled()
                    || d.mode == "enable"
                    || (d.mode == "push" && !d.signed.is_empty()))
        }) {
            return;
        }
        let ends: HashMap<_, _> = statement_ends(
            node,
            file,
            records
                .iter()
                .filter(|d| d.standalone)
                .map(|d| d.line + 1)
                .collect(),
        )
        .into_iter()
        .collect();
        // `ranges_opened_by`: the last lines of the ranges of each directive.
        let mut closings = vec![BTreeSet::new(); records.len()];
        for range in directives.all_ranges().flat_map(|(_, ranges)| ranges) {
            if let Some(directive) = range.directive {
                closings[directive].insert(range.last);
            }
        }
        let by_line: HashMap<_, _> = records
            .iter()
            .enumerate()
            .map(|(i, d)| (d.line, i))
            .collect();
        for (i, d) in records.iter().enumerate() {
            if !d.standalone {
                continue;
            }
            let Some(&end) = ends.get(&(d.line + 1)) else {
                continue;
            };
            let Some(&closing) = by_line.get(&(end + 1)) else {
                continue;
            };
            let close = &records[closing];
            // The opening directive becomes its `-next` form; the closing
            // directive's line goes.
            let text = String::from_utf8_lossy(&file.bytes[d.range.clone()]).into_owned();
            let mut replacement = None;
            let message = if d.disabled()
                && matches!(close.mode, "enable" | "enable-next")
                && d.same_names(close)
                && closings[i].iter().eq([&close.line])
            {
                replacement = sub_word(&text, d.mode, &format!("{}-next", d.mode));
                Some(format!(
                    "Use `{}-next` instead of a `{}`/`enable` pair around a single statement.",
                    d.mode, d.mode
                ))
            } else if d.mode == "push" && !d.signed.is_empty() && d.pop == Some(closing) {
                replacement = Some(push_replacement(&text, d));
                Some(format!(
                    "Use `{}` instead of `push`/`pop` around a single statement.",
                    d.replacement_mode()
                ))
            } else if d.mode == "enable"
                && !d.all_cops()
                && close.disabled()
                && d.same_names(close)
                && closed_open_disables(directives, file, d, closing)
            {
                replacement = sub_word(&text, "enable", "enable-next");
                Some("Use `enable-next` instead of an `enable`/`disable` pair around a single statement.".into())
            } else {
                None
            };
            if !close.standalone {
                continue;
            }
            if let Some(message) = message {
                let correction = replacement.and_then(|replacement| {
                    crate::offense::Correction::from_edits(
                        file,
                        vec![
                            (d.range.clone(), replacement),
                            (
                                crate::cops::style::correction::whole_lines(
                                    file,
                                    close.range.clone(),
                                ),
                                String::new(),
                            ),
                        ],
                    )
                });
                let (line, col) = file.line_col(d.range.start);
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message,
                    line,
                    col,
                    end_line: file.line_of(d.range.end),
                    correction,
                });
            }
        }
    }
}

/// `text.sub(/\b#{word}\b/, replacement)`.
fn sub_word(text: &str, word: &str, replacement: &str) -> Option<String> {
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut from = 0;
    while let Some(i) = text[from..].find(word).map(|i| i + from) {
        let end = i + word.len();
        if !is_word(text[..i].chars().last()) && !is_word(text[end..].chars().next()) {
            return Some(format!("{}{replacement}{}", &text[..i], &text[end..]));
        }
        from = end;
    }
    None
}

/// Upstream's `push_replacement`: a `-next` directive for the signed
/// arguments, keeping the reason after `--`.
fn push_replacement(text: &str, d: &DirectiveComment) -> String {
    let prefix = if text.contains("rustocop") {
        "# rustocop:"
    } else {
        "# rubocop:"
    };
    let after = sub_word(text, "push", "\0")
        .and_then(|marked| marked.split_once('\0').map(|(_, rest)| rest.to_owned()))
        .unwrap_or_default();
    let (cops, reason) = match after.split_once("--") {
        Some((cops, reason)) => (cops.trim().to_owned(), Some(reason.trim().to_owned())),
        None => (after.trim().to_owned(), None),
    };
    let names = |enable: bool| {
        d.signed
            .iter()
            .filter(|(e, _)| *e == enable)
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let directive = match d.replacement_mode() {
        "disable-next" => format!("{prefix}disable-next {}", names(false)),
        "enable-next" => format!("{prefix}enable-next {}", names(true)),
        _ => format!("{prefix}next {cops}"),
    };
    match reason.filter(|r| !r.is_empty()) {
        Some(reason) => format!("{directive} -- {reason}"),
        None => directive,
    }
}

/// `closed_open_disables?`: each cop of the pair has a range that the
/// `enable` ends and one that the `disable` after it, `closing`, opens.
fn closed_open_disables(
    directives: &Directives,
    file: &SourceFile,
    d: &DirectiveComment,
    closing: usize,
) -> bool {
    let index = file.cop_index();
    index.cop_names(d).into_iter().all(|name| {
        let Ok(cop) = index.qualify(name.trim_ascii()) else {
            return false;
        };
        let ranges = directives.disabled_ranges(&cop);
        ranges.iter().any(|range| range.last == d.line)
            && ranges.iter().any(|range| range.directive == Some(closing))
    })
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/directive_scope_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(s)
            .into_iter()
            .filter(|o| o.cop == DirectiveScope.name())
            .collect()
    }
    #[test]
    fn signed_pushes_and_enable_pairs_have_exact_messages() {
        for prefix in ["rubocop", "rustocop"] {
            for (args, replacement) in [
                ("-Metrics/AbcSize", "disable-next"),
                ("+Metrics/AbcSize", "enable-next"),
                ("-Metrics/AbcSize +Style/For", "next"),
            ] {
                let source = format!(
                    "# {prefix}:disable Metrics/AbcSize\n# {prefix}:push {args} -- reviewed\ndef foo\nend\n# {prefix}:pop\n# {prefix}:enable Metrics/AbcSize\n"
                );
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!((found[0].line, found[0].col), (2, 1));
                assert_eq!(
                    found[0].message,
                    format!(
                        "Use `{replacement}` instead of `push`/`pop` around a single statement."
                    )
                );
                assert!(found[0].correction.is_none());
            }
        }
    }
    #[test]
    fn pinned_no_offense_lookalikes() {
        for body in [
            "# rubocop:disable Metrics/AbcSize\ndef foo; end\n\ndef bar; end\n# rubocop:enable Metrics/AbcSize\n",
            "# rubocop:disable Metrics/AbcSize, Metrics/MethodLength\ndef foo; end\n# rubocop:enable Metrics/AbcSize\n# rubocop:enable Metrics/MethodLength\n",
            "foo # rubocop:disable Metrics/AbcSize\n",
            "# rubocop:disable Metrics/AbcSize\ndef foo; end\n",
            "# rubocop:enable Metrics/AbcSize\ndef foo; end\n# rubocop:disable Metrics/AbcSize\ndef bar; end\ndef baz; end\n# rubocop:enable Metrics/AbcSize\n",
            "# rubocop:push -Metrics/AbcSize\n# rubocop:push -Style/For\ndef foo; end\n\ndef quux; end\n# rubocop:pop\ndef bar; end\n# rubocop:pop\n",
            "# rubocop:push\n# rubocop:disable Metrics/AbcSize\ndef foo; end\n# rubocop:pop\n",
            "# rubocop:disable-next Metrics/AbcSize\ndef foo; end\n",
            "# rubocop:disable Metrics/AbcSize\ndef foo; end\n\n# rubocop:enable Metrics/AbcSize\n",
            "# rubocop:disable Metrics/AbcSize\n# protected comment\ndef foo; end\n# rubocop:enable Metrics/AbcSize\n",
            "# rubocop:disable Metrics/AbcSize\n\ndef foo; end\n# rubocop:enable Metrics/AbcSize\n",
            "# rubocop:push -Metrics/AbcSize\ndef foo; end\n",
            "# rubocop:disable Metrics/AbcSize\ndef foo; end # rubocop:enable Metrics/AbcSize\n",
            "# # rubocop:disable Metrics/AbcSize\ndef foo; end\n# rubocop:enable Metrics/AbcSize\n",
        ] {
            assert!(offenses(body).is_empty(), "{body}");
        }
    }
    #[test]
    fn multiline_scopes_heredocs_and_nested_statements() {
        for (body, expected) in [
            ("foo(\n  bar\n)", 1),
            ("foo(<<~H)\n  text\nH", 1),
            ("foo(<<~A, <<~B)\n  a\nA\n  b\nB", 1),
            ("if a\n  b\nelse\n  c\nend", 1),
            ("def foo\n  bar\nrescue\n  baz\nensure\n  quux\nend", 1),
            ("foo\nbar", 0),
        ] {
            let source = format!(
                "# rustocop:todo Metrics/AbcSize\n{body}\n# rustocop:enable Metrics/AbcSize\n"
            );
            assert_eq!(offenses(&source).len(), expected, "{source}");
        }
        let nested = "def foo\n# rubocop:disable Metrics/AbcSize\nbar\n# rubocop:enable Metrics/AbcSize\nend\n";
        assert_eq!(offenses(nested)[0].line, 2);
    }
    #[test]
    fn unicode_mode_boundaries_and_vertical_tabs() {
        for word in ["é", "中", "\u{301}", "_", "2"] {
            let source = format!(
                "# rubocop:disable{word} Metrics/AbcSize\nfoo\n# rubocop:enable Metrics/AbcSize\n"
            );
            assert!(offenses(&source).is_empty(), "{source}");
        }
        let source = "\u{feff}\u{b}#\u{b}rustocop\u{b}:\u{b}todo\u{b}Metrics/AbcSize\r\nfoo\r\n# rustocop:enable Metrics/AbcSize\r\n";
        let found = offenses(source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 3));
    }
    #[test]
    fn self_suppression_and_comments_inside_literals_or_data() {
        for prefix in ["rubocop", "rustocop"] {
            for target in ["Style/DirectiveScope", "DirectiveScope", "Style", "all"] {
                let source = format!(
                    "# {prefix}:disable {target}\n# {prefix}:disable Metrics/AbcSize\nfoo\n# {prefix}:enable Metrics/AbcSize\n"
                );
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
        for source in [
            "x = '# rubocop:disable Metrics/AbcSize'\nfoo\n# rubocop:enable Metrics/AbcSize\n",
            "x = <<~H\n# rubocop:disable Metrics/AbcSize\nfoo\n# rubocop:enable Metrics/AbcSize\nH\n",
            "__END__\n# rubocop:disable Metrics/AbcSize\nfoo\n# rubocop:enable Metrics/AbcSize\n",
            "# mention rubocop:disable Metrics/AbcSize\nfoo\n# rubocop:enable Metrics/AbcSize\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn temporary_enables_interrupt_only_their_own_targets() {
        for prefix in ["rubocop", "rustocop"] {
            for mode in [
                "enable-next Metrics/AbcSize",
                "next +Metrics/AbcSize",
                "next +Metrics/AbcSize -Style/For",
                "enable-next Metrics",
                "enable-next all",
                "next +all +Metrics/AbcSize",
                "next -all +Metrics/AbcSize",
            ] {
                let s = format!(
                    "# {prefix}:disable Metrics/AbcSize\ndef foo\n# {prefix}:{mode}\n  bar\nend\n# {prefix}:enable Metrics/AbcSize\n"
                );
                assert!(offenses(&s).is_empty(), "{s}");
            }
            for mode in [
                "enable-next Style/For",
                "next +Style/For",
                "next +all",
                "next -all",
                "next +all -Style/For",
                "next -all +Style/For",
            ] {
                let s = format!(
                    "# {prefix}:disable Metrics/AbcSize\ndef foo\n# {prefix}:{mode}\n  bar\nend\n# {prefix}:enable Metrics/AbcSize\n"
                );
                let found = offenses(&s);
                assert_eq!(found.len(), 1, "{s}");
                assert_eq!((found[0].line, found[0].col), (1, 1));
                assert_eq!(
                    found[0].message,
                    "Use `disable-next` instead of a `disable`/`enable` pair around a single statement."
                );
            }
        }
    }
    #[test]
    fn repeated_negative_pushes_preserve_disabled_owners() {
        for prefix in ["rubocop", "rustocop"] {
            for (target, args) in [
                ("Metrics/AbcSize", "-Metrics/AbcSize"),
                ("Metrics/AbcSize", "-Metrics/AbcSize -Metrics/AbcSize"),
                ("Metrics/AbcSize", "-Metrics"),
                ("Metrics/AbcSize", "-Metrics +Style/For"),
                ("Metrics/AbcSize", "-Metrics/MethodLength -Metrics/AbcSize"),
                ("Lint/Debugger", "-Debugger"),
                ("Lint/Debugger", "-Lint"),
            ] {
                for mode in ["disable", "todo"] {
                    let source = format!(
                        "# {prefix}:{mode} {target}\ndef foo\n# {prefix}:push {args}\n  bar\n  baz\nend\n# {prefix}:enable {target}\n"
                    );
                    let found = offenses(&source);
                    assert_eq!(found.len(), 1, "{source}");
                    assert_eq!((found[0].line, found[0].col), (1, 1), "{source}");
                    assert_eq!(
                        found[0].message,
                        format!(
                            "Use `{mode}-next` instead of a `{mode}`/`enable` pair around a single statement."
                        )
                    );
                    assert!(found[0].correction.is_none());
                }
            }
        }
    }
    #[test]
    fn effective_push_changes_and_balancing_pops_still_interrupt() {
        for prefix in ["rubocop", "rustocop"] {
            for inner in [
                format!("# {prefix}:push +Metrics/AbcSize\n"),
                format!("# {prefix}:push +Metrics/AbcSize\n# {prefix}:push -Metrics/AbcSize\n"),
                format!("# {prefix}:push -Metrics/AbcSize +Metrics/AbcSize\n"),
                format!("# {prefix}:push -Metrics\n# {prefix}:pop\n"),
                format!("# {prefix}:push -Metrics/AbcSize\n# {prefix}:pop\n"),
            ] {
                let source = format!(
                    "# {prefix}:disable Metrics/AbcSize\ndef foo\n{inner}  bar\n  baz\nend\n# {prefix}:enable Metrics/AbcSize\n"
                );
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
    }
    #[test]
    fn negative_pushes_still_establish_disabled_state_for_enable_pairs() {
        for prefix in ["rubocop", "rustocop"] {
            for args in ["-Metrics/AbcSize", "-Metrics", "-Metrics/AbcSize -Metrics"] {
                let source = format!(
                    "# {prefix}:push {args}\n# {prefix}:enable Metrics/AbcSize\nwork\n# {prefix}:disable Metrics/AbcSize\n"
                );
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!((found[0].line, found[0].col), (2, 1));
                assert_eq!(
                    found[0].message,
                    "Use `enable-next` instead of an `enable`/`disable` pair around a single statement."
                );
            }
            let source = format!(
                "# {prefix}:push +Metrics/AbcSize\n# {prefix}:enable Metrics/AbcSize\nwork\n# {prefix}:disable Metrics/AbcSize\n"
            );
            assert!(offenses(&source).is_empty(), "{source}");
        }
    }
    #[test]
    fn signed_all_pushes_do_not_change_named_disable_state() {
        for prefix in ["rubocop", "rustocop"] {
            for sign in ["+", "-"] {
                let source = format!(
                    "# {prefix}:push {sign}all\n# {prefix}:enable Metrics/AbcSize\nwork\n# {prefix}:disable Metrics/AbcSize\n# {prefix}:pop\n"
                );
                assert!(offenses(&source).is_empty(), "{source}");
                let source = format!(
                    "# {prefix}:disable Metrics/AbcSize\n# {prefix}:push {sign}all\n# {prefix}:enable Metrics/AbcSize\nwork\n# {prefix}:disable Metrics/AbcSize\n# {prefix}:pop\n# {prefix}:enable Metrics/AbcSize\nwork\n# {prefix}:disable Metrics/AbcSize\n"
                );
                let found = offenses(&source);
                assert_eq!(found.len(), 2, "{source}");
                for (offense, line) in found.iter().zip([3, 7]) {
                    assert_eq!((offense.line, offense.col), (line, 1), "{source}");
                    assert_eq!(
                        offense.message,
                        "Use `enable-next` instead of an `enable`/`disable` pair around a single statement."
                    );
                }
            }
        }
    }
    #[test]
    fn signed_all_push_pop_splits_enclosing_ranges_but_unclosed_push_does_not() {
        for prefix in ["rubocop", "rustocop"] {
            for sign in ["+", "-"] {
                for (closed, expected) in [(false, 1), (true, 0)] {
                    let pop = if closed {
                        format!("# {prefix}:pop\n")
                    } else {
                        String::new()
                    };
                    let source = format!(
                        "# {prefix}:disable Metrics/AbcSize\ndef foo\n# {prefix}:push {sign}all\n bar\n baz\n{pop}end\n# {prefix}:enable Metrics/AbcSize\n"
                    );
                    let found = offenses(&source);
                    assert_eq!(found.len(), expected, "{source}");
                    if let Some(offense) = found.first() {
                        assert_eq!((offense.line, offense.col), (1, 1));
                        assert_eq!(
                            offense.message,
                            "Use `disable-next` instead of a `disable`/`enable` pair around a single statement."
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn signed_all_push_pairs_still_report_their_replacement() {
        for prefix in ["rubocop", "rustocop"] {
            for (args, mode) in [
                ("+all", "enable-next"),
                ("-all", "disable-next"),
                ("+all -all", "next"),
            ] {
                let source = format!("# {prefix}:push {args}\nwork\n# {prefix}:pop\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!((found[0].line, found[0].col), (1, 1));
                assert_eq!(
                    found[0].message,
                    format!("Use `{mode}` instead of `push`/`pop` around a single statement.")
                );
            }
        }
    }
    #[test]
    fn detached_and_stacked_temporary_enables_and_restored_owners() {
        for prefix in ["rubocop", "rustocop"] {
            let detached = format!(
                "# {prefix}:disable Metrics/AbcSize\ndef foo\n# {prefix}:enable-next Metrics/AbcSize\n\n  bar\nend\n# {prefix}:enable Metrics/AbcSize\n"
            );
            assert_eq!(offenses(&detached).len(), 1);
            let stacked = format!(
                "# {prefix}:disable Metrics/AbcSize\ndef foo\n# {prefix}:enable-next Metrics/AbcSize\n# comment\n# {prefix}:next +Style/For\n  bar\nend\n# {prefix}:enable Metrics/AbcSize\n"
            );
            assert!(offenses(&stacked).is_empty());
            let restored = format!(
                "# {prefix}:disable Metrics/AbcSize\n# {prefix}:enable-next Metrics/AbcSize\nfoo\n# {prefix}:enable Metrics/AbcSize\nbar\n# {prefix}:disable Metrics/AbcSize\n"
            );
            let found = offenses(&restored);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].line, 4);
        }
    }
    #[test]
    fn many_pairs_share_one_statement_scan_and_cached_comment_records() {
        let source = "# rubocop:disable Metrics/AbcSize\nfoo(<<~H)\ntext\nH\n# rubocop:enable Metrics/AbcSize\n".repeat(3000);
        let file = SourceFile::new("test.rb".into(), source.as_bytes().to_vec());
        let parse = ruby_prism::parse(&file.bytes);
        file.record_comments(&parse);
        let records = file.directive_records().as_ptr();
        assert_eq!(file.directive_records().len(), 6000);
        assert_eq!(records, file.directive_records().as_ptr());
        assert_eq!(offenses(&source).len(), 3000);
    }
    #[test]
    fn enable_pairs_resolve_department_and_all_regions() {
        for outer in ["Metrics", "all", "Metrics/AbcSize"] {
            let activate = if outer == "all" {
                "# rubocop:enable Style/DirectiveScope\n"
            } else {
                ""
            };
            let s = format!(
                "# rubocop:disable {outer}\n{activate}# rubocop:enable Metrics/AbcSize\ndef foo; end\n# rubocop:disable Metrics/AbcSize\n"
            );
            let found = offenses(&s);
            assert_eq!(found.len(), 1, "{s}");
            assert_eq!(
                (found[0].line, found[0].col),
                (if outer == "all" { 3 } else { 2 }, 1)
            );
            assert_eq!(
                found[0].message,
                "Use `enable-next` instead of an `enable`/`disable` pair around a single statement."
            );
        }
    }
    #[test]
    fn plain_pairs_report_exactly_and_correct() {
        for prefix in ["rubocop", "rustocop"] {
            for mode in ["disable", "todo"] {
                let s = format!(
                    "  # {prefix}:{mode} Metrics/AbcSize -- reason\ndef foo\n  bar\nend\n# {prefix}:enable Metrics/AbcSize\n"
                );
                let found = offenses(&s);
                assert_eq!(found.len(), 1, "{s}");
                assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 3, 1));
                assert_eq!(
                    found[0].message,
                    format!(
                        "Use `{mode}-next` instead of a `{mode}`/`enable` pair around a single statement."
                    )
                );
                assert!(
                    crate::cops::testing::correction_offenses(&DirectiveScope, &s)[0]
                        .correction
                        .is_some()
                );
            }
        }
    }
}
