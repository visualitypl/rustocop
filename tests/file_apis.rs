//! real CLI contracts and controlled, local filesystem semantics.
use crate::support::cli::project_with_lib;
use std::{fs, path::Path, process::Output};

const CASES: &[(&str, &str, &str)] = &[
    (
        "Style/NestedFileDirname",
        "File.dirname(File.dirname(path))\n",
        "File.dirname(path, 2)\n",
    ),
    (
        "Style/ExpandPathArguments",
        "File.expand_path(\"..\", __FILE__)\n",
        "File.expand_path(__dir__)\n",
    ),
    (
        "Style/RedundantCurrentDirectoryInPath",
        "require_relative \"./feature\"\n",
        "require_relative \"feature\"\n",
    ),
    (
        "Style/FileTouch",
        "File.open(\"file\", \"a\") {}\n",
        "File.open(\"file\", \"a\") {}\n",
    ),
    (
        "Style/FileWrite",
        "File.open(\"file\", \"w\") { |f| f.write(\"data\") }\n",
        "File.write(\"file\", \"data\")\n",
    ),
    (
        "Style/YAMLFileRead",
        "YAML.safe_load(File.read(File::NULL))\n",
        "YAML.safe_load_file(File::NULL)\n",
    ),
    ("Style/FileNull", "\"/dev/null\"\n", "\"/dev/null\"\n"),
    (
        "Style/FileOpen",
        "File.open(\"file\")\n",
        "File.open(\"file\")\n",
    ),
    (
        "Style/FileRead",
        "File.open(\"file\", &:read)\n",
        "File.read(\"file\")\n",
    ),
    (
        "Style/Dir",
        "File.expand_path(File.dirname(__FILE__))\n",
        "__dir__\n",
    ),
    (
        "Style/DirEmpty",
        "Dir.children(\".\").empty?\n",
        "Dir.empty?(\".\")\n",
    ),
    (
        "Style/FileEmpty",
        "File.size(\"path/to/file\") == 0\n",
        "File.size(\"path/to/file\") == 0\n",
    ),
];
fn cli(cwd: &Path, args: &[&str], status: i32) -> Output {
    let output = crate::support::cli::command()
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{args:?}: {output:?}");
    output
}

#[test]
fn directives_excludes_and_disabled_spans_preserve_bytes() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    for (cop, before, _) in CASES {
        for prefix in ["rubocop", "rustocop"] {
            for target in [*cop, "Style", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\n{before}"),
                    format!("{} # {prefix}:disable {target}\n", before.trim_end()),
                    format!("# {prefix}:disable-next {target}\n{before}"),
                ] {
                    fs::write(&path, &source).unwrap();
                    cli(dir.path(), &["--only", cop, "--fix", "lib/a.rb"], 0);
                    assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
                }
            }
        }
        fs::write(&path, before).unwrap();
        for config in [
            "exclude = [\"lib/a.rb\"]\n".to_string(),
            format!("[cops.\"{cop}\"]\nexclude = [\"lib/a.rb\"]\n"),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            cli(
                &dir.path().join("lib"),
                &["--only", cop, "--fix", "a.rb"],
                0,
            );
            assert_eq!(fs::read(&path).unwrap(), before.as_bytes());
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
    let source = "Dir.\n children(path).empty? # rubocop:disable Style/DirEmpty\n";
    fs::write(&path, source).unwrap();
    cli(
        dir.path(),
        &["--only", "Style/DirEmpty", "--fix", "lib/a.rb"],
        0,
    );
    assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
}

#[test]
fn legacy_encoding_path_bytes_are_reported_but_not_lossily_rewritten() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    let bytes =
        b"# encoding: ISO-8859-1\r\nDir.children(\"caf\xe9\").empty?\r\n__END__\r\nraw\xff\r\n";
    fs::write(&path, bytes).unwrap();
    let output = cli(
        dir.path(),
        &["--only", "Style/DirEmpty", "--fix", "lib/a.rb"],
        1,
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("lib/a.rb:2:1:"));
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn mixed_style_and_layout_fixes_stabilize_in_bounded_explicit_passes() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    fs::write(
        &path,
        "def f\n  return (Dir.children('.').empty?);  \nend\n",
    )
    .unwrap();
    let only = "Style/DirEmpty,Style/StringLiterals,Style/RedundantReturn,Style/RedundantParentheses,Style/Semicolon,Layout";
    // Deliberate single-pass overlap deferrals, never an automatic fix loop.
    for _ in 0..4 {
        let output = crate::support::cli::command()
            .current_dir(dir.path())
            .args(["--only", only, "--fix", "lib/a.rb"])
            .output()
            .unwrap();
        assert_ne!(output.status.code(), Some(2), "{output:?}");
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "def f\n  Dir.empty?(\".\")\nend\n"
    );
    cli(dir.path(), &["--only", only, "--fix", "lib/a.rb"], 0);
}
