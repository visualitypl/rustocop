//! Suppression analysis ported from RuboCop's CommentConfig, DisableNext and
//! PushPop (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use super::{
    comment_attachments,
    comments::{BAN, DirectiveComment},
    names::CopIndex,
    statement_ends,
};
use crate::source::SourceFile;
use ruby_prism::ParseResult;

type Span = (u32, u32);

/// What the config and the run's selection say of the cops, for directives.
#[derive(Debug, Default)]
pub struct DirectiveConfig {
    /// `registry.disabled_names(config)`: the cops of the run, those that
    /// `--only` and `--except` leave, that do not run by themselves. They
    /// are disabled from the start of the file.
    pub disabled: Vec<&'static str>,
    /// The cops that `registry.enabled?` is false of, whatever the run's
    /// selection.
    pub off: HashSet<&'static str>,
    /// Whether the config's own `Enabled: true` keeps directives from
    /// disabling Style/DisableCopsWithinSourceCodeDirective.
    pub ban_enforced: bool,
}

#[cfg(test)]
impl DirectiveConfig {
    /// A config that turns `cops` off.
    pub(crate) fn without(cops: &[&'static str]) -> Self {
        Self {
            disabled: cops.to_vec(),
            off: cops.iter().copied().collect(),
            ban_enforced: false,
        }
    }
}

/// A `DirectiveRange`: lines on which a cop is disabled, `u32::MAX` for the
/// end of the file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DisabledRange {
    pub first: u32,
    pub last: u32,
    /// The index of the opening directive in the file's records; `None` for
    /// the config.
    pub directive: Option<usize>,
}

/// `CopAnalysis`: the ranges so far, and the start and the directive of the
/// disable that is open.
#[derive(Debug, Default)]
struct CopAnalysis {
    ranges: Vec<DisabledRange>,
    open: Option<(u32, Option<usize>)>,
}

impl CopAnalysis {
    fn close(&mut self, last: u32) {
        if let Some((first, directive)) = self.open.take()
            && first <= last
        {
            self.ranges.push(DisabledRange {
                first,
                last,
                directive,
            });
        }
    }

    /// `suspend_disable`
    fn suspend(&mut self, (first, last): Span) {
        if let Some((_, directive)) = self.open {
            self.close(first.saturating_sub(1));
            self.open = Some((last.saturating_add(1), directive));
        }
    }
}

/// The analyses in the order in which RuboCop's hash gets them.
#[derive(Debug, Default)]
struct Analyses {
    cops: Vec<(Cow<'static, str>, CopAnalysis)>,
    index: HashMap<Cow<'static, str>, usize>,
}

impl Analyses {
    fn of(&mut self, cop: Cow<'static, str>) -> &mut CopAnalysis {
        let next = self.cops.len();
        let index = *self.index.entry(cop).or_insert_with_key(|cop| {
            self.cops.push((cop.clone(), CopAnalysis::default()));
            next
        });
        &mut self.cops[index].1
    }
}

/// What the directives of a file disable and enable. The ranges refer to
/// the file's `directive_records`.
#[derive(Debug, Default)]
pub struct Directives {
    analyses: Analyses,
    /// The next statement of each line with a directive for one.
    bounds: HashMap<u32, Span>,
    opt_in: HashSet<Cow<'static, str>>,
    /// RuboCop's `AmbiguousCopName`, up to the origin of the name and after.
    ambiguous: Option<(String, String)>,
    /// Whether `opt_in_cops` raised it.
    opt_in_fails: bool,
}

impl Directives {
    /// `CommentConfig#analyze` and `#opt_in_cops` from the main parse.
    pub fn parse(result: &ParseResult<'_>, file: &SourceFile) -> Self {
        file.record_comments(result);
        let records = file.directive_records();
        if records.is_empty() {
            return Self::default();
        }
        let config = file.directive_config();
        let index = file.cop_index();
        let mut found = Self {
            bounds: next_statements(result, file, records),
            ..Self::default()
        };
        for d in records {
            found.opt_in(d, index);
        }
        found.opt_in_fails = found.ambiguous.is_some();
        for &cop in &config.disabled {
            found.analyses.of(Cow::Borrowed(cop)).open = Some((0, None));
        }
        let mut stack = Vec::new();
        for (i, d) in records.iter().enumerate() {
            match d.mode {
                "push" => {
                    let open = |(_, analysis): &(_, CopAnalysis)| analysis.open;
                    stack.push(found.analyses.cops.iter().map(open).collect::<Vec<_>>());
                    for (plus, cop) in found.signed(d, index) {
                        let analysis = found.analyses.of(cop);
                        if plus {
                            analysis.close(d.line);
                        } else {
                            analysis.open.get_or_insert((d.line, Some(i)));
                        }
                    }
                }
                "pop" => {
                    let Some(saved) = stack.pop() else {
                        continue;
                    };
                    for (n, (_, analysis)) in found.analyses.cops.iter_mut().enumerate() {
                        analysis.close(d.line.saturating_sub(1));
                        let saved = saved.get(n).copied().flatten();
                        analysis.open = saved.map(|(_, directive)| (d.line, directive));
                    }
                }
                "next" => {
                    // Also looked up for a directive that has no statement.
                    let cops = found.signed(d, index);
                    let Some(&bounds) = found.bounds.get(&d.line) else {
                        continue;
                    };
                    for (plus, cop) in cops {
                        let analysis = found.analyses.of(cop);
                        if plus {
                            analysis.suspend(bounds);
                        } else {
                            analysis.ranges.push(range(bounds, i));
                        }
                    }
                }
                mode => {
                    let bounds = found.bounds.get(&d.line).copied();
                    if d.next() && bounds.is_none() {
                        continue;
                    }
                    for name in index.cop_names(d) {
                        let cop = found.qualify(index, name);
                        let analysis = found.analyses.of(cop);
                        match bounds.filter(|_| d.next()) {
                            Some(bounds) if mode == "enable-next" => analysis.suspend(bounds),
                            Some(bounds) => analysis.ranges.push(range(bounds, i)),
                            None if !d.standalone || d.embedded => {
                                if d.disabled() {
                                    analysis.ranges.push(range((d.line, d.line), i));
                                }
                            }
                            None => {
                                analysis.close(d.line);
                                if d.disabled() {
                                    analysis.open = Some((d.line, Some(i)));
                                }
                            }
                        }
                    }
                }
            }
        }
        for (cop, analysis) in &mut found.analyses.cops {
            analysis.close(u32::MAX);
            // `prevent_directive_disabling?`
            if config.ban_enforced && cop == BAN {
                analysis.ranges.clear();
            }
        }
        found
    }

    /// `qualified_cop_name`, which raises for an ambiguous name.
    fn qualify(&mut self, index: &CopIndex, name: &str) -> Cow<'static, str> {
        let name = name.trim_ascii();
        index.qualify(name).unwrap_or_else(|cops| {
            let badge = super::names::badge(name);
            self.ambiguous.get_or_insert_with(|| {
                (
                    format!("Ambiguous cop name `{badge}` used in "),
                    format!(
                        " needs department qualifier. Did you mean {}?",
                        cops.join(" or ")
                    ),
                )
            });
            Cow::Owned(name.to_owned())
        })
    }

    /// `resolve_push_cops`: the arguments by sign, in the order in which the
    /// signs first appear.
    fn signed(&mut self, d: &DirectiveComment, index: &CopIndex) -> Vec<(bool, Cow<'static, str>)> {
        let mut args: Vec<_> = d.signed.iter().collect();
        if let Some(&&(first, _)) = args.first() {
            args.sort_by_key(|(plus, _)| *plus != first);
        }
        (args.into_iter())
            .flat_map(|(plus, name)| self.expand(index, name).into_iter().map(|cop| (*plus, cop)))
            .collect()
    }

    /// `expand_cop_name`
    fn expand(&mut self, index: &CopIndex, name: &str) -> Vec<Cow<'static, str>> {
        match index.department(name) {
            Some(names) => names.iter().map(|&cop| Cow::Borrowed(cop)).collect(),
            None => vec![self.qualify(index, name)],
        }
    }

    /// `opted_in_by`: a plain `enable` switches on only the cops that it
    /// names in full, as it usually ends a `disable`.
    fn opt_in(&mut self, d: &DirectiveComment, index: &CopIndex) {
        match d.mode {
            "push" | "next" => {
                for (_, name) in d.signed.iter().filter(|(plus, _)| *plus) {
                    let cops = self.expand(index, name);
                    self.opt_in.extend(cops);
                }
            }
            "enable" | "enable-next" if d.all_cops() => {}
            "enable" => {
                let names = d.names.iter().filter(|name| index.has_cop(name));
                self.opt_in.extend(names.cloned().map(Cow::Owned));
            }
            "enable-next" => {
                let names = index.cop_names(d).into_iter();
                self.opt_in
                    .extend(names.map(|name| Cow::Owned(name.to_owned())));
            }
            _ => {}
        }
    }

    /// `cop_opted_in?`: whether a directive switches `cop` on. It stays
    /// disabled outside of the lines that the directive enables it on.
    pub(crate) fn opts_in(&self, cop: &str) -> bool {
        self.opt_in.contains(cop)
    }

    /// RuboCop's error for a name of a file, `origin`, that cops of several
    /// departments have.
    pub(crate) fn ambiguous(&self, origin: &str) -> Option<String> {
        let (before, after) = self.ambiguous.as_ref()?;
        Some(format!("{before}{origin}{after}"))
    }

    /// Whether the ambiguous name is one to switch on, which RuboCop looks up
    /// outside any cop.
    pub(crate) fn opt_in_fails(&self) -> bool {
        self.opt_in_fails
    }

    /// Whether `cop` may report an offense on `line`.
    pub fn is_enabled(&self, cop: &str, line: u32) -> bool {
        self.is_enabled_for_lines(cop, line, line)
    }

    /// `cop_enabled_at_lines?`: a disabled line anywhere in an offense
    /// suppresses it.
    pub fn is_enabled_for_lines(&self, cop: &str, first: u32, last: u32) -> bool {
        debug_assert!(first <= last);
        !(self.disabled_ranges(cop).iter()).any(|r| r.last >= first && r.first <= last)
    }

    /// CommentsHelp distinguishes containing / contained disabled intervals
    /// from a merely overlapping interval. `lines` is physical, end-exclusive.
    pub(crate) fn contains_disables(&self, cop: &str, lines: std::ops::Range<u32>) -> bool {
        let (first, last) = (lines.start, lines.end.saturating_sub(1));
        !lines.is_empty()
            && (self.disabled_ranges(cop).iter())
                .any(|r| r.first <= first && r.last >= last || r.first >= first && r.last <= last)
    }

    /// Whether nothing is disabled.
    pub fn is_empty(&self) -> bool {
        self.all_ranges().all(|(_, ranges)| ranges.is_empty())
    }

    pub(crate) fn statement_bounds(&self, directive: &DirectiveComment) -> Option<Span> {
        self.bounds.get(&directive.line).copied()
    }

    /// `cop_disabled_line_ranges[cop]`
    pub(crate) fn disabled_ranges(&self, cop: &str) -> &[DisabledRange] {
        match self.analyses.index.get(cop) {
            Some(&index) => &self.analyses.cops[index].1.ranges,
            None => &[],
        }
    }

    /// `cop_disabled_line_ranges`
    pub(crate) fn all_ranges(&self) -> impl Iterator<Item = (&str, &[DisabledRange])> {
        (self.analyses.cops.iter()).map(|(cop, analysis)| (&**cop, &analysis.ranges[..]))
    }
}

fn range((first, last): Span, directive: usize) -> DisabledRange {
    DisabledRange {
        first,
        last,
        directive: Some(directive),
    }
}

/// `statement_scope_after` for the directives for the next statement, by
/// their lines.
fn next_statements(
    result: &ParseResult<'_>,
    file: &SourceFile,
    records: &[DirectiveComment],
) -> HashMap<u32, Span> {
    let next: Vec<_> = (records.iter())
        .filter(|d| d.standalone && d.next())
        .collect();
    if next.is_empty() {
        return HashMap::new();
    }
    let attachments = comment_attachments(file);
    let lines = (next.iter())
        .filter_map(|d| attachments.get(&d.line).copied())
        .collect();
    let ends: HashMap<_, _> = statement_ends(&result.node(), file, lines)
        .into_iter()
        .collect();
    (next.iter())
        .filter_map(|d| {
            let line = attachments.get(&d.line)?;
            Some((d.line, (*line, *ends.get(line)?)))
        })
        .collect()
}
