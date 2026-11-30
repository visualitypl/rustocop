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

/// A temporary project root: a `.git` marker and a `rustocop.toml` with
/// [`TEST_CONFIG`].
pub fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join("rustocop.toml"), TEST_CONFIG).unwrap();
    dir
}

/// A [`project`] with an empty `lib` directory.
pub fn project_with_lib() -> tempfile::TempDir {
    let dir = project();
    fs::create_dir(dir.path().join("lib")).unwrap();
    dir
}

/// Run rustocop in `root` with `args`, stdin inherited.
pub fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

/// The number of text-format offenses `out` reports for `cop`.
pub fn count(out: &Output, cop: &str) -> usize {
    String::from_utf8_lossy(&out.stdout)
        .matches(&format!("({cop})"))
        .count()
}
