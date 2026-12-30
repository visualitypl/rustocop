//! The rubocop-performance plugin: its cops run, and directives, `--only` and
//! `--except` may name them, when a config loads it, as in RuboCop 1.92 with
//! rubocop-performance 1.27.0. rustocop has the plugin's defaults, so no gem
//! is looked up.
use std::process::Output;

use crate::support::cli::{bare_project, run_unforced};

/// The lines of `out` from the two cops that judge directive names.
fn directive_offenses(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| {
            line.ends_with("(Lint/CopDirectiveSyntax)")
                || line.ends_with("(Lint/RedundantCopDisableDirective)")
        })
        .map(str::to_owned)
        .collect()
}

/// The directive offenses of `file`, holding [`SOURCE`], know the plugin's
/// `Performance/Count`, which may run or not, and suggest it for a typo.
fn assert_knows_the_plugins_names(out: &Output, file: &str) {
    let found: Vec<String> = directive_offenses(out)
        .into_iter()
        .filter(|line| line.starts_with(&format!("{file}:")))
        .collect();
    assert!(
        !found.iter().any(|line| line.contains("`Performance/Count`")
            && line.contains("unknown cop")
            || line.contains("Unknown cop name `Performance/Count`")),
        "{found:?}"
    );
    for line in [
        format!(
            "{file}:2:5: W: Unknown cop name `Performance/Cuont` (did you mean `Performance/Count`?). (Lint/CopDirectiveSyntax)"
        ),
        format!(
            "{file}:2:5: W: Unnecessary disabling of `Performance/Cuont` (did you mean `Performance/Count`?). (Lint/RedundantCopDisableDirective)"
        ),
    ] {
        assert!(found.contains(&line), "{found:?}");
    }
}

const SOURCE: &str =
    "foo # rubocop:disable Performance/Count\nbar # rubocop:disable Performance/Cuont\n";

#[test]
fn a_rubocop_yml_loads_the_plugin_without_its_gem() {
    for key in ["plugins", "require"] {
        let dir = bare_project(&[
            (
                ".rubocop.yml",
                &format!("{key}:\n  - rubocop-performance\n"),
            ),
            ("a.rb", SOURCE),
        ]);
        let out = run_unforced(dir.path(), &[]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if key == "plugins" {
            assert_eq!(stderr, "");
        } else {
            // RuboCop's warning, with the config's absolute path.
            let config = std::fs::canonicalize(dir.path())
                .unwrap()
                .join(".rubocop.yml");
            assert_eq!(
                stderr,
                format!(
                    "rubocop-performance extension supports plugin, specify `plugins: rubocop-performance` instead of `require: rubocop-performance` in {}.\nFor more information, see https://docs.rubocop.org/rubocop/plugin_migration_guide.html.\n",
                    config.display()
                )
            );
        }
        assert_knows_the_plugins_names(&out, "a.rb");
        for selector in [["--only", "Performance"], ["--except", "Performance/Count"]] {
            let out = run_unforced(dir.path(), &selector);
            assert_ne!(out.status.code(), Some(2), "{out:?}");
        }
    }
}

#[test]
fn without_the_plugin_its_cops_are_unknown() {
    let dir = bare_project(&[(".rubocop.yml", ""), ("a.rb", SOURCE)]);
    let out = run_unforced(dir.path(), &["a.rb"]);
    let found = directive_offenses(&out);
    assert!(
        found.contains(
            &"a.rb:1:5: W: Unknown cop name `Performance/Count`. (Lint/CopDirectiveSyntax)"
                .to_owned()
        ),
        "{found:?}"
    );
    let out = run_unforced(dir.path(), &["--only", "Performance"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn a_rustocop_toml_loads_the_plugin() {
    let toml = "plugins = [\"rubocop-performance\"]\n\n[cops.Performance]\nenabled = true\n";
    let dir = bare_project(&[("rustocop.toml", toml), ("a.rb", SOURCE)]);
    let out = run_unforced(dir.path(), &[]);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{out:?}");
    assert_knows_the_plugins_names(&out, "a.rb");
    for (toml, error) in [
        (
            "plugins = [\"rubocop-rails\"]\n",
            "unknown plugin `rubocop-rails`",
        ),
        (
            "[cops.Performance]\nenabled = true\n",
            "unknown cop or department `Performance`",
        ),
        (
            "plugins = [\"rubocop-performance\"]\n[cops.\"Performance/ChainArrayAllocation\"]\nenabled = true\n",
            "rustocop.toml is a cop that rustocop has not ported yet",
        ),
    ] {
        std::fs::write(dir.path().join("rustocop.toml"), toml).unwrap();
        let out = run_unforced(dir.path(), &[]);
        assert_eq!(out.status.code(), Some(2), "{toml}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(error), "{toml}: {stderr}");
    }
}

#[test]
fn import_carries_the_plugin_over() {
    let dir = bare_project(&[(
        ".rubocop.yml",
        "plugins:\n  - rubocop-performance\n  - rubocop-rails\nAllCops:\n  NewCops: enable\n",
    )]);
    let out = run_unforced(dir.path(), &["--import-rubocop-config"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let toml = std::fs::read_to_string(dir.path().join("rustocop.toml")).unwrap();
    assert!(
        toml.contains("plugins = [\"rubocop-performance\"]\n"),
        "{toml}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("plugins"),
        "rubocop-rails is not carried over: {stdout}"
    );
}

#[test]
fn a_disabled_plugin_entry_does_not_load_it() {
    let yml = "plugins:\n  - rubocop-performance:\n      enabled: false\n";
    let dir = bare_project(&[(".rubocop.yml", yml), ("a.rb", SOURCE)]);
    let out = run_unforced(dir.path(), &["--only", "Performance"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let yml = format!("{yml}Performance/Count:\n  Enabled: true\n");
    std::fs::write(dir.path().join(".rubocop.yml"), yml).unwrap();
    let out = run_unforced(dir.path(), &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("`Performance/*` has been extracted to the `rubocop-performance` gem."),
        "{stderr}"
    );
}

#[test]
fn the_plugins_cop_sections_are_checked_against_its_defaults() {
    let yml = "plugins:\n  - rubocop-performance\nPerformance/Count:\n  Bogus: 1\n";
    let dir = bare_project(&[(".rubocop.yml", yml), ("a.rb", "foo\n")]);
    let out = run_unforced(dir.path(), &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Warning: Performance/Count does not support Bogus parameter.\n"),
        "{stderr}"
    );
    let yml = "plugins:\n  - rubocop-performance\nPerformance/Detec:\n  Enabled: true\n";
    std::fs::write(dir.path().join(".rubocop.yml"), yml).unwrap();
    let out = run_unforced(dir.path(), &[]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "Did you mean `Performance/Detect`, `Performance/Size`, `Performance/Casecmp`, `Performance/Count`, `Performance/Sum`, `Performance/Caller`?"
        ),
        "{out:?}"
    );
}

#[test]
fn a_folder_config_knows_the_plugin_that_it_or_the_run_loads() {
    // The run loads the plugin: a folder config may configure its cops.
    let dir = bare_project(&[
        (".rubocop.yml", "plugins:\n  - rubocop-performance\n"),
        (
            "sub/.rubocop.yml",
            "inherit_from: ../.rubocop.yml\nPerformance/Count:\n  Enabled: false\n",
        ),
        ("sub/a.rb", SOURCE),
    ]);
    let out = run_unforced(dir.path(), &[]);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{out:?}");
    // Only the folder's config loads it: its files know the plugin's cops.
    std::fs::write(dir.path().join(".rubocop.yml"), "").unwrap();
    std::fs::write(
        dir.path().join("sub/.rubocop.yml"),
        "plugins:\n  - rubocop-performance\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("b.rb"), SOURCE).unwrap();
    let out = run_unforced(dir.path(), &[]);
    assert_knows_the_plugins_names(&out, "sub/a.rb");
    let found = directive_offenses(&out);
    assert!(
        found
            .iter()
            .any(|line| line.starts_with("b.rb:1:5: W: Unknown cop name `Performance/Count`")),
        "{found:?}"
    );
}

#[test]
fn a_misspelt_selector_suggests_the_plugins_cops() {
    let dir = bare_project(&[
        (".rubocop.yml", "plugins:\n  - rubocop-performance\n"),
        ("a.rb", "foo\n"),
    ]);
    let out = run_unforced(dir.path(), &["--only", "Performance/Cuont"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("did you mean `Performance/Count`?"),
        "{stderr}"
    );
}

#[test]
fn a_nil_entry_removes_a_default_of_a_cop_table() {
    // `PreferredMethods: {detect: ~}` removes RuboCop's `detect: find`, so
    // Performance/Detect falls back to `detect`, as in RuboCop.
    let yml = "plugins:\n  - rubocop-performance\nStyle/CollectionMethods:\n  PreferredMethods:\n    detect: ~\n";
    let dir = bare_project(&[
        (".rubocop.yml", yml),
        ("a.rb", "x.select { |i| i }.first\n"),
    ]);
    let out = run_unforced(dir.path(), &["--only", "Performance/Detect"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout
            .contains("a.rb:1:3: C: Use `detect` instead of `select.first`. (Performance/Detect)"),
        "{out:?}"
    );
}

#[test]
fn a_safe_autocorrect_leaves_out_the_sums_without_an_initial_value() {
    let yml = |sum: &str| format!("plugins:\n  - rubocop-performance\n{sum}");
    let toml = "plugins = [\"rubocop-performance\"]\n[cops.\"Performance/Sum\"]\n";
    let safe = "Performance/Sum:\n  SafeAutoCorrect: true\n";
    let source = "x.inject(1, :+)\ny.inject(:+)\n";
    let with_value = "x.sum(1)\ny.inject(:+)\n";
    let both = "x.sum(1)\ny.sum\n";
    for (name, config, a, all) in [
        (".rubocop.yml", yml(""), source, both),
        (".rubocop.yml", yml(safe), with_value, with_value),
        (
            ".rubocop.yml",
            yml(&format!("Performance:\n  Safe: false\n{safe}")),
            source,
            both,
        ),
        ("rustocop.toml", toml.to_owned(), source, both),
        (
            "rustocop.toml",
            format!("{toml}safe_auto_correct = true\n"),
            with_value,
            with_value,
        ),
    ] {
        for (flag, expected) in [("-a", a), ("-A", all)] {
            let dir = bare_project(&[(name, &config), ("a.rb", source)]);
            run_unforced(dir.path(), &["--only", "Performance/Sum", flag]);
            let corrected = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
            assert_eq!(corrected, expected, "{flag}: {config}");
        }
    }
}
