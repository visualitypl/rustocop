//! Actual CLI behaviour of `Layout/IndentationWidth` partial
//! negative shifts, which leave less-indented lines behind. Native checks only syntax-check (`-w -c`, never run) these
//! authored controls.
use crate::support::cli::{project, run};
use std::{fs, path::Path, process::Command};

const COP: &str = "Layout/IndentationWidth";

/// (before, after) partial shifts of code with mismatched keywords.
const MISMATCHED: &[(&str, &str)] = &[
    // The exact reproducer.
    (
        "if true\n          if true\n  1\n  end\nend\n",
        "if true\n  if true\n    1\n  end\nend\n",
    ),
    (
        "class A\n      def x\n  end\nend\n",
        "class A\n  def x\n  end\nend\n",
    ),
    (
        "if a\n      if b\n        c\n  elsif d\n        e\n      end\nend\n",
        "if a\n  if b\n    c\n  elsif d\n    e\n  end\nend\n",
    ),
    (
        "if a\n      x = [\n  if y\n      end]\nend\n",
        "if a\n  x = [\n  if y\n  end]\nend\n",
    ),
    (
        "def x\n      a\n    rescue\n  b\nend\n",
        "def x\n  a\nrescue\n  b\nend\n",
    ),
];

/// (before, after) partial or complete shifts that keep the
/// native warning output.
const CORRECTED: &[(&str, &str)] = &[
    (
        "if true\n          if true\n            1\n          end\nend\n",
        "if true\n  if true\n    1\n  end\nend\n",
    ),
    (
        "def f\n      if x\n  y\n      end\nend\n",
        "def f\n  if x\n  y\n  end\nend\n",
    ),
    (
        "def x\n      a\n  rescue\n      b\nend\n",
        "def x\n  a\n  rescue\n  b\nend\n",
    ),
    (
        "do_something do\n    foo\nensure\n  handle_error\nend\n",
        "do_something do\n  foo\nensure\nhandle_error\nend\n",
    ),
];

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
fn mismatched_keywords_are_shifted() {
    let dir = project();
    let path = dir.path().join("example.rb");
    for &(before, after) in MISMATCHED {
        fs::write(&path, before).unwrap();
        let out = run(dir.path(), &["--only", COP, "--fix", "example.rb"]);
        assert_eq!(out.status.code(), Some(0), "{before:?} {out:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), after, "{before:?}");
    }
}

#[test]
fn warning_neutral_shifts_stay_corrected_with_identical_native_warnings() {
    let dir = project();
    let path = dir.path().join("example.rb");
    for &(before, after) in CORRECTED {
        fs::write(&path, before).unwrap();
        let native = warnings(dir.path());
        let out = run(
            dir.path(),
            &["--only", COP, "--fix", "--fix-passes", "1", "example.rb"],
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(" applied, "),
            "{before:?} {out:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), after, "{before:?}");
        assert_eq!(warnings(dir.path()), native, "{before:?}");
    }
}

#[test]
fn the_reproducer_composes_to_the_canonical_layout() {
    let dir = project();
    let path = dir.path().join("example.rb");
    fs::write(&path, MISMATCHED[0].0).unwrap();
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
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "if true\n  if true\n    1\n  end\nend\n"
    );
    if let Some(native) = warnings(dir.path()) {
        assert_eq!(native, "");
    }
}
