//! The rustocop binary, run in a throwaway project.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// The settings the tests were written with, before rustocop took
/// RuboCop's defaults: double quotes, the pending cops on, and
/// Style/Documentation and Style/FrozenStringLiteralComment off. `cli`
/// tests the defaults themselves.
pub const TEST_CONFIG: &str = "new_cops = \"enable\"\n\
     \n[cops.\"Style/Documentation\"]\nenabled = false\n\
     \n[cops.\"Style/FrozenStringLiteralComment\"]\nenabled = false\n\
     \n[cops.\"Style/StringLiterals\"]\nenforced_style = \"double_quotes\"\n\
     \n[cops.\"Style/StringLiteralsInInterpolation\"]\nenforced_style = \"double_quotes\"\n";

/// `config` on top of [`TEST_CONFIG`], whose keys and tables it overrides.
/// A `config` that is not TOML is returned as it is.
pub fn with_test_config(config: impl AsRef<str>) -> String {
    fn merge(base: &mut toml::Table, own: toml::Table) {
        for (key, value) in own {
            match (base.get_mut(&key), value) {
                (Some(toml::Value::Table(base)), toml::Value::Table(own)) => merge(base, own),
                (_, value) => {
                    base.insert(key, value);
                }
            }
        }
    }
    let config = config.as_ref();
    let Ok(own) = toml::from_str::<toml::Table>(config) else {
        return config.to_owned();
    };
    let mut base: toml::Table = toml::from_str(TEST_CONFIG).unwrap();
    merge(&mut base, own);
    toml::to_string(&base).unwrap()
}

/// A temporary folder that is not hidden. In one that is, such as the
/// default `.tmpXXXXXX`, RuboCop takes every Ruby file, whatever the
/// excludes, and rustocop does too.
pub fn tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("project")
        .tempdir()
        .unwrap()
}

/// A temporary project root: a `.git` marker and a `rustocop.toml` with
/// [`TEST_CONFIG`].
pub fn project() -> tempfile::TempDir {
    let dir = tempdir();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join("rustocop.toml"), TEST_CONFIG).unwrap();
    dir
}

/// A temporary project root with a `.git` marker and only `files`, and so
/// RuboCop's defaults unless they hold a config.
pub fn bare_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempdir();
    fs::create_dir(tmp.path().join(".git")).unwrap();
    for (name, source) in files {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    tmp
}

/// A [`project`] with an empty `lib` directory.
pub fn project_with_lib() -> tempfile::TempDir {
    let dir = project();
    fs::create_dir(dir.path().join("lib")).unwrap();
    dir
}

/// The rustocop binary with `--force-exclusion`: the config's excludes
/// apply to the files a test names and to `--stdin`, as they do to a
/// folder's files and as editors run RuboCop, and of the files named only
/// the Ruby files are linted. Without it, rustocop lints a file that is
/// named, excluded or not and whatever its name, as RuboCop does.
pub fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustocop"));
    command.arg("--force-exclusion");
    command
}

/// Run rustocop in `root` with `args`, stdin inherited.
pub fn run(root: &Path, args: &[&str]) -> Output {
    let mut command = command();
    keep_read_only(&mut command, root);
    command.current_dir(root).args(args).output().unwrap()
}

/// Root may write a read-only file. When this is root and `root` holds one,
/// run `command` as a user that may not.
pub fn keep_read_only(command: &mut Command, root: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::{
            fs::{MetadataExt, PermissionsExt},
            process::CommandExt,
        };
        fn holds_read_only(dir: &Path) -> bool {
            fs::read_dir(dir).unwrap().flatten().any(|entry| {
                let file = entry.metadata().unwrap();
                file.is_dir() && holds_read_only(&entry.path())
                    || file.is_file() && file.mode() & 0o222 == 0
            })
        }
        if fs::metadata(root).unwrap().uid() == 0 && holds_read_only(root) {
            fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
            command.uid(65534).gid(65534);
        }
    }
    #[cfg(not(unix))]
    let _ = (command, root);
}

/// [`run`] without `--force-exclusion`, which takes only the Ruby files
/// named: a file such as `view.erb` or `Gemfile.lock` is linted when named.
pub fn run_unforced(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

/// `args` with `cops` joined to their `--except`, or in one of its own: of
/// two, only the last counts.
pub fn also_except(args: &[&str], cops: &str) -> Vec<String> {
    let mut args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    match args.iter().position(|arg| arg == "--except") {
        Some(index) => args[index + 1].push_str(&format!(",{cops}")),
        None => args.extend(["--except".to_owned(), cops.to_owned()]),
    }
    args
}

/// The number of text-format offenses `out` reports for `cop`.
pub fn count(out: &Output, cop: &str) -> usize {
    String::from_utf8_lossy(&out.stdout)
        .matches(&format!("({cop})"))
        .count()
}
