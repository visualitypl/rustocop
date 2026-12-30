//! `Lint/RedundantCopEnableDirective`: unnecessary enable and orphan pop comments.
//! Pairing diagnostics port CommentConfig (MIT, Copyright (c) 2012-26
//! Bozhidar Batsov).
use crate::{
    cops::{Cop, NodeContext, style::correction::blank_end},
    directives::comments::{DirectiveComment, DirectiveNames, find_name},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
use std::collections::{BinaryHeap, HashMap, HashSet};
pub struct RedundantCopEnableDirective;
impl Cop for RedundantCopEnableDirective {
    fn name(&self) -> &'static str {
        "Lint/RedundantCopEnableDirective"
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
        let records = file.directive_records();
        // RuboCop skips a file without code.
        if records.is_empty()
            || (node.as_program_node()).is_none_or(|program| program.statements().body().is_empty())
        {
            return;
        }
        self.check_orphan_pops(records, cx, file, out);
        if !records.iter().any(|d| d.standalone && d.mode == "enable") {
            return;
        }
        let index = file.cop_index();
        let mut counts = Pairing::default();
        for cop in &file.directive_config().disabled {
            counts.disable(cop);
        }
        for d in records {
            // The scopes that close themselves take no part in the pairing.
            if !d.standalone || !(d.disabled() || d.mode == "enable") {
                continue;
            }
            if d.disabled() {
                for name in index.cop_names(d) {
                    counts.disable(name);
                }
                continue;
            }
            let (redundant, whole) = if d.all_cops() {
                (Vec::from_iter(counts.enable_all().then_some("all")), true)
            } else {
                let names = index.cop_names(d);
                let redundant: Vec<_> = (names.iter().copied())
                    .filter(|name| counts.enable(name))
                    .collect();
                // `directive.match?`
                let set: HashSet<_> = redundant.iter().collect();
                let whole = names.iter().all(|name| set.contains(name));
                (redundant, whole)
            };
            let named = DirectiveNames::new(d, index);
            let text = &file.bytes[d.range.clone()];
            let mut seen = HashSet::new();
            for name in redundant {
                let name = if named.by_department(name) {
                    name.split('/').next().unwrap_or(name)
                } else {
                    name
                };
                if !seen.insert(name) {
                    continue;
                }
                // RuboCop fails on a name it does not find: `all` of
                // `allowed`.
                let Some(start) = find_name(text, name) else {
                    break;
                };
                self.report(
                    file,
                    d.range.start + start..d.range.start + start + name.len(),
                    format!(
                        "Unnecessary enabling of {}.",
                        if name == "all" { "all cops" } else { name }
                    ),
                    cx.corrections_requested().then(|| {
                        if whole {
                            whole_removal(file, d, Some(d.range.end))
                        } else {
                            comma_removal(file, d.range.clone(), start, name)
                        }
                    }),
                    out,
                );
            }
        }
    }
}
impl RedundantCopEnableDirective {
    fn check_orphan_pops(
        &self,
        records: &[DirectiveComment],
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let mut depth = 0usize;
        for d in records {
            if d.mode == "push" {
                depth += 1;
            } else if d.mode == "pop" && depth > 0 {
                depth -= 1;
            } else if d.mode == "pop" {
                self.report(
                    file,
                    d.directive.clone(),
                    "Unnecessary `rubocop:pop` without a matching `rubocop:push`.".into(),
                    (cx.corrections_requested()).then(|| whole_removal(file, d, None)),
                    out,
                );
            }
        }
    }

    fn report(
        &self,
        file: &SourceFile,
        range: std::ops::Range<usize>,
        message: String,
        correction: Option<Correction>,
        out: &mut Vec<Offense>,
    ) {
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            correction,
        });
    }
}
/// Lazy global decrement makes `enable all` independent of the number of
/// source-named unknown cops. Heap entries are discarded at most once, avoiding
/// a source-vocabulary x directive-count scan on adversarial comments.
#[derive(Default)]
struct Pairing {
    epoch: usize,
    counts: HashMap<String, usize>,
    max: BinaryHeap<(usize, String)>,
}
impl Pairing {
    fn disable(&mut self, name: &str) {
        let n = self.counts.entry(name.to_owned()).or_default();
        *n = (*n).max(self.epoch) + 1;
        self.max.push((*n, name.to_owned()));
    }
    fn enable(&mut self, name: &str) -> bool {
        let n = self.counts.entry(name.to_owned()).or_default();
        if *n <= self.epoch {
            return true;
        }
        *n -= 1;
        self.max.push((*n, name.to_owned()));
        false
    }
    fn enable_all(&mut self) -> bool {
        while self
            .max
            .peek()
            .is_some_and(|(n, name)| self.counts.get(name) != Some(n))
        {
            self.max.pop();
        }
        let redundant = self.max.peek().is_none_or(|(n, _)| *n <= self.epoch);
        self.epoch += 1;
        redundant
    }
}

/// `range_with_surrounding_space(directive.range_with_reason, side: :right)`.
fn whole_removal(
    file: &SourceFile,
    d: &DirectiveComment,
    comment_end: Option<usize>,
) -> Correction {
    let std::ops::Range { start, mut end } = d.directive.clone();
    if let Some(comment_end) = comment_end
        && file.bytes[end..comment_end]
            .trim_ascii_start()
            .starts_with(b"--")
    {
        end = comment_end;
    }
    Correction {
        range: start..blank_end(&file.bytes, end),
        replacement: String::new(),
    }
}

/// RuboCop's `range_with_comma` for the name at `begin` of the comment.
fn comma_removal(
    file: &SourceFile,
    comment: std::ops::Range<usize>,
    mut begin: usize,
    name: &str,
) -> Correction {
    let text = &file.bytes[comment.clone()];
    let remove = |range| Correction {
        range,
        replacement: String::new(),
    };
    let mut end = begin + name.len();
    while begin > 0 && matches!(text[begin - 1], b' ' | b'\t') {
        begin -= 1;
    }
    while matches!(text.get(end), Some(b' ' | b'\t')) {
        end += 1;
    }
    let start = comment.start;
    if begin > 0 && text[begin - 1] == b',' {
        remove(start + begin - 1..start + end)
    } else if text.get(end) == Some(&b',') {
        if text.get(end + 1) != Some(&b' ') {
            begin += 1;
        }
        remove(start + begin..start + end + 1)
    } else {
        remove(comment)
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's lint/redundant_cop_enable_directive_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(source: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Lint/RedundantCopEnableDirective")
            .collect()
    }
    #[test]
    fn pairing_departments_all_lists_and_prefixes() {
        for prefix in ["rubocop", "rustocop"] {
            for (source, names) in [
                // Cops that the default config leaves off count as disabled.
                ("foo\n# P:enable all\n", vec![]),
                // A file without code is not checked.
                ("# P:enable Layout/LineLength\n", vec![]),
                (
                    "# P:disable Layout/LineLength\nfoo\n# P:enable all\n",
                    vec![],
                ),
                (
                    "foo\n# P:disable Layout/LineLength\n# P:enable Lint/EmptyBlock, Layout/LineLength\n",
                    vec!["Lint/EmptyBlock"],
                ),
                (
                    "foo\n# P:disable Layout\n# P:enable Layout, Layout/LineLength\n",
                    vec!["Layout/LineLength"],
                ),
                (
                    "foo\n# P:disable Layout/LineLength\n# P:enable Layout\n",
                    vec!["Layout"],
                ),
                (
                    "foo\n# P:disable Layout/LineLength\n# P:enable Layout/LineLength\n# P:enable Layout/LineLength\n",
                    vec!["Layout/LineLength"],
                ),
                (
                    "foo\n# P:disable Layout/LineLength\n# P:disable Layout/LineLength\n# P:enable Layout/LineLength\n# P:enable Layout/LineLength\n",
                    vec![],
                ),
            ] {
                let found = offenses(&source.replace("P:", &format!("{prefix}:")));
                assert_eq!(
                    found.iter().map(|o| o.message.clone()).collect::<Vec<_>>(),
                    names
                        .iter()
                        .map(|n| format!("Unnecessary enabling of {n}."))
                        .collect::<Vec<_>>(),
                    "{source}"
                );
            }
        }
    }
    #[test]
    fn enabling_again_what_a_block_comment_enabled_is_redundant() {
        for prefix in ["rubocop", "rustocop"] {
            let enable = format!("# {prefix}:enable Style/IpAddresses\n");
            assert!(offenses(&format!("{enable}0\n")).is_empty());
            let found = offenses(&format!("=begin\n{enable}=end\n{enable}0\n"));
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].line, 4);
        }
    }
    #[test]
    fn comments_literals_trailing_and_self_closing_scopes() {
        for s in [
            "foo # rubocop:enable Layout/LineLength\n",
            "# # rubocop:enable Layout/LineLength\n",
            "x = '# rubocop:enable Layout/LineLength'\n",
            "x = <<~H\n# rubocop:enable Layout/LineLength\nH\n",
            "__END__\n# rubocop:enable Layout/LineLength\n",
            "# rubocop:enable-next Layout/LineLength\nfoo(\nbar\n)\n",
            "# rustocop:next +Layout/LineLength\nfoo\n",
            "# rubocop:push -Layout/LineLength\nfoo\n# rubocop:pop\n",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn orphan_pops_include_trailing_comments_and_nested_depth() {
        for prefix in ["rubocop", "rustocop"] {
            let s = format!(
                "# {prefix}:push\n# {prefix}:push -Style/For\n# {prefix}:pop\n# {prefix}:pop\nx # {prefix}:pop\n"
            );
            let found = offenses(&s);
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col), (5, 3));
            assert_eq!(
                found[0].message,
                "Unnecessary `rubocop:pop` without a matching `rubocop:push`."
            );
        }
    }
    #[test]
    fn real_canonical_edits_and_partial_comma_spacing() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            ("foo\n# rubocop:enable Layout/LineLength\n", "foo\n"),
            (
                "foo\n# rubocop:enable Layout/LineLength -- no longer needed\n",
                "foo\n",
            ),
            ("foo = 1\n# rubocop:pop\n", "foo = 1\n"),
            (
                "foo\n# rubocop:disable Layout/LineLength\n# rubocop:enable Lint/EmptyBlock,Layout/LineLength\n",
                "foo\n# rubocop:disable Layout/LineLength\n# rubocop:enable Layout/LineLength\n",
            ),
            (
                "foo\n# rubocop:disable Layout/LineLength, Lint/Debugger\n# rubocop:enable Layout/LineLength,  Lint/EmptyBlock,  Lint/Debugger\n",
                "foo\n# rubocop:disable Layout/LineLength, Lint/Debugger\n# rubocop:enable Layout/LineLength,  Lint/Debugger\n",
            ),
            (
                "foo\n# rubocop:disable Layout/LineLength\n# rubocop:enable Layout/LineLength, Lint/EmptyBlock\n",
                "foo\n# rubocop:disable Layout/LineLength\n# rubocop:enable Layout/LineLength\n",
            ),
        ] {
            assert_correction(&RedundantCopEnableDirective, before, after);
        }
    }
    #[test]
    fn lazy_pairing_counters_match_reference_operations_without_all_cross_products() {
        let mut counts = Pairing::default();
        let mut reference = HashMap::<String, usize>::new();
        for i in 0..10000 {
            let name = format!("Unknown/Cop{}", i % 317);
            match i % 7 {
                0 | 1 | 4 => {
                    counts.disable(&name);
                    *reference.entry(name).or_default() += 1;
                }
                2 | 5 => {
                    let n = reference.entry(name.clone()).or_default();
                    assert_eq!(counts.enable(&name), *n == 0);
                    *n = n.saturating_sub(1);
                }
                _ => {
                    assert_eq!(counts.enable_all(), reference.values().all(|n| *n == 0));
                    for n in reference.values_mut() {
                        *n = n.saturating_sub(1);
                    }
                }
            }
        }
        assert!(counts.max.len() <= 10000);
    }
    #[test]
    fn dense_lists_and_deep_pushes_use_bounded_shared_facts() {
        let n = 3000;
        let list = (0..n)
            .map(|i| format!("Unknown/Cop{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let source = format!("# rustocop:enable {list}\nfoo\n");
        assert_eq!(offenses(&source).len(), n);
        let source = format!(
            "{}# rubocop:enable Layout/LineLength\n{}# rubocop:pop\nfoo\n",
            "# rubocop:push\n".repeat(n),
            "# rubocop:pop\n".repeat(n)
        );
        let found = offenses(&source);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].line, n as u32 + 1);
        assert_eq!(found[1].line, 2 * n as u32 + 2);
    }
    #[test]
    fn cops_of_other_ruby_versions_are_not_disabled() {
        for target in ["Style/ReverseFind", "Security/YAMLLoad"] {
            for prefix in ["rubocop", "rustocop"] {
                let source = format!("# {prefix}:enable {target}\n0\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}: {found:?}");
                assert_eq!(
                    found[0].message,
                    format!("Unnecessary enabling of {target}.")
                );
            }
        }
    }
    #[test]
    fn reserved_syntax_is_excluded_from_diagnostics_not_unknown_selectors() {
        for prefix in ["rubocop", "rustocop"] {
            for suffix in ["", "0\n"] {
                let source = format!("# {prefix}:enable Lint/Syntax\n{suffix}");
                assert!(offenses(&source).is_empty(), "{source}");
            }
            for selector in ["Lint/UnknownCop", "Lint/SyntaxError", "Unknown/Syntax"] {
                let source = format!("# {prefix}:enable Lint/Syntax, {selector}\n0\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}: {found:?}");
                assert_eq!((found[0].line, found[0].col), (1, 24 + prefix.len() as u32));
                assert_eq!(
                    found[0].message,
                    format!("Unnecessary enabling of {selector}.")
                );
            }
        }
    }
    #[test]
    fn unnecessary_enable_has_exact_location_and_message() {
        let found = offenses("foo\n# rubocop:enable Layout/LineLength\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (2, 18));
        assert_eq!(
            found[0].message,
            "Unnecessary enabling of Layout/LineLength."
        );
    }
}
