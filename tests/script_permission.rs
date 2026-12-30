//! ScriptPermission fixtures ported from RuboCop's lint/script_permission_spec.rb
//! (MIT, Copyright (c) 2012-26 Bozhidar Batsov). Never execute fixture source.
#![cfg(unix)]
use crate::support::cli::project;

use std::{
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};

const COP: &str = "Lint/ScriptPermission";
const SOURCE: &[u8] = b"#!/usr/bin/ruby\n";

fn fixture(root: &Path, name: &str, source: &[u8], mode: u32) -> fs::Metadata {
    let path = root.join(name);
    fs::write(&path, source).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    fs::metadata(path).unwrap()
}

fn cli(root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    spawn(crate::support::cli::command(), root, args, stdin)
}

/// [`cli`] without `--force-exclusion`, which takes only the Ruby files
/// named, as in RuboCop: a file without an extension whose first line is
/// not a Ruby shebang is linted when named only without it.
fn unforced(root: &Path, args: &[&str]) -> Output {
    spawn(
        Command::new(env!("CARGO_BIN_EXE_rustocop")),
        root,
        args,
        None,
    )
}

fn spawn(mut command: Command, root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = command
        .current_dir(root)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn findings(out: &Output) -> Vec<String> {
    assert_ne!(out.status.code(), Some(2), "{out:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.ends_with(&format!("({COP})")))
        .map(str::to_owned)
        .collect()
}

fn unchanged(path: &Path, before: &fs::Metadata, source: &[u8]) {
    checked(path, before, source, false);
}

/// The file as it was, but executable when a fix run corrected an offense.
fn checked(path: &Path, before: &fs::Metadata, source: &[u8], corrected: bool) {
    let after = fs::metadata(path).unwrap();
    assert_eq!(fs::read(path).unwrap(), source);
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    let added = if corrected { 0o111 } else { 0 };
    assert_eq!(after.mode(), before.mode() | added);
    assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
}

#[test]
fn defaults_selectors_and_strict_toml_keep_metadata_and_source_policy_separate() {
    let dir = project();
    let before = fixture(dir.path(), "script.rb", SOURCE, 0o644);
    for (config, args, expected) in [
        ("", vec!["script.rb"], 1),
        ("", vec!["--only", "Lint", "script.rb"], 1),
        ("", vec!["--except", COP, "script.rb"], 0),
        ("", vec!["--only", COP, "--except", "Lint", "script.rb"], 0),
        ("", vec!["--only", "Lint/Debugger", "script.rb"], 0),
        ("[cops.Lint]\nenabled = false\n", vec!["script.rb"], 0),
        (
            "[cops.Lint]\nenabled = false\n[cops.\"Lint/ScriptPermission\"]\nenabled = true\n",
            vec!["script.rb"],
            1,
        ),
        (
            "[cops.\"Lint/ScriptPermission\"]\nenabled = false\n",
            vec!["script.rb"],
            0,
        ),
        (
            "[cops.\"Lint/ScriptPermission\"]\nenabled = false\n",
            vec!["--only", COP, "script.rb"],
            1,
        ),
        (
            "[cops.\"Lint/ScriptPermission\"]\nexclude = [\"script.rb\"]\n",
            vec!["--only", COP, "script.rb"],
            0,
        ),
        (
            "exclude = [\"script.rb\"]\n",
            vec!["--only", COP, "script.rb"],
            0,
        ),
    ] {
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(config),
        )
        .unwrap();
        for fix in [false, true] {
            let mut args = args.clone();
            if fix {
                args.push("--fix");
            }
            assert_eq!(
                findings(&cli(dir.path(), &args, None)).len(),
                expected,
                "{config} {args:?}"
            );
            let corrected = fix && expected > 0;
            checked(&dir.path().join("script.rb"), &before, SOURCE, corrected);
        }
        fs::set_permissions(dir.path().join("script.rb"), before.permissions()).unwrap();
    }
    for key in [
        "max = 1",
        "Include = [\"*\"]",
        "permission = true",
        "AutoCorrect = false",
        "target_ruby = \"3.4\"",
    ] {
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!("[cops.\"{COP}\"]\n{key}\n")),
        )
        .unwrap();
        let out = cli(dir.path(), &["--fix", "script.rb"], None);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        unchanged(&dir.path().join("script.rb"), &before, SOURCE);
    }
}

#[test]
fn stdin_existing_missing_and_symlink_names_never_acquire_disk_metadata() {
    let dir = project();
    let before = fixture(dir.path(), "script.rb", SOURCE, 0o644);
    symlink("script.rb", dir.path().join("alias.rb")).unwrap();
    for name in ["script.rb", "alias.rb", "missing.rb", "virtual.jb"] {
        assert!(
            findings(&cli(
                dir.path(),
                &["--only", COP, "--stdin", name],
                Some(SOURCE)
            ))
            .is_empty()
        );
        unchanged(&dir.path().join("script.rb"), &before, SOURCE);
    }
    assert!(!dir.path().join("missing.rb").exists());
}

#[test]
fn executable_empty_noninitial_and_encoded_sources_obey_first_byte_gate() {
    let dir = project();
    for mode in [0o644, 0o755] {
        for (source, expected) in [
            (SOURCE, true),
            (b"#!", true),
            (b"#!/bin/sh\r\n", true),
            (
                b"#!/usr/bin/ruby\n# encoding: ISO-8859-1\n# caf\xe9\n",
                true,
            ),
            (
                b"#!/usr/bin/ruby\n# encoding: Shift_JIS\n# \x82\xa0\n",
                true,
            ),
            (
                b"#!/usr/bin/ruby\nx = <<~TEXT\nhello\nTEXT\n__LINE__\n__END__\nraw\n",
                true,
            ),
            (b"", false),
            (b"puts \"hello\"\n", false),
            (b"\n#!/usr/bin/ruby\n", false),
            (b" #!/usr/bin/ruby\n", false),
            (b"# ordinary\n#!/usr/bin/ruby\n", false),
            (b"\xef\xbb\xbf#!/usr/bin/ruby\n", false),
        ] {
            // Without `--force-exclusion`, names have no Include/Exclude or
            // extension restriction.
            for name in ["script.rb", "script.jb", "bin-script"] {
                let before = fixture(dir.path(), name, source, mode);
                for fix in [false, true] {
                    let mut args = vec!["--only", COP, name];
                    if fix {
                        args.push("--fix");
                    }
                    let offense = expected && mode == 0o644;
                    assert_eq!(
                        findings(&unforced(dir.path(), &args)).len(),
                        usize::from(offense),
                        "{name} {mode:o} {source:?}"
                    );
                    checked(&dir.path().join(name), &before, source, fix && offense);
                }
            }
        }
    }
}

#[test]
fn directive_scopes_do_not_retroactively_disable_the_header() {
    let dir = project();
    for prefix in ["rubocop", "rustocop"] {
        for (source, expected) in [
            ("#!/usr/bin/ruby # P:disable Lint/ScriptPermission\n", 0),
            ("#!/usr/bin/ruby # P:todo ScriptPermission\n", 0),
            ("#!/usr/bin/ruby # P:disable Lint\n", 0),
            ("#!/usr/bin/ruby # P:disable all\n", 0),
            (
                "#!/usr/bin/ruby # P:push -Lint/ScriptPermission\nvalue\n# P:pop\n",
                0,
            ),
            (
                "#!/usr/bin/ruby\n# P:disable Lint/ScriptPermission\nvalue\n# P:enable Lint/ScriptPermission\n",
                1,
            ),
            (
                "#!/usr/bin/ruby # P:disable-next Lint/ScriptPermission\nconsume(\n  value\n)\n",
                1,
            ),
            (
                "#!/usr/bin/ruby # P:next -Lint/ScriptPermission\nconsume(\n  value\n)\n",
                1,
            ),
            (
                "#!/usr/bin/ruby\n# P:push -Lint/ScriptPermission\nconsume(\n  value\n)\n# P:pop\n",
                1,
            ),
        ] {
            let source = source.replace("P:", &format!("{prefix}:"));
            let before = fixture(dir.path(), "script.rb", source.as_bytes(), 0o644);
            for fix in [false, true] {
                let mut args = vec!["--only", COP, "script.rb"];
                if fix {
                    args.push("--fix");
                }
                assert_eq!(
                    findings(&cli(dir.path(), &args, None)).len(),
                    expected,
                    "{source}"
                );
                checked(
                    &dir.path().join("script.rb"),
                    &before,
                    source.as_bytes(),
                    fix && expected > 0,
                );
            }
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(
                "[cops.\"Lint/ScriptPermission\"]\nenabled = false\n",
            ),
        )
        .unwrap();
        let source = format!("#!/usr/bin/ruby # {prefix}:enable Lint/ScriptPermission\n");
        let before = fixture(dir.path(), "script.rb", source.as_bytes(), 0o644);
        // A comment-only enable starts AFTER its line. It cannot opt this
        // first-line-only finding in retroactively (unlike a disable).
        assert!(findings(&cli(dir.path(), &["script.rb"], None)).is_empty());
        assert!(findings(&cli(dir.path(), &["--except", COP, "script.rb"], None)).is_empty());
        unchanged(&dir.path().join("script.rb"), &before, source.as_bytes());
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}

#[test]
fn aliases_report_their_supplied_basename_and_keep_their_identity() {
    let dir = project();
    let before = fixture(dir.path(), "script.rb", SOURCE, 0o644);
    symlink("script.rb", dir.path().join("alias.rb")).unwrap();
    fs::hard_link(dir.path().join("script.rb"), dir.path().join("hard.rb")).unwrap();
    for fix in [false, true] {
        // The link first: its target's mode is left to the target.
        let mut names = vec!["alias.rb", "script.rb"];
        let mut args = vec!["--only", COP];
        if fix {
            args.push("--fix");
        } else {
            // Correcting one hard link changes the mode of the other, which
            // is then reported or not depending on which comes first.
            names.push("hard.rb");
        }
        args.extend(&names);
        let found = findings(&cli(dir.path(), &args, None));
        assert_eq!(found.len(), names.len());
        for name in names {
            assert!(found.iter().any(|s| s
                == &format!(
                    "{name}:1:1: W: Script file {name} doesn't have execute permission. ({COP})"
                )));
            checked(&dir.path().join(name), &before, SOURCE, fix);
        }
        assert!(
            fs::symlink_metadata(dir.path().join("alias.rb"))
                .unwrap()
                .is_symlink()
        );
    }
}

#[test]
fn fatal_inputs_and_read_errors_never_turn_into_permission_diagnostics() {
    let dir = project();
    let source = b"#!/usr/bin/ruby\nx=1\ndef (\n";
    let before = fixture(dir.path(), "script.rb", source, 0o644);
    symlink("missing.rb", dir.path().join("dangling.rb")).unwrap();
    for name in ["script.rb", "missing.rb", "dangling.rb"] {
        let out = cli(dir.path(), &["--only", COP, "--fix", name], None);
        let code = if name == "script.rb" { 1 } else { 2 };
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("doesn't have execute permission"));
        unchanged(&dir.path().join("script.rb"), &before, source);
    }
}

#[test]
fn permission_correction_composes_with_a_source_correction() {
    let dir = project();
    let source = b"#!/usr/bin/ruby\nx=1\n";
    let before = fixture(dir.path(), "script.rb", source, 0o644);
    symlink("script.rb", dir.path().join("alias.rb")).unwrap();
    let out = cli(
        dir.path(),
        &[
            "--only",
            "Lint/ScriptPermission,Layout/SpaceAroundOperators",
            "--fix",
            "script.rb",
            "alias.rb",
        ],
        None,
    );
    // The pass after the source correction finds the file executable.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(findings(&out).is_empty());
    let after = fs::metadata(dir.path().join("script.rb")).unwrap();
    assert_eq!(
        fs::read(dir.path().join("script.rb")).unwrap(),
        b"#!/usr/bin/ruby\nx = 1\n"
    );
    assert_eq!(after.mode(), before.mode() | 0o111);
    assert_eq!(after.ino(), before.ino());
    assert!(
        fs::symlink_metadata(dir.path().join("alias.rb"))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn a_fix_run_adds_the_execute_permission_and_still_reports_the_offense() {
    let dir = project();
    let before = fixture(dir.path(), "script.rb", SOURCE, 0o644);
    for fix in [false, true] {
        let mut args = vec!["--only", COP, "script.rb"];
        if fix {
            args.push("--fix");
        }
        let out = cli(dir.path(), &args, None);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(
            findings(&out),
            vec![
                "script.rb:1:1: W: Script file script.rb doesn't have execute permission. (Lint/ScriptPermission)"
            ]
        );
        checked(&dir.path().join("script.rb"), &before, SOURCE, fix);
    }
}

#[test]
fn a_fix_run_does_not_change_the_file_a_symlink_names() {
    let dir = project();
    let before = fixture(dir.path(), "script.txt", SOURCE, 0o644);
    symlink("script.txt", dir.path().join("alias.rb")).unwrap();
    let out = cli(dir.path(), &["--only", COP, "--fix", "alias.rb"], None);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(findings(&out).len(), 1);
    checked(&dir.path().join("script.txt"), &before, SOURCE, false);
}
