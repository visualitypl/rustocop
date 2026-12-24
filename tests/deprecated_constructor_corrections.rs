//! `Lint/BigDecimalNew` and `Lint/ErbNewArguments` through the CLI.
//! RuboCop canonical reference: MIT, Copyright (c) 2012-26 Bozhidar Batsov.
use crate::support::cli::project;
use crate::support::stdin as stdin_support;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
const BIG: &str = "Lint/BigDecimalNew";
const ERB: &str = "Lint/ErbNewArguments";
const BIG_SAFE: &str = "require 'bigdecimal'\ndef BigDecimal.new(value); ::Kernel.BigDecimal(value); end\n[BigDecimal.new('1.25')]\n";
const BIG_AFTER: &str = "require 'bigdecimal'\ndef BigDecimal.new(value); ::Kernel.BigDecimal(value); end\n[BigDecimal('1.25')]\n";
const ERB_SAFE: &str = "require 'erb'\n[defined?(ERB.new('task-literal', nil, '-'))]\n";
const ERB_AFTER: &str = "require 'erb'\n[defined?(ERB.new('task-literal', trim_mode: '-'))]\n";
fn cli(root: &Path, args: &[&str]) -> Output {
    crate::support::cli::run(root, args)
}
fn unchanged(root: &Path, source: &[u8], args: &[&str], code: i32) -> Output {
    let path = root.join("a.rb");
    fs::write(&path, source).unwrap();
    let old = fs::metadata(&path).unwrap();
    let out = cli(root, args);
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert_eq!(fs::read(&path).unwrap(), source);
    let new = fs::metadata(&path).unwrap();
    assert_eq!(
        (old.modified().unwrap(), old.permissions()),
        (new.modified().unwrap(), new.permissions())
    );
    out
}
#[test]
fn genuine_edits_preserve_envelopes_and_obey_config_directive_and_selection_gates() {
    let dir = project();
    for (cop, safe, after) in [(BIG, BIG_SAFE, BIG_AFTER), (ERB, ERB_SAFE, ERB_AFTER)] {
        for (prefix, eol) in [
            ("", "\n"),
            ("\u{feff}", "\n"),
            ("# frozen_string_literal: true\r\n", "\r\n"),
            ("# frozen_string_literal: false\n", "\n"),
            ("# coding: ISO-8859-1\r\n# comment\r\n", "\r\n"),
        ] {
            let before = format!("{prefix}{}# retained{eol}", safe.replace('\n', eol));
            let expected = format!("{prefix}{}# retained{eol}", after.replace('\n', eol));
            unchanged(dir.path(), before.as_bytes(), &["--only", cop, "a.rb"], 1);
            let out = cli(dir.path(), &["--only", cop, "--fix", "a.rb"]);
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let expected = crate::support::lf::lf_str(&expected);
            assert_eq!(
                fs::read(dir.path().join("a.rb")).unwrap(),
                expected.as_bytes()
            );
            unchanged(
                dir.path(),
                expected.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
        }
        for prefix in [
            b"# coding: ISO-8859-1\r\n# \xe9\r\n".as_slice(),
            b"# coding: Shift_JIS\r\n# \x82\xa0\r\n",
        ] {
            let before = [prefix, safe.as_bytes()].concat();
            unchanged(dir.path(), &before, &["--only", cop, "a.rb"], 1);
            let out = cli(dir.path(), &["--only", cop, "--fix", "a.rb"]);
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert_eq!(
                fs::read(dir.path().join("a.rb")).unwrap(),
                crate::support::lf::lf([prefix, after.as_bytes()].concat())
            );
        }
        for config in [
            "exclude = ['a.rb']\n".to_owned(),
            format!("[cops.\"{cop}\"]\nexclude = ['a.rb']\n"),
            "[cops.Lint]\nenabled = false\n".to_owned(),
            format!("[cops.\"{cop}\"]\nenabled = false\n"),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(
                dir.path(),
                safe.as_bytes(),
                &["--fix", "a.rb", "--except", "Style,Layout,Naming,Security"],
                0,
            );
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
        unchanged(
            dir.path(),
            safe.as_bytes(),
            &["--only", cop, "--except", cop, "--fix", "a.rb"],
            0,
        );
        for prefix in ["rustocop", "rubocop"] {
            for directive in [
                format!("# {prefix}:disable {cop}"),
                format!("# {prefix}:next -{cop}"),
                format!("# {prefix}:disable-next {cop}"),
                format!("# {prefix}:push -{cop}"),
            ] {
                let source = safe.replace("\n[", &format!("\n{directive}\n["));
                unchanged(
                    dir.path(),
                    source.as_bytes(),
                    &["--only", cop, "--fix", "a.rb"],
                    0,
                );
            }
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(format!(
                    "[cops.\"{cop}\"]\nenabled = false\n"
                )),
            )
            .unwrap();
            let source = safe.replace("\n[", &format!("\n# {prefix}:enable-next {cop}\n["));
            let expected = after.replace("\n[", &format!("\n# {prefix}:enable-next {cop}\n["));
            fs::write(dir.path().join("a.rb"), &source).unwrap();
            let out = cli(
                dir.path(),
                &["--fix", "--except", "Style,Layout,Naming,Security", "a.rb"],
            );
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let expected = crate::support::lf::lf_str(&expected);
            assert_eq!(
                fs::read(dir.path().join("a.rb")).unwrap(),
                expected.as_bytes()
            );
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::TEST_CONFIG,
            )
            .unwrap();
        }
    }
}
#[cfg(unix)]
#[test]
fn actual_candidate_atomic_readonly_symlink_validation_and_layout_composition() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let dir = project();
    let path = dir.path().join("a.rb");
    symlink("a.rb", dir.path().join("link.rb")).unwrap();
    for (cop, safe, after) in [(BIG, BIG_SAFE, BIG_AFTER), (ERB, ERB_SAFE, ERB_AFTER)] {
        fs::write(&path, safe).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let old = fs::metadata(&path).unwrap();
        let out = cli(dir.path(), &["--only", cop, "--fix", "link.rb"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert_eq!(fs::read(&path).unwrap(), safe.as_bytes());
        let new = fs::metadata(&path).unwrap();
        assert_eq!(
            (old.ino(), old.modified().unwrap(), old.permissions()),
            (new.ino(), new.modified().unwrap(), new.permissions())
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        unchanged(
            dir.path(),
            format!("{safe}(\n").as_bytes(),
            &["--only", cop, "--fix", "a.rb"],
            1,
        );
        fs::write(&path, safe).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let out = cli(dir.path(), &["--only", cop, "--fix", "link.rb", "a.rb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read(&path).unwrap(), after.as_bytes());
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert!(
            fs::symlink_metadata(dir.path().join("link.rb"))
                .unwrap()
                .is_symlink()
        );
        fs::write(&path, safe.replace("\n[", "  \n[")).unwrap();
        let only = format!("{cop},Layout/TrailingWhitespace");
        let out = cli(dir.path(), &["--only", &only, "--fix", "link.rb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read(&path).unwrap(), after.as_bytes());
        unchanged(
            dir.path(),
            after.as_bytes(),
            &["--only", &only, "--fix", "link.rb"],
            0,
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    }
}
#[test]
fn genuine_candidates_stdin_provenance_is_detection_only() {
    use std::process::Stdio;
    let dir = project();
    for (cop, safe) in [(BIG, BIG_SAFE), (ERB, ERB_SAFE)] {
        let mut command = crate::support::cli::command();
        command
            .current_dir(dir.path())
            .args(["--only", cop, "--stdin", "virtual/candidate.rb"]);

        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Rejection may happen before stdin is read: a broken pipe is allowed
        // only for that documented error path, never detection-only input.
        stdin_support::write_stdin(child.stdin.take().unwrap(), safe.as_bytes(), false).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("virtual/candidate.rb:"),
            "{out:?}"
        );
        assert!(!dir.path().join("virtual").exists());
    }
}

#[test]
fn supplemental_reference_sources_get_native_syntax_checks_only() {
    use std::io::Write;
    use std::process::Stdio;
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "fixtures/deprecated_constructor_corrections.json"
    ))
    .unwrap();
    for row in rows {
        for key in ["source", "upstream_after", "project_after"] {
            let mut child = Command::new(&ruby)
                .args(["--parser=prism", "-c", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(row[key].as_str().unwrap().as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(
                out.status.success(),
                key != "upstream_after" || row["upstream_valid_syntax"].as_bool().unwrap(),
                "{key}\n{row}\n{out:?}"
            );
        }
    }
}
