//! `Lint/RedundantCopDisableDirective` through the CLI.
//! RuboCop-derived directive forms: MIT, Copyright (c) 2012-26 Bozhidar Batsov.
use crate::support::cli::{project_with_lib, with_test_config};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Output, Stdio},
};
const COP: &str = "Lint/RedundantCopDisableDirective";
/// A project that runs only this cop, Lint/Debugger and `cops`: the cop does
/// nothing with `--only`, as in RuboCop.
fn isolated(cops: &[&str]) -> tempfile::TempDir {
    let dir = project_with_lib();
    let mut config = String::new();
    for department in [
        "Bundler",
        "Gemspec",
        "Layout",
        "Lint",
        "Metrics",
        "Migration",
        "Naming",
        "Security",
        "Style",
    ] {
        config += &format!("[cops.{department}]\nenabled = false\n");
    }
    for cop in [COP, "Lint/Debugger"].iter().chain(cops) {
        config += &format!("[cops.\"{cop}\"]\nenabled = true\n");
    }
    fs::write(dir.path().join("rustocop.toml"), with_test_config(config)).unwrap();
    dir
}
fn cli(root: &Path, args: &[&str]) -> Output {
    crate::support::cli::command()
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}
fn count(out: &Output) -> usize {
    assert_ne!(out.status.code(), Some(2), "{out:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.ends_with(&format!("({COP})")))
        .count()
}
fn check(root: &Path, source: &[u8], args: &[&str], expected: usize, after: &[u8]) {
    let path = root.join("lib/a.rb");
    fs::write(&path, source).unwrap();
    let old = fs::metadata(&path).unwrap();
    let out = cli(root, args);
    assert_eq!(count(&out), expected, "{args:?}: {out:?}");
    assert_eq!(fs::read(&path).unwrap(), after, "{args:?}: {out:?}");
    let new = fs::metadata(&path).unwrap();
    assert_eq!(old.permissions(), new.permissions());
    if source == after {
        assert_eq!(old.modified().unwrap(), new.modified().unwrap());
    }
}
#[test]
fn actual_defaults_selectors_config_precedence_paths_and_stdin() {
    let d = project_with_lib();
    let source = b"# rubocop:disable Lint/Debugger\nputs 1\n";
    for (args, expected) in [
        (vec!["lib/a.rb"], 1),
        // RuboCop does not look for redundant directives with `--only`.
        (
            vec![
                "--only",
                "Lint/RedundantCopDisableDirective,Lint/Debugger",
                "lib/a.rb",
            ],
            0,
        ),
        (vec!["--only", "Lint", "lib/a.rb"], 0),
        // A cop that did not run has no offenses.
        (vec!["--except", "Lint/Debugger", "lib/a.rb"], 1),
        (vec!["--except", COP, "lib/a.rb"], 0),
    ] {
        check(d.path(), source, &args, expected, source);
    }
    for (toml, expected) in [
        ("[cops.Lint]\nenabled = false\n", 0),
        (
            "[cops.Lint]\nenabled = false\n[cops.\"Lint/RedundantCopDisableDirective\"]\nenabled = true\n[cops.\"Lint/Debugger\"]\nenabled = true\n",
            1,
        ),
        (
            "[cops.\"Lint/RedundantCopDisableDirective\"]\nenabled = false\n",
            0,
        ),
        ("[cops.\"Lint/Debugger\"]\nexclude = [\"lib/**\"]\n", 1),
        (
            "[cops.\"Lint/RedundantCopDisableDirective\"]\nexclude = [\"lib/**\"]\n",
            0,
        ),
    ] {
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(toml),
        )
        .unwrap();
        check(d.path(), source, &["lib/a.rb"], expected, source);
    }
    fs::write(
        d.path().join("rustocop.toml"),
        crate::support::cli::with_test_config(
            "[cops.\"Lint/RedundantCopDisableDirective\"]\nexclude = [\"lib/skip.rb\"]\n",
        ),
    )
    .unwrap();
    for (path, expected) in [("lib/a.rb", 1), ("lib/skip.rb", 0)] {
        let mut child = crate::support::cli::command()
            .current_dir(d.path())
            .args(["--stdin", path])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(source).unwrap();
        assert_eq!(count(&child.wait_with_output().unwrap()), expected);
    }
    assert_eq!(
        cli(d.path(), &["--stdin", "a.rb", "--fix"]).status.code(),
        Some(2)
    );
    fs::write(
        d.path().join("rustocop.toml"),
        crate::support::cli::with_test_config(
            "[cops.\"Lint/RedundantCopDisableDirective\"]\nstyle = 'anything'\n",
        ),
    )
    .unwrap();
    assert_eq!(cli(d.path(), &["lib/a.rb"]).status.code(), Some(2));
}
#[test]
fn actual_scopes_unknowns_inactive_paths_and_opt_ins() {
    let d = project_with_lib();
    for prefix in ["rubocop", "rustocop"] {
        for (body, expected) in [
            ("# P:disable Debugger\nputs 1\n", 1),
            ("# P:disable Debugger\nbinding.pry\n", 0),
            ("# P:disable-next Debugger\nbinding.pry(value)\n", 0),
            ("# P:disable-next Debugger\n\nputs 1\n", 1),
            ("# P:next -Debugger\nputs 1\n", 0),
            ("# P:next -Debugger\n", 1),
            ("# P:enable-next Debugger\n", 1),
            ("# P:push -Debugger\nputs 1\n# P:pop\n", 0),
            ("binding.pry(\n value\n) # P:disable Debugger\n", 0),
            ("# P:disable all\n", 0), // Inactive/unselected peers remain unknown evidence.
            (
                "# P:disable Lint/RedundantCopDisableDirective\n# P:disable UnknownCop\n",
                0,
            ),
            ("# P:disable Style/Void\n", 1),
            ("# P:disable Lint/NonDeterministicRequireOrder\n", 1), // Up to Ruby 2.7.
            ("# P:disable Lint/UnusedPrivateMethod\n", 1),          // Already configured-off.
            (
                "# P:enable Lint/UnusedPrivateMethod\n# P:disable Lint/UnusedPrivateMethod\n",
                0,
            ),
        ] {
            let source = body.replace("P:", &format!("{prefix}:"));
            check(
                d.path(),
                source.as_bytes(),
                &["lib/a.rb"],
                expected,
                source.as_bytes(),
            );
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(
                "[cops.\"Lint/RedundantCopDisableDirective\"]\nenabled = false\n",
            ),
        )
        .unwrap();
        let source = format!("# {prefix}:enable {COP}\n# {prefix}:disable Lint/Debugger\nputs 1\n");
        check(
            d.path(),
            source.as_bytes(),
            &["lib/a.rb"],
            1,
            source.as_bytes(),
        );
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}
#[test]
fn a_redundant_directive_is_removed() {
    let d = isolated(&[]);
    for (source, after) in [
        ("# rubocop:disable Lint/Debugger\n", ""),
        ("# rustocop:todo Lint/Debugger -- obsolete\r\n", ""),
        ("\n# rubocop:todo Lint/Debugger\r\n", "\n"),
        ("# rubocop:disable Lint/Debugger\nputs 1\n", "puts 1\n"),
        ("# rubocop:disable Lint/Debugger\nputs 1", "puts 1"),
        ("# rubocop:todo Lint/Debugger\r\nputs 1\r\n", "puts 1\n"),
        (
            "puts 1 # rubocop:disable Lint/Debugger because\n",
            "puts 1 # because\n",
        ),
        (
            "\u{feff}# rubocop:disable Lint/Debugger\nputs 1\n",
            "\u{feff}puts 1\n",
        ),
        (
            "#!/usr/bin/env ruby\n# rubocop:disable Lint/Debugger\n",
            "#!/usr/bin/env ruby\n",
        ),
        (
            "# rubocop:disable Lint/Debugger\np DATA.pos\n__END__\na\n",
            "p DATA.pos\n__END__\na\n",
        ),
        (
            "# rubocop:disable Lint/Debugger\n# rubocop:enable Lint/Debugger\n",
            "# rubocop:enable Lint/Debugger\n",
        ),
    ] {
        check(
            d.path(),
            source.as_bytes(),
            &["lib/a.rb"],
            1,
            source.as_bytes(),
        );
        check(
            d.path(),
            source.as_bytes(),
            &["--fix", "lib/a.rb"],
            0,
            after.as_bytes(),
        );
    }
    // An unknown cop may be one that is not loaded.
    for source in [
        "# rubocop:disable UnknownCop\n",
        "# rubocop:disable Style/Void\n",
    ] {
        let source = source.as_bytes();
        check(d.path(), source, &["--fix", "lib/a.rb"], 1, source);
    }
    // What a directive disables is known once the other cops have corrected.
    let d = isolated(&["Style/StringLiterals", "Layout/TrailingWhitespace"]);
    check(
        d.path(),
        b"# rubocop:disable Lint/Debugger\nx = 'value'  \n",
        &["--fix", "lib/a.rb"],
        0,
        b"x = \"value\"\n",
    );
}
#[test]
fn invalid_input_is_fatal_and_symlink_atomic_controls_remain_shared() {
    let d = isolated(&[]);
    let path = d.path().join("lib/a.rb");
    let source = b"# rubocop:disable Lint/Debugger\ndef bad(\n";
    fs::write(&path, source).unwrap();
    let old = fs::metadata(&path).unwrap();
    assert_eq!(cli(d.path(), &["--fix", "lib/a.rb"]).status.code(), Some(2));
    assert_eq!(fs::read(&path).unwrap(), source);
    assert_eq!(
        old.modified().unwrap(),
        fs::metadata(&path).unwrap().modified().unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        fs::write(&path, "# rubocop:disable Lint/Debugger\n").unwrap();
        symlink("a.rb", d.path().join("lib/link.rb")).unwrap();
        let out = cli(d.path(), &["--fix", "lib/link.rb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            fs::symlink_metadata(d.path().join("lib/link.rb"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&path).unwrap(), b"");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}
