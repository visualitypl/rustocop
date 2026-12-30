//! Offense model: departments, severities, and the offenses cops report.

use std::fmt;

use crate::corrections::Edit;

/// The cop departments rustocop ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Department {
    /// Safety checks that flag likely bugs.
    Lint,
    /// Idiomatic Ruby style.
    Style,
    /// Naming conventions.
    Naming,
    /// Checks for potentially dangerous API usage.
    Security,
    /// Formatting concerns (only line length in v0.1).
    Layout,
    /// Method and block complexity metrics.
    Metrics,
    /// Bundler manifest and lockfile conventions.
    Bundler,
    /// Ruby gem specification conventions.
    Gemspec,
    /// Migration aids for directive comments.
    Migration,
    /// The rubocop-performance plugin's cops.
    Performance,
}

impl Department {
    /// All departments.
    pub const ALL: &'static [Department] = &[
        Department::Lint,
        Department::Style,
        Department::Naming,
        Department::Security,
        Department::Layout,
        Department::Metrics,
        Department::Bundler,
        Department::Gemspec,
        Department::Migration,
        Department::Performance,
    ];

    /// The department's name, as used in cop names and config keys.
    pub fn as_str(self) -> &'static str {
        match self {
            Department::Lint => "Lint",
            Department::Style => "Style",
            Department::Naming => "Naming",
            Department::Security => "Security",
            Department::Layout => "Layout",
            Department::Metrics => "Metrics",
            Department::Bundler => "Bundler",
            Department::Gemspec => "Gemspec",
            Department::Migration => "Migration",
            Department::Performance => "Performance",
        }
    }

    /// The plugin a config loads for the department's cops, `None` for
    /// RuboCop's own.
    pub fn plugin(self) -> Option<&'static str> {
        match self {
            Department::Performance => Some(crate::cops::performance::PLUGIN),
            _ => None,
        }
    }

    /// Parse a department name (case-sensitive).
    pub fn parse(s: &str) -> Option<Self> {
        Department::ALL.iter().copied().find(|d| d.as_str() == s)
    }
}

impl fmt::Display for Department {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The severity attached to an offense, as RuboCop names them, from the
/// lowest. Offenses below the run's fail level (`FailLevel`, `refactor` by
/// default) do not fail it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Information only, set by a config's `Severity`.
    Info,
    /// Code that works but could be structured better (`Metrics`).
    Refactor,
    /// A style or convention offense.
    Convention,
    /// A warning.
    Warning,
    /// An error.
    Error,
    /// A fatal error.
    Fatal,
}

impl Severity {
    /// RuboCop's default severity for a cop: `warning` for `Lint` and
    /// `Security` and the cops its `default.yml` marks so, `refactor` for
    /// `Metrics`, `convention` otherwise.
    pub fn for_cop(cop_name: &str) -> Self {
        const WARNINGS: &[&str] = &[
            "Bundler/DuplicatedGem",
            "Bundler/DuplicatedGroup",
            "Bundler/InsecureProtocolSource",
            "Gemspec/DeprecatedAttributeAssignment",
            "Gemspec/DuplicatedAssignment",
            "Gemspec/RequireMFA",
            "Gemspec/RequiredRubyVersion",
            "Gemspec/RubyVersionGlobalsUsage",
            "Layout/BeginEndAlignment",
            "Layout/DefEndAlignment",
            "Layout/EndAlignment",
        ];
        match department_of(cop_name) {
            Department::Lint | Department::Security => Severity::Warning,
            Department::Metrics => Severity::Refactor,
            _ if WARNINGS.contains(&cop_name) => Severity::Warning,
            _ => Severity::Convention,
        }
    }

    /// The severities, from the lowest.
    pub const ALL: [Severity; 6] = [
        Severity::Info,
        Severity::Refactor,
        Severity::Convention,
        Severity::Warning,
        Severity::Error,
        Severity::Fatal,
    ];

    /// The severity of a name, as printed in output, or of its letter
    /// (RuboCop's `Severity.new`).
    pub fn parse(name: &str) -> Option<Self> {
        Severity::ALL
            .into_iter()
            .find(|s| s.as_str() == name || name.len() == 1 && name.starts_with(s.letter()))
    }

    /// The severity name, as printed in output.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Refactor => "refactor",
            Severity::Convention => "convention",
            Severity::Warning => "warning",
            Severity::Error => "error",
            Severity::Fatal => "fatal",
        }
    }

    /// The single-letter severity marker, as printed in text output.
    pub fn letter(self) -> char {
        match self {
            Severity::Info => 'I',
            Severity::Refactor => 'R',
            Severity::Convention => 'C',
            Severity::Warning => 'W',
            Severity::Error => 'E',
            Severity::Fatal => 'F',
        }
    }
}

/// A replacement of a half-open byte range in the original source snapshot.
/// Empty ranges insert text; an empty replacement deletes the range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    /// Byte offsets into the source, start inclusive and end exclusive.
    pub range: std::ops::Range<usize>,
    /// Replacement source text.
    pub replacement: String,
}

/// A single reported offense.
#[derive(Debug, Clone, PartialEq)]
pub struct Offense {
    /// Optional correction, applied only when its cop declares safe fixes.
    pub correction: Option<Correction>,
    /// The full cop name, e.g. `Lint/Debugger`.
    pub cop: &'static str,
    /// The severity of the offense.
    pub severity: Severity,
    /// Human-readable description of the offense.
    pub message: String,
    /// 1-based first line of the offense highlight.
    pub line: u32,
    /// 1-based inclusive last line of the highlight (not the enclosing node).
    /// Equal to `line` for a single-line offense.
    pub end_line: u32,
    /// 1-based (character) column of the offense.
    pub col: u32,
}

/// The cops that make their corrections apart from their offenses, in
/// `correct` instead of `add_offense`'s block: the offenses do not count as
/// correctable, and no directive keeps the cop from correcting.
const CORRECT_APART: &[&str] = &["Style/BisectedAttrAccessor"];

/// Cops that leave code inside the code they correct to the next pass
/// (`ignore_node`).
const LEAVE_NESTED: &[&str] = &[
    "Lint/LiteralAsCondition",
    "Lint/NumberConversion",
    "Style/ClassMethodsDefinitions",
    "Style/SingleArgumentDig",
];

impl Offense {
    /// Whether RuboCop's cop leaves this offense to the next pass when its
    /// correction clashes with one before it, and does not fail.
    pub(crate) fn left_when_nested(&self) -> bool {
        LEAVE_NESTED.contains(&self.cop)
    }

    /// Whether RuboCop's offense is `correctable?`.
    pub fn correctable(&self) -> bool {
        self.correction.is_some() && !self.corrects_apart()
    }

    /// Whether the correction applies even where the offense is disabled.
    pub(crate) fn corrects_apart(&self) -> bool {
        CORRECT_APART.contains(&self.cop)
    }
}

/// A nonfatal finding about the whole supplied file, not a source range.
///
/// Deliberately has neither positions nor a correction: filename conventions
/// and missing gemspec declarations cannot claim a source highlight or repair.
#[derive(Debug, Clone)]
pub struct GlobalOffense {
    /// The full cop name.
    pub cop: &'static str,
    /// The severity of the finding.
    pub severity: Severity,
    /// Human-readable description.
    pub message: String,
}

impl Correction {
    /// One correction from several edits of the original source, as
    /// RuboCop's corrector combines them: of the insertions and replacements
    /// that a cop gives as pairs, insertions at one offset keep the given
    /// order. `None` when edits clash (upstream's clobbering error) or the
    /// text between two edits is not UTF-8. The file keeps the edits, for
    /// the corrections of other cops to merge with.
    pub(crate) fn from_edits(
        file: &crate::source::SourceFile,
        edits: Vec<impl Into<Edit>>,
    ) -> Option<Correction> {
        let edits: Vec<_> = edits.into_iter().map(Into::into).collect();
        let (range, replacement) = crate::corrections::combined(&file.bytes, &edits)?;
        let correction = Correction::replacing(&file.bytes, range, replacement)?;
        crate::corrections::SeparateEdits::keep(file, &correction.range, edits);
        Some(correction)
    }

    /// RuboCop's `corrector.insert_before(range, text)`.
    pub(crate) fn insert_before(
        file: &crate::source::SourceFile,
        range: std::ops::Range<usize>,
        text: impl Into<String>,
    ) -> Option<Correction> {
        Correction::from_edits(file, vec![Edit::Before(range, text.into())])
    }

    /// RuboCop's `corrector.insert_after(range, text)`.
    pub(crate) fn insert_after(
        file: &crate::source::SourceFile,
        range: std::ops::Range<usize>,
        text: impl Into<String>,
    ) -> Option<Correction> {
        Correction::from_edits(file, vec![Edit::After(range, text.into())])
    }

    /// The correction that replaces `range`. When the replacement is not
    /// UTF-8, the bytes it shares with either end of the range are left out;
    /// `None` when the rest is not UTF-8 either.
    pub fn replacing(
        source: &[u8],
        range: std::ops::Range<usize>,
        replacement: Vec<u8>,
    ) -> Option<Correction> {
        let replacement = match String::from_utf8(replacement) {
            Ok(replacement) => return Some(Correction { range, replacement }),
            Err(error) => error.into_bytes(),
        };
        fn shared<'a>(a: impl Iterator<Item = &'a u8>, b: impl Iterator<Item = &'a u8>) -> usize {
            a.zip(b).take_while(|(a, b)| a == b).count()
        }
        let old = &source[range.clone()];
        let head = shared(old.iter(), replacement.iter());
        let tail = shared(old[head..].iter().rev(), replacement[head..].iter().rev());
        Some(Correction {
            range: range.start + head..range.end - tail,
            replacement: String::from_utf8(replacement[head..replacement.len() - tail].to_vec())
                .ok()?,
        })
    }
}

/// RuboCop's `range_with_surrounding_space(side: :right)` end: spaces and
/// tabs, then line breaks.
pub fn space_right(source: &[u8], mut pos: usize) -> usize {
    while matches!(source.get(pos), Some(b' ' | b'\t')) {
        pos += 1;
    }
    while source.get(pos) == Some(&b'\n') {
        pos += 1;
    }
    pos
}

/// RuboCop's `range_with_surrounding_space(side: :right, newlines: false)`
/// end: spaces and tabs only.
pub fn space_right_blank(source: &[u8], mut pos: usize) -> usize {
    while matches!(source.get(pos), Some(b' ' | b'\t')) {
        pos += 1;
    }
    pos
}

/// RuboCop's `range_with_surrounding_space(side: :left)` start: spaces and
/// tabs, then line breaks, before `pos`.
pub fn space_left(source: &[u8], mut pos: usize) -> usize {
    while pos > 0 && matches!(source[pos - 1], b' ' | b'\t') {
        pos -= 1;
    }
    while pos > 0 && source[pos - 1] == b'\n' {
        pos -= 1;
    }
    pos
}

/// The department part of a full cop name (`Lint/Debugger` -> `Lint`).
///
/// Unknown departments resolve to `Lint`; this is only a fallback for offense
/// rendering — config validation never uses it.
pub fn department_of(cop_name: &str) -> Department {
    cop_name
        .split('/')
        .next()
        .and_then(Department::parse)
        .unwrap_or(Department::Lint)
}

#[cfg(test)]
mod tests {
    use super::Severity;

    #[test]
    fn severities_follow_rubocops_defaults() {
        for (cop, severity) in [
            ("Lint/Debugger", Severity::Warning),
            ("Security/Eval", Severity::Warning),
            ("Metrics/AbcSize", Severity::Refactor),
            ("Style/StringLiterals", Severity::Convention),
            ("Layout/EndAlignment", Severity::Warning),
            ("Layout/IndentationWidth", Severity::Convention),
            ("Gemspec/RequireMFA", Severity::Warning),
            ("Bundler/OrderedGems", Severity::Convention),
        ] {
            assert_eq!(Severity::for_cop(cop), severity, "{cop}");
        }
        assert_eq!(Severity::Refactor.letter(), 'R');
        assert_eq!(Severity::Warning.as_str(), "warning");
        assert_eq!(Severity::parse("info"), Some(Severity::Info));
        assert_eq!(Severity::parse("F"), Some(Severity::Fatal));
        assert_eq!(Severity::parse("f"), None);
        assert!(Severity::Info < Severity::Refactor && Severity::Error < Severity::Fatal);
    }
}
