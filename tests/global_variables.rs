//! selectors/no-write policy and controlled regexp-state observations.
use crate::support::cli::project_with_lib;
use std::{fs, path::Path, process::Output};
const COPS: [&str; 3] = [
    "Style/GlobalVars",
    "Style/SpecialGlobalVars",
    "Style/PerlBackrefs",
];
const ALL: &str = "Style/GlobalVars,Style/SpecialGlobalVars,Style/PerlBackrefs";
fn run(dir: &Path, args: &[&str], status: i32, counts: [usize; 3]) -> Output {
    let out = crate::support::cli::command()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    for (cop, count) in COPS.into_iter().zip(counts) {
        assert_eq!(
            text.lines().filter(|line| line.contains(cop)).count(),
            count,
            "{args:?}: {text}"
        );
    }
    out
}
#[test]
fn defaults_only_except_config_and_lint_without_fix_never_write() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    let source = "/(a)/ =~ \"a\"\n$custom = 1\nputs $:\nputs $1\n";
    fs::write(&path, source).unwrap();
    run(dir.path(), &["lib/a.rb"], 1, [1, 1, 1]);
    for (index, cop) in COPS.into_iter().enumerate() {
        let mut only = [0; 3];
        only[index] = 1;
        let mut except = [1; 3];
        except[index] = 0;
        run(dir.path(), &["--only", cop, "lib/a.rb"], 1, only);
        run(dir.path(), &["--except", cop, "lib/a.rb"], 1, except);
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!("[cops.\"{cop}\"]\nenabled = false\n")),
        )
        .unwrap();
        run(dir.path(), &["lib/a.rb"], 1, except);
        run(dir.path(), &["--only", cop, "lib/a.rb"], 1, only);
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!(
                "[cops.Style]\nenabled = false\n[cops.\"{cop}\"]\nenabled = true\n"
            )),
        )
        .unwrap();
        run(dir.path(), &["lib/a.rb"], 1, only);
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
    fs::write(
        dir.path().join("rustocop.toml"),
        crate::support::cli::with_test_config("[cops.Style]\nenabled = false\n"),
    )
    .unwrap();
    run(dir.path(), &["lib/a.rb"], 0, [0; 3]);
    run(dir.path(), &["--only", ALL, "lib/a.rb"], 1, [1; 3]);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    run(
        dir.path(),
        &["--only", ALL, "--except", ALL, "--fix", "lib/a.rb"],
        0,
        [0; 3],
    );
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
}
#[test]
fn directives_and_config_relative_excludes_suppress_findings_and_writes() {
    let dir = project_with_lib();
    let path = dir.path().join("lib/a.rb");
    for (cop, code) in COPS.into_iter().zip(["$custom = 1", "puts $$", "puts $1"]) {
        for prefix in ["rustocop", "rubocop"] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::TEST_CONFIG,
            )
            .unwrap();
            for source in [
                format!("# {prefix}:disable {cop}\n{code}\n"),
                format!("{code} # {prefix}:disable {cop}\n"),
                format!("# {prefix}:disable-next {cop}\n{code}\n"),
            ] {
                fs::write(&path, &source).unwrap();
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                run(dir.path(), &["--only", cop, "--fix", "lib/a.rb"], 0, [0; 3]);
                assert_eq!(fs::read_to_string(&path).unwrap(), source);
                assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
            }
        }
        for config in [
            format!("[cops.\"{cop}\"]\nexclude = ['lib/**']\n"),
            "exclude = ['lib/**']\n".into(),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            fs::write(&path, code).unwrap();
            run(
                &dir.path().join("lib"),
                &["--only", cop, "--fix", "a.rb"],
                0,
                [0; 3],
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), code);
        }
    }
}
