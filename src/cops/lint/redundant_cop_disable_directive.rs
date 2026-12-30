//! `Lint/RedundantCopDisableDirective` — post-investigation suppression diagnostics.
//! Algorithm ported from RuboCop (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
use crate::{
    cops::{
        Cop, PostInvestigation, name_similarity,
        style::correction::{blank_end, blank_start, spaces_end},
    },
    directives::{
        DisabledRange,
        comments::{DirectiveComment, DirectiveNames, find_name},
        names::{CopIndex, badge, base},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use std::{borrow::Cow, collections::HashMap, ops::Range};

pub struct RedundantCopDisableDirective;
const NAME: &str = "Lint/RedundantCopDisableDirective";
impl Cop for RedundantCopDisableDirective {
    fn name(&self) -> &'static str {
        NAME
    }
    fn wants_post_investigation(&self) -> bool {
        true
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_post_investigation(
        &self,
        cx: &PostInvestigation<'_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let first = out.len();
        add_offenses(cx, file, out);
        // A correction that clashes with those before it, such as one that
        // leaves text on a line whose start is removed, stops the cop.
        let corrections = out[first..].iter().map(|offense| {
            let enabled =
                (cx.directives).is_enabled_for_lines(NAME, offense.line, offense.end_line);
            offense.correction.as_ref().filter(|_| enabled)
        });
        if cx.applied
            && let Some(index) = crate::corrections::first_clash(corrections)
        {
            out.truncate(first + index);
        }
    }
}

fn add_offenses(cx: &PostInvestigation<'_>, file: &SourceFile, out: &mut Vec<Offense>) {
    let records = file.directive_records();
    if records.is_empty() {
        return;
    }
    let index = file.cop_index();
    for (directive, cops) in &redundant_cops(cx, file) {
        let d = &records[*directive];
        let mut report = |range: Range<usize>, verb: &str, names: &str, correction| {
            let (line, col) = file.line_col(range.start);
            out.push(Offense {
                cop: NAME,
                severity: RedundantCopDisableDirective.severity(),
                line,
                col,
                end_line: file.line_of(range.end - 1),
                message: format!("Unnecessary {verb} of {names}."),
                correction,
            });
        };
        let count = if matches!(d.mode, "push" | "next") {
            d.signed.len()
        } else {
            d.names.len()
        };
        if d.disabled_all() || count == cops.len() {
            // An unknown cop may be one that is not loaded, and a next
            // directive at the end of a line is misplaced: only reported.
            let correctable =
                !cops.iter().any(|cop| unknown(cop, index)) && (!d.next() || d.standalone);
            let mut cops: Vec<_> = cops.iter().collect();
            cops.sort_unstable();
            let names: Vec<_> = cops.iter().map(|cop| describe(cop, index)).collect();
            let enabling = d.mode == "enable-next";
            report(
                d.directive.clone(),
                if enabling { "enabling" } else { "disabling" },
                &names.join(", "),
                correctable.then(|| comment_removal(file, d)),
            );
            continue;
        }
        let found: Option<Vec<_>> = (cops.iter())
            .map(|cop| Some((cop, cop_range(file, d, cop)?)))
            .collect();
        // RuboCop fails on a name it does not find, such as
        // `line_length`, whose cop's name is spelled otherwise.
        let Some(mut found) = found else {
            return;
        };
        found.sort_by_key(|(_, range)| range.start);
        let ranges: Vec<_> = found.iter().map(|(_, range)| range.clone()).collect();
        for (index_in_list, (cop, range)) in found.into_iter().enumerate() {
            // One offense for a place.
            if index_in_list > 0 && ranges[index_in_list - 1] == range {
                continue;
            }
            let correction = (!unknown(cop, index)).then(|| Correction {
                range: list_removal(file, &ranges, index_in_list),
                replacement: String::new(),
            });
            report(range, "disabling", &describe(cop, index), correction);
        }
    }
}

/// The start of a department's name among those of the redundant cops.
const DEPARTMENT: &str = "DEPARTMENT";

/// The names that each directive, by its index, disables without need, in
/// the order in which RuboCop finds the directives.
#[derive(Default)]
struct Redundant<'a> {
    found: Vec<(usize, Vec<Cow<'a, str>>)>,
    slots: HashMap<usize, usize>,
}

impl<'a> Redundant<'a> {
    fn add(&mut self, directive: usize, name: Cow<'a, str>) {
        let slot = *self.slots.entry(directive).or_insert_with(|| {
            self.found.push((directive, Vec::new()));
            self.found.len() - 1
        });
        let names = &mut self.found[slot].1;
        if !names.contains(&name) {
            names.push(name);
        }
    }
}

/// `each_redundant_disable`
fn redundant_cops<'a>(
    cx: &PostInvestigation<'a>,
    file: &'a SourceFile,
) -> Vec<(usize, Vec<Cow<'a, str>>)> {
    let records = file.directive_records();
    let index = file.cop_index();
    let facts: HashMap<&str, _> = cx.cops.iter().map(|cop| (cop.name, cop)).collect();
    let mut redundant = Redundant::default();
    for (i, d) in records.iter().enumerate() {
        if d.next() && cx.directives.statement_bounds(d).is_none() {
            let signed = d.signed.iter().map(|(_, name)| name);
            let names = (d.names.iter()).filter(|_| d.mode != "next").chain(signed);
            for name in names {
                redundant.add(i, Cow::Borrowed(name));
            }
        }
    }
    let named: Vec<_> = (records.iter())
        .map(|d| DirectiveNames::new(d, index))
        .collect();
    let own = cx.directives.disabled_ranges(NAME);
    let mut without: HashMap<(&str, u32, u32), bool> = HashMap::new();
    // `range_with_offense?` of the cops whose names start with `first_part`.
    // The findings of a cop that failed, and those of an extension's cop,
    // are not known.
    let mut without_offense = |first_part: &'a str, r: &DisabledRange| {
        *without
            .entry((first_part, r.first, r.last))
            .or_insert_with(|| {
                !(cx.cops.iter())
                    .any(|c| c.investigated && !c.completed && c.name.starts_with(first_part))
                    && !has_offense(cx, r, |cop| cop.starts_with(first_part))
            })
    };
    for (cop, ranges) in cx.directives.all_ranges() {
        if ranges.iter().all(|r| r.directive.is_none()) {
            continue;
        }
        let fact = facts.get(cop);
        // The pin does not judge the comments of its pending cops that do
        // not run (`pending_cop_not_run?`).
        if fact.is_some_and(|fact| fact.pending_held_back) {
            continue;
        }
        let off = (index.find(cop))
            .and_then(|cop| facts.get(cop))
            .is_some_and(|fact| !fact.configured_enabled);
        let known = match fact {
            Some(fact) => !fact.investigated || fact.completed,
            None => !index.has_cop(cop) && !file.extension_cops().may_name(cop),
        };
        let first_part = cop.split('/').next().unwrap_or(cop);
        let judged = (ranges.iter().enumerate()).filter_map(|(n, r)| {
            let i = r.directive?;
            let judged = !matches!(records[i].mode, "push" | "next")
                && !own.iter().any(|s| s.first <= r.first && s.last >= r.last);
            judged.then_some((n, r, i))
        });
        let department = || Cow::Owned(format!("{DEPARTMENT}{first_part}"));
        // `each_already_disabled`: disabled by an earlier directive, whether
        // or not there are offenses.
        for (n, r, i) in judged.clone() {
            if n == 0 || ranges[n - 1].last != r.first || records[i].disabled_all() {
                continue;
            }
            if !named[i].by_department(cop) {
                redundant.add(i, Cow::Owned(cop.to_owned()));
            } else if without_offense(first_part, r) {
                redundant.add(i, department());
            }
        }
        // `each_line_range`
        for (n, r, i) in judged {
            if off && r.last == u32::MAX {
                continue;
            }
            if records[i].disabled_all() {
                let followed = ranges.get(n + 1).is_some_and(|next| next.first == r.last);
                if !followed && without_offense("", r) {
                    redundant.add(i, "all".into());
                }
            } else if named[i].by_department(cop) {
                if without_offense(first_part, r) {
                    redundant.add(i, department());
                }
            } else if known && !has_offense(cx, r, |name| name == cop) {
                redundant.add(i, Cow::Owned(cop.to_owned()));
            }
        }
    }
    redundant.found
}

/// Whether one of the cops that `of` accepts has an offense in the range.
fn has_offense(cx: &PostInvestigation<'_>, r: &DisabledRange, of: impl Fn(&str) -> bool) -> bool {
    let corrected = cx.corrected.iter().map(|(offense, _)| offense);
    (cx.raw_offenses.iter().chain(corrected))
        .any(|o| o.line <= r.last && o.end_line >= r.first && of(o.cop))
        || r.first <= 1 && cx.raw_global_offenses.iter().any(|o| of(o.cop))
}

/// `unknown_cop?`
fn unknown(cop: &str, index: &CopIndex) -> bool {
    cop != "all" && !cop.starts_with(DEPARTMENT) && !index.has_cop(cop)
}

fn describe(cop: &str, index: &CopIndex) -> String {
    if cop == "all" {
        return "all cops".to_owned();
    }
    if let Some(department) = cop.strip_prefix(DEPARTMENT) {
        return format!("`{department}` department");
    }
    if index.has_cop(cop) {
        return format!("`{cop}`");
    }
    let similar = (index.names().iter())
        .find(|name| base(name) == base(cop))
        .copied()
        .or_else(|| name_similarity::find_similar_name(cop, index.names()));
    similar.map_or_else(
        || format!("`{cop}` (unknown cop)"),
        |similar| format!("`{cop}` (did you mean `{similar}`?)"),
    )
}

/// `cop_range`: where the comment names the cop, in full or by the last part
/// of its name.
fn cop_range(file: &SourceFile, d: &DirectiveComment, cop: &str) -> Option<Range<usize>> {
    let text = &file.bytes[d.range.clone()];
    let name = cop.strip_prefix(DEPARTMENT).unwrap_or(cop);
    let badge = badge(name);
    let (start, len) = [name, base(&badge)]
        .into_iter()
        .find_map(|name| Some((find_name(text, name)?, name.len())))?;
    Some(d.range.start + start..d.range.start + start + len)
}

/// RuboCop's `remove_entire_comment`: the directive with its `--` reason and
/// the space before it, or after it below a blank line. Other text stays, as
/// a comment.
fn comment_removal(file: &SourceFile, d: &DirectiveComment) -> Correction {
    let bytes = &file.bytes;
    let text = &bytes[d.range.clone()];
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    let Range { start, mut end } = d.directive.clone();
    if text[end - d.range.start..]
        .trim_ascii_start()
        .starts_with(b"--")
    {
        end = d.range.start + text.len();
    }
    let directive = bytes[start..end].trim_ascii();
    // RuboCop's buffer has the last line before the first.
    let previous = if d.line == 1 {
        bytes.rsplit(|&b| b == b'\n').next().unwrap_or_default()
    } else {
        &bytes[file.line_start(d.line - 1)..file.line_start(d.line)]
    };
    let range = if previous.trim_ascii().is_empty() && d.standalone && !d.embedded {
        start..blank_end(bytes, end)
    } else {
        let first = matches!(&bytes[..start], b"" | b"\xef\xbb\xbf");
        let end = if first {
            blank_end(bytes, end)
        } else {
            spaces_end(bytes, end)
        };
        blank_start(bytes, start)..end
    };
    let mut free = text;
    while let Some(rest) = free.strip_prefix(directive) {
        free = rest;
    }
    Correction {
        range,
        replacement: if free.first().is_some_and(|&b| b != b'#') {
            " # ".into()
        } else {
            String::new()
        },
    }
}

/// RuboCop's `directive_range_in_list`: the name at `index` of the redundant
/// `ranges`, with the comma before it when no other name follows, and else the
/// one after it.
fn list_removal(file: &SourceFile, ranges: &[Range<usize>], index: usize) -> Range<usize> {
    let bytes = &file.bytes;
    let Range { mut start, mut end } = ranges[index].clone();
    let last = &ranges[ranges.len() - 1];
    let rest = &bytes[last.end..file.line_start(file.line_of(last.start) + 1)];
    if rest.trim_ascii().is_empty()
        && ranges[index..].windows(2).all(|pair| {
            // Two names can overlap: `Style` is found in `Style/For`.
            let (a, b) = (pair[0].end, pair[1].start);
            bytes[a.min(b)..a.max(b)].trim_ascii() == b","
        })
    {
        start = blank_start(bytes, start);
        while bytes[..start].ends_with(b",") {
            start -= 1;
        }
    }
    while bytes.get(end) == Some(&b',') {
        end += 1;
    }
    start..spaces_end(bytes, end)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's redundant_cop_disable_directive_spec.rb and
    //! comment_config_spec.rb (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{offense::Offense, pipeline::lint_str};

    fn injected(row: &serde_json::Value, names: &[serde_json::Value], fixes: bool) -> Vec<Offense> {
        let source = row["source"].as_str().unwrap();
        let file = SourceFile::new("supplied.rb".into(), source.as_bytes().to_vec());
        let parsed = crate::parser::parse(&file.bytes);
        assert_eq!(parsed.errors().count(), 0, "{row}");
        let disabled: Vec<&'static str> = row["disabled"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| &*Box::leak(n.as_str().unwrap().to_owned().into_boxed_str()))
            .collect();
        file.record_directive_config(crate::directives::DirectiveConfig::without(&disabled).into());
        let directives = crate::directives::Directives::parse(&parsed, &file);
        let cops: Vec<_> = names
            .iter()
            .map(|n| {
                let name: &'static str = Box::leak(n.as_str().unwrap().to_owned().into_boxed_str());
                crate::cops::InvestigatedCop {
                    name,
                    configured_enabled: !disabled.contains(&name),
                    // A cop the config makes pending runs only with
                    // `NewCops: enable` (the oracle's rows say so in
                    // `pending`, the pinned ones in their `config`).
                    pending_held_back: row["pending"]
                        .as_array()
                        .is_some_and(|pending| pending.iter().any(|p| p == name))
                        || (row["config"][name]["Enabled"] == "pending"
                            && row["config"]["AllCops"]["NewCops"] != "enable"),
                    extension: false,
                    investigated: row["unrun"].as_str() != Some(name),
                    completed: row["failed"].as_str() != Some(name)
                        && row["unrun"].as_str() != Some(name),
                }
            })
            .collect();
        let raw: Vec<_> = row["lifecycle"]["raw"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| Offense {
                cop: Box::leak(o["cop"].as_str().unwrap().to_owned().into_boxed_str()),
                line: o["line"].as_u64().unwrap() as u32,
                end_line: o["last"].as_u64().unwrap() as u32,
                col: 1,
                message: String::new(),
                correction: None,
                severity: crate::offense::Severity::Error,
            })
            .collect();
        let cx = PostInvestigation {
            raw_offenses: &raw,
            raw_global_offenses: &[],
            corrected: &[],
            applied: false,
            directives: &directives,
            cops: &cops,
            corrections_requested: fixes,
        };
        let mut out = Vec::new();
        crate::cops::run_post_investigation(&[&RedundantCopDisableDirective], &file, &cx, &mut out);
        out.retain(|o| directives.is_enabled_for_lines(o.cop, o.line, o.end_line));
        out.sort_by_key(|o| (o.line, o.col));
        out
    }

    #[test]
    fn pinned_lifecycle() {
        let dynamic = std::env::var("RUSTOCOP_REDUNDANT_DISABLE_REFERENCE").ok();
        let fixture: serde_json::Value = if let Some(path) = &dynamic {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        } else {
            serde_json::from_str(include_str!(
                "../../../tests/fixtures/redundant_cop_disable_directive.json"
            ))
            .unwrap()
        };
        let mut results = Vec::new();
        for row in fixture["rows"].as_array().unwrap() {
            let line = row["spec_line"].as_u64().unwrap();
            let found = injected(row, fixture["names"].as_array().unwrap(), false);
            results.push(serde_json::json!({ "positions": found.iter().map(|o| [o.line, o.col]).collect::<Vec<_>>(), "messages": found.iter().map(|o| &o.message).collect::<Vec<_>>() }));
            if dynamic.is_some() {
                continue;
            }
            // No public Preview mode.
            let expected = match line {
                104 => vec![(1, 1)],
                _ => row["positions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (p[0].as_u64().unwrap() as u32, p[1].as_u64().unwrap() as u32))
                    .collect(),
            };
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                expected,
                "{row}"
            );
            if line != 104 {
                assert_eq!(
                    found.iter().map(|o| o.message.as_str()).collect::<Vec<_>>(),
                    row["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|m| m.as_str().unwrap())
                        .collect::<Vec<_>>(),
                    "{row}"
                );
            }
        }
        if let Some(path) = dynamic {
            std::fs::write(format!("{path}.out"), serde_json::to_vec(&results).unwrap()).unwrap();
        }
    }
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Lint/RedundantCopDisableDirective")
            .collect()
    }

    #[test]
    fn a_disable_for_a_cop_that_runs_by_default_is_judged() {
        for target in ["Metrics/AbcSize", "Metrics", "Style/Documentation"] {
            let source = format!("def x # rubocop:disable {target}\nend\n");
            assert_eq!(offenses(&source).len(), 1, "{target}");
        }
        let found = offenses("x = 1 # rubocop:disable Style/Copyright\n");
        assert_eq!(found.len(), 1, "{found:?}");
    }
    #[test]
    fn a_failed_cop_retains_directives_and_one_that_did_not_run_does_not() {
        let names = serde_json::json!([NAME, "Lint/Debugger", "Style/For"]);
        for target in ["Lint/Debugger", "Lint", "all"] {
            for (field, count) in [("failed", 0), ("unrun", 1)] {
                let mut row = serde_json::json!({ "source": format!("# rubocop:disable {target}\n"), "disabled": [], "lifecycle": { "raw": [] } });
                row[field] = "Lint/Debugger".into();
                assert_eq!(
                    injected(&row, names.as_array().unwrap(), true).len(),
                    count,
                    "{row}"
                );
            }
        }
        for (source, lines) in [
            ("# rubocop:disable Lint/Debugger\n", vec![1]),
            (
                "# rubocop:enable Lint/Debugger\n# rubocop:disable Lint/Debugger\n",
                vec![],
            ),
            (
                "# rubocop:enable Lint/Debugger\n# rubocop:disable Lint/Debugger\n# rubocop:enable Lint/Debugger\n",
                vec![2],
            ),
        ] {
            let row = serde_json::json!({ "source": source, "disabled": ["Lint/Debugger"], "unrun": "Lint/Debugger", "lifecycle": { "raw": [] } });
            assert_eq!(
                injected(&row, names.as_array().unwrap(), false)
                    .iter()
                    .map(|o| o.line)
                    .collect::<Vec<_>>(),
                lines,
                "{source}"
            );
        }
    }

    #[test]
    fn repeated_targets_preserve_occurrences_and_prefer_qualified_names() {
        for (targets, col, remaining) in [
            ("Lint/Debugger, Lint/Debugger", 19, "Lint/Debugger"),
            (
                "Lint/Debugger, Lint/Debugger, Lint/Debugger",
                19,
                "Lint/Debugger, Lint/Debugger",
            ),
            ("Debugger, Lint/Debugger", 29, "Debugger"),
            ("Lint/Debugger, Debugger", 19, "Debugger"),
            ("Debugger, Debugger", 19, "Debugger"),
        ] {
            let source = format!("# rubocop:disable {targets}\nbinding.pry\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, col), "{source}");
            assert_eq!(
                found[0].message,
                "Unnecessary disabling of `Lint/Debugger`."
            );
            // The correction deletes just the selected occurrence, not every
            // identical spelling or the whole comment.
            let before = format!("# rubocop:disable {targets}\n");
            let row =
                serde_json::json!({ "source": before, "disabled": [], "lifecycle": { "raw": [] } });
            let names = serde_json::json!([NAME, "Lint/Debugger"]);
            let found = injected(&row, names.as_array().unwrap(), true);
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col), (1, col));
            assert_eq!(
                crate::corrections::apply(before.as_bytes(), &found)
                    .unwrap()
                    .bytes,
                format!("# rubocop:disable {remaining}\n").as_bytes()
            );
        }
        assert!(offenses("# rubocop:disable Lint/Debugger\nbinding.pry\n").is_empty());
    }

    #[test]
    fn duplicate_next_targets_respect_effective_statement_boundaries() {
        for prefix in ["rubocop", "rustocop"] {
            for eol in ["\n", "\r\n"] {
                for mode in ["disable-next", "todo-next"] {
                    for (targets, selected) in [
                        ("Lint/Debugger, Lint/Debugger", "Lint/Debugger"),
                        ("Debugger, Debugger", "Debugger"),
                        ("Debugger, Lint/Debugger", "Lint/Debugger"),
                        ("Lint/Debugger, Debugger", "Lint/Debugger"),
                    ] {
                        for body in [
                            "binding.pry\n",
                            "binding.pry(\n value\n)\n",
                            "puts <<~DOC\n#{binding.pry(value)}\nDOC\n",
                        ] {
                            let source = format!(
                                "# {prefix}:{mode} {targets}\n{body}# {prefix}:enable Lint/Debugger, Lint/Void\n"
                            ).replace('\n', eol);
                            let out = crate::pipeline::lint_str_with_corrections(
                                &[
                                    &RedundantCopDisableDirective,
                                    &super::super::Debugger::default(),
                                    &super::super::Void,
                                ],
                                &source,
                            );
                            let found: Vec<_> = out.iter().filter(|o| o.cop == NAME).collect();
                            let single_line = body == "binding.pry\n";
                            assert_eq!(found.len(), usize::from(single_line), "{source}");
                            if single_line {
                                let col = source.find(selected).unwrap() as u32 + 1;
                                assert_eq!((found[0].line, found[0].col), (1, col), "{source}");
                                assert_eq!(
                                    found[0].message,
                                    "Unnecessary disabling of `Lint/Debugger`."
                                );
                            }
                            assert!(
                                out.iter().all(|o| o.cop != "Lint/Debugger"),
                                "necessary suppression: {source}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn detached_identical_next_targets_report_first_token_not_entire_comment() {
        for prefix in ["rubocop", "rustocop"] {
            for eol in ["\n", "\r\n"] {
                for mode in ["disable-next", "todo-next"] {
                    for (targets, selected, identical) in [
                        ("Lint/Debugger, Lint/Debugger", "Lint/Debugger", true),
                        ("Debugger, Debugger", "Debugger", true),
                        ("Debugger, Lint/Debugger", "Lint/Debugger", false),
                        ("Lint/Debugger, Debugger", "Lint/Debugger", false),
                    ] {
                        for gap in ["", "\n"] {
                            let source = format!(
                                "# {prefix}:{mode} {targets}\n{gap}puts 1\n# {prefix}:enable Lint/Debugger, Lint/Void\n"
                            ).replace('\n', eol);
                            let found = offenses(&source);
                            let col = if identical || gap.is_empty() {
                                source.find(selected).unwrap() as u32 + 1
                            } else {
                                1
                            };
                            assert_eq!(found.len(), 1, "{source}");
                            assert_eq!((found[0].line, found[0].col), (1, col), "{source}");
                            assert_eq!(
                                found[0].message,
                                if gap.is_empty() || targets == "Lint/Debugger, Lint/Debugger" {
                                    "Unnecessary disabling of `Lint/Debugger`."
                                } else if identical {
                                    "Unnecessary disabling of `Debugger` (did you mean `Lint/Debugger`?)."
                                } else {
                                    "Unnecessary disabling of `Debugger` (did you mean `Lint/Debugger`?), `Lint/Debugger`."
                                }
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn department_precedes_alias_for_next_directives() {
        let cops: &[&dyn Cop] = &[
            &RedundantCopDisableDirective,
            &super::super::Debugger::default(),
            &super::super::Void,
        ];
        for prefix in ["rubocop", "rustocop"] {
            for eol in ["\n", "\r\n"] {
                for mode in ["disable-next", "todo-next"] {
                    for targets in ["Lint, Debugger", "Debugger, Lint"] {
                        let source = format!(
                            "# {prefix}:{mode} {targets}\nbinding.pry\n# {prefix}:enable Lint/Debugger, Lint/Void\n"
                        ).replace('\n', eol);
                        for fixes in [false, true] {
                            let out = if fixes {
                                crate::pipeline::lint_str_with_corrections(cops, &source)
                            } else {
                                crate::pipeline::lint_str_with(cops, &source)
                            };
                            assert!(out.is_empty(), "{source}: {out:?}");
                            // Also prove department semantics with a completed
                            // universe, not just conservative unrun-cop holds.
                            let row = serde_json::json!({
                                "source": source, "disabled": [],
                                "lifecycle": { "raw": [{ "cop": "Lint/Debugger", "line": 2, "last": 2 }] }
                            });
                            let names = serde_json::json!([NAME, "Lint/Debugger", "Lint/Void"]);
                            assert!(
                                injected(&row, names.as_array().unwrap(), fixes).is_empty(),
                                "{source}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn detached_signed_duplicates_report_unsigned_first_token() {
        for prefix in ["rubocop", "rustocop"] {
            for eol in ["\n", "\r\n"] {
                for targets in [
                    "-Lint/Debugger -Lint/Debugger",
                    "+Lint/Debugger +Lint/Debugger",
                    "-Lint/Debugger +Lint/Debugger",
                    "+Lint/Debugger -Lint/Debugger",
                ] {
                    for tail in ["", "\nputs 1\n"] {
                        let source =
                            format!("# {prefix}:next {targets}\n{tail}").replace('\n', eol);
                        let out = crate::pipeline::lint_str_with_corrections(
                            &[
                                &RedundantCopDisableDirective,
                                &super::super::Debugger::default(),
                            ],
                            &source,
                        );
                        let found: Vec<_> = out.iter().filter(|o| o.cop == NAME).collect();
                        assert_eq!(found.len(), 1, "{source}");
                        assert_eq!(
                            (found[0].line, found[0].col),
                            (1, source.find("Lint/Debugger").unwrap() as u32 + 1),
                            "{source}"
                        );
                        assert_eq!(
                            found[0].message,
                            "Unnecessary disabling of `Lint/Debugger`."
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unknown_duplicates_report_first_token_for_ordinary_and_next_modes() {
        for prefix in ["rubocop", "rustocop"] {
            for eol in ["\n", "\r\n"] {
                for mode in ["disable", "todo", "disable-next", "todo-next"] {
                    for tail in ["", "puts 1\n", "\nputs 1\n"] {
                        let source = format!("# {prefix}:{mode} UnknownCop, UnknownCop\n{tail}")
                            .replace('\n', eol);
                        let found = offenses(&source);
                        assert_eq!(found.len(), 1, "{source}");
                        assert_eq!(
                            (found[0].line, found[0].col),
                            (1, source.find("UnknownCop").unwrap() as u32 + 1),
                            "{source}"
                        );
                        assert_eq!(
                            found[0].message,
                            "Unnecessary disabling of `UnknownCop` (unknown cop)."
                        );
                        assert!(found[0].correction.is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn dense_broad_selectors_are_reported() {
        for target in ["all", "Lint"] {
            let source = format!("# rubocop:disable {target}\n").repeat(1000);
            let names = serde_json::json!([NAME, "Lint/Void", "Lint/Debugger"]);
            let row =
                serde_json::json!({ "source": source, "disabled": [], "lifecycle": { "raw": [] } });
            let found = injected(&row, names.as_array().unwrap(), false);
            assert_eq!(found.len(), if target == "all" { 1 } else { 1000 });
            // The same selector may have distinct effective ranges after a
            // specific enable. Do not cache one range's absence for another.
            let row = serde_json::json!({
                "source": format!("# rubocop:disable {target}\n# rubocop:enable Lint/Debugger\nbinding.pry\n"),
                "disabled": [], "lifecycle": { "raw": [{ "cop": "Lint/Debugger", "line": 3, "last": 3 }] }
            });
            let found = injected(&row, names.as_array().unwrap(), false);
            assert_eq!(found.len(), 1, "{row}");
            assert_eq!((found[0].line, found[0].col), (1, 1));
        }
    }

    #[test]
    fn dense_unknown_targets_and_deep_scopes_are_bounded() {
        let source = format!(
            "# rubocop:disable {}\n",
            (0..3000)
                .map(|i| format!("Unknown/Cop{i}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        assert_eq!(offenses(&source).len(), 1);
        let source = format!(
            "{}# rubocop:disable Lint/Debugger\n{}",
            "# rubocop:push\n".repeat(3000),
            "# rubocop:pop\n".repeat(3000)
        );
        assert_eq!(offenses(&source).len(), 1);
    }

    #[test]
    fn upstream_corrections_and_holds() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/redundant_cop_disable_directive.json"
        ))
        .unwrap();
        let mut corrections = 0;
        let mut holds = 0;
        for row in fixture["rows"].as_array().unwrap() {
            let source = row["source"].as_str().unwrap();
            let out = injected(row, fixture["names"].as_array().unwrap(), true);
            let applied = crate::corrections::apply(source.as_bytes(), &out).unwrap();
            if row["lifecycle"]["hold"] == true {
                holds += 1;
                assert_eq!(applied.bytes, source.as_bytes(), "{row}");
            }
            if let Some(after) = row["lifecycle"]["correction"].as_str() {
                corrections += 1;
                assert_eq!(applied.bytes, after.as_bytes(), "{row}");
            }
        }
        assert_eq!((corrections, holds), (39, 8));
        for (before, after) in [
            ("# rubocop:disable Lint/Debugger\n", ""),
            ("# rustocop:todo Lint/Debugger -- obsolete\r\n", ""),
            ("# rubocop:next -Lint/Debugger +Lint/Void\n", ""),
            (
                "# rubocop:disable Lint/Debugger\n# rubocop:enable Lint/Debugger\n",
                "# rubocop:enable Lint/Debugger\n",
            ),
        ] {
            let row =
                serde_json::json!({ "source": before, "disabled": [], "lifecycle": { "raw": [] } });
            let out = injected(&row, fixture["names"].as_array().unwrap(), true);
            assert_eq!(
                crate::corrections::apply(before.as_bytes(), &out)
                    .unwrap()
                    .bytes,
                after.as_bytes()
            );
            assert!(out.iter().any(|o| o.correction.is_some()));
        }
    }

    #[test]
    fn the_removals_of_a_list_apply_together() {
        for (targets, after) in [
            ("Lint/Debugger, Style/For", "Style/For"),
            ("Style/For, Lint/Debugger", "Style/For"),
            ("Style/For, Lint/Debugger, Lint/Void", "Style/For"),
            ("Lint/Void, Style/For, Lint/Debugger", "Style/For"),
            (
                "Lint/Void, Lint/Debugger, Style/For -- why",
                "Style/For -- why",
            ),
            ("Style/For, Lint/Debugger -- why", "Style/For, -- why"),
            ("Style/For, Lint/Debugger, Lint/Nope", "Style/ForLint/Nope"),
        ] {
            let source = format!("foo # rubocop:disable {targets}\n");
            let row = serde_json::json!({
                "source": source, "disabled": [],
                "lifecycle": { "raw": [{ "cop": "Style/For", "line": 1, "last": 1 }] }
            });
            let names = serde_json::json!([NAME, "Lint/Debugger", "Lint/Void", "Style/For"]);
            let out = injected(&row, names.as_array().unwrap(), true);
            let applied = crate::corrections::apply(source.as_bytes(), &out).unwrap();
            assert_eq!(
                String::from_utf8(applied.bytes).unwrap(),
                format!("foo # rubocop:disable {after}\n")
            );
        }
    }

    #[test]
    fn real_next_signed_scopes_and_multiline_highlights() {
        for prefix in ["rubocop", "rustocop"] {
            for (body, lines) in [
                (
                    "# P:disable-next Lint/Debugger\nbinding.pry(value)\n",
                    vec![],
                ),
                ("# P:disable-next Lint/Debugger\n\nbinding.pry\n", vec![1]),
                ("puts 1 # P:disable-next Lint/Debugger\n", vec![1]),
                ("# P:next -Lint/Debugger\nputs 1\n", vec![]),
                ("# P:next -Lint/Debugger +Lint/Void\n", vec![1]),
                ("# P:enable-next Lint/Debugger\n", vec![1]),
                ("# P:push -Lint/Debugger\nputs 1\n# P:pop\n", vec![]),
                (
                    "binding.pry(\n value\n) # P:disable Lint/Debugger\n",
                    vec![],
                ),
                (
                    "binding.pry(\n value\n)\nputs 1 # P:disable Lint/Debugger\n",
                    vec![4],
                ),
                (
                    "# P:disable Lint/Debugger\nbinding.pry\n# P:disable Lint/Debugger\nbinding.pry\n",
                    vec![3],
                ),
                (
                    "# P:disable-next Lint/Debugger\nputs <<~DOC\n#{binding.pry(value)}\nDOC\n",
                    vec![],
                ),
            ] {
                let source = body.replace("P:", &format!("{prefix}:"));
                assert_eq!(
                    offenses(&source).iter().map(|o| o.line).collect::<Vec<_>>(),
                    lines,
                    "{source}"
                );
            }
        }
    }

    #[test]
    fn unknown_next_uses_statement_self_suppression_not_comment_line() {
        assert!(offenses("# rubocop:disable-next Lint/RedundantCopDisableDirective\n# rubocop:disable-next UnknownCop\nfoo\n").is_empty());
    }

    #[test]
    fn a_disable_in_a_block_comment_counts() {
        let found = offenses("=begin\n# rubocop:disable Lint/Debugger\n=end\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 2);
        assert_eq!(
            found[0].message,
            "Unnecessary disabling of `Lint/Debugger`."
        );
    }

    #[test]
    fn no_offense_lexical_lookalikes() {
        for source in [
            "",
            "# # rubocop:disable Lint/Debugger\n",
            "value = '# rubocop:disable Lint/Debugger'\n",
            "value = <<~DOC\n# rubocop:disable Lint/Debugger\nDOC\n",
            "__END__\n# rubocop:disable Lint/Debugger\n",
            "# rubocop:disable Lint/Syntax\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn actual_empty_and_suppressed_investigations() {
        let found =
            offenses("# rubocop:disable Lint/Debugger\nputs 1\n# rubocop:enable Lint/Debugger\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 1));
        assert_eq!(
            found[0].message,
            "Unnecessary disabling of `Lint/Debugger`."
        );
        assert!(offenses("# rubocop:disable Lint/Debugger\nbinding.pry\n").is_empty());
    }
    #[test]
    fn incomplete_all_is_preserved_and_explicit_self_suppresses() {
        // The live universe includes version-inactive/unrun detectors. Absence
        // of their findings must not justify removing an all/Lint directive.
        assert!(offenses("# rubocop:disable all\n").is_empty());
        assert!(offenses("# rubocop:disable Lint\n").is_empty());
        assert!(
            offenses(
                "# rubocop:disable Lint/RedundantCopDisableDirective\n# rubocop:disable all\n"
            )
            .is_empty()
        );
    }
}
