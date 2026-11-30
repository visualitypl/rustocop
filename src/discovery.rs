//! Target-file discovery, as RuboCop's `TargetFinder` finds files.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use ignore::WalkBuilder;

use crate::config::{
    path_match::{expand_path, fnmatch},
    patterns::{FilePath, Pattern, Patterns},
};

/// What decides the files of a run.
pub struct Selection<'a> {
    /// The folder of the config, which shown paths are relative to.
    pub root: &'a Path,
    /// The current directory.
    pub cwd: &'a Path,
    /// RuboCop's `AllCops: Exclude`.
    pub excludes: &'a Patterns,
    /// RuboCop's `AllCops: Include`, when a `.rubocop.yml` changes it.
    pub include: Option<&'a Patterns>,
    /// `--force-exclusion`: the excludes apply to the files named too.
    pub force_exclusion: bool,
}

impl Selection<'_> {
    /// `path` as patterns see it.
    fn file(&self, path: &Path) -> FilePath {
        FilePath::new(path, &display_path(path, self.root), self.root, self.cwd)
    }

    /// RuboCop's `Config#file_to_exclude?`.
    pub fn excluded(&self, path: &Path) -> bool {
        self.excludes.excludes_file(&self.file(path), self.cwd)
    }
}

/// Collect Ruby inputs and the two opaque gem lock filenames to inspect.
///
/// Explicit file paths are kept whatever their name or extension, and
/// excluded ones too unless `--force-exclusion` is given, as in RuboCop.
/// Directories are walked and yield the files of RuboCop's `AllCops: Include`
/// (by default [`RUBY_EXTENSIONS`], [`RUBY_FILE_NAMES`] and `*Fastfile`),
/// plus `Gemfile.lock` and `gems.locked`, that are not excluded. As in
/// RuboCop's globs, hidden directories are skipped, and of the hidden files
/// only `.irbrc`, `.pryrc` and `.simplecov` are kept. Other extensionless
/// files such as `LICENSE` or `bin/` scripts are skipped. As in RuboCop,
/// `.gitignore` plays no part, and a folder that an `Exclude` ending in
/// `/**/*` covers is not entered.
pub fn collect_files(paths: &[PathBuf], selection: &Selection) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_file() {
            if !selection.force_exclusion || !selection.excluded(path) {
                out.push(path.clone());
            }
        } else if path.is_dir() {
            // RuboCop's `hidden_dir?`: in a hidden directory that is named,
            // every Ruby file counts, hidden or not.
            let hidden_root = path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'));
            let walk_hidden = hidden_root || selection.include.is_some_and(possibly_include_hidden);
            let pruned = pruned_folders(path, selection);
            let cwd = selection.cwd.to_path_buf();
            let walker = WalkBuilder::new(path)
                .standard_filters(false)
                .filter_entry(move |entry| {
                    if entry.depth() == 0 || !entry.file_type().is_some_and(|ft| ft.is_dir()) {
                        return true;
                    }
                    if !walk_hidden && entry.file_name().to_string_lossy().starts_with('.') {
                        return false;
                    }
                    let dir = format!("{}/", expand_path(&entry.path().to_string_lossy(), &cwd));
                    !pruned.iter().any(|pattern| fnmatch(pattern, &dir, true))
                })
                .build();
            for entry in walker.flatten() {
                if entry.file_type().is_some_and(|ft| ft.is_file())
                    && is_supported_input(entry.path(), path, hidden_root, selection)
                    && !selection.excluded(entry.path())
                {
                    out.push(entry.path().to_path_buf());
                }
            }
        } else {
            bail!("path `{}` does not exist", path.display());
        }
    }
    out.sort();
    // One file reached under two spellings (`./a.rb` from walking `.`, and
    // `a.rb` given) is one target, as RuboCop's expanded paths are. Symlinks
    // are not resolved, so a link stays a separate target there too.
    let mut seen = std::collections::HashSet::new();
    out.retain(|path| seen.insert(std::path::absolute(path).unwrap_or_else(|_| path.clone())));
    Ok(out)
}

/// RuboCop's `combined_exclude_glob_patterns`: the `Exclude` patterns ending
/// in `/**/*` inside the walked folder, which a folder there matches whole.
fn pruned_folders(dir: &Path, selection: &Selection) -> Vec<String> {
    let base = format!("{}/", expand_path(&dir.to_string_lossy(), selection.cwd));
    selection
        .excludes
        .iter()
        .filter_map(|pattern| match pattern {
            Pattern::Path(path) if path.ends_with("/**/*") && path.starts_with(&base) => {
                Some(path.clone())
            }
            _ => None,
        })
        .collect()
}

/// RuboCop's `possibly_include_hidden?` for `AllCops: Include`.
fn possibly_include_hidden(include: &Patterns) -> bool {
    include.iter().any(|pattern| match pattern {
        Pattern::Regexp(_) => true,
        Pattern::Path(path) => path.starts_with('.') || path.contains("/."),
        Pattern::Glob(_) => false,
    })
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

/// Whether a file found in the walk of `base` is an input: RuboCop's
/// `ruby_file?` by extension or name, or else a match of the `Include`
/// globs, which match no hidden file but the listed ones (and `*Fastfile`).
/// In a hidden directory that is named, `ruby_file?` alone.
fn is_supported_input(path: &Path, base: &Path, hidden_root: bool, selection: &Selection) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if let Some(include) = selection.include {
        return is_filename_only(path)
            || included(path, name, base, hidden_root, include, selection);
    }
    let ruby_file = RUBY_FILE_NAMES.contains(&name)
        || path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| RUBY_EXTENSIONS.contains(&ext));
    if hidden_root {
        return is_filename_only(path) || ruby_file;
    }
    if name.starts_with('.') {
        return RUBY_FILE_NAMES.contains(&name);
    }
    is_filename_only(path) || ruby_file || name.ends_with("Fastfile")
}

/// RuboCop's `to_inspect?` with an `AllCops: Include` of a `.rubocop.yml`:
/// a Ruby file by the extensions and names it lists (`ruby_file?`), unless
/// hidden in the walked folder, or else a match of the list.
fn included(
    path: &Path,
    name: &str,
    base: &Path,
    hidden_root: bool,
    include: &Patterns,
    selection: &Selection,
) -> bool {
    // Ruby's `File.extname`, which a dotfile without another dot lacks.
    let extension = Path::new(name)
        .extension()
        .filter(|_| !name.starts_with('.') || name[1..].contains('.'))
        .map(|ext| ext.to_string_lossy().into_owned());
    let ruby_file = include.iter().any(|pattern| match pattern {
        Pattern::Path(pattern) => match pattern.strip_prefix("**/*.") {
            Some(ext) => extension.as_deref() == Some(ext),
            None => pattern.replacen("**/", "", 1) == name,
        },
        _ => false,
    });
    if hidden_root {
        return ruby_file;
    }
    let relative = path.strip_prefix(base).unwrap_or(path).to_string_lossy();
    let relative = relative.trim_start_matches("./");
    let hidden = relative.starts_with('.') || relative.contains("/.");
    if !hidden && ruby_file {
        return true;
    }
    include.includes_file(&selection.file(path), selection.cwd)
}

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
    use crate::config::compile_globs;

    /// A selection with `root` as the config's folder and the current
    /// directory.
    fn selection<'a>(root: &'a Path, excludes: &'a Patterns) -> Selection<'a> {
        Selection {
            root,
            cwd: root,
            excludes,
            include: None,
            force_exclusion: false,
        }
    }

    fn setup(tree: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        // Not the default `.tmp` prefix: a hidden directory is walked as
        // RuboCop walks one (see `is_supported_input`).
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
        for path in ["alias/lib/a.rb", "alias", "parent_alias/project/lib"] {
            let supplied = base.join(path);
            let files = collect_files(
                std::slice::from_ref(&supplied),
                &selection(&root, &Patterns::default()),
            )
            .unwrap();
            assert_eq!(files.len(), 1, "{path}: {files:?}");
            let excludes = Patterns::globs(excludes.clone());
            let mut forced = selection(&root, &excludes);
            forced.force_exclusion = true;
            let files = collect_files(std::slice::from_ref(&supplied), &forced).unwrap();
            assert!(files.is_empty(), "{path}: {files:?}");
            // A file named is linted, excluded or not, without
            // `--force-exclusion`; a folder's files are not.
            let files = collect_files(&[supplied], &selection(&root, &excludes)).unwrap();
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
        let files = collect_files(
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

    #[test]
    fn directory_walk_skips_extensionless_files() {
        let (_tmp, root) = setup(&[
            ("LICENSE", "MIT License\n\nCopyright (c) 2026 Someone\n"),
            ("bin/console", "#!/usr/bin/env ruby\nrequire 'irb'\n"),
            ("lib/irb/lc/help-message", "Usage: irb.rb [options]\n"),
            ("lib/gem.rb", "module Gem; end\n"),
        ]);
        let files = collect_files(
            std::slice::from_ref(&root),
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["lib/gem.rb"],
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
        let files = collect_files(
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
            collect_files(&[dir.to_path_buf()], &selection(root, &Patterns::default()))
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
        ]);
        assert_files(
            &shown(&root, &root),
            &[".irbrc", ".simplecov", "lib/.pryrc", "lib/x.rb"],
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
    fn directory_walk_includes_supplied_gem_inputs_only() {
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
        let files =
            collect_files(std::slice::from_ref(&root), &selection(&root, &excludes)).unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &[
                "Gemfile",
                "Gemfile.lock",
                "gems.rb",
                "nested/ci.gemfile",
                "nested/gems.locked",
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
        let files =
            collect_files(std::slice::from_ref(&root), &selection(&root, &excludes)).unwrap();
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
        let files = collect_files(
            std::slice::from_ref(&rakefile),
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_eq!(files, vec![rakefile.clone()]);
    }

    #[test]
    fn keeps_explicit_files_with_other_extensions() {
        let (_tmp, root) = setup(&[
            ("lib/tasks/build.rake", "task :build"),
            ("gem.gemspec", "Gem::Specification.new"),
        ]);
        let rake = root.join("lib/tasks/build.rake");
        let gemspec = root.join("gem.gemspec");
        let files = collect_files(
            &[rake.clone(), gemspec.clone()],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_eq!(files, vec![gemspec, rake]);
    }

    #[test]
    fn explicit_files_alongside_a_directory_walk() {
        let (_tmp, root) = setup(&[
            ("LICENSE", "MIT License"),
            ("Rakefile", "task :default"),
            ("lib/x.rb", "1"),
            ("lib/README", "docs"),
        ]);
        let files = collect_files(
            &[root.join("lib"), root.join("Rakefile")],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_files(
            &files
                .iter()
                .map(|p| display_path(p, &root))
                .collect::<Vec<_>>(),
            &["Rakefile", "lib/x.rb"],
        );
    }

    #[test]
    fn a_file_named_twice_is_collected_once() {
        let (_tmp, root) = setup(&[("lib/x.rb", "1")]);
        let files = collect_files(
            &[
                root.join("."),
                root.join("lib/x.rb"),
                root.join("lib/./x.rb"),
            ],
            &selection(&root, &Patterns::default()),
        )
        .unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
    }

    #[test]
    fn excludes_apply_to_explicit_files_with_force_exclusion() {
        let (_tmp, root) = setup(&[("vendor/tasks/x.rake", "task :x")]);
        let excludes = crate::config::builtin_excludes(&root);
        let named = [root.join("vendor/tasks/x.rake")];
        let files = collect_files(&named, &selection(&root, &excludes)).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        let mut forced = selection(&root, &excludes);
        forced.force_exclusion = true;
        assert!(collect_files(&named, &forced).unwrap().is_empty());
    }

    #[test]
    fn errors_on_missing_path() {
        let err = collect_files(
            &[PathBuf::from("/no/such/path/here")],
            &selection(Path::new(""), &Patterns::default()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }
}
