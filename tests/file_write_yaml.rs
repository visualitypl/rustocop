//! only controlled temporary Ruby/file/YAML fixtures are executed.
use crate::support::cli::project;
use std::{fs, path::Path, process::Command};

fn fix(dir: &Path, cop: &str, status: i32) {
    let output = crate::support::cli::command()
        .current_dir(dir)
        .args(["--only", cop, "--fix", "a.rb"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
}
fn ruby(dir: &Path) -> std::process::Output {
    let output = Command::new("ruby")
        .current_dir(dir)
        .arg("a.rb")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}
fn has_ruby() -> bool {
    Command::new("ruby").arg("--version").output().is_ok()
}
fn unchanged(dir: &Path, cop: &str, source: &[u8], status: i32) {
    fs::write(dir.join("a.rb"), source).unwrap();
    let mtime = fs::metadata(dir.join("a.rb")).unwrap().modified().unwrap();
    fix(dir, cop, status);
    assert_eq!(fs::read(dir.join("a.rb")).unwrap(), source);
    assert_eq!(
        fs::metadata(dir.join("a.rb")).unwrap().modified().unwrap(),
        mtime
    );
}

#[test]
fn touch_never_changes_timestamps_contents_or_return_values() {
    if !has_ruby() {
        return;
    }
    let dir = project();
    let source = "p File.open('file', 'a') {}; p File.binread('file'); p File.mtime('file').to_i\n";
    fs::write(dir.path().join("file"), "old").unwrap();
    fs::write(dir.path().join("a.rb"), source).unwrap();
    let before = ruby(dir.path());
    let mtime = fs::metadata(dir.path().join("file"))
        .unwrap()
        .modified()
        .unwrap();
    unchanged(dir.path(), "Style/FileTouch", source.as_bytes(), 1);
    assert_eq!(before.stdout, ruby(dir.path()).stdout);
    assert_eq!(
        fs::metadata(dir.path().join("file"))
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
}

#[test]
fn yaml_corrections_preserve_defaults_and_keywords() {
    if !has_ruby() {
        return;
    }
    let dir = project();
    for method in ["load", "safe_load", "parse"] {
        for options in [
            "",
            ", fallback: 'empty'",
            ", filename: 'custom', aliases: true",
        ] {
            if method == "parse" && !options.is_empty() {
                continue;
            }
            let source =
                format!("require 'yaml'\np YAML.{method}(File.read(File::NULL){options})\n");
            fs::write(dir.path().join("a.rb"), &source).unwrap();
            let before = ruby(dir.path());
            if options.is_empty() {
                assert_eq!(
                    before.stdout,
                    if method == "parse" {
                        b"false\n".as_slice()
                    } else {
                        b"nil\n"
                    }
                );
            }
            fix(dir.path(), "Style/YAMLFileRead", 0);
            assert_eq!(
                fs::read_to_string(dir.path().join("a.rb")).unwrap(),
                source.replace(
                    &format!("{method}(File.read(File::NULL){options})"),
                    &format!("{method}_file(File::NULL{options})")
                )
            );
            let after = ruby(dir.path());
            assert_eq!(before.stdout, after.stdout);
            assert_eq!(before.stderr, after.stderr);
        }
    }
}

#[test]
fn local_write_object_conversion_occurs_after_truncation_and_closes_on_error() {
    if !has_ruby() {
        return;
    }
    let dir = project();
    for conversion in ["'data'", "raise 'stop'"] {
        let source = format!(
            "$events = []\ncontent = Object.new\ndef content.to_s; $events << File.binread('file').bytes; {conversion}; end\nbefore = Dir.children('/proc/self/fd').size if File.directory?('/proc/self/fd')\nbegin\n p File.open('file', 'w') {{ |f| f.write(content) }}\nrescue => e; p [e.class.name, e.message]; end\np $events\np(Dir.children('/proc/self/fd').size == before) if before\n"
        );
        fs::write(dir.path().join("a.rb"), &source).unwrap();
        fs::write(dir.path().join("file"), "old").unwrap();
        let before = ruby(dir.path());
        assert!(String::from_utf8_lossy(&before.stdout).contains("[[]]"));
        fix(dir.path(), "Style/FileWrite", 0);
        assert!(
            fs::read_to_string(dir.path().join("a.rb"))
                .unwrap()
                .contains("File.write('file', content)")
        );
        fs::write(dir.path().join("file"), "old").unwrap();
        let after = ruby(dir.path());
        assert_eq!(before.stdout, after.stdout);
        assert_eq!(before.stderr, after.stderr);
    }
}

#[test]
fn mixed_safe_cops_and_existing_style_layout_rules_stabilize_in_four_explicit_passes() {
    let dir = project();
    let source = "require 'yaml'\ndef write_file\n  return (File.open('file', 'wb') { |f| f.write('data') });  \nend\ndef load_yaml\n  return (YAML.load(File.read(File::NULL)));  \nend\n";
    fs::write(dir.path().join("a.rb"), source).unwrap();
    let only = "Style/FileWrite,Style/YAMLFileRead,Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/RedundantParentheses,Style/Semicolon,Style/SignalException,Layout";
    for _ in 0..4 {
        let out = crate::support::cli::command()
            .current_dir(dir.path())
            .args(["--only", only, "--fix", "a.rb"])
            .output()
            .unwrap();
        assert_ne!(out.status.code(), Some(2), "{out:?}");
    }
    let expected = "require \"yaml\"\ndef write_file\n  File.binwrite(\"file\", \"data\")\nend\n\ndef load_yaml\n  YAML.load_file(File::NULL)\nend\n";
    assert_eq!(
        fs::read_to_string(dir.path().join("a.rb")).unwrap(),
        expected
    );
    let mtime = fs::metadata(dir.path().join("a.rb"))
        .unwrap()
        .modified()
        .unwrap();
    fix(dir.path(), only, 0);
    assert_eq!(
        fs::metadata(dir.path().join("a.rb"))
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
}
