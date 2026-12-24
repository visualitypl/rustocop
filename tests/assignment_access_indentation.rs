//! Source-only pinned lifecycle fixtures and actual CLI safety proofs.
//! RuboCop examples: MIT, Copyright (c) 2012-26 Bozhidar Batsov.
use crate::support::cli::{project, run};
use rustocop::{
    config::ResolvedConfig,
    cops::{Registry, select_active},
    offense::Severity,
};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
const ACCESS: &str = "Layout/AccessModifierIndentation";
const ASSIGN: &str = "Layout/AssignmentIndentation";
const BOTH: &str = "Layout/AccessModifierIndentation,Layout/AssignmentIndentation";
fn rows() -> Vec<serde_json::Value> {
    serde_json::from_str(include_str!("fixtures/assignment_access_indentation.json")).unwrap()
}
#[test]
fn complete_pinned_custom_source_and_adversarial_original_byte_detection() {
    let registry = Registry::new();
    let config = ResolvedConfig::default();
    let mut mismatches = Vec::new();
    for row in rows() {
        let bytes: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        let cop = row["cop"].as_str().unwrap();
        let active = select_active(&registry, &config, &[cop.into()], &[]);
        let report = rustocop::pipeline::lint_one(
            Path::new("example.rb"),
            Path::new("example.rb"),
            Some(&bytes),
            &active,
            &config,
        );
        assert!(report.internal_errors.is_empty(), "{row}: {report:?}");
        let rejected = row.get("parser_rejection").is_some();
        if crate::support::only_syntax_errors(&report) != rejected {
            mismatches.push(format!("parser {row}: {report:?}"));
            continue;
        }
        let mut found: Vec<_> = report
            .result
            .offenses
            .into_iter()
            .filter(|o| o.cop != "Lint/Syntax")
            .map(|o| {
                assert_eq!(o.severity, Severity::Convention);
                (o.line, o.col, o.end_line, o.message)
            })
            .collect();
        found.sort();
        let expected: Vec<(u32, u32, u32, String)> = if rejected {
            vec![]
        } else {
            crate::support::fixture::value(&row["findings"])
        };
        if found != expected {
            mismatches.push(format!(
                "{}:{} {}\n{:?}\nproject {found:?}\nreference {expected:?}",
                row["origin"],
                row["line"],
                cop,
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

fn assert_unchanged(path: &Path, before: &[u8], old: &fs::Metadata) {
    assert_eq!(fs::read(path).unwrap(), before);
    let new = fs::metadata(path).unwrap();
    assert_eq!(old.modified().unwrap(), new.modified().unwrap());
    assert_eq!(old.permissions(), new.permissions());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(old.ino(), new.ino());
    }
}
fn count(out: &Output, cop: &str) -> usize {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(&format!("({cop})")))
        .count()
}
#[test]
fn every_pinned_source_control_and_encoding_uses_actual_read_only_cli() {
    let d = project();
    let path = d.path().join("example.rb");
    for row in rows() {
        let bytes: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        fs::write(&path, &bytes).unwrap();
        let old = fs::metadata(&path).unwrap();
        let cop = row["cop"].as_str().unwrap();
        let out = run(d.path(), &["--only", cop, "example.rb"]);
        let rejected = row.get("parser_rejection").is_some();
        let findings: Vec<(u32, u32, u32, String)> = if rejected {
            vec![]
        } else {
            crate::support::fixture::value(&row["findings"])
        };
        assert_eq!(
            out.status.code(),
            Some(if rejected {
                1
            } else {
                i32::from(!findings.is_empty())
            }),
            "{row}: {out:?}"
        );
        assert_eq!(count(&out, cop), findings.len(), "{row}: {out:?}");
        for (line, col, _, message) in findings {
            assert!(
                String::from_utf8_lossy(&out.stdout)
                    .contains(&format!("example.rb:{line}:{col}: C: {message} ({cop})")),
                "{row}: {out:?}"
            );
        }
        assert_unchanged(&path, &bytes, &old);
    }
}
#[test]
fn all_main_custom_options_and_source_corrections_replay_at_fixed_defaults() {
    let d = project();
    let path = d.path().join("example.rb");
    for row in rows()
        .into_iter()
        .filter(|r| matches!(r["origin"].as_str(), Some("spec" | "source")))
    {
        let before: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        let after: Vec<u8> = crate::support::fixture::value(&row["after_bytes"]);
        let cop = row["cop"].as_str().unwrap();
        fs::write(&path, &before).unwrap();
        let old = fs::metadata(&path).unwrap();
        let out = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
        assert_eq!(out.status.code(), Some(0), "{row}: {out:?}");
        assert_eq!(fs::read(&path).unwrap(), after, "{row}: {out:?}");
        assert_eq!(
            before.iter().filter(|b| **b == b'\n').count(),
            after.iter().filter(|b| **b == b'\n').count()
        );
        assert_eq!(
            old.permissions(),
            fs::metadata(&path).unwrap().permissions()
        );
        let old = fs::metadata(&path).unwrap();
        let stable = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
        assert_eq!(stable.status.code(), Some(0), "{row}: {stable:?}");
        assert_unchanged(&path, &after, &old);
    }
}
#[test]
fn canonical_alignment_preserves_every_encoded_token_and_crlf_byte() {
    let d = project();
    let path = d.path().join("example.rb");
    for row in rows().into_iter().filter(|r| r["origin"] == "encoding") {
        let before: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        let after: Vec<u8> = crate::support::fixture::value(&row["project_after_bytes"]);
        fs::write(&path, &before).unwrap();
        let cop = row["cop"].as_str().unwrap();
        let out = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
        assert_eq!(out.status.code(), Some(0), "{row}: {out:?}");
        assert_eq!(
            fs::read(&path).unwrap(),
            crate::support::lf::lf(&after),
            "{row}: {out:?}"
        );
    }
}
#[test]
fn adversarial_cli_corrections_are_canonical() {
    let d = project();
    let path = d.path().join("example.rb");
    let mut mismatches = Vec::new();
    let mut corrected = 0;
    for row in rows()
        .into_iter()
        .filter(|r| r["origin"] == "control" && r.get("parser_rejection").is_none())
    {
        let before: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        let canonical: Vec<u8> = crate::support::fixture::value(&row["after_bytes"]);
        let cop = row["cop"].as_str().unwrap();
        fs::write(&path, &before).unwrap();
        let old = fs::metadata(&path).unwrap();
        let out = run(
            d.path(),
            &["--fix", "--fix-passes", "1", "--only", cop, "example.rb"],
        );
        let actual = fs::read(&path).unwrap();
        assert_ne!(out.status.code(), Some(2), "{row}: {out:?}");
        if actual == before {
            assert_unchanged(&path, &before, &old);
            assert_eq!(before, canonical, "{row}: {out:?}");
        } else {
            corrected += 1;
            if actual != canonical {
                mismatches.push(format!(
                    "{row}\nactual {:?}\nreference {:?}",
                    String::from_utf8_lossy(&actual),
                    String::from_utf8_lossy(&canonical)
                ));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} noncanonical corrections:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    assert_eq!(corrected, 1079);
}
#[test]
fn safe_navigation_assignment_parent_cli_anchors_and_no_write_controls() {
    let d = project();
    let path = d.path().join("example.rb");
    for (lhs, expected) in [
        ("x&.y = a =", 2),
        ("  x&.y = a =", 4),
        ("x&.y = @a =", 2),
        ("x&.y = a +=", 2),
        ("x&.y = a = b =", 9),
        ("x&.y =\na =", 2),
        ("x&.y(a =", 7),
        ("x.y = a =", 2),
        ("x&.y ||= a =", 2),
    ] {
        let closing = if lhs == "x&.y(a =" { ")" } else { "" };
        for crlf in [false, true] {
            let encode = |source: String| {
                if crlf {
                    format!("# coding: Windows-1252\n# é\n{source}")
                        .replace('\n', "\r\n")
                        .chars()
                        .map(|c| c as u8)
                        .collect::<Vec<_>>()
                } else {
                    source.into_bytes()
                }
            };
            let after = encode(format!("{lhs}\n{}1{closing}\n", " ".repeat(expected)));
            for indent in [0, expected - 1, expected, expected + 1, expected + 7] {
                let before = encode(format!("{lhs}\n{}1{closing}\n", " ".repeat(indent)));
                fs::write(&path, &before).unwrap();
                let old = fs::metadata(&path).unwrap();
                let lint = run(d.path(), &["--only", ASSIGN, "example.rb"]);
                assert_eq!(
                    lint.status.code(),
                    Some(i32::from(indent != expected)),
                    "{before:?}: {lint:?}"
                );
                assert_eq!(
                    count(&lint, ASSIGN),
                    usize::from(indent != expected),
                    "{lint:?}"
                );
                if indent != expected {
                    let line = lhs.lines().count() + 1 + if crlf { 2 } else { 0 };
                    assert!(String::from_utf8_lossy(&lint.stdout).contains(&format!(
                        "example.rb:{line}:{}: C: Indent the first line of the right-hand-side of a multi-line assignment. ({ASSIGN})", indent + 1)), "{lint:?}");
                }
                assert_unchanged(&path, &before, &old);
                let fix = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
                assert_eq!(fix.status.code(), Some(0), "{before:?}: {fix:?}");
                let after = crate::support::lf::fixed(&before, &after);
                assert_eq!(fs::read(&path).unwrap(), after, "{before:?}: {fix:?}");
                if indent == expected {
                    assert_unchanged(&path, &before, &old);
                }
                let old = fs::metadata(&path).unwrap();
                let stable = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
                assert_eq!(stable.status.code(), Some(0), "{stable:?}");
                assert_unchanged(&path, &after, &old);
            }
        }
    }
    for source in [
        "x&.y =\n1\n".to_string(),
        "x&.y =\n         1\n".to_string(),
        format!("# rubocop:disable {ASSIGN}\nx&.y = a =\n         1\n"),
        format!("# rustocop:disable {ASSIGN}\nx&.y = a =\n         1\n"),
    ] {
        fs::write(&path, &source).unwrap();
        let old = fs::metadata(&path).unwrap();
        let fix = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
        assert_eq!(fix.status.code(), Some(0), "{fix:?}");
        assert_eq!(count(&fix, ASSIGN), 0, "{fix:?}");
        assert_unchanged(&path, source.as_bytes(), &old);
    }
}
#[test]
fn actual_callback_owners_lint_fix_and_nested_canonical_no_write_controls() {
    let d = project();
    let path = d.path().join("example.rb");
    for row in rows().into_iter().filter(|r| r["origin"] == "callback") {
        let before: Vec<u8> = crate::support::fixture::value(&row["bytes"]);
        let after: Vec<u8> = crate::support::fixture::value(&row["after_bytes"]);
        let findings: Vec<(u32, u32, u32, String)> =
            crate::support::fixture::value(&row["findings"]);
        fs::write(&path, &before).unwrap();
        let old = fs::metadata(&path).unwrap();
        let lint = run(d.path(), &["--only", ACCESS, "example.rb"]);
        assert_eq!(
            lint.status.code(),
            Some(i32::from(!findings.is_empty())),
            "{row}: {lint:?}"
        );
        assert_eq!(count(&lint, ACCESS), findings.len(), "{row}: {lint:?}");
        for (line, col, _, message) in findings {
            assert!(
                String::from_utf8_lossy(&lint.stdout)
                    .contains(&format!("example.rb:{line}:{col}: C: {message} ({ACCESS})")),
                "{row}: {lint:?}"
            );
        }
        assert_unchanged(&path, &before, &old);
        let fix = run(d.path(), &["--fix", "--only", ACCESS, "example.rb"]);
        assert_eq!(fix.status.code(), Some(0), "{row}: {fix:?}");
        assert_eq!(fs::read(&path).unwrap(), after, "{row}: {fix:?}");
        assert_eq!(
            old.permissions(),
            fs::metadata(&path).unwrap().permissions()
        );
        if before == after {
            assert_unchanged(&path, &before, &old);
        }
        let old = fs::metadata(&path).unwrap();
        let stable = run(d.path(), &["--fix", "--only", ACCESS, "example.rb"]);
        assert_eq!(stable.status.code(), Some(0), "{row}: {stable:?}");
        assert_unchanged(&path, &after, &old);
    }
}
#[test]
fn implicit_callback_ownership_survives_directives_and_original_encoding() {
    let d = project();
    let path = d.path().join("example.rb");
    for prefix in ["rubocop", "rustocop"] {
        for tail in ["_1", "it", "1"] {
            for disabled in [false, true] {
                let directive = if disabled {
                    format!("# {prefix}:disable {ACCESS}\r\n")
                } else {
                    String::new()
                };
                let source = format!(
                    "# coding: Windows-1252\r\n{directive}foo do\r\nprivate\r\n  bar do\r\nprotected\r\n    '\u{e9}'\r\n  end\r\n  {tail}\r\nend\r\n"
                );
                let before: Vec<u8> = source.chars().map(|c| c as u8).collect();
                let expected = if disabled {
                    before.clone()
                } else {
                    let after = source.replace("\r\nprotected", "\r\n    protected");
                    let after = if tail == "1" {
                        after.replace("\r\nprivate", "\r\n  private")
                    } else {
                        after
                    };
                    after.chars().map(|c| c as u8).collect()
                };
                fs::write(&path, &before).unwrap();
                let old = fs::metadata(&path).unwrap();
                let lint = run(d.path(), &["--only", ACCESS, "example.rb"]);
                assert_eq!(
                    count(&lint, ACCESS),
                    if disabled {
                        0
                    } else if tail == "1" {
                        2
                    } else {
                        1
                    },
                    "{lint:?}"
                );
                assert_eq!(lint.status.code(), Some(i32::from(!disabled)), "{lint:?}");
                assert_unchanged(&path, &before, &old);
                let fix = run(d.path(), &["--fix", "--only", ACCESS, "example.rb"]);
                assert_eq!(fix.status.code(), Some(0), "{fix:?}");
                assert_eq!(
                    fs::read(&path).unwrap(),
                    crate::support::lf::fixed(&before, &expected),
                    "{fix:?}"
                );
                if disabled {
                    assert_unchanged(&path, &before, &old);
                }
            }
        }
    }
}
#[test]
fn actual_metadata_default_config_only_except_and_strict_no_new_knobs() {
    let d = project();
    let path = d.path().join("example.rb");
    let registry = Registry::new();
    assert_eq!(registry.cops().len(), 613);
    for (cop, source) in [
        (ACCESS, "class A\nprivate\n  def foo; end\nend\n"),
        (ASSIGN, "a =\n1\n"),
    ] {
        let c = registry.cops().iter().find(|c| c.name() == cop).unwrap();
        assert!(c.default_enabled() && c.safe_fixes());
        assert!(c.path_policy().is_none());
        assert_eq!(c.ruby_versions(), Default::default());
        assert!(c.max_setting().is_none());
        for (config, flags, expected) in [
            (String::new(), vec![], 1),
            (String::new(), vec!["--only", "Layout"], 1),
            (String::new(), vec!["--only", cop, "--except", "Layout"], 0),
            (format!("[cops.\"{cop}\"]\nenabled=false\n"), vec![], 0),
            ("[cops.Layout]\nenabled=false\n".into(), vec![], 0),
            (
                format!("[cops.\"{cop}\"]\nenabled=false\n"),
                vec!["--only", cop],
                1,
            ),
            (
                format!("[cops.Layout]\nenabled=false\n[cops.\"{cop}\"]\nenabled=true\n"),
                vec![],
                1,
            ),
            ("exclude=['example.rb']\n".into(), vec!["--only", cop], 0),
            (
                format!("[cops.\"{cop}\"]\nexclude=['example.rb']\n"),
                vec!["--only", cop],
                0,
            ),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            fs::write(&path, source).unwrap();
            let old = fs::metadata(&path).unwrap();
            let mut flags = flags;
            flags.push("example.rb");
            let out = run(d.path(), &flags);
            assert_ne!(out.status.code(), Some(2), "{out:?}");
            assert_eq!(count(&out, cop), expected, "{out:?}");
            assert_unchanged(&path, source.as_bytes(), &old);
        }
        for option in [
            "max=4",
            "IndentationWidth=4",
            "EnforcedStyle='outdent'",
            "Width=4",
            "Include=['**/*']",
            "enabled='true'",
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(format!("[cops.\"{cop}\"]\n{option}\n")),
            )
            .unwrap();
            fs::write(&path, source).unwrap();
            let old = fs::metadata(&path).unwrap();
            let out = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert_unchanged(&path, source.as_bytes(), &old);
        }
    }
    fs::write(
        d.path().join("rustocop.toml"),
        crate::support::cli::TEST_CONFIG,
    )
    .unwrap();
    for name in ["Layout/Future", "Layout/Unknown"] {
        assert!(!registry.has_cop(name));
        let out = run(d.path(), &["--fix", "--only", name, "example.rb"]);
        assert_eq!(out.status.code(), Some(2));
    }
}
#[test]
fn both_directive_prefixes_and_whole_rhs_disable_spans_retain_bytes() {
    let d = project();
    let path = d.path().join("example.rb");
    for prefix in ["rubocop", "rustocop"] {
        for (cop, source) in [
            (ACCESS, "class A\nprivate\n  def foo; end\nend\n"),
            (ASSIGN, "a =\nif b\n  foo\nend\n"),
        ] {
            for body in [
                format!("# {prefix}:disable {cop}\n{source}"),
                format!("# {prefix}:push -Layout\n{source}# {prefix}:pop\n"),
                source.replacen(
                    if cop == ACCESS { "private" } else { "if b" },
                    &format!(
                        "{} # {prefix}:todo {cop}",
                        if cop == ACCESS { "private" } else { "if b" }
                    ),
                    1,
                ),
            ] {
                fs::write(&path, &body).unwrap();
                let old = fs::metadata(&path).unwrap();
                let out = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
                assert_eq!(out.status.code(), Some(0), "{out:?}");
                assert_unchanged(&path, body.as_bytes(), &old);
            }
        }
        let source = format!("a =\nbegin\n  foo # {prefix}:disable {ASSIGN}\nend\n");
        fs::write(&path, &source).unwrap();
        let old = fs::metadata(&path).unwrap();
        let out = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
        // The diagnostic owns the complete RHS, so a disabled interior line
        // suppresses the whole finding as well as its containing correction.
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_unchanged(&path, source.as_bytes(), &old);
    }
}
#[test]
fn corrections_keep_the_prefix_and_shift_the_whole_subtree() {
    let d = project();
    let path = d.path().join("example.rb");
    for prefix in ["", "\u{b}", "\t", "\t\u{b}"] {
        let shift = " ".repeat(2 - usize::from(prefix.contains('\t')));
        let access_shift = " ".repeat(2 - prefix.len());
        for (cop, source, after) in [
            (
                ASSIGN,
                format!("value =\n{prefix}begin\n{prefix}  1\n{prefix}end\np value\n"),
                format!(
                    "value =\n{prefix}{shift}begin\n{shift}{prefix}  1\n{shift}{prefix}end\np value\n"
                ),
            ),
            (
                "Layout/ArgumentAlignment",
                format!("def f(*xs); p xs; end\nf(1,\n{prefix}begin\n{prefix}  2\n{prefix}end)\n"),
                format!(
                    "def f(*xs); p xs; end\nf(1,\n{prefix}{shift}begin\n{shift}{prefix}  2\n{shift}{prefix}end)\n"
                ),
            ),
            (
                ACCESS,
                format!("class C\n{prefix}private\n  def value; 1; end\nend\n"),
                format!("class C\n{prefix}{access_shift}private\n  def value; 1; end\nend\n"),
            ),
        ] {
            fs::write(&path, &source).unwrap();
            let old = fs::metadata(&path).unwrap();
            let lint = run(d.path(), &["--only", cop, "example.rb"]);
            assert_eq!(
                lint.status.code(),
                Some(i32::from(source != after)),
                "{source:?}: {lint:?}"
            );
            assert_unchanged(&path, source.as_bytes(), &old);
            let fix = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
            assert_eq!(fix.status.code(), Some(0), "{source:?}: {fix:?}");
            assert_eq!(fs::read(&path).unwrap(), after.as_bytes(), "{source:?}");
            assert_eq!(
                old.permissions(),
                fs::metadata(&path).unwrap().permissions()
            );
            if source == after {
                assert_unchanged(&path, source.as_bytes(), &old);
            }
            let old = fs::metadata(&path).unwrap();
            assert_eq!(
                run(d.path(), &["--fix", "--only", cop, "example.rb"])
                    .status
                    .code(),
                Some(0)
            );
            assert_unchanged(&path, after.as_bytes(), &old);
            if let Ok(ruby) = crate::support::runtime::ruby() {
                // Only these separately authored closed programs execute.
                let before = native::run(&ruby, &source);
                let after = native::run(&ruby, &after);
                assert!(
                    before.status.success() && after.status.success(),
                    "{before:?} {after:?}"
                );
                assert_eq!(before.status.code(), after.status.code());
                assert_eq!(before.stdout, after.stdout);
            }
        }
    }
}
#[test]
fn supplied_paths_stdin_bom_crlf_legacy_encoding_and_data_ranges() {
    use std::{io::Write, process::Stdio};
    let d = project();
    let path = d.path().join("input.arb");
    for (source, after) in [
        (
            b"\xef\xbb\xbf# comment\r\na =\r\n1\r\n__END__\r\nprivate\xc3\xa9\0\r\n".as_slice(),
            b"\xef\xbb\xbf# comment\r\na =\r\n  1\r\n__END__\r\nprivate\xc3\xa9\0\r\n".as_slice(),
        ),
        (
            b"# coding: Windows-1252\r\nmodule A\r\nprivate\r\n  '\xe9'\r\nend\r\n",
            b"# coding: Windows-1252\r\nmodule A\r\n  private\r\n  '\xe9'\r\nend\r\n",
        ),
    ] {
        fs::write(&path, source).unwrap();
        let out = run(d.path(), &["--fix", "--only", BOTH, "input.arb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read(&path).unwrap(), crate::support::lf::lf(after));
        fs::write(&path, b"sentinel\n").unwrap();
        let old = fs::metadata(&path).unwrap();
        let mut child = crate::support::cli::command()
            .current_dir(d.path())
            .args(["--only", BOTH, "--stdin", "input.arb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(source).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_unchanged(&path, b"sentinel\n", &old);
    }
    let old = fs::metadata(&path).unwrap();
    assert_unchanged(&path, b"sentinel\n", &old);
}
#[test]
#[cfg(unix)]
fn read_only_atomic_alias_failure_retains_bytes_identity_and_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let d = project();
    let path = d.path().join("example.rb");
    let source = b"a =\n1\n";
    fs::write(&path, source).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    symlink("example.rb", d.path().join("alias.rb")).unwrap();
    let old = fs::metadata(&path).unwrap();
    let out = run(
        d.path(),
        &["--fix", "--only", BOTH, "alias.rb", "example.rb"],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_unchanged(&path, source, &old);
    assert!(
        fs::symlink_metadata(d.path().join("alias.rb"))
            .unwrap()
            .is_symlink()
    );
}
#[test]
fn assignment_access_existing_alignment_and_style_peers_converge_without_cycles() {
    let d = project();
    let path = d.path().join("example.rb");
    let source = "module A\nprivate\n  def foo\n    value =\n    if true\n      'yes'\n    end\n    value\n  end\nend\n";
    fs::write(&path, source).unwrap();
    let flags = [
        "--fix",
        "--only",
        "Layout,Style/StringLiterals",
        "example.rb",
    ];
    let mut snapshots = vec![source.as_bytes().to_vec()];
    let mut clean = false;
    for _ in 0..8 {
        let out = run(d.path(), &flags);
        assert!(out.stderr.is_empty(), "{out:?}");
        assert_ne!(out.status.code(), Some(2), "{out:?}");
        let bytes = fs::read(&path).unwrap();
        if out.status.code() == Some(0) {
            clean = true;
            break;
        }
        assert!(!snapshots.contains(&bytes), "cycle or no progress: {out:?}");
        snapshots.push(bytes);
    }
    assert!(clean);
    let bytes = fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("  private\n"));
    assert!(String::from_utf8_lossy(&bytes).contains("\"yes\""));
    let old = fs::metadata(&path).unwrap();
    assert_eq!(run(d.path(), &flags).status.code(), Some(0));
    assert_unchanged(&path, &bytes, &old);
}
#[test]
fn native_ruby34_parses_all_reference_bytes_without_executing_them() {
    use std::{io::Write, process::Stdio};
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    for row in rows() {
        let mut sides = vec![&row["bytes"]];
        if row.get("parser_rejection").is_none() {
            sides.push(
                row.get("project_after_bytes")
                    .unwrap_or(&row["after_bytes"]),
            );
        }
        for side in sides {
            let bytes: Vec<u8> = crate::support::fixture::value(side);
            let mut child = Command::new(&ruby)
                .args(["--parser=prism", "-W0", "-c"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(
                out.status.success(),
                row.get("parser_rejection").is_none(),
                "{row}: {out:?}"
            );
        }
    }
}
use crate::support::deprecated_constructor_native as native;
#[test]
fn emoji_width_cli_exact_corrections_and_no_offense_identity() {
    let d = project();
    let path = d.path().join("example.rb");
    for (word, width) in [
        ("❤️", 1),
        ("❤︎", 1),
        ("👨‍👩‍👧‍👦", 8),
        ("👩🏽‍💻", 6),
        ("🇵🇱", 2),
        ("1️⃣", 1),
        ("e\u{301}", 1),
        ("\u{2e3b}", 3),
        ("\u{9be}", 1),
        ("a\u{8}", 0),
    ] {
        let expected = width + 8;
        let after = format!("f '{word}', a =\n{}b\n", " ".repeat(expected));
        for indent in [0, expected - 1, expected, expected + 1] {
            let before = format!("f '{word}', a =\n{}b\n", " ".repeat(indent));
            fs::write(&path, &before).unwrap();
            let old = fs::metadata(&path).unwrap();
            let lint = run(d.path(), &["--only", ASSIGN, "example.rb"]);
            assert_eq!(
                lint.status.code(),
                Some(i32::from(indent != expected)),
                "{before:?}: {lint:?}"
            );
            assert_eq!(count(&lint, ASSIGN), usize::from(indent != expected));
            if indent != expected {
                assert!(
                    String::from_utf8_lossy(&lint.stdout).contains(&format!(
                        "example.rb:2:{}: C: Indent the first line",
                        indent + 1
                    )),
                    "{lint:?}"
                );
            }
            assert_unchanged(&path, before.as_bytes(), &old);
            let fix = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
            assert_eq!(fix.status.code(), Some(0), "{before:?}: {fix:?}");
            assert_eq!(fs::read(&path).unwrap(), after.as_bytes());
            if indent == expected {
                assert_unchanged(&path, before.as_bytes(), &old);
            }
            let old = fs::metadata(&path).unwrap();
            let stable = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
            assert_eq!(stable.status.code(), Some(0), "{stable:?}");
            assert_unchanged(&path, after.as_bytes(), &old);
        }
    }
}
#[test]
fn bounded_authored_implicit_and_nested_classic_callbacks_preserve_runtime() {
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    let source = "$trace=[]\nclass C\n  def self.private; $trace << :private; end\n  def self.protected; $trace << :protected; end\n  def self.foo; yield 7; end\n  foo do\nprivate\n    $trace << _1\n    foo do\nprotected\n      $trace << :inner\n    end\n  end\n  -> do\nprivate\n    $trace << it\n  end.call(9)\nend\np [$trace, __LINE__]\n";
    let before = native::run(&ruby, source);
    assert!(before.status.success(), "{before:?}");
    let d = project();
    let path = d.path().join("example.rb");
    fs::write(&path, source).unwrap();
    let lint = run(d.path(), &["--only", ACCESS, "example.rb"]);
    assert_eq!(lint.status.code(), Some(1), "{lint:?}");
    assert_eq!(count(&lint, ACCESS), 1, "{lint:?}");
    let fix = run(d.path(), &["--fix", "--only", ACCESS, "example.rb"]);
    assert_eq!(fix.status.code(), Some(0), "{fix:?}");
    let after = fs::read_to_string(&path).unwrap();
    assert_eq!(after, source.replace("\nprotected", "\n      protected"));
    let actual = native::run(&ruby, &after);
    assert_eq!(actual.status.code(), before.status.code());
    assert_eq!(actual.stdout, before.stdout);
    assert_eq!(actual.stderr, before.stderr);
    let old = fs::metadata(&path).unwrap();
    assert_eq!(
        run(d.path(), &["--fix", "--only", ACCESS, "example.rb"])
            .status
            .code(),
        Some(0)
    );
    assert_unchanged(&path, after.as_bytes(), &old);
}
// Keep the original #new/Enumerable witnesses as actual canonical edits too.
fn assert_constructor_corrects(ruby: &str, source: &str, cop: &str) {
    let original = source.replace("C.allocate", "C.new");
    assert_possible_reader_corrects(ruby, &original, cop);
}
fn assert_possible_reader_corrects(ruby: &str, original: &str, cop: &str) {
    let d = project();
    let path = d.path().join("example.rb");
    fs::write(&path, original).unwrap();
    let old = fs::metadata(&path).unwrap();
    let before = native::run(ruby, original);
    assert!(before.status.success(), "{before:?}");
    let out = run(d.path(), &["--fix", "--only", cop, "example.rb"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_ne!(fs::read(&path).unwrap(), original.as_bytes());
    assert_eq!(
        old.permissions(),
        fs::metadata(&path).unwrap().permissions()
    );
    let after = native::run(ruby, &fs::read_to_string(path).unwrap());
    assert_eq!(before.status.code(), after.status.code());
    assert_eq!(before.stdout, after.stdout);
    assert_eq!(before.stderr, after.stderr);
}
#[test]
fn bounded_authored_safe_setter_parent_preserves_nil_short_circuit_and_dispatch() {
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    // Constructor and Enumerable dispatch do not imply a listed observer.
    let source = "$trace=[]\nclass C\n  def y=(value); $trace << [:set, value, __LINE__]; end\nend\n[nil, C.allocate].each do |x|\n  a = 0\n  x&.y = a =\n         begin\n           $trace << :rhs\n           [a, __LINE__]\n         end\n  p [a, $trace, __LINE__]\nend\n";
    assert_constructor_corrects(&ruby, source, ASSIGN);
    assert_possible_reader_corrects(&ruby, source, ASSIGN);
    let source = source.replace(
        "[nil, C.allocate].each do |x|",
        "i = 0\nwhile i < 2\n  x = (i == 0 ? nil : C.allocate)\n  i += 1",
    );
    let source = source.as_str();
    let before = native::run(&ruby, source);
    assert!(before.status.success(), "{before:?}");
    let d = project();
    let path = d.path().join("example.rb");
    fs::write(&path, source).unwrap();
    let lint = run(d.path(), &["--only", ASSIGN, "example.rb"]);
    assert_eq!(lint.status.code(), Some(1), "{lint:?}");
    assert_eq!(count(&lint, ASSIGN), 1, "{lint:?}");
    let fix = run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"]);
    assert_eq!(fix.status.code(), Some(0), "{fix:?}");
    let after = fs::read_to_string(&path).unwrap();
    assert_eq!(after, source.replace("\n         ", "\n    "));
    let actual = native::run(&ruby, &after);
    assert_eq!(actual.status.code(), before.status.code());
    assert_eq!(actual.stdout, before.stdout);
    assert_eq!(actual.stderr, before.stderr);
    let old = fs::metadata(&path).unwrap();
    assert_eq!(
        run(d.path(), &["--fix", "--only", ASSIGN, "example.rb"])
            .status
            .code(),
        Some(0)
    );
    assert_unchanged(&path, after.as_bytes(), &old);
}
#[test]
fn bounded_authored_native_runtime_preserves_dispatch_values_lines_control_and_warnings() {
    let Ok(ruby) = crate::support::runtime::ruby() else {
        return;
    };
    // Both construction and allocation allow these intended whitespace edits.
    let source = "$trace=[]\nmodule M\n  def self.private; $trace << :private; super; end\nprivate\n  def value\n    x =\nif true\n  $trace << :rhs\n  [\"one\ntwo\", <<~H, __LINE__]\n raw\nH\nend\n    x\n  ensure\n    $trace << :ensure\n  end\n  public :value\nend\nclass C; include M; end\np [C.allocate.value, $trace, __LINE__, C.public_instance_methods(false), M.private_instance_methods(false)]\n";
    assert_constructor_corrects(&ruby, source, BOTH);
    let before = native::run(&ruby, source);
    assert!(before.status.success(), "{before:?}");
    let d = project();
    let path = d.path().join("example.rb");
    fs::write(&path, source).unwrap();
    let out = run(d.path(), &["--fix", "--only", BOTH, "example.rb"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let after = fs::read_to_string(&path).unwrap();
    assert_ne!(after, source);
    let actual = native::run(&ruby, &after);
    assert_eq!(actual.status.code(), before.status.code());
    assert_eq!(actual.stdout, before.stdout);
    assert_eq!(actual.stderr, before.stderr);
}
