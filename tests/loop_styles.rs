//! pinned RuboCop loop specs (MIT, Copyright (c) 2012-26
//! Bozhidar Batsov), real pipeline/CLI controls and controlled runtime witnesses.
use crate::support::cli::project;
use std::{fs, path::Path, process::Command};
const NEG: &str = "Style/NegatedWhile";
const DO: &str = "Style/WhileUntilDo";
const MOD: &str = "Style/WhileUntilModifier";
const ALL: &str = "Style/NegatedWhile,Style/WhileUntilDo,Style/WhileUntilModifier";
const CASES: [(&str, &str, &str); 3] = [
    (NEG, "while !true\n work\nend\n", "until true\n work\nend\n"),
    (
        DO,
        "while cond do\n work\nend\n",
        "while cond\n work\nend\n",
    ),
    (MOD, "while cond\n work\nend\n", "work while cond\n"),
];
fn cli(root: &Path, args: &[&str]) -> std::process::Output {
    let o = crate::support::cli::command()
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_ne!(o.status.code(), Some(2), "{args:?}: {o:?}");
    o
}
fn unchanged(root: &Path, source: &[u8], args: &[&str]) -> std::process::Output {
    fs::write(root.join("a.rb"), source).unwrap();
    let time = fs::metadata(root.join("a.rb")).unwrap().modified().unwrap();
    let o = cli(root, args);
    assert_eq!(fs::read(root.join("a.rb")).unwrap(), source, "{o:?}");
    assert_eq!(
        fs::metadata(root.join("a.rb")).unwrap().modified().unwrap(),
        time
    );
    o
}
fn correct(root: &Path, cop: &str, before: &str) -> String {
    fs::write(root.join("a.rb"), before).unwrap();
    cli(root, &["--only", cop, "--fix", "--fix-passes", "1", "a.rb"]);
    fs::read_to_string(root.join("a.rb")).unwrap()
}
#[test]
fn default_on_selectors_config_and_no_write_without_fix() {
    let d = project();
    for (cop, before, after) in CASES {
        let registry = rustocop::cops::Registry::new();
        let rule = registry.cops().iter().find(|c| c.name() == cop).unwrap();
        assert!(rule.default_enabled() && rule.safe_fixes());
        assert_eq!(rule.ruby_versions(), Default::default());
        assert!(rule.path_policy().is_none() && rule.max_setting().is_none());
        for (cfg, args, expected) in [
            (String::new(), vec!["a.rb"], true),
            (String::new(), vec!["--only", cop, "a.rb"], true),
            (
                String::new(),
                vec!["--only", cop, "--except", cop, "--fix", "a.rb"],
                false,
            ),
            (
                format!("[cops.\"{cop}\"]\nenabled=false\n"),
                vec!["a.rb"],
                false,
            ),
            (
                format!("[cops.\"{cop}\"]\nenabled=false\n"),
                vec!["--only", cop, "a.rb"],
                true,
            ),
            (
                format!("[cops.Style]\nenabled=false\n[cops.\"{cop}\"]\nenabled=true\n"),
                vec!["a.rb"],
                true,
            ),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(cfg),
            )
            .unwrap();
            let o = unchanged(d.path(), before.as_bytes(), &args);
            assert_eq!(
                String::from_utf8_lossy(&o.stdout).contains(&format!("({cop})")),
                expected,
                "{o:?}"
            );
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
        assert_eq!(correct(d.path(), cop, before), after);
        unchanged(
            d.path(),
            after.as_bytes(),
            &["--only", cop, "--fix", "a.rb"],
        );
    }
}
#[test]
fn legacy_bytes_do_not_hide_modifier_offenses_or_get_lossily_corrected() {
    let d = project();
    let source = b"# coding: ISO-8859-1\nwhile cond\n \"caf\xe9\"\nend\n";
    let o = unchanged(d.path(), source, &["--only", MOD, "--fix", "a.rb"]);
    assert!(
        String::from_utf8_lossy(&o.stdout).contains(&format!("({MOD})")),
        "{o:?}"
    );
}
fn ruby_observation(ruby: &str, source: &str) -> Vec<u8> {
    let o = Command::new(ruby).args(["-e", source]).output().unwrap();
    assert!(o.status.success(), "{ruby}: {source}: {o:?}");
    o.stdout
}

#[test]
fn stdin_clean_and_parser_error_paths_never_write() {
    use std::io::Write;
    use std::process::Stdio;
    let d = project();
    for (cop, before, _) in CASES {
        fs::write(d.path().join("a.rb"), b"sentinel\n").unwrap();
        let mut child = crate::support::cli::command()
            .current_dir(d.path())
            .args(["--only", cop, "--stdin", "a.rb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(before.as_bytes())
            .unwrap();
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&o.stdout).contains(&format!("({cop})")));
        assert_eq!(fs::read(d.path().join("a.rb")).unwrap(), b"sentinel\n");
        unchanged(d.path(), b"work\n", &["--only", cop, "--fix", "a.rb"]);
        let bad = b"while (\n";
        fs::write(d.path().join("a.rb"), bad).unwrap();
        let time = fs::metadata(d.path().join("a.rb"))
            .unwrap()
            .modified()
            .unwrap();
        let o = crate::support::cli::command()
            .current_dir(d.path())
            .args(["--only", cop, "--fix", "a.rb"])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(1), "{o:?}");
        assert_eq!(fs::read(d.path().join("a.rb")).unwrap(), bad);
        assert_eq!(
            fs::metadata(d.path().join("a.rb"))
                .unwrap()
                .modified()
                .unwrap(),
            time
        );
    }
}
#[test]
fn original_style_peers_preserve_control_flow_and_literal_values() {
    let d = project();
    let before = "def run\n while true do\n  raise 'boom'\n end\nend\nbegin\n run\nrescue => e\n p e.message\nend\n";
    let peers = format!(
        "{ALL},Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/Semicolon,Style/RedundantParentheses,Style/SignalException,Layout"
    );
    let mut current = before.to_owned();
    for _ in 0..4 {
        current = correct(d.path(), &peers, &current);
    }
    assert_eq!(correct(d.path(), &peers, &current), current);
    assert!(current.contains("raise \"boom\" while true"), "{current}");
    if Command::new("ruby").arg("--version").output().is_ok() {
        assert_eq!(
            ruby_observation("ruby", before),
            ruby_observation("ruby", &current)
        );
    }
}
#[test]
fn all_three_cops_and_layout_converge_in_explicit_bounded_passes() {
    let d = project();
    let before = "while !true do\n  work\nend\n";
    let one = correct(d.path(), ALL, before);
    assert_eq!(one, "until true\n  work\nend\n");
    let two = correct(d.path(), ALL, &one);
    let three = correct(d.path(), ALL, &two);
    let four = correct(d.path(), ALL, &three);
    assert_eq!(four, three);
    assert_eq!(three, "work until true\n");
    let mut current = before.to_owned();
    for _ in 0..4 {
        current = correct(d.path(), &format!("{ALL},Layout"), &current);
    }
    assert_eq!(
        correct(d.path(), &format!("{ALL},Layout"), &current),
        current
    );
}
