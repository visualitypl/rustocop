//! CLI policy, safe fixes and controlled Ruby semantic observations.
use crate::support::cli::project;
use std::{fs, path::Path};
const ONE: &str = "Style/OneLineConditional";
const PARENS: &str = "Style/ParenthesesAroundCondition";
const BOTH: &str = "Style/OneLineConditional,Style/ParenthesesAroundCondition";
const CASES: [(&str, &str, &str); 2] = [
    (ONE, "if a then b else c end\n", "a ? b : c\n"),
    (PARENS, "if (a); b; end\n", "if a; b; end\n"),
];
fn cli(root: &Path, args: &[&str]) -> std::process::Output {
    crate::support::cli::command()
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}
fn unchanged(root: &Path, cop: &str, source: &[u8], args: &[&str], count: usize) {
    let path = root.join("a.rb");
    fs::write(&path, source).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let o = cli(root, args);
    assert_ne!(o.status.code(), Some(2), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| l.contains(cop))
            .count(),
        count,
        "{o:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), source, "{o:?}");
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
}
#[test]
fn default_only_except_and_config_no_write_policy() {
    let d = project();
    for (cop, source, _) in CASES {
        for (config, selectors, count) in [
            (String::new(), vec![], 1),
            (String::new(), vec!["--only", cop], 1),
            (String::new(), vec!["--only", "Style", "--except", cop], 0),
            (format!("[cops.\"{cop}\"]\nenabled = false\n"), vec![], 0),
            (
                format!("[cops.\"{cop}\"]\nenabled = false\n"),
                vec!["--only", cop],
                1,
            ),
            (
                format!("[cops.Style]\nenabled = false\n[cops.\"{cop}\"]\nenabled = true\n"),
                vec![],
                1,
            ),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            let mut args = selectors;
            args.push("a.rb");
            unchanged(d.path(), cop, source.as_bytes(), &args, count);
        }
        let registry = rustocop::cops::Registry::new();
        let rule = registry.cops().iter().find(|c| c.name() == cop).unwrap();
        assert!(rule.default_enabled() && rule.safe_fixes());
        assert_eq!(rule.ruby_versions(), Default::default());
        assert!(rule.path_policy().is_none() && rule.max_setting().is_none());
    }
}
#[test]
fn excludes_and_all_directive_scopes_do_not_write() {
    let d = project();
    for (cop, source, _) in CASES {
        for config in [
            "exclude = [\"a.rb\"]\n".to_owned(),
            format!("[cops.\"{cop}\"]\nexclude = [\"a.rb\"]\n"),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(
                d.path(),
                cop,
                source.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
        for prefix in ["rustocop", "rubocop"] {
            for target in [cop, "Style", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\n{source}"),
                    format!("# {prefix}:disable-next {target}\n{source}"),
                    format!("{} # {prefix}:disable {target}\n", source.trim_end()),
                ] {
                    unchanged(
                        d.path(),
                        cop,
                        source.as_bytes(),
                        &["--only", cop, "--fix", "a.rb"],
                        0,
                    );
                }
            }
        }
    }
}
#[test]
fn all_pinned_correction_calls_run_through_cli() {
    // Ported RuboCop examples: MIT, Copyright (c) 2012-26 Bozhidar Batsov.
    let d = project();
    let mut fixes = 0;
    for (cop, fixture) in [
        (
            ONE,
            include_str!("fixtures/one_line_conditional_pinned.json"),
        ),
        (
            PARENS,
            include_str!("fixtures/parentheses_around_condition_pinned.json"),
        ),
    ] {
        let cases: Vec<serde_json::Value> = serde_json::from_str(fixture).unwrap();
        for c in cases {
            let Some(after) = c["correction"].as_str() else {
                continue;
            };
            fixes += 1;
            let source = c["source"].as_str().unwrap();
            let (source, after) = if source.contains("yield") {
                (
                    format!("def fixture\n{source}end\n"),
                    format!("def fixture\n{after}end\n"),
                )
            } else {
                (source.to_owned(), after.to_owned())
            };
            fs::write(d.path().join("a.rb"), &source).unwrap();
            let o = cli(
                d.path(),
                &["--only", cop, "--fix", "--fix-passes", "1", "a.rb"],
            );
            assert_ne!(o.status.code(), Some(2), "{c}: {o:?}");
            assert_eq!(
                fs::read_to_string(d.path().join("a.rb")).unwrap(),
                after,
                "{c}: {o:?}"
            );
            // Nested candidates deliberately take one explicit pass at a time.
            if !["if cond2; bar else baz end"]
                .iter()
                .any(|s| after.contains(s))
            {
                unchanged(
                    d.path(),
                    cop,
                    after.as_bytes(),
                    &["--only", cop, "--fix", "--fix-passes", "1", "a.rb"],
                    0,
                );
            }
        }
    }
    assert_eq!(fixes, 63);
}
#[test]
fn selected_default_and_style_layout_composition_stabilizes_within_eight_passes() {
    let d = project();
    let source = "def f(a)\n return (if (a) then { :key => 'value' } else nil end);\nend\n";
    for selection in [
        Some(BOTH),
        Some(
            "Style/OneLineConditional,Style/ParenthesesAroundCondition,Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/Semicolon,Style/RedundantParentheses,Style/SignalException,Layout",
        ),
        None,
    ] {
        fs::write(d.path().join("a.rb"), source).unwrap();
        let mut stable = false;
        for _ in 0..8 {
            let before = fs::read(d.path().join("a.rb")).unwrap();
            let mut args = vec![];
            if let Some(s) = selection {
                args.extend(["--only", s]);
            }
            args.extend(["--fix", "a.rb"]);
            let o = cli(d.path(), &args);
            assert_ne!(o.status.code(), Some(2), "{o:?}");
            if before == fs::read(d.path().join("a.rb")).unwrap() {
                stable = true;
                break;
            }
        }
        assert!(stable, "{selection:?}");
        let after = fs::read_to_string(d.path().join("a.rb")).unwrap();
        assert!(!after.contains("then"), "{after}");
        if selection != Some(BOTH) {
            assert!(!after.contains("(a) ?"), "{after}");
        }
    }
}
#[test]
fn strict_config_and_stdin_never_write() {
    use std::{io::Write, process::Stdio};
    let d = project();
    for (cop, source, _) in CASES {
        for key in ["max = 1", "EnforcedStyle = \"other\""] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(format!("[cops.\"{cop}\"]\n{key}\n")),
            )
            .unwrap();
            fs::write(d.path().join("a.rb"), source).unwrap();
            assert_eq!(
                cli(d.path(), &["--only", cop, "--fix", "a.rb"])
                    .status
                    .code(),
                Some(2)
            );
            assert_eq!(fs::read_to_string(d.path().join("a.rb")).unwrap(), source);
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
        fs::write(d.path().join("a.rb"), "sentinel\n").unwrap();
        let mut child = crate::support::cli::command()
            .current_dir(d.path())
            .args(["--only", cop, "--stdin", "a.rb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(1), "{o:?}");
        assert!(String::from_utf8_lossy(&o.stdout).contains(cop));
        assert_eq!(
            fs::read_to_string(d.path().join("a.rb")).unwrap(),
            "sentinel\n"
        );
    }
}

#[test]
fn an_index_assignment_as_condition_is_parenthesized() {
    let d = project();
    let path = d.path().join("a.rb");
    fs::write(&path, "p(if a[0] = b then :yes else :no end)\n").unwrap();
    let o = cli(d.path(), &["--only", ONE, "--fix", "a.rb"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let fixed = fs::read_to_string(&path).unwrap();
    assert_eq!(fixed, "p((a[0] = b) ? :yes : :no)\n");
}
