//! controlled local path semantics, correction composition and no-write.
use crate::support::cli::project;
use std::{fs, path::Path};

fn fix(dir: &Path, cop: &str, path: &str, status: i32) {
    let out = crate::support::cli::command()
        .current_dir(dir)
        .args(["--only", cop, "--fix", path])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(status), "{out:?}");
}
#[test]
fn clean_error_and_disabled_files_do_not_write() {
    let dir = project();
    for (cop, source, status) in [
        ("Style/NestedFileDirname", b"File.dirname(path, 2)\n".as_slice(), 0),
        ("Style/ExpandPathArguments", b"File.expand_path(\n".as_slice(), 1),
        ("Style/RedundantCurrentDirectoryInPath", b"require_relative('./feature') # rustocop:disable Style/RedundantCurrentDirectoryInPath\n".as_slice(), 0),
    ] {
        let path = dir.path().join("a.rb");
        fs::write(&path, source).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fix(dir.path(), cop, "a.rb", status);
        assert_eq!(fs::read(&path).unwrap(), source);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    }
}

#[test]
fn corrections_keep_the_bytes_of_a_legacy_encoding() {
    let dir = project();
    let path = dir.path().join("a.rb");
    fs::write(
        &path,
        b"# encoding: ISO-8859-1\nrequire_relative './caf\xe9'\n",
    )
    .unwrap();
    fix(
        dir.path(),
        "Style/RedundantCurrentDirectoryInPath",
        "a.rb",
        0,
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        b"# encoding: ISO-8859-1\nrequire_relative 'caf\xe9'\n"
    );
}
