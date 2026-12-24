//! real CLI, exact bytes and controlled Ruby observations.
use crate::support::cli::project_with_lib;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Output, Stdio},
};

const COP: &str = "Style/MethodCallWithArgsParentheses";
const BEFORE: &str = "object.test 1\n";
const AFTER: &str = "object.test(1)\n";

fn cli(dir: &Path, args: &[&str], status: i32) -> Output {
    let output = crate::support::cli::command()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{args:?}: {output:?}");
    output
}

#[test]
fn opt_in_fix_selectors_config_and_no_write_contract() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    fs::write(&path, BEFORE).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    cli(dir.path(), &["--fix", "lib/a.rb"], 0);
    cli(dir.path(), &["--only", COP, "lib/a.rb"], 1);
    cli(
        dir.path(),
        &["--only", COP, "--except", COP, "--fix", "lib/a.rb"],
        0,
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), BEFORE);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    for config in [
        format!("[cops.\"{COP}\"]\nenabled = false\n"),
        "[cops.Style]\nenabled = false\n".into(),
    ] {
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(config),
        )
        .unwrap();
        cli(dir.path(), &["--fix", "lib/a.rb"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), BEFORE);
        cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), AFTER);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], 0);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        fs::write(&path, BEFORE).unwrap();
    }
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::with_test_config(format!(
            "[cops.Style]\nenabled = false\n[cops.\"{COP}\"]\nenabled = true\n"
        )),
    )
    .unwrap();
    cli(dir.path(), &["--fix", "lib/a.rb"], 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), AFTER);
}

#[test]
fn directives_exclusions_and_stdin_preserve_bytes_and_mtime() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    for prefix in ["rustocop", "rubocop"] {
        for target in [COP, "MethodCallWithArgsParentheses", "Style", "all"] {
            for source in [
                format!("# {prefix}:disable {target}\n{BEFORE}"),
                format!("object.test 1 # {prefix}:disable {target}\n"),
                format!("# {prefix}:disable-next {target}\nobject.test 1,\n  2\n"),
                format!("object.test 1,\n  2 # {prefix}:disable {target}\n"),
            ] {
                fs::write(&path, &source).unwrap();
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], 0);
                assert_eq!(fs::read_to_string(&path).unwrap(), source);
                assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
            }
        }
        // The highlight and correction stop before the literal block body.
        let before = format!("object.test 1 do\n  body # {prefix}:disable {COP}\nend\n");
        fs::write(&path, &before).unwrap();
        cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before.replacen("test 1", "test(1)", 1)
        );
        // A directive within a physical argument span withholds the entire
        // atomic edit, even if the offense's send location ends earlier.
        let before =
            format!("object.test <<~TEXT,\n  body # literal\nTEXT\n  1 # {prefix}:disable {COP}\n");
        fs::write(&path, &before).unwrap();
        cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }
    for config in [
        "exclude = [\"lib/a.rb\"]\n".to_string(),
        format!("[cops.\"{COP}\"]\nexclude = [\"lib/a.rb\"]\n"),
    ] {
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(config),
        )
        .unwrap();
        fs::write(&path, BEFORE).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        cli(
            &dir.path().join("lib"),
            &["--only", COP, "--fix", "a.rb"],
            0,
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), BEFORE);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    }
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::TEST_CONFIG,
    )
    .unwrap();
    let mut child = crate::support::cli::command()
        .current_dir(dir.path())
        .args(["--only", COP, "--stdin", "lib/a.rb"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(BEFORE.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("lib/a.rb:1:1:"));
    assert_eq!(fs::read_to_string(&path).unwrap(), BEFORE);
}

#[test]
fn clean_macro_operator_setter_forwarding_and_error_files_are_not_written() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    for (source, status) in [
        (AFTER, 0),
        (
            "macro :value\nobject.foo = 1\nobject[1] = 2\nobject + 1\n",
            0,
        ),
        ("def f(...); object.test(...); end\n", 0),
        ("object.test(\n", 1),
        ("yield\n", 0),
    ] {
        fs::write(&path, source).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        cli(dir.path(), &["--only", COP, "--fix", "lib/a.rb"], status);
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    }
}

#[test]
fn incompatible_peers_converge() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    for (peer, source, after) in [
        (
            "Style/RedundantParentheses",
            "object.test ((1))\n",
            "object.test(1)\n",
        ),
        (
            "Style/NestedParenthesizedCalls",
            "object.test(inner 1)\n",
            "object.test(inner(1))\n",
        ),
        (
            "Style/RescueModifier",
            "object.test (a rescue b)\n",
            "object.test(begin\n              a\n            rescue\n              b\n            end)\n",
        ),
        (
            "Style/TernaryParentheses",
            "object.test ((a) ? b : c)\n",
            "object.test(a ? b : c)\n",
        ),
        (
            "Style/TrailingCommaInArguments",
            "object.test inner(1,)\n",
            "object.test(inner(1))\n",
        ),
    ] {
        fs::write(&path, source).unwrap();
        let only = format!("{COP},{peer}");
        let output = cli(dir.path(), &["--only", &only, "lib/a.rb"], 1);
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains(COP));
        assert!(report.contains(peer));
        cli(dir.path(), &["--only", &only, "--fix", "lib/a.rb"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }
}

#[test]
fn mixed_style_layout_is_deterministic_and_stabilizes_within_a_finite_bound() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    let source = "def f\n  return (self::take 'x',{:key => 1});  \nend\n";
    let only = "Style/MethodCallWithArgsParentheses,Style/ColonMethodCall,Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/RedundantParentheses,Style/Semicolon,Style/SignalException,Layout";
    let mut first_pass = None;
    for _ in 0..2 {
        fs::write(&path, source).unwrap();
        for pass in 0..4 {
            let output = crate::support::cli::command()
                .current_dir(dir.path())
                .args(["--only", only, "--fix", "lib/a.rb"])
                .output()
                .unwrap();
            assert_ne!(output.status.code(), Some(2), "{output:?}");
            if pass == 0 {
                let bytes = fs::read(&path).unwrap();
                if let Some(expected) = &first_pass {
                    assert_eq!(&bytes, expected);
                } else {
                    first_pass = Some(bytes);
                }
            }
        }
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "def f\n  self.take(\"x\", { key: 1 })\nend\n"
        );
        cli(dir.path(), &["--only", only, "--fix", "lib/a.rb"], 0);
    }
}
