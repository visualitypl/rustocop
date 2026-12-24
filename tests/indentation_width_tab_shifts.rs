//! Actual CLI behaviour of `Layout/IndentationWidth` negative
//! shifts over tab-containing indentation. Native Ruby 3.4 expands tabs to
//! 8-column stops, so removing trailing prefix bytes on a span's first line
//! and leading bytes on the others can move natively compared keywords by
//! different amounts. Native checks only syntax-check (`-w -c`, never run) these
//! authored controls.
use crate::support::cli::{project, run};
use std::{fs, path::Path, process::Command};

const COP: &str = "Layout/IndentationWidth";

/// (before, after) shifts that change the native warning output: the first
/// line loses the end of its prefix, the others its start.
const REORDERED: &[(&str, &str)] = &[
    // The exact reproducer.
    (
        "if true\n  \tif true\n  \t  1\n  \tend\nend\n",
        "if true\n  if true\n \t  1\n \tend\nend\n",
    ),
    (
        "if true\n  \tif a\n  \t  1\n  \telse\n  \t  2\n  \tend\nend\n",
        "if true\n  if a\n \t  1\n \telse\n \t  2\n \tend\nend\n",
    ),
    (
        "if a\n  \t-> do\n  \t  1\n  \tend\nend\n",
        "if a\n  -> do\n \t  1\n \tend\nend\n",
    ),
    (
        "if a\n  \tcase b\n  \twhen c\n  \tend\nend\n",
        "if a\n  case b\n \twhen c\n \tend\nend\n",
    ),
    (
        "if a\n \t\tif b\n \t\tend\nend\n",
        "if a\n \tif b\n\t\tend\nend\n",
    ),
    (
        "def f\n  \t x\n \trescue\n  \t y\nend\n",
        "def f\n  x\nrescue\n\t y\nend\n",
    ),
    (
        "if true\n \t if x\n1\n\telse\n 2\n end\nend\n",
        "if true\n \tif x\n    1\n\telse\n   2\nend\nend\n",
    ),
    // A space-only partial shift of a stabby lambda.
    (
        "if a\n      -> do\n  end\nend\n",
        "if a\n  -> do\n  end\nend\n",
    ),
    (
        "if a\n\tif b\n\t  c\n\tend\nend\n",
        "if a\n\t if b\n \t  c\n \tend\nend\n",
    ),
];

/// (before, after) tab-containing shifts that keep the native warnings.
const CORRECTED: &[(&str, &str)] = &[
    (
        "if true\n  \t  if x\n  \t    1\n  \t  end\nend\n",
        "if true\n  if x\n    1\n  end\nend\n",
    ),
    (
        "def f\n   \tx\n  \trescue\n  \t  y\nend\n",
        "def f\n  x\n\trescue\n\t  y\nend\n",
    ),
    // A positive shift appends spaces after the whole prefix.
];

const BINARY: &[u8] = b"# coding: BINARY\n# raw \xff\n";

/// The plain, CRLF, BOM and BINARY-with-raw-FF forms of `source`.
fn variants(source: &str) -> Vec<Vec<u8>> {
    let mut bom = b"\xef\xbb\xbf".to_vec();
    bom.extend_from_slice(source.as_bytes());
    let mut binary = BINARY.to_vec();
    binary.extend_from_slice(source.as_bytes());
    vec![
        source.as_bytes().to_vec(),
        source.replace('\n', "\r\n").into_bytes(),
        bom,
        binary,
    ]
}

/// Native Ruby 3.4 `-w -c` diagnostics of `example.rb`, when `RUSTOCOP_RUBY34`
/// is configured.
fn warnings(root: &Path) -> Option<String> {
    let ruby = crate::support::runtime::ruby().ok()?;
    let out = Command::new(ruby)
        .current_dir(root)
        .args(["-w", "-c", "example.rb"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"Syntax OK\n");
    Some(String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn order_changing_tab_shifts_are_corrected() {
    let dir = project();
    let path = dir.path().join("example.rb");
    for &(before, after) in REORDERED {
        fs::write(&path, before).unwrap();
        let out = run(dir.path(), &["--only", COP, "--fix", "example.rb"]);
        assert_eq!(out.status.code(), Some(0), "{before:?} {out:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), after, "{before:?}");
    }
}

#[test]
fn order_keeping_tab_shifts_stay_corrected_with_identical_native_warnings() {
    let dir = project();
    let path = dir.path().join("example.rb");
    for &(before, after) in CORRECTED {
        for (before, after) in variants(before).into_iter().zip(variants(after)) {
            fs::write(&path, &before).unwrap();
            let native = warnings(dir.path());
            let out = run(dir.path(), &["--only", COP, "--fix", "example.rb"]);
            assert!(
                String::from_utf8_lossy(&out.stdout).contains(" applied, "),
                "{before:?} {out:?}"
            );
            let after = crate::support::lf::lf(&after);
            assert_eq!(fs::read(&path).unwrap(), after, "{before:?}");
            assert_eq!(warnings(dir.path()), native, "{before:?}");
            // The corrected file is stable: a second fix pass writes nothing.
            let old = fs::metadata(&path).unwrap();
            let out = run(dir.path(), &["--only", COP, "--fix", "example.rb"]);
            assert_eq!(out.status.code(), Some(0), "{after:?} {out:?}");
            assert_eq!(fs::read(&path).unwrap(), after);
            assert_eq!(
                old.modified().unwrap(),
                fs::metadata(&path).unwrap().modified().unwrap()
            );
        }
    }
}

#[test]
fn whole_layout_composes_tab_shifts_to_a_stable_canonical_layout() {
    let dir = project();
    let path = dir.path().join("example.rb");
    for (source, canonical) in [
        (REORDERED[0].0, "if true\n  if true\n    1\n  end\nend\n"),
        (
            REORDERED[1].0,
            "if true\n  if a\n    1\n  else\n    2\n  end\nend\n",
        ),
        (REORDERED[2].0, "if a\n  -> do\n    1\n  end\nend\n"),
        (CORRECTED[0].0, "if true\n  if x\n    1\n  end\nend\n"),
    ] {
        fs::write(&path, source).unwrap();
        let mut runs = 0;
        loop {
            runs += 1;
            assert!(
                runs <= 6,
                "no fixed point: {}",
                fs::read_to_string(&path).unwrap()
            );
            let out = run(dir.path(), &["--only", "Layout", "--fix", "example.rb"]);
            if out.status.code() == Some(0) {
                break;
            }
            assert_eq!(out.status.code(), Some(1), "{out:?}");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), canonical, "{source:?}");
        if let Some(native) = warnings(dir.path()) {
            assert_eq!(native, "", "{source:?}");
        }
        // Stable zero: another pass reports nothing and writes nothing.
        let old = fs::metadata(&path).unwrap();
        let out = run(dir.path(), &["--only", "Layout", "--fix", "example.rb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(
            old.modified().unwrap(),
            fs::metadata(&path).unwrap().modified().unwrap()
        );
    }
}
