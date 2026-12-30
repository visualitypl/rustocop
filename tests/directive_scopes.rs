//! end-to-end source opt-ins and fixed CLI precedence.
use std::fs;

fn debugger_lines(source: &str, flags: &[&str]) -> Vec<u32> {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::with_test_config("[cops.\"Lint/Debugger\"]\nenabled = false\n"),
    )
    .unwrap();
    fs::write(dir.path().join("x.rb"), source).unwrap();
    let out = crate::support::cli::command()
        .current_dir(dir.path())
        .args(flags)
        .arg("x.rb")
        .output()
        .unwrap();
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_ne!(out.status.code(), Some(2), "{out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|line| line.contains("(Lint/Debugger)"))
        .map(|line| line.split(':').nth(1).unwrap().parse().unwrap())
        .collect()
}

#[test]
fn safe_fixes_compose_with_signed_and_restored_scopes() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::TEST_CONFIG,
    )
    .unwrap();
    for prefix in ["rubocop", "rustocop"] {
        for (mode, close) in [("next", ""), ("push", "pop")] {
            let source = format!(
                "# {prefix}:disable StringLiterals\n# {prefix}:{mode} +StringLiterals -SignalException\nfail 'one'\n# {prefix}:{close}\nfail 'two'\n"
            );
            let path = dir.path().join("x.rb");
            fs::write(&path, &source).unwrap();
            let out = crate::support::cli::command()
                .current_dir(dir.path())
                .args([
                    "--only",
                    "Style/StringLiterals,Style/SignalException",
                    "--fix",
                    "x.rb",
                ])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                source
                    .replace("'one'", "\"one\"")
                    .replace("fail 'two'", "raise 'two'")
            );
        }
        for mode in ["enable-next Style/StringLiterals", "next +StringLiterals"] {
            let source = format!("# {prefix}:{mode}\n'one'\n'other'\n");
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(
                    "[cops.\"Style/StringLiterals\"]\nenabled = false\n",
                ),
            )
            .unwrap();
            let path = dir.path().join("x.rb");
            fs::write(&path, &source).unwrap();
            let out = crate::support::cli::command()
                .current_dir(dir.path())
                .args(["--except", "Lint/Void", "--fix", "x.rb"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                source.replace("'one'", "\"one\"")
            );
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}

#[test]
fn explicit_ban_remains_immune_to_all_new_suppression_forms() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    let ban = "Style/DisableCopsWithinSourceCodeDirective";
    let config = format!("[cops.\"{ban}\"]\nenabled = true\n");
    fs::write(dir.path().join("rustocop.toml"), config).unwrap();
    for prefix in ["rubocop", "rustocop"] {
        for mode in [
            format!("todo-next {ban}"),
            format!("next -{ban}"),
            format!("push -{ban}"),
            format!("disable {ban}"),
        ] {
            let source = format!(
                "# {prefix}:{mode}\n# {prefix}:enable-next Lint/Debugger\nbinding.pry\n# {prefix}:pop\n"
            );
            fs::write(dir.path().join("x.rb"), &source).unwrap();
            let out = crate::support::cli::command()
                .current_dir(dir.path())
                .args(["--only", ban, "x.rb"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{source} {out:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout)
                    .matches("directives are not permitted")
                    .count(),
                2,
                "{source} {out:?}"
            );
        }
    }
}

#[test]
fn a_ban_that_only_the_source_turns_on_can_be_disabled() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::TEST_CONFIG,
    )
    .unwrap();
    let ban = "Style/DisableCopsWithinSourceCodeDirective";
    for prefix in ["rubocop", "rustocop"] {
        for mode in [format!("enable-next {ban}"), format!("next +{ban}")] {
            for (body, expected) in [
                ("foo\n".to_owned(), vec![]),
                ("\nfoo\n".to_owned(), vec![]),
                (format!("foo( # {prefix}:disable {ban}\n  bar\n)\n"), vec![]),
                (
                    format!("foo( # {prefix}:disable Style/For\n  bar\n)\n"),
                    vec![4],
                ),
            ] {
                let source = format!(
                    "# {prefix}:disable Lint/Debugger\nbinding.pry\n# {prefix}:{mode}\n{body}# {prefix}:disable Style/StringLiterals\n"
                );
                fs::write(dir.path().join("x.rb"), &source).unwrap();
                let out = crate::support::cli::command()
                    .current_dir(dir.path())
                    .arg("x.rb")
                    .output()
                    .unwrap();
                assert!(out.stderr.is_empty(), "{out:?}");
                assert_ne!(out.status.code(), Some(2), "{out:?}");
                let lines: Vec<u32> = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .filter(|line| line.contains(&format!("({ban})")))
                    .map(|line| line.split(':').nth(1).unwrap().parse().unwrap())
                    .collect();
                assert_eq!(lines, expected, "{source} {out:?}");
            }
        }
    }
}

#[test]
fn source_opt_ins_still_respect_file_and_stdin_path_exclusions() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::create_dir(dir.path().join("lib")).unwrap();
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::with_test_config(
            "[cops.\"Lint/Debugger\"]\nenabled = false\nexclude = [\"lib/x.rb\"]\n",
        ),
    )
    .unwrap();
    for prefix in ["rubocop", "rustocop"] {
        for mode in ["enable-next Lint", "next +Debugger", "push +Lint/Debugger"] {
            let source = format!("# {prefix}:{mode}\nbinding.pry\n");
            fs::write(dir.path().join("lib/x.rb"), &source).unwrap();
            for stdin in [false, true] {
                let mut command = crate::support::cli::command();
                command
                    .current_dir(dir.path().join("lib"))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                if stdin {
                    command.arg("--stdin").stdin(Stdio::piped());
                }
                let mut child = command.arg("x.rb").spawn().unwrap();
                if stdin {
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(source.as_bytes())
                        .unwrap();
                }
                let out = child.wait_with_output().unwrap();
                assert_eq!(out.status.code(), Some(0), "{source} {out:?}");
                assert!(out.stderr.is_empty(), "{out:?}");
                assert!(!String::from_utf8_lossy(&out.stdout).contains("(Lint/Debugger)"));
            }
        }
    }
}

#[test]
fn disabled_cops_opt_in_only_for_the_enabling_scope() {
    for prefix in ["rubocop", "rustocop"] {
        for (open, close) in [
            ("enable-next Lint/Debugger", ""),
            ("next +Debugger", ""),
            ("push +Lint", "pop"),
        ] {
            let source = format!(
                "binding.pry\n# {prefix}:{open}\nbinding.pry\n# {prefix}:{close}\nbinding.pry\n"
            );
            assert_eq!(debugger_lines(&source, &[]), [3], "{source}");
            assert!(debugger_lines(&source, &["--except", "Lint/Debugger"]).is_empty());
            assert!(debugger_lines(&source, &["--only", "Style/StringLiterals"]).is_empty());
            assert_eq!(
                debugger_lines(&source, &["--only", "Lint/Debugger"]),
                [1, 3, 5]
            );
        }
        for mode in ["enable-next all", "next +all", "push +all"] {
            let source = format!("# {prefix}:{mode}\nbinding.pry\n");
            assert!(debugger_lines(&source, &[]).is_empty(), "{source}");
        }
        let source = format!("binding.pry\n# {prefix}:enable Lint/Debugger\nbinding.pry\n");
        assert_eq!(debugger_lines(&source, &[]), [3]);
        // Without its department the name does not run the cop.
        let source = format!("binding.pry\n# {prefix}:enable Debugger\nbinding.pry\n");
        assert!(debugger_lines(&source, &[]).is_empty());
        for target in ["Lint", "all"] {
            let source = format!("# {prefix}:enable {target}\nbinding.pry\n");
            assert!(debugger_lines(&source, &[]).is_empty());
        }
    }
}

/// The offenses of the directive cops, as RuboCop 1.92 gives them.
#[test]
fn directive_cops_follow_the_config_and_the_selection() {
    const DEBUGGER_OFF: &str = "Lint/Debugger:\n  Enabled: false\n";
    const REDUNDANT_ENABLE: &str = "Lint/RedundantCopEnableDirective";
    let enable = "foo\n# rubocop:enable Lint/Debugger\n";
    let unnecessary =
        "x.rb:2:18: W: Unnecessary enabling of Lint/Debugger. (Lint/RedundantCopEnableDirective)";
    let size = "foo\n# rubocop:enable Style/ZeroLengthPredicate\n";
    let cases: [(&str, &[&str], &str, &[&str]); 12] = [
        (DEBUGGER_OFF, &[], enable, &[]),
        ("", &[], enable, &[unnecessary]),
        // Only the cops of the run count as disabled.
        (
            DEBUGGER_OFF,
            &["--only", REDUNDANT_ENABLE],
            enable,
            &[unnecessary],
        ),
        (
            DEBUGGER_OFF,
            &["--except", "Lint/Debugger"],
            enable,
            &[unnecessary],
        ),
        (
            DEBUGGER_OFF,
            &["--only", "Lint/RedundantCopEnableDirective,Lint/Debugger"],
            enable,
            &[unnecessary],
        ),
        // `--safe` turns the unsafe cops off.
        ("", &["--safe"], size, &[]),
        (
            "",
            &[],
            size,
            &[
                "x.rb:2:18: W: Unnecessary enabling of Style/ZeroLengthPredicate. (Lint/RedundantCopEnableDirective)",
            ],
        ),
        (
            "Naming:\n  Enabled: false\n",
            &[],
            "foo\n# rubocop:enable Naming\n",
            &[],
        ),
        // The name itself, not the longer one before it.
        (
            "",
            &["--except", "Lint/CopDirectiveSyntax"],
            "# rubocop:disable Lint/DebuggerX\nfoo\n# rubocop:enable Lint/DebuggerX, Lint/Debugger\n",
            &[
                "x.rb:1:1: W: Unnecessary disabling of `Lint/DebuggerX` (did you mean `Lint/Debugger`?). (Lint/RedundantCopDisableDirective)",
                "x.rb:3:34: W: Unnecessary enabling of Lint/Debugger. (Lint/RedundantCopEnableDirective)",
            ],
        ),
        (
            "Style/DirectiveScope:\n  Enabled: true\nStyle/Alias:\n  Enabled: false\n",
            &[],
            "# rubocop:enable Style/Alias\nfoo\n# rubocop:disable Style/Alias\n",
            &[
                "x.rb:1:1: C: Use `enable-next` instead of an `enable`/`disable` pair around a single statement. (Style/DirectiveScope)",
            ],
        ),
        (
            "",
            &[],
            "foo # rubocop:disable Metrics, Lint/Debugger, Layout/LineLength, Bundler\n",
            &[
                "x.rb:1:5: W: Unnecessary disabling of `Bundler` department, `Metrics` department, `Layout/LineLength`, `Lint/Debugger`. (Lint/RedundantCopDisableDirective)",
            ],
        ),
        (
            "",
            &[],
            "# rubocop:disable-next-line Lint/Debugger\nfoo\n",
            &[
                "x.rb:1:1: W: Malformed directive comment detected. The mode name must be one of `enable`, `disable`, `disable-next`, `enable-next`, `todo`, `todo-next`, `next`, `push`, or `pop`. (Lint/CopDirectiveSyntax)",
            ],
        ),
    ];
    for (config, args, source, expected) in cases {
        let config = format!("AllCops:\n  NewCops: disable\n{config}");
        let dir = crate::support::cli::bare_project(&[(".rubocop.yml", &config), ("x.rb", source)]);
        let out = crate::support::cli::run(dir.path(), &[args, &["x.rb"]].concat());
        let out = String::from_utf8(out.stdout).unwrap();
        let found: Vec<_> = out.lines().filter(|l| l.contains("Directive")).collect();
        assert_eq!(found, expected, "{args:?} {config} {source}");
    }
}

#[test]
fn an_ambiguous_cop_name_stops_the_run() {
    let source = "# rubocop:disable SelfAssignment\nfoo\n";
    let dir = crate::support::cli::bare_project(&[("x.rb", source)]);
    let out = crate::support::cli::run(dir.path(), &["x.rb"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("Ambiguous cop name `SelfAssignment` used in"),
        "{error}"
    );
}

#[test]
fn redundant_disables_with_corrections_follow_rubocop() {
    let layout = "disable Layout/TrailingWhitespace";
    for (source, corrected, corrections) in [
        // An offense that an earlier pass corrected still counts, on the line
        // that it had then: removing line 1 moves the directive to that line.
        (
            format!("\nfoo\nbar  \n# rubocop:{layout}\nbaz\n"),
            format!("foo\nbar\n# rubocop:{layout}\nbaz\n"),
            "2 corrections",
        ),
        (
            format!("foo\nbar  \n# rubocop:{layout}\nbaz\n"),
            "foo\nbar\nbaz\n".to_owned(),
            "2 corrections",
        ),
        // The second correction clashes with the first, and is not reported.
        (
            "foo\n\n# rubocop:disable Style/For\n# rubocop:disable Style/Not text\nfoo\n".into(),
            "foo\n\n# rubocop:disable Style/Not text\nfoo\n".into(),
            "1 correction",
        ),
    ] {
        let dir = crate::support::cli::bare_project(&[("x.rb", &source)]);
        let out = crate::support::cli::run(dir.path(), &["-a", "x.rb"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("x.rb")).unwrap(),
            corrected,
            "{out:?}"
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("{corrections} applied")),
            "{source} {out:?}"
        );
    }
}
