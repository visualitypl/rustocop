//! A `.rubocop.yml` read as RuboCop 1.92 reads it, and the files a run
//! takes. Each expectation was checked against RuboCop 1.92.
use std::{
    io::Write as _,
    path::Path,
    process::{Command, Output, Stdio},
};

use crate::support::cli::{bare_project, count};

const SOURCE: &str = "x = 'a'\nbinding.pry\n";

/// Run rustocop in `dir` as RuboCop is run, without `--force-exclusion`.
fn lint(dir: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(stdin) = stdin {
        input.write_all(stdin.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

/// The files that `cop` reports in `out`, in order.
fn reported(out: &Output, cop: &str) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.ends_with(&format!("({cop})")))
        .map(|line| line.split(':').next().unwrap_or_default().to_owned())
        .collect()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_rubocop_yml_is_read_with_the_files_it_inherits_from() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "inherit_from: .rubocop_todo.yml\nStyle/StringLiterals:\n  EnforcedStyle: double_quotes\n",
        ),
        (
            ".rubocop_todo.yml",
            "Lint/Debugger:\n  Exclude:\n    - a.rb\n",
        ),
        ("a.rb", SOURCE),
        ("b.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["b.rb"], "{out:?}");
    assert_eq!(reported(&out, "Style/StringLiterals"), ["a.rb", "b.rb"]);
    assert_eq!(stderr(&out), "");
    // `inherit_mode` joins the lists instead.
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "inherit_from: .rubocop_todo.yml\ninherit_mode:\n  merge:\n    - Exclude\nLint/Debugger:\n  Exclude:\n    - b.rb\n",
    )
    .unwrap();
    assert!(reported(&lint(dir.path(), &[], None), "Lint/Debugger").is_empty());
}

#[test]
fn a_rustocop_toml_wins_and_config_names_either() {
    let dir = bare_project(&[
        (".rubocop.yml", "Lint/Debugger:\n  Enabled: false\n"),
        (
            "rustocop.toml",
            "[cops.\"Style/FrozenStringLiteralComment\"]\nenabled = false\n",
        ),
        (
            "other.yml",
            "Style/FrozenStringLiteralComment:\n  Enabled: false\n",
        ),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(count(&out, "Lint/Debugger"), 1);
    assert_eq!(count(&out, "Style/FrozenStringLiteralComment"), 0);
    let out = lint(dir.path(), &["--config", ".rubocop.yml"], None);
    assert_eq!(count(&out, "Lint/Debugger"), 0);
    assert_eq!(count(&out, "Style/FrozenStringLiteralComment"), 1);
    // A config that is not a `.rubocop*` file has paths relative to the
    // current directory.
    let out = lint(dir.path(), &["-c", "other.yml"], None);
    assert_eq!(count(&out, "Style/FrozenStringLiteralComment"), 0);
}

#[test]
fn a_folder_with_its_own_rubocop_yml_runs_with_it() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "Style/StringLiterals:\n  EnforcedStyle: double_quotes\n",
        ),
        (
            "spec/.rubocop.yml",
            "inherit_from: ../.rubocop.yml\nLint/Debugger:\n  Enabled: false\n",
        ),
        ("a.rb", SOURCE),
        ("spec/b.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["a.rb"], "{out:?}");
    assert_eq!(
        reported(&out, "Style/StringLiterals"),
        ["a.rb", "spec/b.rb"]
    );
    // `--config` is the config of every file.
    let out = lint(dir.path(), &["-c", ".rubocop.yml"], None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["a.rb", "spec/b.rb"]);
}

#[test]
fn a_file_named_or_given_on_stdin_is_excluded_only_with_force_exclusion() {
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  Exclude:\n    - 'gen/**/*'\n"),
        ("gen/a.rb", SOURCE),
        ("vendor/b.rb", SOURCE),
        ("c.rb", SOURCE),
    ]);
    let walked = lint(dir.path(), &[], None);
    assert_eq!(reported(&walked, "Lint/Debugger"), ["c.rb", "vendor/b.rb"]);
    let named = ["gen/a.rb", "c.rb"];
    assert_eq!(
        reported(&lint(dir.path(), &named, None), "Lint/Debugger"),
        ["c.rb", "gen/a.rb"]
    );
    let forced = ["--force-exclusion", "gen/a.rb", "c.rb"];
    assert_eq!(
        reported(&lint(dir.path(), &forced, None), "Lint/Debugger"),
        ["c.rb"]
    );
    let stdin = ["--stdin", "gen/x.rb"];
    assert_eq!(
        count(&lint(dir.path(), &stdin, Some(SOURCE)), "Lint/Debugger"),
        1
    );
    let forced = ["--force-exclusion", "--stdin", "gen/x.rb"];
    let out = lint(dir.path(), &forced, Some(SOURCE));
    assert_eq!(
        (out.status.code(), count(&out, "Lint/Debugger")),
        (Some(0), 0)
    );
}

#[test]
fn gitignore_plays_no_part_and_default_excludes_follow_the_current_directory() {
    let dir = bare_project(&[
        (".gitignore", "ignored/\n"),
        ("ignored/a.rb", SOURCE),
        ("tmp/b.rb", SOURCE),
        ("sub/tmp/c.rb", SOURCE),
        ("sub/d.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    // RuboCop's default `tmp/**/*` is the `tmp` of the current directory.
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        ["ignored/a.rb", "sub/d.rb", "sub/tmp/c.rb"]
    );
    // From `sub`, it is `sub/tmp`.
    let out = lint(&dir.path().join("sub"), &[".."], None);
    assert_eq!(count(&out, "Lint/Debugger"), 3, "{out:?}");
}

#[test]
fn all_cops_exclude_replaces_the_defaults_unless_merged() {
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  Exclude:\n    - 'bin/**/*'\n"),
        ("bin/a.rb", SOURCE),
        ("vendor/b.rb", SOURCE),
    ]);
    assert_eq!(
        reported(&lint(dir.path(), &[], None), "Lint/Debugger"),
        ["vendor/b.rb"]
    );
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "inherit_mode:\n  merge:\n    - Exclude\nAllCops:\n  Exclude:\n    - 'bin/**/*'\n",
    )
    .unwrap();
    assert!(reported(&lint(dir.path(), &[], None), "Lint/Debugger").is_empty());
}

#[test]
fn unknown_names_are_errors_unless_an_extension_may_define_them() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "Lint/Debuger:\n  Enabled: false\nRails/Output:\n  Enabled: false\n",
        ),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        stderr(&out),
        "error: unrecognized cop or department Lint/Debuger found in .rubocop.yml\n\
         Did you mean `Lint/Debugger`?\n\
         unrecognized cop or department Rails/Output found in .rubocop.yml\n"
    );
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "plugins:\n  - rubocop-rails\nLint/Debuger:\n  Enabled: false\nRails/Output:\n  Enabled: false\nStyle/HashSyntax:\n  UseHashRocketsWithSymbolValues: true\n",
    )
    .unwrap();
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        stderr(&out),
        "Warning: Lint/Debuger in .rubocop.yml is not a rustocop cop; it is ignored.\n\
         Warning: rustocop does not support Style/HashSyntax: UseHashRocketsWithSymbolValues (in .rubocop.yml); it is ignored.\n"
    );
}

#[test]
fn rubocop_rails_adds_its_default_excludes() {
    let dir = bare_project(&[
        (".rubocop.yml", "plugins:\n  - rubocop-rails\n"),
        ("bin/setup.rb", SOURCE),
        ("db/schema.rb", SOURCE),
        ("db/seeds.rb", SOURCE),
    ]);
    assert_eq!(
        reported(&lint(dir.path(), &[], None), "Lint/Debugger"),
        ["db/seeds.rb"]
    );
}

#[test]
fn inherit_gem_reads_the_config_of_an_installed_gem() {
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "inherit_gem:\n  house-style: config/base.yml\n",
        ),
        ("a.rb", SOURCE),
        (
            "gems/specifications/house-style-1.0.gemspec",
            "Gem::Specification.new { |s| s.name = 'house-style'; s.version = '1.0'; s.summary = 'x'; s.authors = ['x'] }\n",
        ),
        (
            "gems/gems/house-style-1.0/config/base.yml",
            "Lint/Debugger:\n  Enabled: false\n",
        ),
    ]);
    let ruby_dir = Path::new(&ruby).parent().unwrap().to_owned();
    let path = format!(
        "{}:{}",
        ruby_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gem_path = Command::new(&ruby)
        .args(["-e", "print Gem.path.join(':')"])
        .output()
        .unwrap()
        .stdout;
    let out = Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(dir.path())
        .env("PATH", path)
        .env(
            "GEM_PATH",
            format!(
                "{}:{}",
                dir.path().join("gems").display(),
                String::from_utf8_lossy(&gem_path)
            ),
        )
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(count(&out, "Lint/Debugger"), 0);
    assert_eq!(count(&out, "Style/StringLiterals"), 0);
}

#[test]
fn write_baseline_leaves_a_rubocop_yml_alone() {
    let dir = bare_project(&[(".rubocop.yml", ""), ("a.rb", SOURCE)]);
    let out = lint(dir.path(), &["--write-baseline"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("--write-baseline writes a rustocop.toml"),
        "{out:?}"
    );
    assert!(!dir.path().join("rustocop.toml").exists());
}
