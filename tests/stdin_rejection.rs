//! Test-only stdin protocol controls; no sleeps or scheduler-dependent pipe races.
use crate::support::stdin;

use std::{
    fs,
    io::{self, ErrorKind, Write},
    process::Stdio,
};

struct ErrorWriter(ErrorKind);
impl Write for ErrorWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(self.0.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn successful_writes_deliver_all_bytes_in_both_modes() {
    for early_error in [false, true] {
        let mut bytes = Vec::new();
        stdin::write_stdin(&mut bytes, b"binding.pry\n", early_error).unwrap();
        assert_eq!(bytes, b"binding.pry\n");
    }
}

#[test]
fn broken_pipe_is_allowed_only_for_an_expected_early_error() {
    assert_eq!(
        stdin::write_stdin(ErrorWriter(ErrorKind::BrokenPipe), b"input", false)
            .unwrap_err()
            .kind(),
        ErrorKind::BrokenPipe
    );
    stdin::write_stdin(ErrorWriter(ErrorKind::BrokenPipe), b"input", true).unwrap();
}

#[test]
fn other_write_errors_are_never_allowed() {
    for early_error in [false, true] {
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::WriteZero,
            ErrorKind::Other,
        ] {
            assert_eq!(
                stdin::write_stdin(ErrorWriter(kind), b"input", early_error)
                    .unwrap_err()
                    .kind(),
                kind
            );
        }
    }
}

/// Larger than any Linux pipe buffer (the unprivileged maximum is 1 MiB), so a
/// writer to a child that never reads must block until the child exits and then
/// hit a broken pipe: the scheduling race is forced the same way on every run.
const LARGE: usize = 8 << 20;

fn large_source() -> Vec<u8> {
    b"# padding comment line\n".repeat(LARGE / 23 + 1)
}

fn spawn_stdin_run(dir: &std::path::Path, args: &[&str]) -> std::process::Child {
    crate::support::cli::command()
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn large_input_to_a_valid_stdin_run_is_read_completely_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    let mut source = large_source();
    source.extend_from_slice(b"binding.pry\n");
    let line = source.iter().filter(|&&b| b == b'\n').count();
    for expect_early_error in [false, true] {
        let mut child =
            spawn_stdin_run(dir.path(), &["--only", "Lint/Debugger", "--stdin", "x.rb"]);
        stdin::write_stdin(child.stdin.take().unwrap(), &source, expect_early_error).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        // The offense on the final line proves every byte was delivered and read.
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(&format!("x.rb:{line}:1:")),
            "{output:?}"
        );
        assert!(!dir.path().join("x.rb").exists());
    }
}
