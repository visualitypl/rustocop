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
        ["gen/a.rb", "c.rb"]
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
            "Lint/Debuger:\n  Enabled: false\nStyl:\n  Enabled: false\n",
        ),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        stderr(&out),
        "error: unrecognized cop or department Lint/Debuger found in .rubocop.yml\n\
         Did you mean `Lint/Debugger`?\n\
         unrecognized cop or department Styl found in .rubocop.yml\n\
         Did you mean `Style`?\n"
    );
    // RuboCop's obsolete config comes first.
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "Rails/Output:\n  Enabled: false\nMetrics/LineLength:\n  Max: 10\n",
    )
    .unwrap();
    assert_eq!(
        stderr(&lint(dir.path(), &[], None)),
        "error: The `Metrics/LineLength` cop has been moved to `Layout/LineLength`.\n\
         (obsolete configuration found in .rubocop.yml, please update it)\n\
         `Rails/*` has been extracted to the `rubocop-rails` gem.\n\
         (obsolete configuration found in .rubocop.yml, please update it)\n"
    );
    // An extension whose gem is not found may define any cop.
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "plugins:\n  - rubocop-nowhere\nLint/Debuger:\n  Enabled: false\nNowhere/Cop:\n  Enabled: false\nStyle/HashSyntax:\n  UseHashRocketsWithSymbolValues: true\n",
    )
    .unwrap();
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        stderr(&out),
        "Warning: rustocop could not find the gem rubocop-nowhere that `plugins` names in .rubocop.yml; its defaults are left out.\n\
         Warning: Lint/Debuger in .rubocop.yml is not a rustocop cop; it is ignored.\n\
         Warning: rustocop does not support Style/HashSyntax: UseHashRocketsWithSymbolValues (in .rubocop.yml); it is ignored.\n"
    );
}

#[test]
fn directives_may_name_a_projects_own_cop_that_the_config_sets_up() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "require:\n  - ./lib/no_foo\nStyle/NoFoo:\n  Enabled: true\n",
        ),
        (
            "a.rb",
            "foo # rubocop:disable Style/NoFoo\nfoo # rubocop:disable Style/NoFo\n",
        ),
        (
            "b.rb",
            "# rubocop:disable Naming/PredicateName\nfoo\n# rubocop:enable Naming/PredicateName\n",
        ),
    ]);
    let out = lint(dir.path(), &["--only", "Lint/CopDirectiveSyntax"], None);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let found: Vec<_> = text.lines().filter(|line| line.contains(".rb:")).collect();
    assert_eq!(
        found,
        [
            "a.rb:2:5: W: Unknown cop name `Style/NoFo` (did you mean `Style/NoFoo`?). (Lint/CopDirectiveSyntax)",
            "b.rb:1:1: W: Unknown cop name `Naming/PredicateName` (did you mean `Naming/PredicatePrefix`?). (Lint/CopDirectiveSyntax)",
            "b.rb:3:1: W: Unknown cop name `Naming/PredicateName` (did you mean `Naming/PredicatePrefix`?). (Lint/CopDirectiveSyntax)",
        ],
        "{out:?}"
    );
}

#[test]
fn allowed_patterns_may_use_rubys_own_regexp_syntax() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "Layout/LineLength:\n  Max: 10\n  AllowedPatterns:\n    - '\\A\\s*def test_\\w+\\s*\\Z'\n    - '#{version}'\n    - 'x{,3}y\\h+z'\n",
        ),
        (
            "a.rb",
            "def test_aaaaaaaa\nend\n# aaaaaaaa #{version}\n# aaaaaaaa xxxyffz\n# aaaaaaaa xygz\n",
        ),
    ]);
    let out = lint(dir.path(), &["--only", "Layout/LineLength"], None);
    assert_eq!(stderr(&out), "");
    assert_eq!(reported(&out, "Layout/LineLength").len(), 1, "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("a.rb:5:11:"));
}

#[test]
fn erb_in_a_config_finds_the_rubocop_gem_activated() {
    let mut files: Vec<(String, String)> = vec![
        (
            ".rubocop.yml".into(),
            "<% version = Gem.loaded_specs.fetch(\"rubocop\").version %>\nLayout/LineLength:\n  Max: <%= version ? 5 : 80 %>\n".into(),
        ),
        ("a.rb".into(), "foo + bar\n".into()),
    ];
    files.extend(gem("rubocop", &[("lib/rubocop.rb", "")]));
    let files: Vec<_> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.arg("a.rb").output().unwrap();
    assert_eq!(reported(&out, "Layout/LineLength"), ["a.rb"], "{out:?}");
}

#[test]
fn a_renamed_cop_takes_the_config_of_its_old_name() {
    let dir = bare_project(&[
        (".rubocop.yml", "Naming/PredicateName:\n  Enabled: false\n"),
        ("a.rb", "def is_admin\n  true\nend\n"),
    ]);
    let out = lint(dir.path(), &["--only", "Naming"], None);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = stderr(&out);
    assert!(
        text.starts_with(
            "Warning: The `Naming/PredicateName` cop has been renamed to `Naming/PredicatePrefix`."
        ),
        "{text}"
    );
    assert!(
        text.contains("Warning: Using `Naming/PredicateName` configuration in "),
        "{text}"
    );
}

#[test]
fn inherit_mode_merges_a_list_with_rubocops_default() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "inherit_mode:\n  merge:\n    - AllowedNames\nNaming/MethodParameterName:\n  AllowedNames:\n    - zz\n",
        ),
        ("a.rb", "def foo(id, zz, xy1)\nend\n"),
    ]);
    let out = lint(dir.path(), &["--only", "Naming/MethodParameterName"], None);
    assert_eq!(count(&out, "Naming/MethodParameterName"), 0, "{out:?}");
}

#[test]
fn old_target_ruby_versions_are_accepted() {
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  TargetRubyVersion: 2.6\n"),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &["--show-ruby-version"], None);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!(
            "Ruby 3.4 (TargetRubyVersion 2.6 in {})\n",
            std::fs::canonicalize(dir.path())
                .unwrap()
                .join(".rubocop.yml")
                .display()
        )
    );
    // Its corrections may not run on the older Ruby, so the run says so.
    let out = lint(dir.path(), &[], None);
    assert!(
        stderr(&out).starts_with(
            "Warning: rustocop checks Ruby 3.4 or newer; TargetRubyVersion 2.6 (in .rubocop.yml) is checked as 3.4"
        ),
        "{out:?}"
    );
}

#[test]
fn values_rubocop_takes_and_rustocop_does_not_are_warnings() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "Layout/LineLength:\n  Max: 0\nStyle/SymbolProc:\n  AllowedMethods: map\nLayout/IndentationWidth:\n  Width: 2\nNaming/FileName:\n  Regex: ~\n",
        ),
        ("a.rb", "[1].map { |x| x.respond_to }\n"),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    // A scalar is a list of one, as RuboCop's `Array()` makes it.
    assert_eq!(count(&out, "Style/SymbolProc"), 0, "{out:?}");
    assert_eq!(
        stderr(&out),
        "Warning: rustocop does not support Layout/LineLength: Max: 0 (in .rubocop.yml); it is ignored.\n"
    );
}

#[test]
fn an_ambiguous_short_name_is_an_error() {
    let dir = bare_project(&[
        (".rubocop.yml", "MultipleComparison:\n  Enabled: false\n"),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains(
            "needs department qualifier. Did you mean Lint/MultipleComparison or Style/MultipleComparison?"
        ),
        "{out:?}"
    );
}

#[test]
fn a_folder_without_a_config_runs_with_rubocops_defaults() {
    let dir = bare_project(&[
        ("Gemfile", ""),
        ("proj/.rubocop.yml", "Lint/Debugger:\n  Enabled: false\n"),
        ("proj/a.rb", SOURCE),
        ("other/x.rb", SOURCE),
    ]);
    let out = lint(&dir.path().join("proj"), &[".", "../other"], None);
    // Outside the current directory, RuboCop shows the absolute path.
    let other = std::fs::canonicalize(dir.path())
        .unwrap()
        .join("other/x.rb");
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        [other.display().to_string()],
        "{out:?}"
    );
}

#[cfg(unix)]
#[test]
fn files_come_in_rubocops_order_and_symlinked_files_count() {
    let dir = bare_project(&[
        ("z.rb", SOURCE),
        ("lib/a/x.rb", SOURCE),
        ("lib/a-b/x.rb", SOURCE),
        ("lib/foo/bar.rb", SOURCE),
        ("lib/foo.rb", SOURCE),
    ]);
    std::os::unix::fs::symlink("foo.rb", dir.path().join("lib/link.rb")).unwrap();
    let out = lint(dir.path(), &["z.rb", "lib"], None);
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        [
            "z.rb",
            "lib/a-b/x.rb",
            "lib/a/x.rb",
            "lib/foo.rb",
            "lib/foo/bar.rb",
            "lib/link.rb"
        ]
    );
}

#[test]
fn a_hidden_folder_that_holds_the_current_one_is_walked() {
    let dir = bare_project(&[(".hid/x.rb", SOURCE), ("a.rb", SOURCE)]);
    let out = lint(&dir.path().join(".hid"), &[".."], None);
    assert_eq!(count(&out, "Lint/Debugger"), 2, "{out:?}");
}

/// A command that runs rustocop in `dir`, where `gems/` holds installed
/// gems, with the Ruby of the tests to find them; `None` without one.
fn with_gems(dir: &Path) -> Option<Command> {
    let ruby = crate::support::runtime::ruby().ok()?;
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustocop"));
    command.current_dir(dir).env("PATH", path).env(
        "GEM_PATH",
        format!(
            "{}:{}",
            dir.join("gems").display(),
            String::from_utf8_lossy(&gem_path)
        ),
    );
    Some(command)
}

/// The files of an installed gem `name` with `files` in its folder.
fn gem(name: &str, files: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all = vec![(
        format!("gems/specifications/{name}-1.0.gemspec"),
        format!(
            "Gem::Specification.new {{ |s| s.name = '{name}'; s.version = '1.0'; s.summary = 'x'; s.authors = ['x'] }}\n"
        ),
    )];
    all.extend(
        files
            .iter()
            .map(|(path, text)| (format!("gems/gems/{name}-1.0/{path}"), (*text).to_owned())),
    );
    all
}

#[test]
fn inherit_gem_reads_the_config_of_an_installed_gem() {
    let mut files: Vec<(String, String)> = vec![
        (
            ".rubocop.yml".into(),
            "inherit_gem:\n  house-style: config/base.yml\n".into(),
        ),
        ("a.rb".into(), SOURCE.into()),
    ];
    files.extend(gem(
        "house-style",
        &[("config/base.yml", "Lint/Debugger:\n  Enabled: false\n")],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(count(&out, "Lint/Debugger"), 0);
    assert!(reported(&out, "Style/FrozenStringLiteralComment").contains(&"a.rb".to_owned()));
}

#[test]
fn a_plugins_defaults_join_rubocops() {
    let mut files: Vec<(String, String)> = vec![
        (
            ".rubocop.yml".into(),
            "plugins:\n  - rubocop-fake\nFake/Cop:\n  Enabled: false\nFake/SafeNavigation:\n  Enabled: false\n".into(),
        ),
        ("bin/setup.rb".into(), SOURCE.into()),
        ("app/a.rb".into(), SOURCE.into()),
        ("lib/b.rb".into(), SOURCE.into()),
        ("lib/c.rb".into(), "foo && foo.bar\n".into()),
    ];
    // The plugin's cop of the same short name as a core one keeps its
    // name, as RuboCop has loaded the plugin's cops.
    files.extend(gem(
        "rubocop-fake",
        &[(
            "config/default.yml",
            "AllCops:\n  Exclude:\n    - bin/*\nFake/Cop:\n  Enabled: true\nFake/SafeNavigation:\n  Enabled: true\nLint/Debugger:\n  Exclude:\n    - app/**/*\n",
        )],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(stderr(&out), "");
    assert_eq!(reported(&out, "Lint/Debugger"), ["lib/b.rb"], "{out:?}");
    assert_eq!(reported(&out, "Style/SafeNavigation"), ["lib/c.rb"]);
    // With the plugin's cops known, an unknown name is an error again.
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "plugins:\n  - rubocop-fake\nFake/Nope:\n  Enabled: false\n",
    )
    .unwrap();
    let out = with_gems(dir.path()).unwrap().output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// The lines of `out` from the cops that check directives.
fn directive_offenses(out: &Output) -> Vec<String> {
    const COPS: [&str; 5] = [
        "Lint/CopDirectiveSyntax",
        "Lint/MissingCopEnableDirective",
        "Lint/RedundantCopDisableDirective",
        "Lint/RedundantCopEnableDirective",
        "Migration/DepartmentName",
    ];
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| COPS.iter().any(|cop| line.ends_with(&format!("({cop})"))))
        .map(str::to_owned)
        .collect()
}

#[test]
fn directives_may_name_the_cops_of_a_loaded_plugin() {
    let mut files: Vec<(String, String)> = vec![
        (".rubocop.yml".into(), "plugins:\n  - rubocop-fake\n".into()),
        // RuboCop runs Fake/On: whether the disable is needed is unknown.
        ("a.rb".into(), "foo # rubocop:disable Fake/On\n".into()),
        ("b.rb".into(), "foo # rubocop:disable Fake/Onn\n".into()),
        (
            "c.rb".into(),
            "# rubocop:disable Fake/Off\nfoo\n# rubocop:enable Fake/Off\n".into(),
        ),
        ("d.rb".into(), "foo # rubocop:disable Fake\n".into()),
        ("e.rb".into(), "# rubocop:disable Fake/On\nfoo\n".into()),
        (
            "f.rb".into(),
            "# rubocop:disable Fake/New\nfoo\n# rubocop:enable Fake/New\n".into(),
        ),
        ("g.rb".into(), "foo # rubocop:disable On\n".into()),
        // Fake/Off is off, so a source disable finds it already disabled,
        // and an enable pairs with that.
        ("h.rb".into(), "foo\n# rubocop:enable Fake/Off\n".into()),
        ("i.rb".into(), "# rubocop:disable Fake/Off\nfoo\n".into()),
        // A repeated disable is reported whatever Fake/On finds.
        (
            "j.rb".into(),
            "# rubocop:disable Fake/On\nfoo\n# rubocop:disable Fake/On\nbar\n# rubocop:enable Fake/On\n"
                .into(),
        ),
        // Fake/Sub/Thing is in department Fake/Sub, which is on.
        (
            "k.rb".into(),
            "# rubocop:disable Fake/Sub/Thing\nfoo\n# rubocop:enable Fake/Sub/Thing\n".into(),
        ),
        ("l.rb".into(), "foo # rubocop:disable Fake/Sub\n".into()),
        // The source enable runs Fake/Off, which may then find something.
        (
            "m.rb".into(),
            "# rubocop:enable Fake/Off\nfoo\n# rubocop:disable Fake/Off\nfoo\n# rubocop:enable Fake/Off\n"
                .into(),
        ),
        // RuboCop names a department by its first part.
        ("n.rb".into(), "foo\n# rubocop:enable Fake/Sub\n".into()),
        ("o.rb".into(), "# rubocop:disable Fake/Sub\nfoo\n".into()),
    ];
    files.extend(gem(
        "rubocop-fake",
        &[(
            "config/default.yml",
            "Fake/On:\n  Enabled: true\nFake/Off:\n  Enabled: false\nFake/New:\n  Enabled: pending\nFake/Sub:\n  Enabled: true\nFake/Sub/Thing:\n  Enabled: true\n",
        )],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(stderr(&out), "");
    assert_eq!(
        directive_offenses(&out),
        [
            "b.rb:1:5: W: Unknown cop name `Fake/Onn` (did you mean `Fake/On`?). (Lint/CopDirectiveSyntax)",
            "b.rb:1:5: W: Unnecessary disabling of `Fake/Onn` (did you mean `Fake/On`?). (Lint/RedundantCopDisableDirective)",
            "c.rb:1:1: W: Unnecessary disabling of `Fake/Off`. (Lint/RedundantCopDisableDirective)",
            "e.rb:1:1: W: Re-enable Fake/On cop with `# rubocop:enable` after disabling it. (Lint/MissingCopEnableDirective)",
            "g.rb:1:23: C: Department name is missing. (Migration/DepartmentName)",
            "i.rb:1:1: W: Unnecessary disabling of `Fake/Off`. (Lint/RedundantCopDisableDirective)",
            "j.rb:3:1: W: Unnecessary disabling of `Fake/On`. (Lint/RedundantCopDisableDirective)",
            "n.rb:2:18: W: Unnecessary enabling of Fake. (Lint/RedundantCopEnableDirective)",
            "o.rb:1:1: W: Re-enable Fake department with `# rubocop:enable` after disabling it. (Lint/MissingCopEnableDirective)",
        ],
        "{out:?}"
    );
    // `--only` leaves the plugin's cops out, as it does rustocop's.
    let out = with_gems(dir.path())
        .unwrap()
        .args(["--only", "Lint", "c.rb", "i.rb", "j.rb"])
        .output()
        .unwrap();
    assert_eq!(directive_offenses(&out), Vec::<String>::new(), "{out:?}");
    // RuboCop has the plugin's cops, so `--only` and `--except` may name them.
    for selector in [["--except", "Fake/Off"], ["--only", "Fake"]] {
        let out = with_gems(dir.path())
            .unwrap()
            .args(selector)
            .arg("a.rb")
            .output()
            .unwrap();
        assert_ne!(out.status.code(), Some(2), "{out:?}");
    }
    // A department that is off turns off the cops under it, those of a
    // department in it too (`override_enabled_for_disabled_departments`).
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "plugins:\n  - rubocop-fake\nFake:\n  Enabled: false\n",
    )
    .unwrap();
    let out = with_gems(dir.path())
        .unwrap()
        .args(["a.rb", "k.rb"])
        .output()
        .unwrap();
    assert_eq!(
        directive_offenses(&out),
        [
            "a.rb:1:5: W: Unnecessary disabling of `Fake/On`. (Lint/RedundantCopDisableDirective)",
            "k.rb:1:1: W: Unnecessary disabling of `Fake/Sub/Thing`. (Lint/RedundantCopDisableDirective)",
        ],
        "{out:?}"
    );
}

#[test]
fn a_gem_that_is_not_found_leaves_the_next_one_found() {
    let mut files: Vec<(String, String)> = vec![
        (
            ".rubocop.yml".into(),
            "plugins:\n  - rubocop-nowhere\n  - rubocop-fake\n".into(),
        ),
        ("a.rb".into(), SOURCE.into()),
    ];
    files.extend(gem(
        "rubocop-fake",
        &[("config/default.yml", "Fake/Cop:\n  Enabled: true\n")],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(
        stderr(&out),
        "Warning: rustocop could not find the gem rubocop-nowhere that `plugins` names in .rubocop.yml; its defaults are left out.\n"
    );
}

#[test]
fn directives_may_name_any_cop_of_a_plugin_that_is_not_found() {
    let dir = bare_project(&[
        (".rubocop.yml", "plugins:\n  - rubocop-nowhere\n"),
        (
            "a.rb",
            "foo # rubocop:disable Nowhere/Cop, Style/Foo\nbar # rubocop:disable Nowhere, Debugger\n",
        ),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(
        directive_offenses(&out),
        [
            "a.rb:1:5: W: Unknown cop name `Style/Foo` (did you mean `Style/Not`?). (Lint/CopDirectiveSyntax)",
            "a.rb:1:36: W: Unnecessary disabling of `Style/Foo` (did you mean `Style/Not`?). (Lint/RedundantCopDisableDirective)",
            "a.rb:2:32: W: Unnecessary disabling of `Lint/Debugger`. (Lint/RedundantCopDisableDirective)",
            "a.rb:2:32: C: Department name is missing. (Migration/DepartmentName)",
        ],
        "{out:?}"
    );
}

#[test]
fn paths_are_shown_relative_to_the_current_directory() {
    let dir = bare_project(&[(".rubocop.yml", ""), ("a.rb", SOURCE), ("sub/b.rb", SOURCE)]);
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let sub = root.join("sub");
    let only = ["--only", "Lint/Debugger"];
    let out = lint(&sub, &only, None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["b.rb"], "{out:?}");
    // Outside the current directory, a path is absolute.
    let out = lint(&sub, &[&only[..], &[".."]].concat(), None);
    let a = root.join("a.rb").display().to_string();
    assert_eq!(reported(&out, "Lint/Debugger"), [a.as_str(), "b.rb"]);
    let out = lint(
        &sub,
        &[&only[..], &["--stdin", "../a.rb"]].concat(),
        Some(SOURCE),
    );
    assert_eq!(reported(&out, "Lint/Debugger"), [a.as_str()]);
    let out = lint(
        &sub,
        &[&only[..], &["--format", "json", "../a.rb"]].concat(),
        None,
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["files"][0]["path"], a.as_str());
    // Errors and the GitHub format show the same paths.
    std::fs::write(sub.join("bad.rb"), "def\n").unwrap();
    let out = lint(&sub, &[&only[..], &["bad.rb", "b.rb"]].concat(), None);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.lines().any(|line| line.starts_with("bad.rb:1:")),
        "{text}"
    );
    let out = lint(
        &sub,
        &[&only[..], &["--format", "github", "b.rb"]].concat(),
        None,
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.starts_with("::error file=b.rb,line=2,col=1,"),
        "{text}"
    );
    // A message that names the file names it as shown, each spelling its own.
    let dup = "class A\n  def f; end\n  def f; end\nend\n";
    std::fs::write(root.join("dup.rb"), dup).unwrap();
    let out = lint(
        &sub,
        &["--only", "Lint/DuplicateMethods", "../dup.rb"],
        None,
    );
    let shown = root.join("dup.rb").display().to_string();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.contains(&format!("defined at both {shown}:2 and {shown}:3.")),
        "{text}"
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("dup.rb"), root.join("link.rb")).unwrap();
        let args = ["-a", "--only", "Lint/DuplicateMethods", "dup.rb", "link.rb"];
        let out = lint(&root, &args, None);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        for name in ["dup.rb", "link.rb"] {
            let line =
                format!("{name}:3:3: W: Method `A#f` is defined at both {name}:2 and {name}:3.");
            assert!(text.contains(&line), "{text}");
        }
        // A name through a symlink to the config's folder has the same path
        // relative to it, yet its errors keep its own shown path.
        let links = tempfile::tempdir().unwrap();
        let link = links.path().join("l");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        std::fs::write(root.join("broken.rb"), "def (\n").unwrap();
        let other = link.join("broken.rb").display().to_string();
        let args = ["-a", "--only", "Lint/Debugger", "broken.rb", other.as_str()];
        let out = lint(&root, &args, None);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let errors = |name: &str| {
            let prefix = format!("{name}:1:");
            text.lines().filter(|l| l.starts_with(&prefix)).count()
        };
        assert!(errors("broken.rb") > 0, "{text}");
        assert_eq!(errors("broken.rb"), errors(&other), "{text}");
    }
    // Two files of one path relative to the config's folder keep their own.
    let dir = bare_project(&[
        ("foo.rb", SOURCE),
        ("r/foo.rb", SOURCE),
        ("r/.rubocop.yml", ""),
    ]);
    let args = ["-c", "r/.rubocop.yml", "foo.rb", "r/foo.rb"];
    let out = lint(dir.path(), &[&only[..], &args].concat(), None);
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        ["foo.rb", "r/foo.rb"],
        "{out:?}"
    );
    let out = lint(
        dir.path(),
        &[&only[..], &args, &["--format", "json"]].concat(),
        None,
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<_> = json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].clone())
        .collect();
    assert_eq!(paths, ["foo.rb", "r/foo.rb"]);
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

#[test]
fn a_folder_named_is_walked_with_its_own_config() {
    let dir = bare_project(&[
        (".rubocop.yml", ""),
        (
            "sub/.rubocop.yml",
            "inherit_from: ../.rubocop.yml\nAllCops:\n  Exclude:\n    - 'gen/**/*'\n    - skip.rb\n",
        ),
        ("sub/gen/a.rb", SOURCE),
        ("sub/skip.rb", SOURCE),
        ("sub/b.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &["sub"], None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["sub/b.rb"], "{out:?}");
    // The current directory's config takes all three, and a file named is
    // checked against it, also with `--force-exclusion`.
    assert_eq!(
        reported(&lint(dir.path(), &[], None), "Lint/Debugger"),
        ["sub/b.rb", "sub/gen/a.rb", "sub/skip.rb"]
    );
    let named = ["--force-exclusion", "sub", "sub/skip.rb"];
    assert_eq!(
        reported(&lint(dir.path(), &named, None), "Lint/Debugger"),
        ["sub/b.rb", "sub/skip.rb"]
    );
}

#[test]
fn force_exclusion_keeps_only_the_ruby_files_named() {
    let dir = bare_project(&[
        ("a.rb", SOURCE),
        ("notes.txt", SOURCE),
        ("AppFastfile", SOURCE),
        ("script", "#!/usr/bin/env ruby\nbinding.pry\n"),
        ("shell", "#!/bin/sh\nbinding.pry\n"),
    ]);
    let named = ["a.rb", "notes.txt", "AppFastfile", "script", "shell"];
    assert_eq!(
        reported(&lint(dir.path(), &named, None), "Lint/Debugger"),
        ["a.rb", "notes.txt", "AppFastfile", "script", "shell"]
    );
    let forced: Vec<&str> = std::iter::once("--force-exclusion").chain(named).collect();
    assert_eq!(
        reported(&lint(dir.path(), &forced, None), "Lint/Debugger"),
        ["a.rb", "AppFastfile", "script"]
    );
    // What `--stdin` reads is a Ruby file whatever its name.
    let stdin = ["--force-exclusion", "--stdin", "notes.txt"];
    assert_eq!(
        count(&lint(dir.path(), &stdin, Some(SOURCE)), "Lint/Debugger"),
        1
    );
}

#[test]
fn a_hidden_folder_yields_its_ruby_files_whatever_the_excludes() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  Exclude:\n    - .hid/skip.rb\n    - '.hid/gen/**/*'\n",
        ),
        (".hid/skip.rb", SOURCE),
        (".hid/ok.rb", SOURCE),
        (".hid/.deep/x.rb", SOURCE),
        (".hid/gen/a.rb", SOURCE),
        (".hid/notes.txt", SOURCE),
    ]);
    let out = lint(dir.path(), &[".hid"], None);
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        [".hid/.deep/x.rb", ".hid/ok.rb", ".hid/skip.rb"],
        "{out:?}"
    );
    // So is `.` when the current directory is hidden.
    let out = lint(&dir.path().join(".hid"), &[], None);
    assert_eq!(count(&out, "Lint/Debugger"), 3, "{out:?}");
}

#[test]
fn an_include_of_the_config_takes_files_in_hidden_folders() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  Include:\n    - 'lib/{.a,b}/*.rb'\n",
        ),
        ("lib/.a/x.rb", SOURCE),
        ("lib/b/y.rb", SOURCE),
        ("lib/c.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(
        reported(&out, "Lint/Debugger"),
        ["lib/.a/x.rb", "lib/b/y.rb"],
        "{out:?}"
    );
}

#[test]
fn write_baseline_stops_when_a_folder_has_its_own_rubocop_yml() {
    let dir = bare_project(&[
        ("a.rb", SOURCE),
        ("sub/.rubocop.yml", "Lint/Debugger:\n  Enabled: false\n"),
        ("sub/b.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &["--write-baseline"], None);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(stderr(&out).contains("sub/.rubocop.yml"), "{out:?}");
    assert!(!dir.path().join("rustocop.toml").exists());
}

#[test]
fn a_file_named_under_two_spellings_is_one_target() {
    let dir = bare_project(&[("lib/a.rb", SOURCE)]);
    let out = lint(dir.path(), &["lib/a.rb", "lib/../lib/a.rb"], None);
    assert_eq!(reported(&out, "Lint/Debugger"), ["lib/a.rb"], "{out:?}");
}

#[test]
fn required_ruby_version_follows_rubocops_target() {
    let gemspec =
        "Gem::Specification.new do |spec|\n  spec.required_ruby_version = '>= 3.1'\nend\n";
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  TargetRubyVersion: 3.1\n"),
        ("x.gemspec", gemspec),
    ]);
    let cop = ["--only", "Gemspec/RequiredRubyVersion"];
    assert_eq!(
        count(&lint(dir.path(), &cop, None), "Gemspec/RequiredRubyVersion"),
        0
    );
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "AllCops:\n  TargetRubyVersion: 3.3\n",
    )
    .unwrap();
    let out = lint(dir.path(), &cop, None);
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("(3.3, which may be specified in .rubocop.yml)"),
        "{out:?}"
    );
    // Without `TargetRubyVersion`, RuboCop takes the gemspec's own.
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "AllCops:\n  NewCops: enable\n",
    )
    .unwrap();
    assert_eq!(
        count(&lint(dir.path(), &cop, None), "Gemspec/RequiredRubyVersion"),
        0
    );
}

#[test]
fn inherit_from_takes_a_glob_that_starts_with_a_dot() {
    let dir = bare_project(&[
        (".rubocop.yml", "inherit_from: ./cfg/*.yml\n"),
        ("cfg/a.yml", "Lint/Debugger:\n  Enabled: false\n"),
        ("a.rb", SOURCE),
    ]);
    assert_eq!(count(&lint(dir.path(), &[], None), "Lint/Debugger"), 0);
}

#[test]
fn json_lists_files_in_the_order_of_the_run() {
    let dir = bare_project(&[("z.rb", SOURCE), ("a.rb", SOURCE)]);
    let out = lint(dir.path(), &["--format", "json", "z.rb", "a.rb"], None);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["z.rb", "a.rb"]);
}

/// The cop and severity of each offense in `--format json` output.
fn severities(out: &Output) -> Vec<(String, String)> {
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    json["files"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| file["offenses"].as_array().unwrap().clone())
        .map(|o| {
            let text = |key: &str| o[key].as_str().unwrap().to_owned();
            (text("cop_name"), text("severity"))
        })
        .collect()
}

#[test]
fn severity_safety_and_fail_level_follow_the_config() {
    let header = "AllCops:\n  NewCops: enable\n  SuggestExtensions: false\n";
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            &format!(
                "{header}Lint/Debugger:\n  Severity: error\nStyle:\n  Severity: info\nStyle/StringLiterals:\n  SafeAutoCorrect: false\nLint/EmptyEnsure:\n  Severity: foo\n"
            ),
        ),
        (
            "a.rb",
            "# frozen_string_literal: true\n\nx = \"a\"\nbinding.pry\nbegin\n  x\nensure\nend\n",
        ),
    ]);
    let out = lint(dir.path(), &["--format", "json", "a.rb"], None);
    assert_eq!(
        severities(&out),
        [
            ("Style/StringLiterals".to_owned(), "info".to_owned()),
            ("Lint/Debugger".to_owned(), "error".to_owned()),
            ("Lint/EmptyEnsure".to_owned(), "warning".to_owned()),
        ],
        "{out:?}"
    );
    assert_eq!(
        stderr(&out),
        "Warning: Invalid severity 'foo'. Valid severities are info, refactor, convention, warning, error, fatal.\n"
    );
    // `SafeAutoCorrect: false`: only `-A` corrects.
    let read = || std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
    lint(
        dir.path(),
        &["-a", "--only", "Style/StringLiterals", "a.rb"],
        None,
    );
    assert!(read().contains("x = \"a\""));
    lint(
        dir.path(),
        &["-A", "--only", "Style/StringLiterals", "a.rb"],
        None,
    );
    assert!(read().contains("x = 'a'"));
    // An info offense fails no run; `FailLevel` raises the bar.
    let only = |args: &[&str]| lint(dir.path(), args, None).status.code();
    assert_eq!(only(&["--only", "Style/StringLiterals", "a.rb"]), Some(0));
    std::fs::write(
        dir.path().join("a.rb"),
        "# frozen_string_literal: true\n\nx = \"a\"\nbinding.pry\n",
    )
    .unwrap();
    assert_eq!(only(&["--only", "Style/StringLiterals", "a.rb"]), Some(0));
    assert_eq!(only(&["a.rb"]), Some(1));
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        format!("{header}  FailLevel: fatal\nLint/Debugger:\n  Severity: error\n"),
    )
    .unwrap();
    assert_eq!(only(&["a.rb"]), Some(0));
}

#[test]
fn all_cops_settings_that_cops_read() {
    let header = "AllCops:\n  NewCops: enable\n  SuggestExtensions: false\n";
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            &format!(
                "{header}  ActiveSupportExtensionsEnabled: true\n  StringLiteralsFrozenByDefault: true\n"
            ),
        ),
        ("a.rb", "x.count(&:foo?) > 1\nX = \"a\".freeze\n"),
    ]);
    let out = lint(dir.path(), &["a.rb"], None);
    assert_eq!(
        reported(&out, "Style/CollectionQuerying"),
        ["a.rb"],
        "{out:?}"
    );
    assert_eq!(reported(&out, "Style/RedundantFreeze"), ["a.rb"]);
    std::fs::write(dir.path().join(".rubocop.yml"), header).unwrap();
    let out = lint(dir.path(), &["a.rb"], None);
    assert!(
        reported(&out, "Style/CollectionQuerying").is_empty(),
        "{out:?}"
    );
    assert!(reported(&out, "Style/RedundantFreeze").is_empty());
}

#[test]
fn the_target_ruby_version_rubocop_finds_must_be_one_it_knows() {
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  SuggestExtensions: false\n"),
        (".ruby-version", "1.9.3\n"),
        ("a.rb", "x = 1\n"),
    ]);
    let out = lint(dir.path(), &["a.rb"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains(
            "RuboCop found unsupported Ruby version 1.9 in `.ruby-version`. 1.9-compatible analysis was dropped after version 0.41."
        ),
        "{out:?}"
    );
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "AllCops:\n  SuggestExtensions: false\n  ParserEngine: parser_prism\n  TargetRubyVersion: 3.1\n",
    )
    .unwrap();
    let out = lint(dir.path(), &["a.rb"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains(
            "RuboCop supports target Ruby versions 3.3 and above with Prism. Specified target Ruby version: 3.1"
        ),
        "{out:?}"
    );
}

#[test]
fn naming_file_name_reads_all_cops_include_and_exclude() {
    let source = "# frozen_string_literal: true\n\nx = 1\n";
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\n  Include:\n    - '**/*.rb'\n    - '**/MyFile'\n  Exclude:\n    - Foo.rb\n",
        ),
        ("MyFile", source),
        ("Foo.rb", source),
        ("Bar.rb", source),
    ]);
    let out = lint(dir.path(), &["MyFile", "Foo.rb", "Bar.rb"], None);
    assert_eq!(reported(&out, "Naming/FileName"), ["Bar.rb"], "{out:?}");
}

#[test]
fn an_extensions_value_for_a_core_cop_parameter_rustocop_lacks_is_a_warning() {
    let mut files: Vec<(String, String)> = vec![
        (
            ".rubocop.yml".into(),
            "plugins:\n  - rubocop-fake\nAllCops:\n  SuggestExtensions: false\n".into(),
        ),
        ("a.rb".into(), "x = 1\n".into()),
    ];
    files.extend(gem(
        "rubocop-fake",
        &[(
            "config/default.yml",
            "Style/CollectionCompact:\n  AllowedReceivers:\n    - params\n",
        )],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(
        stderr(&out),
        "Warning: rustocop does not support Style/CollectionCompact: AllowedReceivers, which an extension's defaults set; it is ignored.\n",
        "{out:?}"
    );
}

#[test]
fn a_config_runs_through_erb_in_its_folder() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\nLayout/LineLength:\n  Max: <%= YAML.load_file('vals.yml')['max'] %>\nStyle/StringLiterals:\n  EnforcedStyle: <%= 'Größe'.size == 5 ? 'double_quotes' : 'single_quotes' %>\n",
        ),
        ("vals.yml", "max: 12\n"),
        ("a.rb", "# frozen_string_literal: true\n\nx = 'aaaaaaaa'\n"),
    ]);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command
        .env_remove("LANG")
        .env_remove("LC_ALL")
        .arg("a.rb")
        .output()
        .unwrap();
    assert_eq!(
        reported(&out, "Layout/LineLength"),
        ["a.rb", "a.rb"],
        "{out:?}"
    );
    assert_eq!(reported(&out, "Style/StringLiterals"), ["a.rb"]);
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        "AllCops:\n  SuggestExtensions: false\nLayout/LineLength:\n  Max: <%= nope %>\n",
    )
    .unwrap();
    let out = with_gems(dir.path()).unwrap().arg("a.rb").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("undefined local variable or method"),
        "{out:?}"
    );
}

/// A server of `files` on a local port, answering 404 for other paths.
fn serve(files: &'static [(&'static str, &'static str)]) -> u16 {
    use std::io::{BufRead, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap_or_default();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let path = request.split_whitespace().nth(1).unwrap_or_default();
            let response = match files.iter().find(|(name, _)| *name == path) {
                Some((_, body)) => format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ),
                None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned(),
            };
            let _ = (&stream).write_all(response.as_bytes());
        }
    });
    port
}

#[test]
fn inherit_from_fetches_a_remote_config_and_the_files_it_names() {
    let port = serve(&[
        (
            "/base.yml",
            "inherit_from: cfg/nested.yml\nStyle/StringLiterals:\n  EnforcedStyle: double_quotes\n",
        ),
        ("/cfg/nested.yml", "Lint/Debugger:\n  Enabled: false\n"),
    ]);
    let cache = tempfile::tempdir().unwrap();
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            &format!(
                "inherit_from: http://127.0.0.1:{port}/base.yml\nAllCops:\n  SuggestExtensions: false\n"
            ),
        ),
        ("a.rb", SOURCE),
    ]);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command
        .env("RUBOCOP_CACHE_ROOT", cache.path())
        .arg("a.rb")
        .output()
        .unwrap();
    assert_eq!(reported(&out, "Style/StringLiterals"), ["a.rb"], "{out:?}");
    assert!(reported(&out, "Lint/Debugger").is_empty());
    assert!(
        cache
            .path()
            .join("rubocop_cache")
            .read_dir()
            .unwrap()
            .count()
            == 2
    );
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        format!("inherit_from: http://127.0.0.1:{port}/nope.yml\n"),
    )
    .unwrap();
    let out = with_gems(dir.path())
        .unwrap()
        .env("RUBOCOP_CACHE_ROOT", cache.path())
        .arg("a.rb")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        stderr(&out),
        format!(
            "error: 404 \"Not Found\" while downloading remote config file http://127.0.0.1:{port}/nope.yml\n"
        )
    );
}

#[test]
fn an_invalid_severity_warns_only_of_a_cop_that_reports() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\nLint/Debugger:\n  Severity: foo\nLint/EmptyEnsure:\n  Severity: bar\nStyle/StringLiterals:\n  Severity: false\n",
        ),
        ("a.rb", SOURCE),
    ]);
    let out = lint(dir.path(), &["a.rb"], None);
    assert_eq!(
        stderr(&out),
        "Warning: Invalid severity 'foo'. Valid severities are info, refactor, convention, warning, error, fatal.\n"
    );
    assert_eq!(reported(&out, "Lint/Debugger"), ["a.rb"]);
}

#[test]
fn rubocop_target_ruby_version_comes_before_target_ruby_version() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\n  NewCops: enable\n  TargetRubyVersion: 3.4\n",
        ),
        ("a.rb", "puts([1].reverse.find(&:odd?))\n"),
    ]);
    let run = |version: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rustocop"));
        command.current_dir(dir.path()).arg("a.rb");
        match version {
            Some(version) => command.env("RUBOCOP_TARGET_RUBY_VERSION", version),
            None => command.env_remove("RUBOCOP_TARGET_RUBY_VERSION"),
        };
        command.output().unwrap()
    };
    assert!(reported(&run(None), "Style/ReverseFind").is_empty());
    assert_eq!(reported(&run(Some("4.0")), "Style/ReverseFind"), ["a.rb"]);
}

#[test]
fn a_remote_configs_relative_files_resolve_one_after_another() {
    // RuboCop's `inherit_from_remote` changes the path of the parent's URL
    // as it goes (`URI#dup` is shallow): `other.yml` is `cfg/other.yml`.
    let port = serve(&[
        (
            "/base.yml",
            "inherit_from:\n  - cfg/deeper.yml\n  - other.yml\n",
        ),
        ("/cfg/deeper.yml", "Layout/LineLength:\n  Max: 100\n"),
        ("/cfg/other.yml", "Lint/Debugger:\n  Enabled: false\n"),
        (
            "/other.yml",
            "Style/StringLiterals:\n  EnforcedStyle: double_quotes\n",
        ),
    ]);
    let cache = tempfile::tempdir().unwrap();
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            &format!(
                "inherit_from: http://127.0.0.1:{port}/base.yml\nAllCops:\n  SuggestExtensions: false\n"
            ),
        ),
        ("a.rb", SOURCE),
    ]);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command
        .env("RUBOCOP_CACHE_ROOT", cache.path())
        .arg("a.rb")
        .output()
        .unwrap();
    assert!(reported(&out, "Lint/Debugger").is_empty(), "{out:?}");
    assert!(reported(&out, "Style/StringLiterals").is_empty());
}

#[test]
fn without_a_config_the_ruby_version_is_rubocops_target() {
    // RuboCop reads no `.mise.toml`: the target is its default, which would
    // not flag the `require` (Ruby 4.0 would).
    let dir = bare_project(&[
        (".mise.toml", "[tools]\nruby = \"4.0\"\n"),
        ("a.rb", "require 'pathname'\nx = 1\n"),
    ]);
    let show = || {
        let out = lint(dir.path(), &["--show-ruby-version"], None);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(show(), "Ruby 3.4 (default; no file declares a version)\n");
    // A `rustocop.toml` without `ruby_version` finds the same target, so a
    // baseline's run is clean: with the default, and with a gemspec's 3.2,
    // which Gemspec/RequiredRubyVersion compares with.
    for gemspec in [false, true] {
        if gemspec {
            std::fs::remove_file(dir.path().join("rustocop.toml")).unwrap();
            std::fs::write(
                dir.path().join("x.gemspec"),
                "Gem::Specification.new { |s| s.required_ruby_version = '>= 3.2' }\n",
            )
            .unwrap();
        }
        let before = show();
        let out = lint(dir.path(), &["--write-baseline"], None);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(show(), before);
        let out = lint(dir.path(), &[], None);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
}

#[test]
fn prisms_target_error_needs_a_ruby_file_to_parse() {
    let dir = bare_project(&[(
        ".rubocop.yml",
        "AllCops:\n  SuggestExtensions: false\n  ParserEngine: parser_prism\n  TargetRubyVersion: 3.1\n",
    )]);
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    std::fs::write(dir.path().join("a.rb"), "x = 1\n").unwrap();
    // `-L` parses no file.
    let out = lint(dir.path(), &["-L"], None);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn a_target_that_the_parser_engine_does_not_parse_ends_the_run() {
    let error = |files: &[(&str, &str)]| {
        let mut all = vec![("a.rb", "x = 1\n")];
        all.extend_from_slice(files);
        let dir = bare_project(&all);
        let out = lint(dir.path(), &[], None);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        stderr(&out)
    };
    // The `parser` gem stops at 3.4.
    assert!(
        error(&[(
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\n  ParserEngine: parser_whitequark\n  TargetRubyVersion: 4.0\n",
        )])
        .contains("RuboCop supports target Ruby versions 3.4 and below with `parser`. Specified target Ruby version: 4.0"),
    );
    // An engine that RuboCop does not have.
    assert!(
        error(&[(
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\n  ParserEngine: foo\n",
        )])
        .contains("The keyword argument `parser_engine` accepts `default`, `parser_whitequark`, `parser_prism`, or `prism`, but `foo` was passed.")
    );
    // Without a config, RuboCop checks no version, but Prism knows none
    // after 4.1.
    assert!(
        error(&[(".ruby-version", "4.2.0\n")]).contains(
            "RuboCop supports target Ruby versions 3.3 and above with Prism. Specified target Ruby version: 4.2"
        )
    );
}

#[test]
fn a_rustocop_toml_checks_the_version_of_the_rubocop_yml_it_replaces() {
    // `TargetRubyVersion: 3.3` is checked as 3.4, whatever `.ruby-version`
    // says, and the imported `ruby_version` keeps it.
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "AllCops:\n  SuggestExtensions: false\n  TargetRubyVersion: 3.3\n",
        ),
        (".ruby-version", "4.0.1\n"),
        (
            "a.rb",
            "# frozen_string_literal: true\n\nrequire 'pathname'\n",
        ),
    ]);
    assert_eq!(lint(dir.path(), &[], None).status.code(), Some(0));
    let out = lint(dir.path(), &["--import-rubocop-config"], None);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let toml = std::fs::read_to_string(dir.path().join("rustocop.toml")).unwrap();
    assert!(toml.contains("ruby_version = \"3.3\"\n"), "{toml}");
    let out = lint(dir.path(), &[], None);
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    // Without `ruby_version`, the target is found from the config's folder,
    // wherever the run starts.
    std::fs::write(dir.path().join("rustocop.toml"), "exclude = []\n").unwrap();
    std::fs::write(dir.path().join(".ruby-version"), "3.4.1\n").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/.ruby-version"), "4.0.1\n").unwrap();
    let out = lint(&dir.path().join("sub"), &["--show-ruby-version"], None);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Ruby 3.4 (3.4 in `.ruby-version`)\n"
    );
    // A `--config` through `..` too.
    std::fs::remove_file(dir.path().join(".ruby-version")).unwrap();
    let out = lint(
        &dir.path().join("sub"),
        &["--show-ruby-version", "--config", "../rustocop.toml"],
        None,
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Ruby 3.4 (default; no file declares a version)\n"
    );
    // Any version that RuboCop knows, as given.
    std::fs::write(dir.path().join("rustocop.toml"), "ruby_version = \"2.6\"\n").unwrap();
    let out = lint(dir.path(), &["--show-ruby-version"], None);
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace(root.to_str().unwrap(), "ROOT"),
        "Ruby 3.4 (ruby_version 2.6 in ROOT/rustocop.toml)\n"
    );
}

#[test]
fn text_the_erb_of_a_config_prints_is_not_part_of_the_config() {
    let dir = bare_project(&[
        (
            ".rubocop.yml",
            "<% puts 'hey'; warn 'you' %>Lint/Debugger:\n  Enabled: false\n",
        ),
        ("a.rb", SOURCE),
    ]);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.args(["-f", "files"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.starts_with(b"hey\n"), "{out:?}");
    assert_eq!(stderr(&out), "you\n");
    let out = with_gems(dir.path()).unwrap().output().unwrap();
    assert_eq!(count(&out, "Lint/Debugger"), 0, "{out:?}");
}

#[test]
fn the_files_a_plugins_config_inherits_from_name_its_cops() {
    let mut files: Vec<(String, String)> = vec![
        (".rubocop.yml".into(), "require:\n  - rubocop-fake\n".into()),
        ("a.rb".into(), SOURCE.into()),
    ];
    files.extend(gem(
        "rubocop-fake",
        &[
            ("config/default.yml", "inherit_from:\n  - ./fake.yml\n"),
            (
                "config/fake.yml",
                "Fake/Cop:\n  Enabled: true\nLint/Debugger:\n  Enabled: false\n",
            ),
        ],
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = bare_project(&files);
    let Some(mut command) = with_gems(dir.path()) else {
        return;
    };
    let out = command.output().unwrap();
    assert_eq!(stderr(&out), "");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(count(&out, "Lint/Debugger"), 0);
}
