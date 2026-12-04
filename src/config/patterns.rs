//! The path patterns of a config, `Include` and `Exclude`, and how they
//! match a file.

use std::path::{Path, PathBuf};

use globset::GlobMatcher;

use super::{
    path_match::{expand_path, is_glob, match_path},
    rubocop::{is_absolute, relative_path},
};

/// Path patterns: the globs of a `rustocop.toml`, or the strings and
/// regexps of a `.rubocop.yml`, which match as RuboCop's do.
#[derive(Debug, Default, Clone)]
pub struct Patterns(Vec<Pattern>);

/// One pattern of [`Patterns`].
#[derive(Debug, Clone)]
pub enum Pattern {
    /// A glob of `rustocop.toml`, matched against the path relative to the
    /// config's folder.
    Glob(GlobMatcher),
    /// A string of a `.rubocop.yml`: absolute in an `Exclude`, as RuboCop
    /// makes them, and relative to the config's folder in an `Include`.
    Path(String),
    /// A regexp of a `.rubocop.yml`.
    Regexp(regex::Regex),
}

/// A file as patterns see it.
#[derive(Debug)]
pub struct FilePath {
    /// The path relative to the config's folder, as rustocop shows it; the
    /// globs of `rustocop.toml` match it.
    pub shown: PathBuf,
    /// The expanded path, RuboCop's `File.expand_path`.
    pub absolute: String,
    /// RuboCop's `path_relative_to_config`.
    pub relative: String,
}

impl FilePath {
    /// `path`, read from `cwd` and shown as `shown`, for a config in `root`.
    pub fn new(path: &Path, shown: &Path, root: &Path, cwd: &Path) -> Self {
        let absolute = expand_path(&path.to_string_lossy(), cwd);
        let relative = relative_path(&absolute, &root.to_string_lossy());
        FilePath {
            shown: shown.to_path_buf(),
            absolute,
            relative,
        }
    }
}

impl Patterns {
    /// Globs of a `rustocop.toml`.
    pub fn globs(globs: Vec<GlobMatcher>) -> Self {
        Patterns(globs.into_iter().map(Pattern::Glob).collect())
    }

    pub fn push(&mut self, pattern: Pattern) {
        self.0.push(pattern);
    }

    pub fn extend(&mut self, other: Patterns) {
        self.0.extend(other.0);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Pattern> {
        self.0.iter()
    }

    /// RuboCop's `Config#file_to_exclude?`, for `AllCops: Exclude`.
    pub fn excludes_file(&self, file: &FilePath, cwd: &Path) -> bool {
        self.0.iter().any(|pattern| match pattern {
            Pattern::Glob(glob) => glob_matches(glob, &file.shown),
            Pattern::Path(path) => match_path(path, &file.absolute, cwd),
            Pattern::Regexp(regex) => regex.is_match(&file.absolute),
        })
    }

    /// A cop's `Exclude`: RuboCop's `file_name_matches_any?(file, 'Exclude',
    /// false)`.
    pub fn cop_excludes(&self, file: &FilePath, cwd: &Path) -> bool {
        self.file_patterns_match(&file.relative, file, cwd)
            || self.file_patterns_match(&file.absolute, file, cwd)
    }

    /// A cop's `Include`: RuboCop's `file_name_matches_any?(file, 'Include',
    /// true)`.
    pub fn cop_includes(&self, file: &FilePath, cwd: &Path) -> bool {
        if self.file_patterns_match(&file.relative, file, cwd) {
            return true;
        }
        if file.relative.starts_with("..") {
            return self.file_patterns_match(&file.absolute, file, cwd);
        }
        // `matches_absolute_include_pattern?`.
        self.0.iter().any(|pattern| match pattern {
            Pattern::Path(path) if is_absolute(path) || path.starts_with("..") => {
                match_path(path, &file.absolute, cwd)
            }
            _ => false,
        })
    }

    /// RuboCop's `Config#file_to_include?`, for `AllCops: Include`.
    pub fn includes_file(&self, file: &FilePath, cwd: &Path) -> bool {
        self.includes_file_by(file, cwd, |_| true)
    }

    /// [`Patterns::includes_file`] by the patterns that `by` keeps, as its
    /// block does: the check for hidden files reads them all.
    pub fn includes_file_by(
        &self,
        file: &FilePath,
        cwd: &Path,
        by: impl Fn(&Pattern) -> bool,
    ) -> bool {
        let relative = &file.relative;
        let hidden = relative.starts_with('.') && !relative.starts_with("..");
        if hidden && !self.possibly_include_hidden() {
            return false;
        }
        self.0
            .iter()
            .filter(|pattern| by(pattern))
            .any(|pattern| match pattern {
                Pattern::Glob(glob) => glob_matches(glob, &file.shown),
                Pattern::Path(path) => {
                    let absolute =
                        is_absolute(path) || path.starts_with("..") || relative.starts_with("..");
                    let target = if absolute { &file.absolute } else { relative };
                    match_path(path, target, cwd)
                }
                Pattern::Regexp(regex) => {
                    let target = if relative.starts_with("..") {
                        &file.absolute
                    } else {
                        relative
                    };
                    regex.is_match(target)
                }
            })
    }

    /// RuboCop's `possibly_include_hidden?`.
    fn possibly_include_hidden(&self) -> bool {
        self.0.iter().any(|pattern| match pattern {
            Pattern::Regexp(_) => true,
            Pattern::Path(path) => path.starts_with('.') || path.contains("/."),
            Pattern::Glob(_) => false,
        })
    }

    /// RuboCop's `FilePatterns#match?`: a string without wildcards is
    /// compared whole, the rest go through `match_path?`.
    fn file_patterns_match(&self, path: &str, file: &FilePath, cwd: &Path) -> bool {
        self.0.iter().any(|pattern| match pattern {
            Pattern::Glob(glob) => glob_matches(glob, &file.shown),
            Pattern::Path(pattern) if !is_glob(pattern) => pattern == path,
            Pattern::Path(pattern) => match_path(pattern, path, cwd),
            Pattern::Regexp(regex) => regex.is_match(path),
        })
    }
}

#[cfg(test)]
impl Patterns {
    /// Whether a cop's `Exclude` of these patterns matches `path`, relative
    /// to a config in `/`.
    pub(crate) fn matches(&self, path: &str) -> bool {
        let root = Path::new("/");
        let file = FilePath::new(Path::new(path), Path::new(path), root, root);
        self.cop_excludes(&file, root)
    }
}

/// Whether a pattern has an uppercase letter: one that names files that
/// need not be in snake case (`Config#allowed_camel_case_file?`).
pub fn uppercase(pattern: &Pattern) -> bool {
    let upper = |text: &str| text.bytes().any(|b| b.is_ascii_uppercase());
    match pattern {
        Pattern::Glob(glob) => upper(glob.glob().glob()),
        Pattern::Path(path) => upper(path),
        Pattern::Regexp(regex) => upper(regex.as_str()),
    }
}

/// Whether `glob` matches `path`, given without a leading `./`.
pub(crate) fn glob_matches(glob: &GlobMatcher, path: &Path) -> bool {
    let path = path.to_string_lossy();
    glob.is_match(path.trim_start_matches("./"))
}
