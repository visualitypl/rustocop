//! Shared lexical directive facts for the Style directive cops. Matching is
//! ported from RuboCop's DirectiveComment (MIT, Copyright (c) 2012-26
//! Bozhidar Batsov); rustocop also accepts its own marker spelling.
use super::names::CopIndex;
use crate::source::SourceFile;
use std::{collections::HashSet, ops::Range};

pub(crate) const BAN: &str = "Style/DisableCopsWithinSourceCodeDirective";

#[derive(Debug, Clone)]
pub(crate) struct DirectiveComment {
    /// The whole comment.
    pub range: Range<usize>,
    /// The directive in it: `DirectiveComment#range`.
    pub directive: Range<usize>,
    pub line: u32,
    pub mode: &'static str,
    /// The names as written, `raw_cop_names`.
    pub names: Vec<String>,
    /// The arguments of a `push` or `next`, each with whether its sign is `+`.
    pub signed: Vec<(bool, String)>,
    pub standalone: bool,
    pub embedded: bool,
    pub pop: Option<usize>,
}
impl DirectiveComment {
    pub fn disabled(&self) -> bool {
        matches!(self.mode, "disable" | "todo")
    }
    /// Whether it is for the next statement only.
    pub fn next(&self) -> bool {
        matches!(
            self.mode,
            "disable-next" | "todo-next" | "enable-next" | "next"
        )
    }
    pub fn all_cops(&self) -> bool {
        self.names == ["all"]
    }
    pub fn disabled_all(&self) -> bool {
        self.all_cops() && matches!(self.mode, "disable" | "todo" | "disable-next" | "todo-next")
    }
    pub fn same_names(&self, other: &Self) -> bool {
        let mut a: Vec<_> = self.names.iter().collect();
        let mut b: Vec<_> = other.names.iter().collect();
        a.sort_unstable();
        b.sort_unstable();
        a == b
    }
    pub fn replacement_mode(&self) -> &'static str {
        match (
            self.signed.iter().any(|(enable, _)| *enable),
            self.signed.iter().any(|(enable, _)| !enable),
        ) {
            (true, true) => "next",
            (true, false) => "enable-next",
            _ => "disable-next",
        }
    }
    pub fn has_cops(&self) -> bool {
        if matches!(self.mode, "push" | "next") {
            !self.signed.is_empty()
        } else {
            !self.names.is_empty()
        }
    }
}

pub(crate) fn collect(file: &SourceFile) -> Vec<DirectiveComment> {
    let mut records: Vec<DirectiveComment> = Vec::new();
    let mut pushes = Vec::new();
    for range in file.comments() {
        let text = &file.bytes[range.clone()];
        let Some(found) = super::syntax::first(text) else {
            continue;
        };
        if super::is_commented_out(&text[..found.start]) {
            continue;
        }
        let line = file.line_of(range.start);
        let record = DirectiveComment {
            range: range.clone(),
            directive: range.start + found.start..range.start + found.end,
            line,
            mode: found.mode,
            names: found.names().map(str::to_owned).collect(),
            signed: (found.signed_args())
                .map(|(plus, name)| (plus, name.to_owned()))
                .collect(),
            standalone: super::starts_line(file, range.start),
            embedded: found.start != 0,
            pop: None,
        };
        if record.mode == "push" {
            pushes.push(records.len());
        }
        if record.mode == "pop"
            && let Some(push) = pushes.pop()
        {
            records[push].pop = Some(records.len());
        }
        records.push(record);
    }
    records
}

/// The departments and the names of a directive, to tell a cop that it names
/// through its department from one that it names itself.
pub(crate) struct DirectiveNames<'a> {
    departments: Vec<&'a str>,
    names: HashSet<&'a str>,
}
impl<'a> DirectiveNames<'a> {
    pub fn new(directive: &'a DirectiveComment, index: &CopIndex) -> Self {
        let names = directive.names.iter().map(String::as_str);
        Self {
            departments: (names.clone())
                .filter(|name| index.department(name).is_some())
                .collect(),
            names: names.collect(),
        }
    }
    /// `in_directive_department?`
    pub fn in_department(&self, cop: &str) -> bool {
        self.departments.iter().any(|name| cop.starts_with(name))
    }
    /// `in_directive_department?` without `overridden_by_department?`
    pub fn by_department(&self, cop: &str) -> bool {
        self.in_department(cop) && !self.names.contains(cop)
    }
}

/// The start of the first `name` in `text` that no word character follows:
/// `text.index(/#{Regexp.escape(name)}(?!\w)/)`.
pub(crate) fn find_name(text: &[u8], name: &str) -> Option<usize> {
    let mut from = 0;
    loop {
        let start = from + memchr::memmem::find(&text[from..], name.as_bytes())?;
        if !(text.get(start + name.len())).is_some_and(|&b| super::is_word(b)) {
            return Some(start);
        }
        from = start + 1;
    }
}

/// RuboCop's department of `cop`: all but its last part, such as an
/// extension's `Capybara/RSpec`.
pub(crate) fn department(cop: &str) -> &str {
    cop.rsplit_once('/')
        .map_or(cop, |(department, _)| department)
}
