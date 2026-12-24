//! selectors, atomic byte safety, runtime observations and composition.
use crate::support::cli::project;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
const PARAMS: &str = "Style/SingleLineBlockParams";
const DO_END: &str = "Style/SingleLineDoEndBlock";
const CHAIN: &str = "Style/MultilineBlockChain";
const ONLY: &str =
    "Style/SingleLineBlockParams,Style/SingleLineDoEndBlock,Style/MultilineBlockChain";
const CASES: [(&str, &str, &str); 3] = [
    (
        PARAMS,
        "xs.reduce { |memo, item| memo + item }\n",
        "xs.reduce { |acc, elem| acc + elem }\n",
    ),
    (DO_END, "foo do bar end\n", "foo do\n bar \nend\n"),
    (
        CHAIN,
        "foo do\n  bar\nend.map { it }\n",
        "foo do\n  bar\nend.map { it }\n",
    ),
];
fn cli(dir: &Path, args: &[&str]) -> Output {
    crate::support::cli::command()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}
fn unchanged(dir: &Path, source: &[u8], args: &[&str], status: i32) {
    let path = dir.join("x.rb");
    fs::write(&path, source).unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    let out = cli(dir, args);
    assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
    assert_eq!(fs::read(&path).unwrap(), source);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
}
#[test]
fn default_opt_in_only_except_and_config_precedence() {
    let dir = project();
    for (cop, before, after) in CASES {
        unchanged(dir.path(), before.as_bytes(), &["--only", cop, "x.rb"], 1);
        let default = cli(dir.path(), &["x.rb"]);
        assert_eq!(
            String::from_utf8_lossy(&default.stdout).contains(cop),
            cop != PARAMS,
            "{default:?}"
        );
        unchanged(
            dir.path(),
            before.as_bytes(),
            &[
                "--only",
                cop,
                "--except",
                cop,
                "--fix",
                "--fix-passes",
                "1",
                "x.rb",
            ],
            0,
        );
        for (config, args, expected) in [
            (
                "[cops.Style]\nenabled=false\n".into(),
                vec!["--fix", "--fix-passes", "1", "x.rb"],
                before,
            ),
            (
                format!("[cops.\"{cop}\"]\nenabled=false\n"),
                vec!["--only", cop, "--fix", "--fix-passes", "1", "x.rb"],
                after,
            ),
            (
                format!("[cops.Style]\nenabled=false\n[cops.\"{cop}\"]\nenabled=true\n"),
                vec!["--fix", "--fix-passes", "1", "x.rb"],
                after,
            ),
        ] {
            // `{ it }` opens and closes on one line: the default-on
            // Layout/MultilineBlockLayout and BlockEndNewline leave it alone
            // although the chained call starts at `foo`, as the pinned Team
            // does (rubocop-ast `BlockNode#single_line?`).
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            fs::write(dir.path().join("x.rb"), before).unwrap();
            let out = cli(dir.path(), &args);
            assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
            assert_eq!(
                fs::read_to_string(dir.path().join("x.rb")).unwrap(),
                expected,
                "{cop}"
            );
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}
#[test]
fn directives_excludes_and_noncorrectable_offenses_do_not_write() {
    let dir = project();
    for (cop, before, _) in CASES {
        for prefix in ["rustocop", "rubocop"] {
            for target in [cop, "Style", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\n{before}"),
                    format!("# {prefix}:disable-next {target}\n{before}"),
                ] {
                    unchanged(
                        dir.path(),
                        source.as_bytes(),
                        &["--only", cop, "--fix", "x.rb"],
                        0,
                    );
                }
            }
        }
        for config in [
            format!("[cops.\"{cop}\"]\nexclude=[\"x.rb\"]\n"),
            "exclude=[\"x.rb\"]\n".into(),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(
                dir.path(),
                before.as_bytes(),
                &["--only", cop, "--fix", "x.rb"],
                0,
            );
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
    unchanged(
        dir.path(),
        CASES[2].1.as_bytes(),
        &["--only", CHAIN, "--fix", "x.rb"],
        1,
    );
}
#[test]
fn disabled_interior_spans_and_inline_directives() {
    let dir = project();
    // As in RuboCop, the enabled offense's renames reach the heredoc line on
    // which the cop is disabled.
    let path = dir.path().join("x.rb");
    fs::write(
        &path,
        "xs.reduce { |memo,item| <<~TEXT }\n#{memo+item # rubocop:disable Style/SingleLineBlockParams\n}\nTEXT\n",
    )
    .unwrap();
    cli(dir.path(), &["--only", PARAMS, "--fix", "x.rb"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "xs.reduce { |acc, elem| <<~TEXT }\n#{acc+elem # rubocop:disable Style/SingleLineBlockParams\n}\nTEXT\n"
    );
    for (cop, source, status) in [
        (
            PARAMS,
            "xs.reduce { |memo,item| memo+item } # rustocop:disable Style/SingleLineBlockParams\n",
            0,
        ),
        (
            DO_END,
            "foo do bar end # rustocop:disable Style/SingleLineDoEndBlock\n",
            0,
        ),
    ] {
        unchanged(
            dir.path(),
            source.as_bytes(),
            &["--only", cop, "--fix", "x.rb"],
            status,
        );
    }
    // As in RuboCop, a directive inside the heredoc body does not hold the edit.
    fs::write(
        &path,
        "foo do <<~TEXT end\n#{1 # rubocop:disable Style/SingleLineDoEndBlock\n}\nTEXT\n",
    )
    .unwrap();
    cli(dir.path(), &["--only", DO_END, "--fix", "x.rb"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "foo do\n <<~TEXT \n#{1 # rubocop:disable Style/SingleLineDoEndBlock\n}\nTEXT\nend\n"
    );
}
#[test]
fn stdin_detection_never_write() {
    let dir = project();
    let path = dir.path().join("x.rb");
    fs::write(&path, "on disk\n").unwrap();
    for (cop, before, _) in CASES {
        let mut child = crate::support::cli::command()
            .current_dir(dir.path())
            .args(["--only", cop, "--stdin", "x.rb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(before.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains(cop));
        assert_eq!(fs::read_to_string(&path).unwrap(), "on disk\n");
    }
}
fn ruby(dir: &Path) -> Output {
    Command::new("ruby")
        .current_dir(dir)
        .arg("x.rb")
        .output()
        .unwrap()
}

#[test]
fn definition_body_and_parameter_heredocs_are_closed_scopes_at_runtime() {
    let dir = project();
    let path = dir.path().join("x.rb");
    for (inner, invoke) in [
        ("def tag(x=<<~TXT); $seen<<x; end", "tag"),
        ("def tag; $seen<< <<~TXT; end", "tag"),
        ("def tag = $seen<< <<~TXT", "tag"),
        ("class C; $seen<< <<~TXT; end", ""),
        ("module M; $seen<< <<~TXT; end", ""),
        ("class << self; $seen<< <<~TXT; end", ""),
    ] {
        let source = format!(
            "$seen=[]\ndef acc; 10; end\ndef elem; 20; end\nvalue=[1,2].reduce {{ |memo,item| {inner}; memo+item }}\n#{{acc}} #{{[0].map {{ elem }}.first}}\nTXT\n{invoke}\np [value,$seen]\n"
        );
        let after = source
            .replace("|memo,item|", "|acc, elem|")
            .replace("memo+item", "acc+elem");
        fs::write(&path, &source).unwrap();
        let before = Command::new("ruby")
            .current_dir(dir.path())
            .arg("x.rb")
            .output()
            .ok();
        if let Some(before) = &before {
            assert!(before.status.success(), "{source}: {before:?}");
            assert_eq!(before.stdout, b"[3, [\"10 20\\n\"]]\n");
        }
        let out = cli(dir.path(), &["--only", PARAMS, "--fix", "x.rb"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read(&path).unwrap(), after.as_bytes());
        if let Some(before) = before {
            let after = ruby(dir.path());
            assert_eq!(
                (after.status.code(), after.stdout, after.stderr),
                (before.status.code(), before.stdout, before.stderr)
            );
        }
    }
}

#[test]
fn selected_and_default_style_layout_composition_stabilizes_without_cycles() {
    let dir = project();
    for only in [ONLY, "Style,Layout", "defaults"] {
        for source in [
            "f = lambda do |x| x+1 end\nxs = [1,2].reduce(0) do |memo,item| memo+item end\np xs\n",
            "def target(*args, **kwargs, &block); block.call(*args, **kwargs); end\np(target(1) do |x| x+1 end)\n",
        ] {
            fs::write(dir.path().join("x.rb"), source).unwrap();
            let before = Command::new("ruby")
                .current_dir(dir.path())
                .arg("x.rb")
                .output()
                .ok();
            let mut seen = vec![source.as_bytes().to_vec()];
            let mut stable = false;
            for _ in 0..6 {
                let out = if only == "defaults" {
                    cli(
                        dir.path(),
                        &["--except", "Lint,Naming,Security", "--fix", "x.rb"],
                    )
                } else {
                    cli(dir.path(), &["--only", only, "--fix", "x.rb"])
                };
                assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
                let bytes = fs::read(dir.path().join("x.rb")).unwrap();
                if bytes == *seen.last().unwrap() {
                    stable = true;
                    break;
                }
                assert!(!seen.contains(&bytes), "correction cycle: {seen:?}");
                seen.push(bytes);
            }
            assert!(stable, "{only}: {seen:?}");
            if let Some(before) = before {
                let after = ruby(dir.path());
                assert!(before.status.success(), "{before:?}");
                assert_eq!(
                    (after.status.code(), after.stdout, after.stderr),
                    (before.status.code(), before.stdout, before.stderr)
                );
            }
        }
    }
}
