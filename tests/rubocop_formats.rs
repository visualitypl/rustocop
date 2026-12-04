//! RuboCop's formats and the options that pick what they show, compared
//! with the output of RuboCop 1.92 on the same projects.
use std::{
    path::Path,
    process::{Command, Output},
    time::{Duration, SystemTime},
};

use crate::support::cli::bare_project;

const CONFIG: &str =
    "AllCops:\n  SuggestExtensions: false\n  TargetRubyVersion: 3.4\n  NewCops: disable\n";
const FSL: &str = "# frozen_string_literal: true\n\n";

/// rustocop's stdout in `dir`, with `dir` as `ROOT`, and its exit code.
fn run(dir: &Path, args: &[&str]) -> (String, Option<i32>) {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let root = dir.canonicalize().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    (
        stdout.replace(root.to_str().unwrap(), "ROOT"),
        out.status.code(),
    )
}

fn two_files() -> tempfile::TempDir {
    bare_project(&[
        (".rubocop.yml", CONFIG),
        ("a.rb", &format!("{FSL}puts \"a\"\nbinding.pry\n")),
        ("b.rb", &format!("{FSL}puts 1\n")),
    ])
}

const STRING_LITERALS: &str = "Style/StringLiterals: Prefer single-quoted strings when you don't need string interpolation or special symbols.";

#[test]
fn the_formats_show_what_rubocops_show() {
    let dir = two_files();
    let simple = format!(
        "== a.rb ==\nC:  3:  6: [Correctable] {STRING_LITERALS}\nW:  4:  1: Lint/Debugger: Remove debugger entry point binding.pry.\n\n2 files inspected, 2 offenses detected, 1 offense autocorrectable\n"
    );
    let expected = [
        ("simple", simple.clone()),
        ("quiet", simple),
        ("worst", "\n2  a.rb\n--\n2  Total in 1 file\n\n".to_owned()),
        (
            "markdown",
            format!(
                "# RuboCop Inspection Report\n\n2 files inspected, 2 offenses detected:\n\n### a.rb - (2 offenses)\n  * **Line # 3 - convention:** {STRING_LITERALS}\n\n    ```rb\n    puts \"a\"\n    ```\n\n  * **Line # 4 - warning:** Lint/Debugger: Remove debugger entry point `binding.pry`.\n\n    ```rb\n    binding.pry\n    ```\n\n"
            ),
        ),
        (
            "emacs",
            format!(
                "ROOT/a.rb:3:6: C: [Correctable] {STRING_LITERALS}\nROOT/a.rb:4:1: W: Lint/Debugger: Remove debugger entry point `binding.pry`.\n"
            ),
        ),
        ("files", "ROOT/a.rb\n".to_owned()),
    ];
    for (format, expected) in expected {
        assert_eq!(
            run(dir.path(), &["--format", format]),
            (expected, Some(1)),
            "{format}"
        );
    }
}

#[test]
fn junit_lists_each_files_cops_with_lint_syntax_under_only() {
    let dir = two_files();
    let failure = |cop: &str, message: &str, at: &str| {
        format!(
            "    <testcase classname='a' name='{cop}'>\n      <failure type='{cop}' message='{message}'>\n        ROOT/a.rb:{at}\n      </failure>\n    </testcase>\n"
        )
    };
    let debugger = failure(
        "Lint/Debugger",
        "Lint/Debugger: Remove debugger entry point `binding.pry`.",
        "4:1",
    );
    let strings = failure(
        "Style/StringLiterals",
        &STRING_LITERALS.replace('\'', "&apos;"),
        "3:6",
    );
    let head = "<?xml version='1.0'?>\n<testsuites>\n  <testsuite name='rubocop' tests='2' failures='2'>\n";
    let tail = "  </testsuite>\n</testsuites>\n";
    assert_eq!(
        run(
            dir.path(),
            &[
                "--format",
                "junit",
                "--only",
                "Lint/Debugger,Style/StringLiterals"
            ]
        ),
        (
            format!(
                "{head}{debugger}    <testcase classname='a' name='Lint/Syntax'/>\n{strings}    <testcase classname='b' name='Lint/Debugger'/>\n    <testcase classname='b' name='Lint/Syntax'/>\n    <testcase classname='b' name='Style/StringLiterals'/>\n{tail}"
            ),
            Some(1)
        )
    );
    // `--display-only-failed`, written to a folder that `--out` makes.
    let (stdout, code) = run(
        dir.path(),
        &[
            "--format",
            "junit",
            "--display-only-failed",
            "--out",
            "reports/sub/rubocop.xml",
        ],
    );
    assert_eq!((stdout.as_str(), code), ("", Some(1)));
    let written = std::fs::read_to_string(dir.path().join("reports/sub/rubocop.xml")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(
        written.replace(root.to_str().unwrap(), "ROOT"),
        format!("{head}{debugger}{strings}{tail}")
    );

    // A folder's config decides its files' cops.
    let dir = bare_project(&[
        (".rubocop.yml", CONFIG),
        (
            "sub/.rubocop.yml",
            "inherit_from: ../.rubocop.yml\nStyle/MethodCalledOnDoEndBlock:\n  Enabled: true\n",
        ),
        ("sub/b.rb", &format!("{FSL}foo do\n  1\nend.bar\n")),
    ]);
    let (stdout, _) = run(dir.path(), &["--format", "junit", "--display-only-failed"]);
    assert!(
        stdout.contains("<failure type='Style/MethodCalledOnDoEndBlock'"),
        "{stdout}"
    );
}

#[test]
fn extra_details_and_style_guides_come_from_the_config() {
    let dir = two_files();
    std::fs::write(
        dir.path().join(".rubocop.yml"),
        format!(
            "{CONFIG}  StyleGuideBaseURL: https://example.com/guide/\nStyle/StringLiterals:\n  StyleGuide: '#my-strings'\n  Details: My details here.\n  References:\n    - https://ref.example/one\nLint/Debugger:\n  Reference: https://ref.example/dbg\n"
        ),
    )
    .unwrap();
    assert_eq!(
        run(dir.path(), &["-S", "-E", "--format", "simple", "a.rb"]),
        (
            format!(
                "== a.rb ==\nC:  3:  6: [Correctable] {STRING_LITERALS} My details here. (https://example.com/guide/#my-strings, https://ref.example/one)\nW:  4:  1: Lint/Debugger: Remove debugger entry point binding.pry. (https://ref.example/dbg)\n\n1 file inspected, 2 offenses detected, 1 offense autocorrectable\n"
            ),
            Some(1)
        )
    );
}

#[test]
fn fail_fast_takes_a_folders_newest_files_first_and_stops_at_a_shown_failure() {
    let dir = bare_project(&[
        (".rubocop.yml", CONFIG),
        ("a.rb", &format!("{FSL}x = \"a\"\n")),
        ("b.rb", &format!("{FSL}binding.pry\n")),
        ("lib/c.rb", &format!("{FSL}y = \"b\"\n")),
        ("lib/d.rb", &format!("{FSL}puts 1\n")),
    ]);
    for (seconds, file) in [(1, "a.rb"), (2, "b.rb"), (3, "lib/c.rb"), (4, "lib/d.rb")] {
        std::fs::File::options()
            .write(true)
            .open(dir.path().join(file))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_836_800 + seconds))
            .unwrap();
    }
    let useless = |name: &str| {
        format!(
            "W:  3:  1: [Correctable] Lint/UselessAssignment: Useless assignment to variable - {name}.\nC:  3:  5: [Correctable] {STRING_LITERALS}\n\n2 files inspected, 2 offenses detected, 2 offenses autocorrectable\n"
        )
    };
    assert_eq!(
        run(dir.path(), &["-F", "--format", "simple"]),
        (format!("== lib/c.rb ==\n{}", useless("y")), Some(1))
    );
    let (json, _) = run(dir.path(), &["-F", "--format", "json"]);
    assert!(
        json.contains("\"inspected_file_count\":2,\"offense_count\":2,\"target_file_count\":4"),
        "{json}"
    );
    // `b.rb` fails the run, but its offense is not shown, and so does not
    // stop it.
    assert_eq!(
        run(
            dir.path(),
            &[
                "-F",
                "--display-only-correctable",
                "--format",
                "simple",
                "b.rb",
                "a.rb",
                "lib/c.rb"
            ]
        ),
        (format!("== a.rb ==\n{}", useless("x")), Some(1))
    );
}

#[test]
fn an_edit_that_loses_to_a_wider_one_is_corrected_once() {
    // RuboCop: 4:1 Layout/IndentationWidth and 4:10 Style/StringLiterals,
    // both corrected in the first pass.
    let dir = bare_project(&[
        (".rubocop.yml", CONFIG),
        ("a.rb", &format!("{FSL}def foo\n    puts \"a\"\nend\n")),
    ]);
    let (stdout, code) = run(dir.path(), &["-a", "--format", "simple"]);
    assert_eq!(code, Some(0), "{stdout}");
    assert_eq!(stdout.matches("[Corrected]").count(), 2, "{stdout}");
    assert!(
        stdout.ends_with("1 file inspected, 2 offenses detected, 2 offenses corrected\n"),
        "{stdout}"
    );
    // And with a line removed above it (RuboCop: 3 offenses, 3 corrected).
    std::fs::write(
        dir.path().join("a.rb"),
        format!("{FSL}def foo\n\n    puts \"a\"\nend\n"),
    )
    .unwrap();
    let (stdout, _) = run(dir.path(), &["-a", "--format", "simple"]);
    assert!(
        stdout.ends_with("1 file inspected, 3 offenses detected, 3 offenses corrected\n"),
        "{stdout}"
    );
    // An edit inside a node that RuboCop replaces whole loses in RuboCop
    // too, and is listed in both passes, where it was each time.
    std::fs::write(
        dir.path().join("a.rb"),
        format!("{FSL}def b; puts \"x\"; end\n"),
    )
    .unwrap();
    let (stdout, _) = run(dir.path(), &["-a", "--format", "simple"]);
    assert!(
        stdout.contains("C:  3: 13: [Corrected] Style/StringLiterals")
            && stdout.ends_with("1 file inspected, 4 offenses detected, 4 offenses corrected\n"),
        "{stdout}"
    );
}

#[test]
fn display_options_are_checked_as_rubocop_checks_them() {
    let dir = two_files();
    let error = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    assert!(
        error(&["--display-only-failed", "--format", "ju"])
            .contains("--display-only-failed can only be used together with --format junit.")
    );
    assert!(
        error(&[
            "--display-only-failed",
            "--format",
            "junit",
            "--display-only-correctable"
        ])
        .contains("--display-only-failed cannot be used together with other display options.")
    );
    assert!(error(&["--except", "Lint/Syntax"]).contains("Syntax checking cannot be turned off."));
    assert!(
        error(&["-a", "-A"])
            .contains("Both safe and unsafe autocorrect options are specified, use only one.")
    );
    assert!(
        error(&["-a", "--display-only-safe-correctable"])
            .contains("--autocorrect cannot be used with --display-only-[safe-]correctable.")
    );
    // A syntax error is an offense without a correction.
    std::fs::write(dir.path().join("c.rb"), "puts(\n").unwrap();
    let (stdout, code) = run(
        dir.path(),
        &["--display-only-correctable", "--format", "simple"],
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.ends_with("3 files inspected, 1 offense detected, 1 offense autocorrectable\n"),
        "{stdout}"
    );
    // A baseline silences what is not shown too.
    let dir = bare_project(&[("a.rb", "puts \"a\"\nbinding.pry\nx = 1\n")]);
    let (stdout, code) = run(
        dir.path(),
        &["--write-baseline", "--display-only-correctable"],
    );
    assert_eq!(code, Some(0), "{stdout}");
    assert_eq!(run(dir.path(), &["--format", "quiet"]).1, Some(0));
}
