//! RuboCop's formatters, `lib/rubocop/formatter` (MIT License, Copyright (c)
//! 2012-26 Bozhidar Batsov), over a rustocop report: `progress`, `clang`,
//! `simple`, `quiet`, `emacs`, `files`, `tap`, `worst`, `markdown` and
//! `junit`. rustocop's `text`, `github` and `offenses` formats are its own.
//!
//! An offense records where it starts and not where it ends, so the line of
//! `^` under a source line covers one character, unless the offense goes on
//! to a later line, which RuboCop marks to the end of the first one.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use crate::{offense::Severity, pipeline::RunReport};

/// What the formatters read besides the report.
pub struct Context<'a> {
    pub report: &'a RunReport,
    /// The run's config, for `-E` and `-S`.
    pub config: &'a crate::config::ResolvedConfig,
    /// Whether a cop has corrections that the config keeps: RuboCop's
    /// `correctable?` of its offenses.
    pub correctable: &'a dyn Fn(&str) -> bool,
    /// `-a` without `-A`: the summary counts what `-A` would correct.
    pub safe_autocorrect: bool,
    /// RuboCop's `display_cop_names?`: messages start with the cop's name.
    pub display_cop_names: bool,
    /// `-E`: messages end with the cop's `Details`.
    pub extra_details: bool,
    /// `-S`: messages end with the cop's style guide and reference URLs.
    pub display_style_guide: bool,
    /// `--display-only-failed`: `junit` lists only the cops that report.
    pub display_only_failed: bool,
    /// The current directory, which `emacs`, `files` and `junit` show
    /// absolute paths from.
    pub cwd: PathBuf,
    /// Source lines by file, read when a format shows them.
    sources: RefCell<HashMap<PathBuf, Vec<String>>>,
}

impl<'a> Context<'a> {
    pub fn new(
        report: &'a RunReport,
        correctable: &'a dyn Fn(&str) -> bool,
        config: &'a crate::config::ResolvedConfig,
    ) -> Self {
        Context {
            report,
            config,
            correctable,
            safe_autocorrect: report.fix && !report.fix_unsafe,
            display_cop_names: true,
            extra_details: false,
            display_style_guide: false,
            display_only_failed: false,
            cwd: std::env::current_dir().unwrap_or_default(),
            sources: RefCell::default(),
        }
    }

    /// The file at `shown`, absolute (RuboCop's file names).
    fn absolute(&self, shown: &Path) -> PathBuf {
        self.cwd.join(shown)
    }

    /// The file at `shown`, relative to the current directory
    /// (`PathUtil.relative_path`).
    fn relative(&self, shown: &Path) -> String {
        crate::config::rubocop::relative_path(
            &self.absolute(shown).to_string_lossy(),
            &self.cwd.to_string_lossy(),
        )
    }

    /// Line `line` of the file at `shown`, as it is now (`location.source_line`).
    fn source_line(&self, shown: &Path, line: u32) -> String {
        let mut sources = self.sources.borrow_mut();
        let lines = sources.entry(shown.to_path_buf()).or_insert_with(|| {
            let bytes = match &self.report.stdin_source {
                Some(bytes) if self.report.inspected.len() == 1 => bytes.clone(),
                _ => std::fs::read(self.absolute(shown)).unwrap_or_default(),
            };
            String::from_utf8_lossy(&bytes)
                .split('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
                .collect()
        });
        (lines.get((line as usize).saturating_sub(1)).cloned()).unwrap_or_default()
    }
}

/// An offense's state, as the formatters mark it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
    Uncorrected,
    Correctable,
    Corrected,
}

/// One offense as RuboCop reports it: its message starts with the cop's
/// name when cop names are displayed.
pub(crate) struct Entry<'a> {
    pub line: u32,
    pub col: u32,
    end_line: u32,
    pub severity: Severity,
    pub cop: &'a str,
    pub message: String,
    pub status: Status,
    /// The line of a corrected offense, in the pass that corrected it.
    source: Option<String>,
}

impl Entry<'_> {
    /// `[Corrected] `, `[Correctable] ` or nothing, then the message.
    fn marked(&self) -> String {
        let mark = match self.status {
            Status::Corrected => "[Corrected] ",
            Status::Correctable => "[Correctable] ",
            Status::Uncorrected => "",
        };
        format!("{mark}{}", self.message)
    }

    /// [`Entry::marked`] with its `` `code` `` as `code`: the text formats
    /// colour what is in backticks, and drop them (`annotate_message`).
    fn annotated(&self) -> String {
        let marked = self.marked();
        let mut out = String::with_capacity(marked.len());
        let mut rest = marked.as_str();
        while let Some(open) = rest.find('`') {
            let Some(close) = rest[open + 1..].find('`') else {
                break;
            };
            out.push_str(&rest[..open]);
            out.push_str(&rest[open + 1..open + 1 + close]);
            rest = &rest[open + close + 2..];
        }
        out.push_str(rest);
        out
    }
}

/// The offenses of one inspected file.
pub(crate) struct File<'a> {
    pub shown: &'a Path,
    pub entries: Vec<Entry<'a>>,
}

/// Every inspected file and its offenses, in the order of the run: the
/// corrected ones (each where it was when it was corrected) and the rest,
/// without repeats and sorted as RuboCop's `Offense#<=>` sorts them.
pub(crate) fn files<'a>(cx: &Context<'a>) -> Vec<File<'a>> {
    let report = cx.report;
    let results: HashMap<&Path, &crate::pipeline::FileResult> = report
        .results
        .iter()
        .map(|result| (result.shown.as_path(), result))
        .collect();
    let mut errors: HashMap<&Path, Vec<&crate::pipeline::LintError>> = HashMap::new();
    for error in &report.errors {
        if error.position.is_some() {
            errors.entry(error.path.as_path()).or_default().push(error);
        }
    }
    // `MessageAnnotator#annotate`.
    let annotations = RefCell::new(HashMap::new());
    let message = |cop: &str, message: &str| {
        let mut text = if cx.display_cop_names {
            format!("{cop}: {message}")
        } else {
            message.to_owned()
        };
        if cx.extra_details || cx.display_style_guide {
            let mut annotations = annotations.borrow_mut();
            let (details, urls) = annotations
                .entry(cop.to_owned())
                .or_insert_with(|| cx.config.annotations(cop));
            if cx.extra_details
                && let Some(details) = details
            {
                text = format!("{text} {details}");
            }
            if cx.display_style_guide && !urls.is_empty() {
                text = format!("{text} ({})", urls.join(", "));
            }
        }
        text
    };
    let status = |cop: &str| {
        if (cx.correctable)(cop) {
            Status::Correctable
        } else {
            Status::Uncorrected
        }
    };
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    for shown in &report.inspected {
        if !seen.insert(shown.as_path()) {
            continue;
        }
        let mut entries = Vec::new();
        if let Some(result) = results.get(shown.as_path()) {
            for (offense, line) in &result.corrected {
                entries.push(Entry {
                    line: offense.line,
                    col: offense.col,
                    end_line: offense.end_line,
                    severity: offense.severity,
                    cop: offense.cop,
                    message: message(offense.cop, &offense.message),
                    status: Status::Corrected,
                    source: Some(line.clone()),
                });
            }
            for offense in &result.global_offenses {
                entries.push(Entry {
                    line: 1,
                    col: 1,
                    end_line: 1,
                    severity: offense.severity,
                    cop: offense.cop,
                    message: message(offense.cop, &offense.message),
                    status: status(offense.cop),
                    source: None,
                });
            }
            for offense in &result.offenses {
                entries.push(Entry {
                    line: offense.line,
                    col: offense.col,
                    end_line: offense.end_line,
                    severity: offense.severity,
                    cop: offense.cop,
                    message: message(offense.cop, &offense.message),
                    status: status(offense.cop),
                    source: None,
                });
            }
        }
        // A syntax error is a fatal offense of Lint/Syntax.
        for error in errors.get(shown.as_path()).into_iter().flatten() {
            let (line, col) = error.position.unwrap_or((1, 1));
            let text = error.message.strip_suffix(" (Lint/Syntax)");
            entries.push(Entry {
                line,
                col,
                end_line: line,
                severity: Severity::Fatal,
                cop: "Lint/Syntax",
                message: message("Lint/Syntax", text.unwrap_or(&error.message)),
                status: Status::Uncorrected,
                source: None,
            });
        }
        // `flatten.uniq` keeps the first; `sort` is stable.
        entries.sort_by(|a, b| {
            (a.line, a.col, a.cop, &a.message, a.severity)
                .cmp(&(b.line, b.col, b.cop, &b.message, b.severity))
        });
        entries.dedup_by(|later, kept| {
            (
                later.line,
                later.col,
                later.cop,
                &later.message,
                later.severity,
            ) == (kept.line, kept.col, kept.cop, &kept.message, kept.severity)
        });
        files.push(File { shown, entries });
    }
    files
}

/// `TextUtil.pluralize`.
fn pluralize(count: usize, thing: &str, no_for_zero: bool) -> String {
    match count {
        0 if no_for_zero => format!("no {thing}s"),
        1 => format!("1 {thing}"),
        _ => format!("{count} {thing}s"),
    }
}

/// `SimpleTextFormatter::Report#summary`.
fn summary(cx: &Context<'_>, files: &[File<'_>]) -> String {
    let entries = files.iter().flat_map(|file| &file.entries);
    let offenses = entries.clone().count();
    let corrected = entries
        .clone()
        .filter(|e| e.status == Status::Corrected)
        .count();
    let correctable = entries.filter(|e| e.status == Status::Correctable).count();
    let inspected = pluralize(cx.report.files_inspected, "file", false);
    let detected = pluralize(offenses, "offense", true);
    let correctable_text = if cx.safe_autocorrect {
        format!(
            "{} can be corrected with `rubocop -A`",
            pluralize(correctable, "more offense", false)
        )
    } else {
        format!(
            "{} autocorrectable",
            pluralize(correctable, "offense", false)
        )
    };
    let corrected_text = format!("{} corrected", pluralize(corrected, "offense", false));
    match (corrected > 0, correctable > 0) {
        (true, true) => {
            format!(
                "{inspected} inspected, {detected} detected, {corrected_text}, {correctable_text}"
            )
        }
        (true, false) => format!("{inspected} inspected, {detected} detected, {corrected_text}"),
        (false, true) => format!("{inspected} inspected, {detected} detected, {correctable_text}"),
        (false, false) => format!("{inspected} inspected, {detected} detected"),
    }
}

/// `simple`, and `quiet`, which leaves out the summary of a clean run.
pub fn simple(cx: &Context<'_>, quiet: bool) -> String {
    let files = files(cx);
    let mut out = String::new();
    for file in &files {
        if file.entries.is_empty() {
            continue;
        }
        let _ = writeln!(out, "== {} ==", file.shown.display());
        for entry in &file.entries {
            let _ = writeln!(
                out,
                "{}:{:>3}:{:>3}: {}",
                entry.severity.letter(),
                entry.line,
                entry.col,
                entry.annotated()
            );
        }
    }
    let offenses = files.iter().map(|file| file.entries.len()).sum::<usize>();
    if !quiet || offenses > 0 {
        let _ = write!(out, "\n{}\n", summary(cx, &files));
    }
    out
}

/// `emacs`: one line per offense, with the file's absolute path.
pub fn emacs(cx: &Context<'_>) -> String {
    let mut out = String::new();
    for file in files(cx) {
        let path = cx.absolute(file.shown);
        for entry in &file.entries {
            let _ = writeln!(
                out,
                "{}:{}:{}: {}: {}",
                path.display(),
                entry.line,
                entry.col,
                entry.severity.letter(),
                entry.marked().replace('\n', " ")
            );
        }
    }
    out
}

/// `files`: the absolute path of each file with offenses.
pub fn file_list(cx: &Context<'_>) -> String {
    let mut out = String::new();
    for file in files(cx) {
        if !file.entries.is_empty() {
            let _ = writeln!(out, "{}", cx.absolute(file.shown).display());
        }
    }
    out
}

/// `worst`'s table of counts: most first, then by name; then the total.
fn counts_table(counts: &BTreeMap<String, usize>, files: usize) -> String {
    let total: usize = counts.values().sum();
    let mut ordered: Vec<(&String, &usize)> = counts.iter().collect();
    // Ties in `Pathname` order, which puts `/` first.
    let key = |name: &str| name.replace('/', "\0");
    ordered.sort_by(|a, b| b.1.cmp(a.1).then_with(|| key(a.0).cmp(&key(b.0))));
    let width = total.to_string().len() + 2;
    let mut out = String::from("\n");
    for (name, count) in ordered {
        let _ = writeln!(out, "{count:<width$}{name}");
    }
    let _ = write!(
        out,
        "--\n{total}  Total in {}\n\n",
        pluralize(files, "file", false)
    );
    out
}

/// `worst`: the offenses of each file, most first.
pub fn worst(cx: &Context<'_>) -> String {
    let files = files(cx);
    let counts: BTreeMap<String, usize> = files
        .iter()
        .filter(|file| !file.entries.is_empty())
        .map(|file| (cx.relative(file.shown), file.entries.len()))
        .collect();
    counts_table(&counts, counts.len())
}

/// `markdown`.
pub fn markdown(cx: &Context<'_>) -> String {
    let files = files(cx);
    let offenses = files.iter().map(|file| file.entries.len()).sum::<usize>();
    let mut out = format!(
        "# RuboCop Inspection Report\n\n{} inspected, {} detected:\n\n",
        pluralize(cx.report.files_inspected, "file", false),
        pluralize(offenses, "offense", true)
    );
    for file in &files {
        if file.entries.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "### {} - ({})",
            cx.relative(file.shown),
            pluralize(file.entries.len(), "offense", false)
        );
        for entry in &file.entries {
            let _ = write!(
                out,
                "  * **Line # {} - {}:** {}\n\n",
                entry.line,
                entry.severity.as_str(),
                entry.message
            );
            let mut code =
                (entry.source.clone()).unwrap_or_else(|| cx.source_line(file.shown, entry.line));
            if entry.end_line != entry.line {
                code.push_str(" ...");
            }
            if !code.trim().is_empty() {
                let _ = write!(out, "    ```rb\n    {code}\n    ```\n\n");
            }
        }
    }
    out
}

/// `junit`: a test case for each cop on each file.
pub fn junit(cx: &Context<'_>) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let files = files(cx);
    let offenses = files.iter().map(|file| file.entries.len()).sum::<usize>();
    let cwd = format!("{}/", cx.cwd.display());
    // Each file's config's cops, the first time the file is inspected.
    let mut config_of = HashMap::new();
    for (shown, config) in cx.report.inspected.iter().zip(&cx.report.inspected_cops) {
        config_of.entry(shown.as_path()).or_insert(*config);
    }
    let mut out = String::from("<?xml version='1.0'?>\n<testsuites>\n");
    let _ = writeln!(
        out,
        "  <testsuite name='rubocop' tests='{}' failures='{offenses}'>",
        files.len()
    );
    for file in &files {
        let absolute = cx.absolute(file.shown).display().to_string();
        let classname = absolute
            .strip_suffix(".rb")
            .unwrap_or(&absolute)
            .replace(&cwd, "");
        let classname = escape(&classname.replace('/', "."));
        let cops = (config_of.get(file.shown)).and_then(|config| cx.report.cops.get(*config));
        for cop in cops.into_iter().flatten() {
            let failures: Vec<&Entry<'_>> = file
                .entries
                .iter()
                .filter(|entry| entry.cop == *cop)
                .collect();
            if failures.is_empty() {
                if !cx.display_only_failed {
                    let _ = writeln!(out, "    <testcase classname='{classname}' name='{cop}'/>");
                }
                continue;
            }
            let _ = writeln!(out, "    <testcase classname='{classname}' name='{cop}'>");
            for entry in failures {
                let _ = writeln!(
                    out,
                    "      <failure type='{cop}' message='{}'>",
                    escape(&entry.message)
                );
                let _ = writeln!(
                    out,
                    "        {}",
                    escape(&format!("{absolute}:{}:{}", entry.line, entry.col))
                );
                out.push_str("      </failure>\n");
            }
            out.push_str("    </testcase>\n");
        }
    }
    out.push_str("  </testsuite>\n</testsuites>\n");
    out
}

/// The source line of an offense and the `^` under it
/// (`ClangStyleFormatter#report_line` and `#report_highlighted_area`), each
/// after `prefix`; nothing for a blank line.
fn source_and_highlight(
    cx: &Context<'_>,
    file: &File<'_>,
    entry: &Entry<'_>,
    prefix: &str,
) -> String {
    let line = (entry.source.clone()).unwrap_or_else(|| cx.source_line(file.shown, entry.line));
    if line.trim().is_empty() {
        return String::new();
    }
    let multiline = entry.end_line != entry.line;
    let mut out = String::new();
    let _ = writeln!(out, "{prefix}{line}{}", if multiline { " ..." } else { "" });
    let before: String = line.chars().take(entry.col as usize - 1).collect();
    let highlighted: String = if multiline {
        line.chars().skip(entry.col as usize - 1).collect()
    } else {
        line.chars().skip(entry.col as usize - 1).take(1).collect()
    };
    let tabs: String = before.chars().filter(|&c| c == '\t').collect();
    let others: String = before.chars().filter(|&c| c != '\t').collect();
    let _ = writeln!(
        out,
        "{prefix}{tabs}{}{}",
        " ".repeat(unicode_width::UnicodeWidthStr::width(others.as_str())),
        "^".repeat(unicode_width::UnicodeWidthStr::width(highlighted.as_str()))
    );
    out
}

/// The offenses of a file in `clang`'s layout.
fn clang_file(cx: &Context<'_>, file: &File<'_>, out: &mut String) {
    for entry in &file.entries {
        let _ = writeln!(
            out,
            "{}:{}:{}: {}: {}",
            file.shown.display(),
            entry.line,
            entry.col,
            entry.severity.letter(),
            entry.annotated()
        );
        out.push_str(&source_and_highlight(cx, file, entry, ""));
    }
}

/// `clang`: each offense with its source line, then the summary.
pub fn clang(cx: &Context<'_>) -> String {
    let files = files(cx);
    let mut out = String::new();
    for file in &files {
        clang_file(cx, file, &mut out);
    }
    let _ = write!(out, "\n{}\n", summary(cx, &files));
    out
}

/// `progress`, RuboCop's default: a mark per file, then the offenses as
/// `clang` shows them.
pub fn progress(cx: &Context<'_>) -> String {
    let files = files(cx);
    let mut out = format!(
        "Inspecting {}\n",
        pluralize(cx.report.target_count, "file", false)
    );
    for file in &files {
        // `max_by` keeps the first of the highest.
        let mark = file
            .entries
            .iter()
            .fold(None::<&Entry<'_>>, |best, entry| match best {
                Some(best) if best.severity >= entry.severity => Some(best),
                _ => Some(entry),
            })
            .map_or('.', |entry| entry.severity.letter());
        out.push(mark);
    }
    out.push('\n');
    if files.iter().any(|file| !file.entries.is_empty()) {
        out.push_str("\nOffenses:\n\n");
        for file in &files {
            clang_file(cx, file, &mut out);
        }
    }
    let _ = write!(out, "\n{}\n", summary(cx, &files));
    out
}

/// `tap`: a TAP test per file.
pub fn tap(cx: &Context<'_>) -> String {
    let files = files(cx);
    let mut out = format!("1..{}\n", cx.report.target_count);
    for (index, file) in files.iter().enumerate() {
        let number = index + 1;
        if file.entries.is_empty() {
            let _ = writeln!(out, "ok {number} - {}", file.shown.display());
            continue;
        }
        let _ = writeln!(out, "not ok {number} - {}", file.shown.display());
        for entry in &file.entries {
            let _ = writeln!(
                out,
                "# {}:{}:{}: {}: {}",
                file.shown.display(),
                entry.line,
                entry.col,
                entry.severity.letter(),
                entry.annotated()
            );
            out.push_str(&source_and_highlight(cx, file, entry, "# "));
        }
    }
    let _ = write!(out, "\n{}\n", summary(cx, &files));
    out
}
