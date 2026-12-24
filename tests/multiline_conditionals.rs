//! CLI controls and controlled Ruby semantic witnesses.
use crate::support::cli::project;
use std::{fs, path::Path};
const IF: &str = "Style/MultilineIfThen";
const TERNARY: &str = "Style/MultilineTernaryOperator";
const WHEN: &str = "Style/MultilineWhenThen";
const ALL: &str = "Style/MultilineIfThen,Style/MultilineTernaryOperator,Style/MultilineWhenThen";
const CASES: [(&str, &str, &str); 3] = [
    (IF, "if cond then\n work\nend\n", "if cond\n work\nend\n"),
    (
        TERNARY,
        "a = cond ?\n yes : no\n",
        "a = if cond\n  yes\nelse\n  no\nend\n",
    ),
    (
        WHEN,
        "case x\nwhen one then\n work\nend\n",
        "case x\nwhen one\n work\nend\n",
    ),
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
fn default_on_selectors_config_and_plain_lint_do_not_write() {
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
fn exclusions_and_both_directive_prefixes_hold_bytes() {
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
                unchanged(
                    d.path(),
                    cop,
                    format!("# {prefix}:disable {target}\n{source}").as_bytes(),
                    &["--only", cop, "--fix", "a.rb"],
                    0,
                );
            }
            let next = if cop == WHEN {
                source.replacen('\n', &format!("\n# {prefix}:disable-next {cop}\n"), 1)
            } else {
                format!("# {prefix}:disable-next {cop}\n{source}")
            };
            unchanged(
                d.path(),
                cop,
                next.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
            let inline = if cop == TERNARY {
                format!("{} # {prefix}:disable {cop}\n", source.trim_end())
            } else {
                source.replacen(" then\n", &format!(" then # {prefix}:disable {cop}\n"), 1)
            };
            unchanged(
                d.path(),
                cop,
                inline.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
        }
    }
    // As in RuboCop, an interior comment moves above the rewrite.
    fs::write(
        d.path().join("a.rb"),
        "a = cond ?\n # rubocop:disable Lint/Debugger\n yes : no\n",
    )
    .unwrap();
    let o = cli(d.path(), &["--only", TERNARY, "--fix", "a.rb"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(
        fs::read_to_string(d.path().join("a.rb")).unwrap(),
        "# rubocop:disable Lint/Debugger\na = if cond\n  yes\nelse\n  no\nend\n"
    );
}
#[test]
fn all_pinned_correction_calls_are_canonical_and_single_pass_stable() {
    // RuboCop specs: MIT, Copyright (c) 2012-26 Bozhidar Batsov.
    let d = project();
    let mut count = 0;
    for (cop, fixture) in [
        (IF, include_str!("fixtures/multiline_if_then_pinned.json")),
        (
            TERNARY,
            include_str!("fixtures/multiline_ternary_operator_pinned.json"),
        ),
        (
            WHEN,
            include_str!("fixtures/multiline_when_then_pinned.json"),
        ),
    ] {
        let cases: Vec<serde_json::Value> = serde_json::from_str(fixture).unwrap();
        for c in cases {
            let Some(after) = c["correction"].as_str() else {
                continue;
            };
            count += 1;
            fs::write(d.path().join("a.rb"), c["source"].as_str().unwrap()).unwrap();
            let o = cli(d.path(), &["--only", cop, "--fix", "a.rb"]);
            assert_eq!(o.status.code(), Some(0), "{cop}: {c}: {o:?}");
            assert_eq!(
                fs::read_to_string(d.path().join("a.rb")).unwrap(),
                after,
                "{c}"
            );
            unchanged(
                d.path(),
                cop,
                after.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
        }
    }
    assert_eq!(count, 25);
}
#[test]
fn selected_and_default_style_layout_interactions_stabilize_within_eight_passes() {
    let d = project();
    let source = "def f(ready)\n if ready then\n  return ready ?\n   { :key => 'value' } : nil;\n else\n  case ready\n  when false then\n   raise Exception, 'boom'\n  end\n end\nend\n";
    for selected in [
        Some(ALL),
        Some(
            "Style/MultilineIfThen,Style/MultilineTernaryOperator,Style/MultilineWhenThen,Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/Semicolon,Style/RedundantParentheses,Style/SignalException,Layout",
        ),
        None,
    ] {
        fs::write(d.path().join("a.rb"), source).unwrap();
        let mut stable = false;
        for _ in 0..8 {
            let old = fs::read(d.path().join("a.rb")).unwrap();
            let mut args = vec![];
            if let Some(selected) = selected {
                args.extend(["--only", selected]);
            }
            args.extend(["--fix", "a.rb"]);
            let o = cli(d.path(), &args);
            assert_ne!(o.status.code(), Some(2), "{o:?}");
            if old == fs::read(d.path().join("a.rb")).unwrap() {
                stable = true;
                break;
            }
        }
        assert!(stable, "{selected:?}");
        let after = fs::read_to_string(d.path().join("a.rb")).unwrap();
        assert!(!after.contains(" then"), "{after}");
    }
}
#[test]
fn strict_config_and_stdin_never_write() {
    use std::{io::Write, process::Stdio};
    let d = project();
    for (cop, source, _) in CASES {
        for (config, key) in [
            (format!("[cops.\"{cop}\"]\nmax = 1\n"), "max"),
            (
                format!("[cops.\"{cop}\"]\nEnforcedStyle = \"other\"\n"),
                "EnforcedStyle",
            ),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            fs::write(d.path().join("a.rb"), source).unwrap();
            let o = cli(d.path(), &["--only", cop, "--fix", "a.rb"]);
            assert_eq!(o.status.code(), Some(2), "{o:?}");
            assert!(String::from_utf8_lossy(&o.stderr).contains(key), "{o:?}");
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
