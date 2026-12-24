//! The command line as RuboCop reads it. The expected results are those of
//! RuboCop 1.92 for the same files and options.
use std::process::Output;

use crate::support::cli::{bare_project, run_unforced};

const SOURCE: &str = "# frozen_string_literal: true\n\nx = \"a\"\nputs x\n";
const CORRECTED: &str = "# frozen_string_literal: true\n\nx = 'a'\nputs x\n";

/// The exit code, stdout and stderr of `rustocop -f files args` in `dir`,
/// with the paths of stdout relative to it.
fn files(dir: &tempfile::TempDir, args: &[&str]) -> (i32, String, String) {
    outcome(
        dir,
        &run_unforced(dir.path(), &[&["-f", "files"], args].concat()),
    )
}

fn outcome(dir: &tempfile::TempDir, output: &Output) -> (i32, String, String) {
    let root = format!("{}/", dir.path().canonicalize().unwrap().display());
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(&root, "");
    (
        output.status.code().unwrap(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

fn result(code: i32, stdout: &str, stderr: &str) -> (i32, String, String) {
    (code, stdout.to_owned(), stderr.to_owned())
}

#[test]
fn a_rubocop_file_and_rubocop_opts_come_before_the_arguments() {
    let dir = bare_project(&[("lib/a.rb", SOURCE)]);
    let options = |text: &str| std::fs::write(dir.path().join(".rubocop"), text).unwrap();
    let with_env = |options: &str, args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(dir.path())
            .env("RUBOCOP_OPTS", options)
            .args(args)
            .output()
            .unwrap();
        outcome(&dir, &output)
    };
    let found = || result(1, "lib/a.rb\n", "");

    options("--only Lint\n");
    assert_eq!(files(&dir, &["lib"]), result(0, "", ""));
    assert_eq!(files(&dir, &["--only", "Style", "lib"]), found());
    // The environment comes after the file.
    assert_eq!(with_env("--only Style --format files", &["lib"]), found());
    // The last of a repeated option counts.
    options("--fail-level E --fail-fast");
    assert_eq!(files(&dir, &["lib"]), result(0, "lib/a.rb\n", ""));
    assert_eq!(
        files(&dir, &["--fail-level", "C", "--fail-fast", "lib"]),
        found()
    );
    options("--enable-pending-cops");
    assert_eq!(files(&dir, &["--disable-pending-cops", "lib"]), found());
    // The words are those of a shell, without comments.
    options("--format 'fil'\"es\" \\\n lib/a\\.rb");
    assert_eq!(
        outcome(&dir, &run_unforced(dir.path(), &[])),
        result(2, "", "Error: No such file or directory: \\\n\n")
    );
    options("--format 'fil'\"es\"\n\tlib/a\\.rb");
    assert_eq!(outcome(&dir, &run_unforced(dir.path(), &[])), found());
    options("--format 'files");
    let (code, stdout, stderr) = files(&dir, &["lib"]);
    assert_eq!((code, &*stdout), (2, ""));
    assert!(stderr.contains("Unmatched quote"), "{stderr}");
    // Only the file of the current directory.
    options("--only Lint");
    let output = run_unforced(&dir.path().join("lib"), &["-f", "files"]);
    assert_eq!(outcome(&dir, &output), found());

    options("-a");
    assert_eq!(files(&dir, &["lib"]), result(0, "lib/a.rb\n", ""));
    let text = std::fs::read_to_string(dir.path().join("lib/a.rb")).unwrap();
    assert_eq!(text, CORRECTED);
}

#[test]
fn only_and_except_take_the_last_list_and_lint_joins_the_one_before() {
    let dir = bare_project(&[("a.rb", SOURCE)]);
    for (args, code) in [
        (&["--only", "Style", "--only", "Lint"][..], 0),
        (&["--except", "Style", "--except", "Lint"], 1),
        (&["--only", "Style", "-l"], 1),
        (&["-l", "--only", "Style"], 1),
        (&["-l", "--only", "Lint/Debugger", "--except", "Lint"], 0),
        (&["--only", "Style/StringLiterals,"], 1),
        (&["--only", ","], 0),
        (&["--except", ","], 1),
    ] {
        let (actual, _, stderr) = files(&dir, args);
        assert_eq!((actual, &*stderr), (code, ""), "{args:?}");
    }
}

#[test]
fn a_cop_name_without_its_department_is_qualified_with_a_warning() {
    let dir = bare_project(&[("a.rb", SOURCE)]);
    for (flag, name, code, stderr) in [
        (
            "--only",
            "StringLiterals",
            1,
            "--only option: Warning: no department given for StringLiterals.\n",
        ),
        (
            "--except",
            "StringLiterals",
            0,
            "--except option: Warning: no department given for StringLiterals.\n",
        ),
        ("--only", "string_literals", 1, ""),
        (
            "--only",
            "Nope/StringLiterals",
            1,
            "--only option: Warning: Nope/StringLiterals has the wrong namespace - replace it with Style/StringLiterals\n",
        ),
        (
            "--only",
            "layout/string_literals",
            1,
            "--only option: Warning: Layout/StringLiterals has the wrong namespace - replace it with Style/StringLiterals\n",
        ),
        (
            "--only",
            "Syntax",
            0,
            "--only option: Warning: no department given for Syntax.\n",
        ),
        (
            "--only",
            "SelfAssignment",
            2,
            "--only option: Warning: no department given for SelfAssignment.\n\
             error: Ambiguous cop name `SelfAssignment` used in --only option needs department qualifier. \
             Did you mean Lint/SelfAssignment or Style/SelfAssignment?\n",
        ),
        (
            "--only",
            "RedundantCopDisableDirective",
            2,
            "error: Lint/RedundantCopDisableDirective cannot be used with --only.\n",
        ),
    ] {
        let stdout = if code == 1 { "a.rb\n" } else { "" };
        assert_eq!(
            files(&dir, &[flag, name]),
            result(code, stdout, stderr),
            "{flag} {name}"
        );
    }
    // The names are looked up for a run that inspects a file.
    assert_eq!(
        files(&dir, &["--only", "StringLiterals", "-L"]),
        result(0, "a.rb\n", "")
    );
    // `--safe` leaves an unsafe cop that `--only` names.
    std::fs::write(dir.path().join("a.rb"), "x = 'a'\n").unwrap();
    let named = files(&dir, &["--safe", "--only", "frozen_string_literal_comment"]);
    assert_eq!(named, result(1, "a.rb\n", ""));
}

#[test]
fn a_missing_file_ends_the_run_after_the_files_before_it() {
    let dir = bare_project(&[("a.rb", SOURCE), ("b.rb", SOURCE)]);
    let missing = "Error: No such file or directory: nope.rb\n";
    for (args, expected) in [
        (
            &["a.rb", "nope.rb", "b.rb"][..],
            result(2, "a.rb\n", missing),
        ),
        (&["nope.rb", "a.rb"], result(2, "", missing)),
        (&["--force-exclusion", "nope.rb"], result(2, "", missing)),
        (
            &["--force-exclusion", "a.rb", "nope.txt"],
            result(1, "a.rb\n", ""),
        ),
        (&["-L", "a.rb", "nope.rb"], result(0, "a.rb\nnope.rb\n", "")),
        // It stops at the first file that fails.
        (&["-F", "a.rb", "nope.rb"], result(1, "a.rb\n", "")),
        (
            &["-a", "a.rb", "nope.rb", "b.rb"],
            result(2, "a.rb\n", missing),
        ),
    ] {
        assert_eq!(files(&dir, args), expected, "{args:?}");
    }
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(
        (&*read("a.rb"), &*read("b.rb")),
        (CORRECTED, SOURCE),
        "the file after the missing one is left"
    );
}

#[test]
fn a_quoted_glob_is_expanded() {
    let dir = bare_project(&[
        ("lib/sub/c.rb", SOURCE),
        ("lib/a.rb", SOURCE),
        ("lib/.h.rb", SOURCE),
    ]);
    assert_eq!(
        files(&dir, &["lib/**/*.rb"]),
        result(1, "lib/a.rb\nlib/sub/c.rb\n", "")
    );
    assert_eq!(files(&dir, &["nolib/**/*.rb"]), result(0, "", ""));
}

#[test]
fn rubocops_options_without_effect_and_deprecated_names_are_taken() {
    let dir = bare_project(&[("a.rb", SOURCE)]);
    for option in [
        "--no-server",
        "--raise-cop-error",
        "--no-exclude-limit",
        "--auto-gen-enforced-style",
        "--no-auto-gen-enforced-style",
    ] {
        assert_eq!(files(&dir, &[option]), result(1, "a.rb\n", ""), "{option}");
    }
    for (option, new) in [
        ("--auto-correct", "--autocorrect"),
        ("--safe-auto-correct", "--autocorrect"),
        ("--auto-correct-all", "--autocorrect-all"),
    ] {
        std::fs::write(dir.path().join("a.rb"), SOURCE).unwrap();
        let notice = format!("{option} is deprecated; use {new} instead.\n");
        assert_eq!(files(&dir, &[option]), result(0, "a.rb\n", &notice));
        let text = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
        assert_eq!(text, CORRECTED, "{option}");
    }
}

#[test]
fn editor_mode_holds_back_contextual_corrections() {
    let source = "# frozen_string_literal: true\n\ndef foo(abc)\n  b = 1\n  \"x\"\nend\n";
    let dir = bare_project(&[
        ("a.rb", source),
        ("sub/b.rb", source),
        (
            "sub/.rubocop.yml",
            "Lint/UselessAssignment:\n  AutoCorrect: always\nStyle/StringLiterals:\n  AutoCorrect: contextual\n",
        ),
    ]);
    let args = ["-f", "emacs", "--editor-mode", "--display-only-correctable"];
    let (code, stdout, _) = outcome(&dir, &run_unforced(dir.path(), &args));
    assert_eq!(code, 1);
    let places: Vec<&str> = stdout
        .lines()
        .map(|line| line.split(": ").next().unwrap())
        .collect();
    assert_eq!(places, ["a.rb:5:3", "sub/b.rb:4:3"], "{stdout}");
    run_unforced(dir.path(), &["-a", "--editor-mode"]);
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("a.rb"), source.replace("\"x\"", "'x'"));
    assert_eq!(read("sub/b.rb"), source.replace("b = 1", "1"));
}

#[cfg(target_os = "linux")]
#[test]
fn output_that_cannot_be_written_is_an_error() {
    let dir = bare_project(&[("a.rb", SOURCE)]);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(dir.path())
        .stdout(
            std::fs::File::options()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    let (code, _, stderr) = outcome(&dir, &output);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: could not write the output: No space left"),
        "{stderr}"
    );
}

#[test]
fn a_long_option_may_be_cut_short() {
    let dir = bare_project(&[("a.rb", SOURCE)]);
    let only = ["--onl", "Lint"];
    assert_eq!(files(&dir, &only), result(0, "", ""));
    assert_eq!(files(&dir, &["--autocorrect-a"]), result(0, "a.rb\n", ""));
    let text = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
    assert_eq!(text, CORRECTED);
}

#[test]
fn editor_mode_leaves_the_parser_out_of_a_syntax_error() {
    let dir = bare_project(&[
        (".rubocop.yml", "AllCops:\n  TargetRubyVersion: 3.4\n"),
        ("a.rb", "x = (\n"),
    ]);
    let message = "a.rb:1:6: F: Lint/Syntax: expected a matching `)`";
    let (code, stdout, _) = outcome(
        &dir,
        &run_unforced(dir.path(), &["-f", "emacs", "--editor-mode"]),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, format!("{message}\n"));
    let (_, stdout, _) = outcome(&dir, &run_unforced(dir.path(), &["-f", "emacs"]));
    assert_eq!(
        stdout,
        format!(
            "{message} (Using Ruby 3.4 parser; configure using `TargetRubyVersion` parameter, under `AllCops`)\n"
        )
    );
}
