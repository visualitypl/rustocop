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

/// The emacs lines and the exit code of `args` on a.rb, whose string has a
/// correction, b.rb, which starts with `directive`, and z.rb; and whether the
/// run corrected a.rb, b.rb and z.rb.
fn ambiguous(directive: &str, args: &[&str]) -> (Vec<String>, i32, [bool; 3]) {
    let string = "x = \"s\"\n";
    let bad = format!("{directive}\n{string}");
    let dir =
        crate::support::cli::bare_project(&[("a.rb", string), ("b.rb", &bad), ("z.rb", string)]);
    let args = [
        &[
            "--format",
            "emacs",
            "--except",
            "Style/FrozenStringLiteralComment",
        ],
        args,
    ];
    let out = crate::support::cli::run(dir.path(), &args.concat());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("mbiguous cop name"),
        "{directive} {args:?} {error}"
    );
    let corrected =
        |(name, source): (&str, &str)| fs::read_to_string(dir.path().join(name)).unwrap() != source;
    let lines = String::from_utf8(out.stdout).unwrap();
    let shown = |line: &str| line.rsplit('/').next().unwrap()[..4].to_owned();
    let mut files: Vec<_> = lines
        .lines()
        .filter(|line| line.contains(": C: "))
        .map(|line| shown(line.split(':').next().unwrap()))
        .collect();
    files.dedup();
    (
        files,
        out.status.code().unwrap(),
        [("a.rb", string), ("b.rb", &bad), ("z.rb", string)].map(corrected),
    )
}

#[test]
fn an_ambiguous_cop_name_stops_the_run_at_its_file() {
    let only = ["--only", "Style/StringLiterals"];
    let none = [false; 3];
    let files = |names: &[&str]| {
        names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>()
    };
    for directive in [
        "# rubocop:disable SelfAssignment",
        "# rubocop:enable-next self_assignment",
        "foo # rubocop:next -SelfAssignment",
        "# rubocop:push +SelfAssignment",
        "=begin\n# rubocop:disable SelfAssignment\n=end",
        // RuboCop reads the directives of a file with syntax errors too.
        "# rubocop:disable SelfAssignment\ny = (",
    ] {
        // The offenses of the files before are reported, and corrected.
        assert_eq!(
            ambiguous(directive, &only),
            (files(&["a.rb"]), 2, none),
            "{directive}"
        );
        assert_eq!(
            ambiguous(directive, &[&only[..], &["-a"]].concat()),
            (files(&["a.rb"]), 2, [true, false, false]),
            "{directive}"
        );
        // Also when no cop has an offense.
        assert_eq!(
            ambiguous(directive, &["--only", "Lint/Debugger"]),
            (files(&[]), 2, none),
            "{directive}"
        );
    }
}

#[test]
fn without_a_look_for_redundant_disables_an_ambiguous_name_fails_the_cops_of_its_file() {
    let files = |names: &[&str]| {
        names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>()
    };
    for except in ["Lint", "Lint/RedundantCopDisableDirective"] {
        let args = ["--except", except, "-a", "--only", "Style/StringLiterals"];
        assert_eq!(
            ambiguous("# rubocop:disable SelfAssignment", &args),
            (files(&["a.rb", "z.rb"]), 1, [true, false, true])
        );
        // RuboCop looks up the names to switch on outside the cops.
        assert_eq!(
            ambiguous("# rubocop:push +SelfAssignment", &args),
            (files(&["a.rb"]), 2, [true, false, false])
        );
    }
}

#[test]
fn a_run_that_an_ambiguous_name_ends_does_not_print_the_source() {
    let source = "x = 1 # rubocop:disable SelfAssignment\n";
    let dir = crate::support::cli::bare_project(&[("in", source)]);
    for (args, printed) in [(&["-a"][..], false), (&["-a", "--except", "Lint"], true)] {
        let out = crate::support::cli::command()
            .current_dir(dir.path())
            .args(args)
            .args(["--stdin", "x.rb"])
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        let shown = String::from_utf8_lossy(&out.stdout);
        assert_eq!(shown.contains("===================="), printed, "{shown}");
    }
}

#[test]
fn an_ambiguous_name_fails_the_directive_syntax_cop() {
    // An unattached `disable-next` disables nothing, so nothing else reads it.
    for (source, reported) in [
        ("foo\n\n# rubocop:disable-next SelfAssignment\n", 0),
        (
            "# rubocop:disable Foo/SelfAssignment\n# rubocop:disable Foo/Bar\n",
            0,
        ),
        (
            "# rubocop:disable Foo/Bar\n# rubocop:disable Foo/SelfAssignment\n",
            1,
        ),
    ] {
        let dir = crate::support::cli::bare_project(&[("x.rb", source)]);
        let args = ["--only", "Lint/CopDirectiveSyntax", "x.rb"];
        let out = crate::support::cli::run(dir.path(), &args);
        assert_eq!(out.status.code(), Some(1), "{source} {out:?}");
        let found = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            found.matches("Unknown cop name").count(),
            reported,
            "{found}"
        );
    }
}

/// `source` after `-A` with `cop` only.
fn corrected_by(cop: &str, config: &str, source: &str) -> String {
    let dir = crate::support::cli::bare_project(&[(".rubocop.yml", config), ("x.rb", source)]);
    crate::support::cli::run(dir.path(), &["-A", "--only", cop, "x.rb"]);
    fs::read_to_string(dir.path().join("x.rb")).unwrap()
}

#[test]
fn an_offense_that_a_directive_disables_does_not_hold_back_the_ones_in_it() {
    let spaces = "Layout/SpaceInsideArrayLiteralBrackets";
    let space = "Layout/SpaceInsideArrayLiteralBrackets:\n  EnforcedStyle: space\n";
    for (cop, config, before, after) in [
        (
            "Style/BlockDelimiters",
            "",
            "a.each { |x| # rubocop:disable COP\n  b.each {\n    c\n  }\n}\n",
            "a.each { |x| # rubocop:disable COP\n  b.each do\n    c\n  end\n}\n",
        ),
        // The comment of a chain moves before it with its line break.
        (
            "Style/BlockDelimiters",
            "",
            "a.map { |x|\n  x\n}.select { |y| # rubocop:disable COP\n  y\n}\n",
            "# rubocop:disable COP\na.map do |x|\n  x\nend.select { |y|   y\n}\n\n",
        ),
        (
            "Style/NestedTernaryOperator",
            "",
            "a ? (b ? c : # rubocop:disable COP\n  (d ? e : f)) : g\n",
            "if a\nif b\nc\nelse\n# rubocop:disable COP\n  (d ? e : f)\nend\nelse\ng\nend\n",
        ),
        (
            "Style/NegatedIfElseCondition",
            "",
            "!x ? 1 : ( # rubocop:disable COP\n  !z ? 3 : 4)\n",
            "!x ? 1 : ( # rubocop:disable COP\n  z ? 4 : 3)\n",
        ),
        (
            spaces,
            "",
            "x = [ 1, # rubocop:disable COP\n  2 ]\n",
            "x = [1, # rubocop:disable COP\n  2]\n",
        ),
        (
            spaces,
            space,
            "x = [1, # rubocop:disable COP\n  2]\n",
            "x = [ 1, # rubocop:disable COP\n  2 ]\n",
        ),
        (
            "Style/MapCompactWithConditionalBlock",
            "",
            "a.map { |x| # rubocop:disable COP\n  x if x.map { |y| y if y.foo }.compact }.compact\n",
            "a.map { |x| # rubocop:disable COP\n  x if x.select { |y| y.foo } }.compact\n",
        ),
    ] {
        let [before, after] = [before, after].map(|source| source.replace("COP", cop));
        assert_eq!(corrected_by(cop, config, &before), after, "{cop}");
    }
}

#[test]
fn a_comment_that_disables_a_modifier_cop_is_not_part_of_the_modifier_line() {
    let call = format!("  some_method_name_long({})\n", "a".repeat(60));
    for prefix in ["rubocop", "rustocop"] {
        for (keyword, cop) in [
            ("if", "Style/IfUnlessModifier"),
            ("while", "Style/WhileUntilModifier"),
        ] {
            let source = format!(
                "# frozen_string_literal: true\n\n{keyword} cond # {prefix}:disable {cop}\n{call}end\n"
            );
            let dir = crate::support::cli::bare_project(&[("x.rb", &source)]);
            let out = crate::support::cli::run(dir.path(), &["-a", "x.rb"]);
            assert_eq!(out.status.code(), Some(0), "{source} {out:?}");
            let left = fs::read_to_string(dir.path().join("x.rb")).unwrap();
            assert_eq!(left, source);
        }
    }
}

#[test]
fn a_correction_loop_leaves_redundant_disables_and_the_other_cops_out() {
    // Style/AccessorGrouping replaces the first line by itself.
    let source = "# frozen_string_literal: true\n\nclass A\n  attr_reader :a\n  \
                  attr_reader :a # rubocop:disable Style/AccessorGrouping\n  \
                  attr_reader :b\n  foo # rubocop:disable Lint/Void\nend\n";
    let dir = crate::support::cli::bare_project(&[("x.rb", source)]);
    let out = crate::support::cli::run(dir.path(), &["-a", "--format", "emacs", "x.rb"]);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("restored an earlier version"), "{error}");
    let found = String::from_utf8_lossy(&out.stdout);
    assert!(
        found.contains("[Corrected] Style/AccessorGrouping"),
        "{found}"
    );
    assert!(!found.contains("Lint/DuplicateMethods"), "{found}");
    let left = fs::read_to_string(dir.path().join("x.rb")).unwrap();
    assert!(left.contains("foo # rubocop:disable Lint/Void"), "{left}");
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
