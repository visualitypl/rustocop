//! Target-file discovery, as RuboCop's `TargetFinder` finds files.

use std::{
    io::BufRead as _,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use anyhow::Result;

use crate::config::{
    FolderConfigs, ResolvedConfig,
    path_match::{brace_expand, expand_path, fnmatch},
    patterns::{FilePath, Pattern, Patterns},
};

/// What decides the files of a run, by the config of a folder: the current
/// directory's for the files named, or the walked folder's.
pub struct Selection<'a> {
    /// The folder of the config, which shown paths are relative to.
    pub root: &'a Path,
    /// The current directory.
    pub cwd: &'a Path,
    /// RuboCop's `AllCops: Exclude`.
    pub excludes: &'a Patterns,
    /// RuboCop's `AllCops: Include`, when a `.rubocop.yml` changes it.
    pub include: Option<&'a Patterns>,
    /// `--force-exclusion`: the excludes apply to the files named too, and
    /// only Ruby files are taken of them.
    pub force_exclusion: bool,
    /// `-F`: a folder's files newest first, by their modification time in
    /// seconds, as RuboCop orders them with `--fail-fast`.
    pub newest_first: bool,
}

impl<'a> Selection<'a> {
    /// The selection of `config`.
    pub fn of(config: &'a ResolvedConfig, cwd: &'a Path, force_exclusion: bool) -> Self {
        Selection {
            root: &config.root,
            cwd,
            excludes: &config.global_excludes,
            include: config.include.as_ref(),
            force_exclusion,
            newest_first: false,
        }
    }

    /// `path` as patterns see it.
    fn file(&self, path: &Path) -> FilePath {
        FilePath::new(path, &display_path(path, self.root), self.root, self.cwd)
    }

    /// RuboCop's `Config#file_to_exclude?`.
    pub fn excluded(&self, path: &Path) -> bool {
        self.excludes.excludes_file(&self.file(path), self.cwd)
    }

    /// RuboCop's `Config#file_to_include?`.
    fn included(&self, path: &Path) -> bool {
        match self.include {
            Some(include) => include.includes_file(&self.file(path), self.cwd),
            // Of the default patterns, `**/*.rb`, `**/Gemfile` and so on,
            // only those whose last part matches the name can match.
            None => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                (name.ends_with("Fastfile")
                    || RUBY_FILE_NAMES.contains(&&*name)
                    || name
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| RUBY_EXTENSIONS.contains(&ext)))
                    && DEFAULT_INCLUDE.includes_file(&self.file(path), self.cwd)
            }
        }
    }

    /// RuboCop's `ruby_extension?` or `ruby_filename?`: whether the
    /// extension or the name of `path` is one of a pattern of `AllCops:
    /// Include` that has no other part, as `**/*.rb` or `**/Gemfile`.
    fn ruby_name(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let extension = extname(&name);
        let Some(include) = self.include else {
            return RUBY_FILE_NAMES.contains(&&*name)
                || extension
                    .strip_prefix('.')
                    .is_some_and(|ext| RUBY_EXTENSIONS.contains(&ext));
        };
        include.iter().any(|pattern| match pattern {
            Pattern::Path(pattern) => match pattern.strip_prefix("**/*") {
                Some(own) if own.starts_with('.') => own == extension,
                _ => pattern.replacen("**/", "", 1) == name,
            },
            Pattern::Glob(_) | Pattern::Regexp(_) => false,
        })
    }

    /// RuboCop's `included_file?`, which a file named must be with
    /// `--force-exclusion`: a Ruby file (`ruby_file?`) or one that `AllCops:
    /// Include` lists.
    fn included_file(&self, path: &Path) -> bool {
        self.ruby_name(path) || ruby_executable(path) || self.included(path)
    }
}

/// RuboCop's default `AllCops: Include`.
pub(crate) static DEFAULT_INCLUDE: LazyLock<Patterns> = LazyLock::new(|| {
    let mut include = Patterns::default();
    for ext in RUBY_EXTENSIONS {
        include.push(Pattern::Path(format!("**/*.{ext}")));
    }
    for name in RUBY_FILE_NAMES {
        include.push(Pattern::Path(format!("**/{name}")));
    }
    include.push(Pattern::Path("**/*Fastfile".to_owned()));
    include
});

/// Ruby's `File.extname` of a file name: from its last dot, but for the
/// dots it starts with, or empty.
fn extname(name: &str) -> &str {
    let name = name.trim_start_matches('.');
    name.rfind('.').map_or("", |dot| &name[dot..])
}

/// RuboCop's `ruby_executable?` with its default `RubyInterpreters`: a file
/// without an extension whose first line names `ruby`, `rake` or `jruby`
/// after a `#!`. Ruby fails to match a line that is not UTF-8, and so it is
/// not one.
fn ruby_executable(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if !extname(&name).is_empty() {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut line = Vec::new();
    if std::io::BufReader::new(file)
        .read_until(b'\n', &mut line)
        .is_err()
    {
        return false;
    }
    let Ok(line) = std::str::from_utf8(&line) else {
        return false;
    };
    line.find("#!").is_some_and(|start| {
        let rest = &line[start..];
        ["ruby", "rake", "jruby"]
            .iter()
            .any(|interpreter| rest.contains(interpreter))
    })
}

/// Collect the files to inspect, as RuboCop's `TargetFinder#find` does.
///
/// Explicit file paths, and the files that a path with a `*` finds, are kept
/// whatever their name or extension, missing ones, which the run reports, and
/// excluded ones too, unless `--force-exclusion` is given: then only the
/// Ruby files of them that the config of the current directory does not
/// exclude. A directory is walked by its own config (see [`FolderConfigs`]):
/// it yields the files of RuboCop's `AllCops: Include` (by default
/// [`RUBY_EXTENSIONS`], [`RUBY_FILE_NAMES`] and `*Fastfile`) and the files
/// without an extension that start with a Ruby shebang, such as `bin/rails`,
/// that are not excluded. As in RuboCop's globs, hidden directories are
/// skipped unless `AllCops: Include` is the config's own, and hidden files
/// are kept only as the patterns match them. A hidden directory itself, by
/// its expanded name, yields every Ruby file in it whatever the excludes.
/// As in RuboCop, `.gitignore` plays no part, and a folder that an `Exclude`
/// ending in `/**/*` covers is not entered.
pub fn collect_files(
    paths: &[PathBuf],
    selection: &Selection,
    folders: &mut FolderConfigs,
) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(path, selection, folders, &mut out)?;
            continue;
        }
        // RuboCop's `process_explicit_path` and `without_excluded`.
        let mut files = match path.to_str().filter(|path| path.contains('*')) {
            Some(pattern) => glob(pattern, selection.cwd),
            // Without a trailing slash, which no file can be opened by.
            None => vec![path.components().collect()],
        };
        files.retain(|file| {
            !file.is_dir()
                && (!selection.force_exclusion
                    || (selection.included_file(file) && !selection.excluded(file)))
        });
        out.append(&mut files);
    }
    // One file reached under two spellings (`./a.rb` from walking `.`, and
    // `a.rb` or `lib/../a.rb` given) is one target, as RuboCop's expanded
    // paths are, in the place of the first; the spelling with the fewest
    // parts stays. Symlinks are not resolved, so a link stays a separate
    // target there too.
    let mut first: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    let mut targets: Vec<PathBuf> = Vec::new();
    for path in out {
        let key = expanded(&path, selection.cwd);
        match first.get(&key) {
            Some(&index) => {
                if path.components().count() < targets[index].components().count() {
                    targets[index] = path;
                }
            }
            None => {
                first.insert(key, targets.len());
                targets.push(path);
            }
        }
    }
    Ok(targets)
}

/// Ruby's `Dir[pattern]` in `cwd`: the paths that `pattern` matches, by the
/// alternatives of its braces in turn, and those of one by their names, a
/// folder at a time. Wildcards match no hidden name, and `**/` follows no
/// symlink.
fn glob(pattern: &str, cwd: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    brace_expand(pattern.as_bytes(), &mut |pattern| {
        let pattern = String::from_utf8_lossy(pattern);
        // One that ends in a separator matches folders only.
        if !pattern.ends_with('/') {
            let base = if pattern.starts_with('/') { "/" } else { "" };
            let parts: Vec<&str> = (pattern.split('/').filter(|part| !part.is_empty())).collect();
            glob_in(Path::new(base), &[&parts], cwd, &mut found);
        }
        false
    });
    found
}

/// The paths in the folder `dir` that any of `patterns`, the components of a
/// glob left to match, matches (`glob_helper` in Ruby's dir.c).
fn glob_in(dir: &Path, patterns: &[&[&str]], cwd: &Path, found: &mut Vec<PathBuf>) {
    let recursive = |pattern: &[&str]| pattern.len() > 1 && pattern[0] == "**";
    // A `**/` also matches no folder at all.
    let mut left: Vec<&[&str]> = Vec::new();
    for mut pattern in patterns.iter().copied() {
        // Two in a row can reach one pattern twice.
        while !left.contains(&pattern) {
            left.push(pattern);
            if recursive(pattern) {
                pattern = &pattern[1..];
            }
        }
    }
    // A name without a wildcard is not looked for in the folder, which `..`
    // is not listed in.
    if let [pattern] = left[..]
        && let Some(name) = literal(pattern[0])
    {
        let path = dir.join(name);
        if pattern.len() > 1 {
            glob_in(&path, &[&pattern[1..]], cwd, found);
        } else if cwd.join(&path).symlink_metadata().is_ok() {
            found.push(path);
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(cwd.join(dir)) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
    names.sort_unstable();
    for name in names {
        let path = dir.join(&name);
        let text = name.to_string_lossy();
        let mut next: Vec<&[&str]> = Vec::new();
        let mut matched = false;
        for pattern in &left {
            if recursive(pattern) {
                if !text.starts_with('.') && !cwd.join(&path).is_symlink() {
                    next.push(pattern);
                }
            } else if fnmatch(pattern[0], &text, false) {
                match &pattern[1..] {
                    [] => matched = true,
                    rest => next.push(rest),
                }
            }
        }
        if matched {
            found.push(path.clone());
        }
        if !next.is_empty() && cwd.join(&path).is_dir() {
            glob_in(&path, &next, cwd, found);
        }
    }
}

/// The name that the glob component `part` stands for, when it has no
/// wildcard.
fn literal(part: &str) -> Option<String> {
    let mut name = String::new();
    let mut chars = part.chars();
    while let Some(c) = chars.next() {
        match c {
            '*' | '?' | '[' => return None,
            '\\' => name.extend(chars.next()),
            c => name.push(c),
        }
    }
    Some(name)
}

/// `path` expanded against `cwd`, as RuboCop's `File.expand_path`.
fn expanded(path: &Path, cwd: &Path) -> PathBuf {
    match path.to_str() {
        Some(text) => PathBuf::from(expand_path(text, cwd)),
        None => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// RuboCop's `target_files_in_dir`: the files to inspect in the folder
/// `dir`, by its config, and by the Ruby names of `selection`, the config of
/// the current directory.
fn walk(
    dir: &Path,
    selection: &Selection,
    folders: &mut FolderConfigs,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    let base_dir = PathBuf::from(expand_path(&dir.to_string_lossy(), selection.cwd));
    // RuboCop's `hidden_dir?`, by the folder's expanded name: `.` is one
    // when the current directory is.
    let hidden_root = base_dir
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'));
    let slot = folders.slot(&base_dir)?;
    let base = Selection::of(folders.get(slot), selection.cwd, selection.force_exclusion);
    // RuboCop's glob walks hidden folders too, but only the patterns of an
    // `AllCops: Include` of the config's own can take a file in one.
    let walk_hidden = hidden_root || base.include.is_some();
    let pruned = pruned_folders(&base_dir, &base);
    let excluded = |dir: &Path| {
        let dir = format!("{}/", dir.to_string_lossy());
        pruned.iter().any(|pattern| fnmatch(pattern, &dir, true))
    };
    // A hidden folder that holds the config's folder can hold included
    // files: `Include` is relative to the config's folder.
    let root = expanded(base.root, selection.cwd);
    let mut found = Vec::new();
    // The folders left to search, each with its expanded path.
    let mut left = vec![(dir.to_path_buf(), base_dir)];
    while let Some((folder, full)) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(mut kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let path = folder.join(&name);
            let link = kind.is_symlink();
            if link {
                // A broken link, and one of a chain too long, is neither.
                let Ok(target) = std::fs::metadata(&path) else {
                    continue;
                };
                kind = target.file_type();
            }
            if kind.is_dir() {
                let full = full.join(&name);
                let hidden = !walk_hidden
                    && name.to_string_lossy().starts_with('.')
                    && !root.starts_with(&full);
                if !hidden && !excluded(&full) && !(link && skipped_link(&folder, &path, excluded))
                {
                    left.push((path, full));
                }
                continue;
            }
            let take = kind.is_file()
                && if hidden_root {
                    // In a hidden folder, every Ruby file, whatever the excludes.
                    selection.ruby_name(&path) || ruby_executable(&path)
                } else {
                    to_inspect(&path, dir, &base, selection)
                };
            if take {
                found.push((full.join(&name), path));
            }
        }
    }
    // RuboCop sorts a folder's files by their expanded paths, as strings.
    found.sort_by(|(a, _), (b, _)| a.as_os_str().cmp(b.as_os_str()));
    if selection.newest_first {
        // Ties keep RuboCop's glob order: a folder's files, then its
        // folders', one folder after another.
        found.sort_by_cached_key(|(_, path)| {
            let modified = std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok();
            let seconds = modified.and_then(|time| {
                time.duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|age| age.as_secs())
            });
            let parts: Vec<_> = path.components().map(|part| part.as_os_str()).collect();
            let glob: Vec<_> = (parts.iter().enumerate())
                .map(|(index, part)| (index + 1 < parts.len(), part.to_os_string()))
                .collect();
            (std::cmp::Reverse(seconds), glob)
        });
    }
    out.extend(found.into_iter().map(|(_, path)| path));
    Ok(())
}

/// RuboCop's `symlink_excluded_or_infinite_loop?` for `link`, a link to a
/// folder found in `folder`: whether an exclude covers the folder it leads
/// to, or `folder` is in that one. As in RuboCop, `folder` is so by the text
/// of its path (`/a/lib2` is in `/a/lib`), and a loop through a second link
/// ends only where the system follows no more links.
fn skipped_link(folder: &Path, link: &Path, excluded: impl Fn(&Path) -> bool) -> bool {
    let (Ok(folder), Ok(target)) = (folder.canonicalize(), link.canonicalize()) else {
        return true;
    };
    let (folder, prefix) = (folder.as_os_str(), target.as_os_str());
    excluded(&target) || (folder.as_encoded_bytes()).starts_with(prefix.as_encoded_bytes())
}

/// RuboCop's `to_inspect?` for `path`, found in the walk of `dir`: not
/// excluded by the folder's config, `base`, and a Ruby file by the names of
/// the current directory's, `selection`, unless hidden in the folder, or
/// else included by the folder's config.
fn to_inspect(path: &Path, dir: &Path, base: &Selection, selection: &Selection) -> bool {
    // The names first: most files of a folder are not Ruby files, and a
    // shebang is one read of a file.
    let relative = path.strip_prefix(dir).unwrap_or(path).to_string_lossy();
    let hidden = relative.starts_with('.') || relative.contains("/.");
    if (!hidden && selection.ruby_name(path)) || base.included(path) {
        return !base.excluded(path);
    }
    !hidden && !base.excluded(path) && ruby_executable(path)
}

/// RuboCop's `combined_exclude_glob_patterns`: the `Exclude` patterns ending
/// in `/**/*` inside the walked folder `base_dir`, an expanded path, which a
/// folder there matches whole. The `exclude` globs of a `rustocop.toml`
/// count too, made absolute. As in RuboCop, whose pattern is then
/// `base_dir/{}`, a config without such a pattern anywhere covers `base_dir`
/// itself, which only a link can lead back to.
fn pruned_folders(base_dir: &Path, base: &Selection) -> Vec<String> {
    let prefix = format!("{}/", base_dir.to_string_lossy());
    let mut folders: Vec<String> = (base.excludes.iter())
        .filter_map(|pattern| match pattern {
            Pattern::Path(path) => Some(path.clone()),
            Pattern::Glob(glob) => {
                let glob = glob.glob().glob();
                let path = format!("{}/{glob}", base.root.to_string_lossy());
                Some(expand_path(&path, base.cwd))
            }
            Pattern::Regexp(_) => None,
        })
        .filter(|path| path.ends_with("/**/*"))
        .collect();
    if folders.is_empty() {
        return vec![prefix];
    }
    folders.retain(|path| path.starts_with(&prefix));
    folders
}

/// Closed, case-sensitive supplied gem lock names. These are never Ruby source,
/// even when explicitly named or supplied through stdin. Do not resolve aliases.
pub(crate) fn is_filename_only(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "Gemfile.lock" || name == "gems.locked")
}

/// The extensions in RuboCop 1.92's default `AllCops: Include` (`**/*.rb`
/// and so on), case-sensitive.
pub const RUBY_EXTENSIONS: &[&str] = &[
    "rb",
    "arb",
    "axlsx",
    "builder",
    "gemfile",
    "gemspec",
    "jb",
    "jbuilder",
    "mspec",
    "opal",
    "pluginspec",
    "podspec",
    "rabl",
    "rake",
    "rbw",
    "ru",
    "ruby",
    "schema",
    "spec",
    "thor",
];

/// The file names in RuboCop 1.92's default `AllCops: Include`, besides
/// `**/*Fastfile`.
pub const RUBY_FILE_NAMES: &[&str] = &[
    ".irbrc",
    ".pryrc",
    ".simplecov",
    "buildfile",
    "Appraisals",
    "Berksfile",
    "Brewfile",
    "Buildfile",
    "Capfile",
    "Dangerfile",
    "Deliverfile",
    "Fastfile",
    "Gemfile",
    "Guardfile",
    "Jarfile",
    "Mavenfile",
    "Podfile",
    "Puppetfile",
    "Rakefile",
    "rakefile",
    "Schemafile",
    "Snapfile",
    "Steepfile",
    "Thorfile",
    "Vagrantfile",
];

/// The path to report for a file: relative to the config root when possible,
/// without a leading `./`. Only the display name changes, not the disk path;
/// interior parent components are preserved rather than resolving through symlinks.
/// Leading `..` in a relative input walks the actual cwd before rebasing it.
/// An absolute input that reaches the root through a symlinked directory is
/// rebased at the outermost prefix naming the root; the rest stays as supplied.
pub fn display_path(path: &Path, config_root: &Path) -> PathBuf {
    let absolute;
    let relative = if path.is_relative() && config_root.is_absolute() {
        let mut base = std::env::current_dir().unwrap_or_default();
        let mut components = path.components();
        // getcwd names the actual working directory, so leading parent steps
        // can be consumed safely. Do not collapse `link/..` inside the input:
        // it may traverse a symlink and must retain its alias-specific policy.
        while let Some(component) = components.clone().next() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    base.pop();
                }
                _ => break,
            }
            components.next();
        }
        absolute = base.join(components.as_path());
        absolute.strip_prefix(config_root).unwrap_or(path)
    } else {
        path.strip_prefix(config_root)
            .ok()
            .or_else(|| strip_root_alias(path, config_root))
            .unwrap_or(path)
    };
    // Components remove interior `.` too, without resolving `..` or symlinks.
    relative
        .strip_prefix(".")
        .unwrap_or(relative)
        .components()
        .collect()
}

fn strip_root_alias<'a>(path: &'a Path, config_root: &Path) -> Option<&'a Path> {
    if !path.is_absolute() || !config_root.is_absolute() {
        return None;
    }
    let root = directory_identity(config_root)?;
    let mut prefixes: Vec<&Path> = path.ancestors().skip(1).collect();
    prefixes.reverse();
    prefixes
        .into_iter()
        .find(|prefix| directory_identity(prefix).as_ref() == Some(&root))
        .and_then(|prefix| path.strip_prefix(prefix).ok())
}

#[cfg(unix)]
fn directory_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::metadata(path).ok()?;
    metadata.is_dir().then(|| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn directory_identity(path: &Path) -> Option<PathBuf> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    std::fs::canonicalize(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::compile_globs, cops::Registry};

    /// A selection with `root` as the config's folder and the current
    /// directory.
    fn selection<'a>(root: &'a Path, excludes: &'a Patterns) -> Selection<'a> {
        Selection {
            root,
            cwd: root,
            excludes,
            include: None,
            force_exclusion: false,
            newest_first: false,
        }
    }

    /// [`collect_files`] for a run whose config is the one of `selection`.
    fn collect(paths: &[PathBuf], selection: &Selection) -> Result<Vec<PathBuf>> {
        static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::new);
        let config = ResolvedConfig {
            root: selection.root.to_path_buf(),
            cwd: selection.cwd.to_path_buf(),
            global_excludes: selection.excludes.clone(),
            include: selection.include.cloned(),
            ..ResolvedConfig::default()
        };
        let mut folders = FolderConfigs::new(&config, &REGISTRY, selection.cwd);
        collect_files(paths, selection, &mut folders)
    }

    fn setup(tree: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        // Not the default `.tmp` prefix: a hidden directory is walked as
        // RuboCop walks one (see `walk`).
        let tmp = tempfile::Builder::new().prefix("tree").tempdir().unwrap();
        for (path, contents) in tree {
            let full = tmp.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, contents).unwrap();
        }
        let root = tmp.path().to_path_buf();
        (tmp, root)
    }

    fn assert_files(actual: &[PathBuf], expected: &[&str]) {
        let actual: Vec<String> = actual.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(actual, expected.to_vec());
    }

    #[test]
    fn display_paths_strip_leading_current_directory_components() {
        for root in [Path::new(""), Path::new("/project")] {
            for (path, expected) in [
                ("./ok.rb", "ok.rb"),
                ("././ok.rb", "ok.rb"),
                ("./lib/nested.rb", "lib/nested.rb"),
                ("./../ok.rb", "../ok.rb"),
                (".hidden.rb", ".hidden.rb"),
            ] {
                assert_eq!(
                    display_path(Path::new(path), root).to_str().unwrap(),
                    expected,
                    "path={path}, root={root:?}"
                );
            }
        }
    }

    #[test]
    fn display_paths_rebase_leading_parent_steps_from_the_actual_cwd() {
        let cwd = std::env::current_dir().unwrap();
        let input = Path::new("..")
            .join(cwd.file_name().unwrap())
            .join("lib/a.rb");
        assert_eq!(display_path(&input, &cwd), Path::new("lib/a.rb"));
        assert_eq!(
            display_path(Path::new("lib/link/../a.rb"), &cwd),
            Path::new("lib/link/../a.rb")
        );
    }

    #[test]
    fn display_paths_keep_config_relative_and_outside_paths() {
        for (path, expected) in [
            ("/project/lib/ok.rb", "lib/ok.rb"),
            ("lib/ok.rb", "lib/ok.rb"),
            ("../ok.rb", "../ok.rb"),
            ("/outside/ok.rb", "/outside/ok.rb"),
            ("lib/link/../ok.rb", "lib/link/../ok.rb"),
        ] {
            assert_eq!(
                display_path(Path::new(path), Path::new("/project"))
                    .to_str()
                    .unwrap(),
                expected,
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    fn symlinked_project() -> (tempfile::TempDir, PathBuf, PathBuf) {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("real/project");
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::create_dir_all(base.join("outside")).unwrap();
        std::fs::write(root.join("lib/a.rb"), "1").unwrap();
        symlink(&root, base.join("alias")).unwrap();
        symlink(base.join("real"), base.join("parent_alias")).unwrap();
        symlink(root.join("lib"), root.join("linked")).unwrap();
        symlink(root.join("lib/a.rb"), base.join("outside/link.rb")).unwrap();
        (tmp, base, root)
    }

    #[cfg(unix)]
    #[test]
    fn display_paths_rebase_absolute_paths_through_symlinks_to_the_root() {
        let (_tmp, base, root) = symlinked_project();
        for (path, expected) in [
            ("alias/lib/a.rb", "lib/a.rb"),
            ("parent_alias/project/lib/a.rb", "lib/a.rb"),
            ("alias/linked/a.rb", "linked/a.rb"),
            ("alias/lib/../lib/a.rb", "lib/../lib/a.rb"),
            ("alias/lib/missing.rb", "lib/missing.rb"),
        ] {
            assert_eq!(
                display_path(&base.join(path), &root),
                Path::new(expected),
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn display_paths_keep_file_symlinks_and_unrelated_paths_outside_the_root() {
        let (_tmp, base, root) = symlinked_project();
        for path in ["outside/link.rb", "outside/other.rb", "real/sibling.rb"] {
            let path = base.join(path);
            assert_eq!(display_path(&path, &root), path);
        }
    }

    #[cfg(unix)]
    #[test]
    fn excludes_apply_to_absolute_paths_through_symlinks_to_the_root() {
        let (_tmp, base, root) = symlinked_project();
        let excludes = compile_globs(&["lib/a.rb".to_string()], "test").unwrap();
        for path in ["alias/lib/a.rb", "alias/lib", "parent_alias/project/lib"] {
            let supplied = base.join(path);
            let files = collect(
                std::slice::from_ref(&supplied),
                &selection(&root, &Patterns::default()),
            )
            .unwrap();
            assert_eq!(files.len(), 1, "{path}: {files:?}");
            let excludes = Patterns::globs(excludes.clone());
            let mut forced = selection(&root, &excludes);
            forced.force_exclusion = true;
            let files = collect(std::slice::from_ref(&supplied), &forced).unwrap();
            assert!(files.is_empty(), "{path}: {files:?}");
            // A file named is linted, excluded or not, without
            // `--force-exclusion`; a folder's files are not.
            let files = collect(&[supplied], &selection(&root, &excludes)).unwrap();
            assert_eq!(
                files.len(),
                usize::from(path.ends_with(".rb")),
                "{path}: {files:?}"
            );
        }
    }

    #[test]
    fn collects_rb_files_recursively() {
        let (_tmp, root) = setup(&[
            ("app/models/user.rb", "class User; end"),
            ("lib/deep/thing.rb", "1 + 1"),
            ("app/assets/style.css", "body {}"),
            ("notes.txt", "not ruby"),
        ]);
        let files = collect(
            std::slice::from_ref(&root),
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        // Paths stay absolute (as read from disk); display is relativized.
        assert!(files.iter().all(|p| p.is_absolute()));
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["app/models/user.rb", "lib/deep/thing.rb"],
        );
    }

    // The expected files are those of RuboCop's `-L`, in its order.
    #[cfg(unix)]
    #[test]
    fn directory_walk_enters_symlinked_directories() {
        use std::os::unix::fs::symlink;
        let (_tmp, root) = setup(&[
            ("p/lib/a.rb", "1"),
            ("p/lib2/b.rb", "1"),
            ("p/skip/c.rb", "1"),
            ("p/.hid/d.rb", "1"),
            ("out/e.rb", "1"),
            ("out/.f.rb", "1"),
        ]);
        let project = root.join("p");
        for (target, link) in [
            ("../out", "outside"),
            ("lib", "inside"),
            ("skip", "to_skip"),
            (".hid", "to_hidden"),
            ("../out", ".link"),
            ("nowhere", "broken"),
            // Its text starts with the path of `lib`.
            ("../lib", "lib2/sibling"),
            ("../lib2", "lib/other"),
            (".", "self"),
            ("..", "lib/up"),
            ("../p/lib", "../out/back"),
        ] {
            symlink(target, project.join(link)).unwrap();
        }
        let shown = |excludes: &[&str]| -> Vec<String> {
            let mut patterns = Patterns::default();
            for exclude in excludes {
                patterns.push(Pattern::Path(
                    project.join(exclude).to_string_lossy().into_owned(),
                ));
            }
            (collect(
                std::slice::from_ref(&project),
                &selection(&project, &patterns),
            )
            .unwrap())
            .iter()
            .map(|path| display_path(path, &project).display().to_string())
            .collect()
        };
        assert_eq!(
            shown(&["skip/**/*", "inside/a.rb"]),
            [
                "inside/other/b.rb",
                "lib/a.rb",
                "lib/other/b.rb",
                "lib2/b.rb",
                "outside/.f.rb",
                "outside/back/a.rb",
                "outside/back/other/b.rb",
                "outside/e.rb",
                "to_hidden/d.rb",
            ]
        );
    }

    // As RuboCop's `-L` lists them.
    #[cfg(unix)]
    #[test]
    fn a_link_back_to_the_walked_directory_is_skipped_without_folder_excludes() {
        use std::os::unix::fs::symlink;
        let (_tmp, root) = setup(&[("p/lib/a.rb", "1"), ("out/e.rb", "1")]);
        let project = root.join("p").canonicalize().unwrap();
        symlink("../out", project.join("link")).unwrap();
        symlink("../p", root.join("out/home")).unwrap();
        let mut excludes = Patterns::default();
        let files = collect(
            std::slice::from_ref(&project),
            &selection(&project, &excludes),
        )
        .unwrap();
        assert_eq!(
            files,
            ["lib/a.rb", "link/e.rb"].map(|path| project.join(path))
        );
        // The system ends the loop.
        excludes.push(Pattern::Path("/x/**/*".to_owned()));
        let files = collect(
            std::slice::from_ref(&project),
            &selection(&project, &excludes),
        )
        .unwrap();
        assert!(files.contains(&project.join("link/home/link/home/lib/a.rb")));
    }

    #[test]
    fn directory_walk_takes_extensionless_files_with_a_ruby_shebang() {
        let (_tmp, root) = setup(&[
            ("LICENSE", "MIT License\n\nCopyright (c) 2026 Someone\n"),
            ("bin/console", "#!/usr/bin/env ruby\nrequire 'irb'\n"),
            ("bin/task", "#!/usr/bin/env rake\ntask :a\n"),
            ("bin/deploy", "#!/bin/sh\nruby deploy.rb\n"),
            ("bin/tool.sh", "#!/usr/bin/env ruby\nputs 1\n"),
            ("bin/empty", ""),
            (".console", "#!/usr/bin/env ruby\nputs 1\n"),
            (".hidden/console", "#!/usr/bin/env ruby\nputs 1\n"),
            ("skip/console", "#!/usr/bin/env ruby\nputs 1\n"),
            ("lib/irb/lc/help-message", "Usage: irb.rb [options]\n"),
            ("lib/gem.rb", "module Gem; end\n"),
        ]);
        let excludes = Patterns::globs(compile_globs(&["skip/*".to_string()], "test").unwrap());
        let files = collect(std::slice::from_ref(&root), &selection(&root, &excludes)).unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["bin/console", "bin/task", "lib/gem.rb"],
        );
    }

    #[test]
    fn directory_walk_requires_exact_supported_names_and_extensions() {
        let (_tmp, root) = setup(&[
            ("Rakefile", "task :default"),
            ("lib/tasks/build.rake", "task :build"),
            ("config.ru", "run App"),
            ("app/views/a.json.jbuilder", "json.a 1"),
            ("fastlane/Fastfile", "lane :a"),
            ("fastlane/AppFastfile", "lane :a"),
            ("Vagrantfile", "1"),
            ("gem.gemspec", "Gem::Specification.new"),
            ("lib/upper.RB", "1"),
            ("lib/RAKEFILE", "1"),
            ("lib/backup.rb.orig", "1"),
            ("lib/x.rb", "1"),
        ]);
        let files = collect(
            std::slice::from_ref(&root),
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &[
                "Rakefile",
                "Vagrantfile",
                "app/views/a.json.jbuilder",
                "config.ru",
                "fastlane/AppFastfile",
                "fastlane/Fastfile",
                "gem.gemspec",
                "lib/tasks/build.rake",
                "lib/x.rb",
            ],
        );
    }

    #[test]
    fn directory_walk_keeps_only_the_included_hidden_files() {
        let shown = |dir: &Path, root: &Path| {
            collect(&[dir.to_path_buf()], &selection(root, &Patterns::default()))
                .unwrap()
                .iter()
                .map(|p| display_path(p, root))
                .collect::<Vec<_>>()
        };
        let (_tmp, root) = setup(&[
            (".irbrc", "1"),
            ("lib/.pryrc", "1"),
            (".simplecov", "1"),
            (".hidden.rb", "1"),
            (".config/x.rb", "1"),
            (".config/.irbrc", "1"),
            ("lib/x.rb", "1"),
            ("lib/.bar.rb", "1"),
        ]);
        // `**/*.rb` matches a hidden file in a folder that is not hidden,
        // RuboCop's `hidden_file_in_not_hidden_dir?`.
        assert_files(
            &shown(&root, &root),
            &[
                ".irbrc",
                ".simplecov",
                "lib/.bar.rb",
                "lib/.pryrc",
                "lib/x.rb",
            ],
        );
        // In a hidden directory that is named, every Ruby file counts.
        let (_tmp, root) = setup(&[
            (".config/x.rb", "1"),
            (".config/.irbrc", "1"),
            (".config/.y.rb", "1"),
            (".config/.deep/z.rb", "1"),
            (".config/AppFastfile", "1"),
            (".config/notes.txt", "1"),
        ]);
        assert_files(
            &shown(&root.join(".config"), &root),
            &[
                ".config/.deep/z.rb",
                ".config/.irbrc",
                ".config/.y.rb",
                ".config/x.rb",
            ],
        );
    }

    #[test]
    fn a_hidden_directory_keeps_only_the_folder_excludes_of_a_rustocop_toml() {
        let (_tmp, root) = setup(&[
            (".hid/gen/a.rb", "1"),
            (".hid/skip.rb", "1"),
            (".hid/ok.rb", "1"),
        ]);
        let globs = [".hid/gen/**/*".to_string(), ".hid/skip.rb".to_string()];
        let excludes = Patterns::globs(compile_globs(&globs, "test").unwrap());
        let files = collect(&[root.join(".hid")], &selection(&root, &excludes)).unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &[".hid/ok.rb", ".hid/skip.rb"],
        );
    }

    #[test]
    fn directory_walk_takes_gem_files_but_not_their_locks() {
        let (_tmp, root) = setup(&[
            ("Gemfile", "binding.pry"),
            ("nested/ci.gemfile", "binding.pry"),
            ("gems.rb", "binding.pry"),
            ("pkg/example.gemspec", "binding.pry"),
            ("Gemfile.lock", "not Ruby"),
            ("nested/gems.locked", "not Ruby"),
            ("gemfile", "ignored"),
            ("other.GEMSPEC", "ignored"),
            ("Gemfile.backup", "ignored"),
            ("other.lock", "ignored"),
            (".hidden/Gemfile", "ignored"),
            ("vendor/Gemfile", "excluded"),
        ]);
        let excludes = crate::config::builtin_excludes(&root);
        let files = collect(std::slice::from_ref(&root), &selection(&root, &excludes)).unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &[
                "Gemfile",
                "gems.rb",
                "nested/ci.gemfile",
                "pkg/example.gemspec",
            ],
        );
    }

    #[test]
    fn applies_global_excludes() {
        let (_tmp, root) = setup(&[
            ("tmp/schema.rb", "create_table"),
            ("app/models/user.rb", "class User; end"),
            ("vendor/gem/lib/x.rb", "1"),
        ]);
        let mut excludes = crate::config::builtin_excludes(&root);
        excludes.extend(Patterns::globs(
            compile_globs(&["vendor/**".to_string()], "test").unwrap(),
        ));
        let files = collect(std::slice::from_ref(&root), &selection(&root, &excludes)).unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["app/models/user.rb"],
        );
    }

    #[test]
    fn keeps_explicit_non_rb_files() {
        let (_tmp, root) = setup(&[("Rakefile", "task :default")]);
        let rakefile = root.join("Rakefile");
        for given in [rakefile.clone(), rakefile.join("")] {
            let files = collect(&[given], &selection(&root, &Patterns::default())).unwrap();
            // Without the slash of `Rakefile/`: a path to compare as text.
            assert_eq!(files[0].as_os_str(), rakefile.as_os_str());
            assert_eq!(files.len(), 1);
        }
    }

    #[test]
    fn keeps_explicit_files_with_other_extensions() {
        let (_tmp, root) = setup(&[
            ("lib/tasks/build.rake", "task :build"),
            ("gem.gemspec", "Gem::Specification.new"),
        ]);
        let rake = root.join("lib/tasks/build.rake");
        let gemspec = root.join("gem.gemspec");
        let files = collect(
            &[rake.clone(), gemspec.clone()],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        // In the order named, as in RuboCop.
        assert_eq!(files, vec![rake, gemspec]);
    }

    #[test]
    fn explicit_files_alongside_a_directory_walk() {
        let (_tmp, root) = setup(&[
            ("LICENSE", "MIT License"),
            ("Rakefile", "task :default"),
            ("lib/x.rb", "1"),
            ("lib/README", "docs"),
        ]);
        let files = collect(
            &[root.join("lib"), root.join("Rakefile")],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["lib/x.rb", "Rakefile"],
        );
    }

    #[test]
    fn a_file_named_twice_is_collected_once() {
        let (_tmp, root) = setup(&[("lib/x.rb", "1")]);
        let files = collect(
            &[
                root.join("."),
                root.join("lib/../lib/x.rb"),
                root.join("lib/x.rb"),
                root.join("lib/./x.rb"),
            ],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        // The spelling with the fewest parts stays.
        assert_eq!(files, [root.join("lib/x.rb")]);
    }

    #[test]
    fn excludes_apply_to_explicit_files_with_force_exclusion() {
        let (_tmp, root) = setup(&[("vendor/tasks/x.rake", "task :x")]);
        let excludes = crate::config::builtin_excludes(&root);
        let named = [root.join("vendor/tasks/x.rake")];
        let files = collect(&named, &selection(&root, &excludes)).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        let mut forced = selection(&root, &excludes);
        forced.force_exclusion = true;
        assert!(collect(&named, &forced).unwrap().is_empty());
    }

    #[test]
    fn a_missing_path_is_kept_as_a_file_named() {
        let named = [PathBuf::from("/no/such/path/here")];
        let excludes = Patterns::default();
        let mut selection = selection(Path::new(""), &excludes);
        assert_eq!(collect(&named, &selection).unwrap(), named);
        selection.force_exclusion = true;
        assert!(collect(&named, &selection).unwrap().is_empty());
    }

    // The expected files are those of RuboCop's `-L`, in its order.
    #[cfg(unix)]
    #[test]
    fn a_path_with_a_star_is_expanded_as_ruby_globs_it() {
        let (_tmp, root) = setup(&[
            ("lib/a.rb", "1"),
            ("lib/b.rb", "1"),
            ("lib/.h.rb", "1"),
            ("lib/.hd/e.rb", "1"),
            ("lib/s*r.rb", "1"),
            ("lib/sub.rb", "1"),
            ("lib/sub/c.rb", "1"),
            ("lib/sub/.hid/d.rb", "1"),
            ("lib/z.txt", "1"),
        ]);
        std::os::unix::fs::symlink("sub", root.join("lib/link")).unwrap();
        std::os::unix::fs::symlink("nowhere.rb", root.join("lib/dang.rb")).unwrap();
        let top = [
            "lib/a.rb",
            "lib/b.rb",
            "lib/dang.rb",
            "lib/s*r.rb",
            "lib/sub.rb",
        ];
        let all = [&top[..4], &["lib/sub/c.rb"], &top[4..]].concat();
        for (pattern, expected) in [
            ("lib/**/*.rb", all.clone()),
            ("**/*", [&all[..], &["lib/z.txt"]].concat()),
            ("lib/*.rb", top.to_vec()),
            ("lib/*", [&top[..], &["lib/z.txt"]].concat()),
            ("lib/**", [&top[..], &["lib/z.txt"]].concat()),
            ("{lib/sub,lib}/*.rb", [&["lib/sub/c.rb"], &top[..]].concat()),
            ("**/c.rb", vec!["lib/sub/c.rb"]),
            ("**/**/c.rb", vec!["lib/sub/c.rb"]),
            ("**/sub/*.rb", vec!["lib/sub/c.rb"]),
            ("lib/*/c.rb", vec!["lib/link/c.rb", "lib/sub/c.rb"]),
            ("lib/link/*.rb", vec!["lib/link/c.rb"]),
            ("lib/s\\*r.rb", vec!["lib/s*r.rb"]),
            ("li\\b//*b.rb", vec!["lib/b.rb", "lib/sub.rb"]),
            ("lib/.*.rb", vec!["lib/.h.rb"]),
            ("lib/[ab]*.rb", vec!["lib/a.rb", "lib/b.rb"]),
            ("lib/../lib/a*.rb", vec!["lib/../lib/a.rb"]),
            ("lib/{*.rb", vec![]),
            ("nolib/**/*.rb", vec![]),
            ("*/", vec![]),
            // Without a `*`, a path is a file named.
            ("lib/a?rb", vec!["lib/a?rb"]),
        ] {
            // An absolute pattern finds absolute paths.
            let files = collect(
                &[root.join(pattern)],
                &selection(&root, &Patterns::default()),
            );
            let expected: Vec<PathBuf> = expected.iter().map(|path| root.join(path)).collect();
            assert_eq!(files.unwrap(), expected, "{pattern}");
        }
    }
}
