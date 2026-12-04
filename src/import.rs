//! `--import-rubocop-config`: a `rustocop.toml` from a project's
//! `.rubocop.yml`.
//!
//! A `rustocop.toml` says less than a `.rubocop.yml`: the paths to skip,
//! the Ruby version, whether a cop or department is on, the paths a cop
//! skips or checks, and the settings that a cop declares (`Cop::settings`), such as
//! the `max` of `Layout/LineLength`. The import carries those over and lists
//! every other setting, so that none is dropped silently.

use std::{collections::BTreeMap, fmt::Write as _, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use yaml_rust2::{Yaml, YamlLoader};

use crate::{
    cops::{
        Registry,
        settings::{Kind, Setting},
    },
    offense::Department,
};

/// The file an import reads.
// The current directory only; RuboCop also looks in parent
// directories and in `.config/`.
pub const RUBOCOP_FILE_NAME: &str = ".rubocop.yml";

/// How deep `inherit_from` can nest. A file that inherits from itself ends
/// here.
const INHERIT_DEPTH: usize = 10;

/// The settings of a RuboCop config, by section (`AllCops`, a department or
/// a cop) and key.
type Sections = BTreeMap<String, BTreeMap<String, Yaml>>;

/// What an import gives.
#[derive(Default)]
pub struct Import {
    /// The text of the `rustocop.toml`; empty when nothing carries over.
    pub toml: String,
    /// The files read, an inherited file before the one that names it.
    pub files: Vec<String>,
    /// The settings that a `rustocop.toml` cannot say, one line each.
    pub dropped: Vec<String>,
    /// Whether the config inherits from a gem or a URL. Those are not read,
    /// so what the config leaves unsaid is not known to be RuboCop's default.
    base_unread: bool,
    /// The plugins that `plugins` and `require` load of those rustocop has
    /// cops of.
    plugins: Vec<String>,
}

/// Import the RuboCop config at `path` and the files it inherits from.
pub fn import(path: &Path, registry: &Registry) -> Result<Import> {
    let mut import = Import::default();
    let mut sections = load(path, 0, &mut import)?;
    // The cops of the plugins the config loads are known too.
    let with_plugins;
    let registry = if import.plugins.is_empty() {
        registry
    } else {
        with_plugins = Registry::with_plugins(&import.plugins);
        &with_plugins
    };
    let mut settings = String::new();
    let mut unknown = Vec::new();
    // `AllCops: NewCops`, once read: whether pending cops run. Without the
    // key they do not, unless an unread base may say otherwise.
    let mut new_cops = (!import.base_unread).then_some(false);
    // `AllCops` first: its keys are top-level ones, which TOML wants before
    // the tables.
    let all_cops = sections.remove_entry("AllCops");
    for (name, section) in all_cops.into_iter().chain(sections) {
        let top = name == "AllCops";
        let cop = registry.has_cop(&name);
        // A plugin's department is one only when the config loads it.
        let department = Department::parse(&name)
            .filter(|d| d.plugin().is_none_or(|p| registry.plugins().contains(&p)));
        if !top && !cop && department.is_none() {
            unknown.push(name);
            continue;
        }
        let (mut lines, mut dropped) = (String::new(), Vec::new());
        let declared = registry.cop(&name).map_or(&[][..], |cop| cop.settings());
        for (key, value) in section {
            if let Some(setting) = declared.iter().find(|s| s.is_rubocop_key(&key)) {
                carry_over(setting, key, value, &mut lines, &mut dropped);
                continue;
            }
            match (key.as_str(), value) {
                ("Enabled", Yaml::Boolean(on)) if !top => {
                    let _ = writeln!(lines, "enabled = {on}");
                }
                ("NewCops", Yaml::String(value))
                    if top && matches!(value.as_str(), "enable" | "disable" | "pending") =>
                {
                    let on = value == "enable";
                    new_cops = Some(on);
                    let value = if on { "enable" } else { "disable" };
                    let _ = writeln!(lines, "new_cops = \"{value}\"");
                }
                // A cop that RuboCop has pending follows `new_cops`; another
                // one that the config makes pending runs as `NewCops` says.
                ("Enabled", Yaml::String(value))
                    if cop && value == "pending" && crate::cops::policy::pending(&name) => {}
                ("Enabled", Yaml::String(value))
                    if cop && value == "pending" && new_cops.is_some() =>
                {
                    let on = new_cops.unwrap_or_default();
                    let _ = writeln!(lines, "enabled = {on}");
                }
                // `AutoCorrect: contextual` corrects on the command line.
                ("AutoCorrect", Yaml::Boolean(true)) if cop => {}
                ("AutoCorrect", Yaml::String(value))
                    if cop && matches!(value.as_str(), "always" | "contextual") => {}
                ("AutoCorrect", Yaml::Boolean(false)) if cop => {
                    let _ = writeln!(lines, "autocorrect = false");
                }
                ("AutoCorrect", Yaml::String(value)) if cop && value == "disabled" => {
                    let _ = writeln!(lines, "autocorrect = false");
                }
                // A department takes no `exclude` or `include`.
                ("Include", Yaml::Array(patterns)) if cop => {
                    let mut kept = String::new();
                    let mut all = true;
                    for pattern in patterns {
                        let pattern = pattern.into_string().unwrap_or_default();
                        let glob = pattern.trim_start_matches("./");
                        if glob.starts_with('/') || globset::Glob::new(glob).is_err() {
                            all = false;
                        } else {
                            let _ = writeln!(kept, "  {},", toml::Value::String(glob.into()));
                        }
                    }
                    // A partial list would check fewer files than RuboCop.
                    if all {
                        let _ = write!(lines, "include = [\n{kept}]\n");
                    } else {
                        dropped.push(key);
                    }
                }
                ("Exclude", Yaml::Array(patterns)) if top || cop => {
                    let mut kept = String::new();
                    for pattern in patterns {
                        let pattern = pattern.into_string().unwrap_or_default();
                        let glob = pattern.trim_start_matches("./");
                        // Paths are matched relative to the config file, so
                        // an absolute pattern matches nothing, and neither
                        // does a regexp, which YAML gives as `/.../`.
                        if glob.starts_with('/') || globset::Glob::new(glob).is_err() {
                            dropped.push(format!("Exclude `{pattern}`"));
                        } else {
                            let _ = writeln!(kept, "  {},", toml::Value::String(glob.into()));
                        }
                    }
                    if !kept.is_empty() {
                        let _ = write!(lines, "exclude = [\n{kept}]\n");
                    }
                }
                ("ActiveSupportExtensionsEnabled", Yaml::Boolean(on)) if top => {
                    let _ = writeln!(lines, "active_support_extensions = {on}");
                }
                ("StringLiteralsFrozenByDefault", Yaml::Boolean(on)) if top => {
                    let _ = writeln!(lines, "string_literals_frozen_by_default = {on}");
                }
                // A version that RuboCop knows, which `ruby_version` takes.
                ("TargetRubyVersion", value) if top && let Some(version) = known_ruby(&value) => {
                    let _ = writeln!(lines, "ruby_version = \"{version:?}\"");
                }
                _ => dropped.push(key),
            }
        }
        if !lines.is_empty() {
            if !top {
                let _ = writeln!(settings, "\n[cops.\"{name}\"]");
            }
            settings.push_str(&lines);
        }
        if !dropped.is_empty() {
            import
                .dropped
                .push(format!("{name}: {}", dropped.join(", ")));
        }
    }
    if !unknown.is_empty() {
        import.dropped.push(format!(
            "not rustocop cops or departments: {}",
            unknown.join(", ")
        ));
    }
    if !import.plugins.is_empty() {
        let quoted: Vec<_> = import.plugins.iter().map(|p| format!("{p:?}")).collect();
        settings.insert_str(0, &format!("plugins = [{}]\n", quoted.join(", ")));
    }
    if !settings.is_empty() {
        import.toml = format!(
            "# Written by `rustocop --import-rubocop-config` from {}.\n{settings}",
            import.files.join(" and ")
        );
    }
    Ok(import)
}

/// Write `value`, which a `.rubocop.yml` gives the parameter `key` of a cop,
/// as the cop's `setting` in a `rustocop.toml`. What the setting cannot say
/// goes to `dropped`.
fn carry_over(
    setting: &Setting,
    key: String,
    value: Yaml,
    lines: &mut String,
    dropped: &mut Vec<String>,
) {
    let name = setting.name;
    match (setting.kind, value) {
        (Kind::Count, Yaml::Integer(count)) if count > 0 => {
            let _ = writeln!(lines, "{name} = {count}");
        }
        (Kind::Size, Yaml::Integer(size)) if size >= 0 => {
            let _ = writeln!(lines, "{name} = {size}");
        }
        (Kind::Choice(choices), Yaml::String(choice)) if choices.contains(&choice.as_str()) => {
            let _ = writeln!(lines, "{name} = \"{choice}\"");
        }
        (Kind::Choices(choices), Yaml::String(choice)) if choices.contains(&choice.as_str()) => {
            let _ = writeln!(lines, "{name} = \"{choice}\"");
        }
        (Kind::Choices(choices), Yaml::Array(entries))
            if !entries.is_empty()
                && entries
                    .iter()
                    .all(|e| e.as_str().is_some_and(|c| choices.contains(&c))) =>
        {
            let quoted: Vec<_> = entries
                .iter()
                .filter_map(|e| e.as_str())
                .map(|c| format!("\"{c}\""))
                .collect();
            let _ = writeln!(lines, "{name} = [{}]", quoted.join(", "));
        }
        (Kind::Delimiters(keys), Yaml::Hash(table))
            if !table.is_empty()
                && table.iter().all(|(key, value)| {
                    key.as_str().is_some_and(|k| keys.contains(&k))
                        && value.as_str().is_some_and(|v| v.is_ascii() && v.len() == 2)
                }) =>
        {
            let pairs: Vec<_> = table
                .iter()
                .filter_map(|(key, value)| Some((key.as_str()?, value.as_str()?)))
                .map(|(key, value)| {
                    format!(
                        "{} = {}",
                        toml::Value::String(key.into()),
                        toml::Value::String(value.into())
                    )
                })
                .collect();
            let _ = writeln!(lines, "{name} = {{ {} }}", pairs.join(", "));
        }
        (Kind::Table, Yaml::Hash(table))
            if table.iter().all(|(key, value)| {
                key.as_str().is_some() && (value.as_str().is_some() || value.is_null())
            }) =>
        {
            let pairs: Vec<_> = table
                .iter()
                .filter_map(|(key, value)| {
                    let value = value.as_str().map_or_else(
                        || "false".to_owned(),
                        |v| toml::Value::String(v.into()).to_string(),
                    );
                    Some(format!(
                        "{} = {value}",
                        toml::Value::String(key.as_str()?.into())
                    ))
                })
                .collect();
            let _ = writeln!(lines, "{name} = {{ {} }}", pairs.join(", "));
        }
        (Kind::Groups, Yaml::Array(entries)) if entries.iter().all(|e| e.as_str().is_some()) => {
            let quoted: Vec<_> = entries
                .iter()
                .filter_map(Yaml::as_str)
                .map(|e| toml::Value::String(e.into()).to_string())
                .collect();
            let _ = writeln!(lines, "{name} = [{}]", quoted.join(", "));
        }
        (Kind::Groups, Yaml::Hash(table))
            if table.iter().all(|(group, entries)| {
                group.as_str().is_some()
                    && (entries.is_null()
                        || entries.as_str().is_some()
                        || entries
                            .as_vec()
                            .is_some_and(|v| v.iter().all(|e| e.as_str().is_some())))
            }) =>
        {
            let pairs: Vec<_> = table
                .iter()
                .filter_map(|(group, entries)| {
                    let value = if entries.is_null() {
                        "false".to_owned()
                    } else if let Some(entry) = entries.as_str() {
                        toml::Value::String(entry.into()).to_string()
                    } else {
                        let quoted: Vec<_> = entries
                            .as_vec()?
                            .iter()
                            .filter_map(Yaml::as_str)
                            .map(|e| toml::Value::String(e.into()).to_string())
                            .collect();
                        format!("[{}]", quoted.join(", "))
                    };
                    Some(format!(
                        "{} = {value}",
                        toml::Value::String(group.as_str()?.into())
                    ))
                })
                .collect();
            let _ = writeln!(lines, "{name} = {{ {} }}", pairs.join(", "));
        }
        (Kind::Flag, Yaml::Boolean(flag)) => {
            let _ = writeln!(lines, "{name} = {flag}");
        }
        (Kind::Strings, Yaml::Array(entries)) if entries.iter().all(|e| e.as_str().is_some()) => {
            let mut kept = String::new();
            for entry in entries.iter().filter_map(|e| e.as_str()) {
                let _ = writeln!(kept, "  {},", toml::Value::String(entry.into()));
            }
            let _ = write!(lines, "{name} = [\n{kept}]\n");
        }
        (Kind::Pattern, Yaml::String(pattern)) => match rust_regex(&pattern) {
            Some(regex) => {
                let _ = writeln!(lines, "{name} = {}", toml::Value::String(regex));
            }
            None => dropped.push(format!("{key} `{pattern}`")),
        },
        (Kind::Patterns, Yaml::Array(patterns)) => {
            let mut kept = String::new();
            for pattern in patterns {
                let pattern = pattern.into_string().unwrap_or_default();
                match rust_regex(&pattern) {
                    Some(regex) => {
                        let _ = writeln!(kept, "  {},", toml::Value::String(regex));
                    }
                    None => dropped.push(format!("{key} `{pattern}`")),
                }
            }
            if !kept.is_empty() {
                let _ = write!(lines, "{name} = [\n{kept}]\n");
            }
        }
        _ => dropped.push(key),
    }
}

/// `pattern`, an entry of `AllowedPatterns`, as a regular expression of the
/// `regex` crate; `None` when it is not one. An entry is the source of a
/// Ruby regexp, or a regexp literal.
// The YAML parser drops the `!ruby/regexp` tag, so a literal is
// known by its slashes. The two syntaxes share what most patterns use; the
// classes `\d`, `\w` and `\s` are ASCII in Ruby and Unicode here.
fn rust_regex(pattern: &str) -> Option<String> {
    let literal = pattern
        .strip_prefix('/')
        .and_then(|rest| rest.rsplit_once('/'));
    let regex = match literal {
        Some((source, flags)) => {
            let mut prefix = String::new();
            for flag in flags.chars() {
                // Ruby's `m` lets `.` match a newline, which is `s` here.
                prefix.push_str(match flag {
                    'i' => "(?i)",
                    'x' => "(?x)",
                    'm' => "(?s)",
                    _ => return None,
                });
            }
            prefix + source
        }
        None => pattern.to_owned(),
    };
    // Ruby's `\p{Word}` is the `regex` crate's Unicode `\w`.
    let regex = regex
        .replace(r"\p{Word}", r"\w")
        .replace(r"\p{word}", r"\w")
        .replace(r"\P{Word}", r"\W")
        .replace(r"\P{word}", r"\W");
    regex::bytes::Regex::new(&regex).is_ok().then_some(regex)
}

/// The sections of the config at `path`, laid over those of the files it
/// inherits from.
fn load(path: &Path, depth: usize, import: &mut Import) -> Result<Sections> {
    if depth > INHERIT_DEPTH {
        bail!(
            "{}: `inherit_from` nests more than {INHERIT_DEPTH} files deep",
            path.display()
        );
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("could not read {}", path.display()))?;
    let documents = YamlLoader::load_from_str(&text)
        .map_err(|err| anyhow!("invalid YAML in {}: {err}", path.display()))?;
    let mut top = documents
        .into_iter()
        .next()
        .and_then(Yaml::into_hash)
        .unwrap_or_default();
    let key = |name: &str| Yaml::String(name.into());

    // `inherit_mode: merge: [Exclude]` joins the `Exclude` lists of this file
    // and the inherited ones.
    let join_excludes = top.remove(&key("inherit_mode")).is_some_and(|mode| {
        let merged = mode["merge"].as_vec();
        merged.is_some_and(|keys| keys.contains(&key("Exclude")))
    });
    let inherited = match top.remove(&key("inherit_from")) {
        Some(Yaml::Array(files)) => files,
        Some(file) => vec![file],
        None => Vec::new(),
    };
    let mut sections = Sections::new();
    for file in inherited.iter().filter_map(Yaml::as_str) {
        if file.contains("://") {
            import.dropped.push(format!("inherit_from: {file}"));
            import.base_unread = true;
            continue;
        }
        // The `Exclude` paths of an inherited file are read as
        // relative to the imported file. RuboCop reads those of a
        // `.rubocop*.yml` in another directory as relative to that directory.
        let parent = load(&path.with_file_name(file), depth + 1, import)?;
        merge(&mut sections, parent, join_excludes);
    }
    import.files.push(path.display().to_string());

    let mut own = Sections::new();
    for (name, value) in top {
        let Some(name) = name.into_string() else {
            continue;
        };
        match value {
            // The name of a section starts with a capital letter; `require`,
            // `plugins` and `inherit_gem` are directives.
            Yaml::Hash(section) if name.starts_with(char::is_uppercase) => {
                let pair = |(key, value): (Yaml, Yaml)| Some((key.into_string()?, value));
                own.insert(name, section.into_iter().filter_map(pair).collect());
            }
            // A plugin whose cops rustocop has carries over.
            value if matches!(name.as_str(), "plugins" | "require") => {
                let entries = match value {
                    Yaml::Array(entries) => entries,
                    other => vec![other],
                };
                let mut others = false;
                for entry in entries {
                    let plugin = match &entry {
                        // `enabled: false` (or nil) leaves the plugin unloaded.
                        Yaml::Hash(options) => match options.iter().next() {
                            Some((_, Yaml::Hash(o)))
                                if matches!(
                                    o.get(&Yaml::String("enabled".into())),
                                    Some(Yaml::Boolean(false) | Yaml::Null)
                                ) =>
                            {
                                continue;
                            }
                            first => first.and_then(|(name, _)| name.as_str()),
                        },
                        other => other.as_str(),
                    };
                    match plugin {
                        Some(plugin) if Registry::PLUGINS.contains(&plugin) => {
                            if !import.plugins.iter().any(|p| p == plugin) {
                                import.plugins.push(plugin.to_owned());
                            }
                        }
                        _ => others = true,
                    }
                }
                if others && !import.dropped.contains(&name) {
                    import.dropped.push(name);
                }
            }
            _ => {
                import.base_unread |= name == "inherit_gem";
                if !import.dropped.contains(&name) {
                    import.dropped.push(name);
                }
            }
        }
    }
    merge(&mut sections, own, join_excludes);
    Ok(sections)
}

/// Lay `over` on `base` as RuboCop does for `inherit_from`: a key of the
/// inheriting file replaces the inherited one, unless both are `Exclude`
/// lists to join.
fn merge(base: &mut Sections, over: Sections, join_excludes: bool) {
    for (name, section) in over {
        let merged = base.entry(name).or_default();
        for (key, value) in section {
            if join_excludes
                && key == "Exclude"
                && let (Some(Yaml::Array(list)), Yaml::Array(more)) = (merged.get_mut(&key), &value)
            {
                list.extend(more.iter().cloned());
            } else {
                merged.insert(key, value);
            }
        }
    }
}

/// A `TargetRubyVersion` that RuboCop knows, read with Ruby's `to_f`.
fn known_ruby(value: &Yaml) -> Option<f64> {
    let version = match value {
        Yaml::Real(text) | Yaml::String(text) => crate::config::target_ruby::to_f(text),
        Yaml::Integer(number) => *number as f64,
        _ => return None,
    };
    crate::config::target_ruby::known(version).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{RawConfig, ResolvedConfig};

    fn import_files(files: &[(&str, &str)]) -> Result<Import> {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut import = import(&dir.path().join(files[0].0), &Registry::new())?;
        let root = format!("{}/", dir.path().display());
        for file in &mut import.files {
            *file = file.replace(&root, "");
        }
        import.toml = import.toml.replace(&root, "");
        Ok(import)
    }

    #[test]
    fn it_carries_over_what_a_rustocop_toml_can_say_and_lists_the_rest() {
        let import = import_files(&[(
            ".rubocop.yml",
            "require:\n  - rubocop-rails\n\
             AllCops:\n  NewCops: enable\n  TargetRubyVersion: 4.0\n  Exclude:\n    - 'bin/**/*'\n    - ./gen/*\n    - !ruby/regexp /_pb\\.rb$/\n\
             Style:\n  Enabled: false\n  Exclude: ['a.rb']\n\
             Style/StringLiterals:\n  Enabled: true\n  EnforcedStyle: single_quotes\n\
             Style/HashSyntax:\n  EnforcedStyle: hash_rockets\n  UseHashRocketsWithSymbolValues: true\n  AutoCorrect: contextual\n\
             Layout/LineLength:\n  AutoCorrect: disabled\n  Max: 100\n  Exclude:\n    - \"spec/**/*\"\n  AllowedPatterns:\n    - !ruby/regexp /\\A +(it|describe) [\"']/i\n    - '^\\s*#'\n    - '(?<=a)b'\n\
             Metrics/MethodLength:\n  Max: 20\n  Enabled: pending\n\
             Rails/Output:\n  Enabled: false\n\
             Lint/Debugger:\n  Exclude: []\n",
        )])
        .unwrap();
        assert_eq!(
            import.toml,
            "# Written by `rustocop --import-rubocop-config` from .rubocop.yml.\n\
             exclude = [\n  \"bin/**/*\",\n  \"gen/*\",\n]\n\
             new_cops = \"enable\"\n\
             ruby_version = \"4.0\"\n\
             \n\
             [cops.\"Layout/LineLength\"]\n\
             allowed_patterns = [\n  '''(?i)\\A +(it|describe) [\"']''',\n  '^\\s*#',\n]\n\
             autocorrect = false\n\
             exclude = [\n  \"spec/**/*\",\n]\n\
             max = 100\n\
             \n\
             [cops.\"Metrics/MethodLength\"]\n\
             enabled = true\n\
             max = 20\n\
             \n\
             [cops.\"Style\"]\n\
             enabled = false\n\
             \n\
             [cops.\"Style/HashSyntax\"]\n\
             enforced_style = \"hash_rockets\"\n\
             \n\
             [cops.\"Style/StringLiterals\"]\n\
             enabled = true\n\
             enforced_style = \"single_quotes\"\n"
        );
        assert_eq!(
            import.dropped,
            [
                "require",
                "AllCops: Exclude `/_pb\\.rb$/`",
                "Layout/LineLength: AllowedPatterns `(?<=a)b`",
                "Style: Exclude",
                "Style/HashSyntax: UseHashRocketsWithSymbolValues",
                "not rustocop cops or departments: Rails/Output",
            ]
        );
        // The config is one that rustocop accepts.
        let raw: RawConfig = toml::from_str(&import.toml).unwrap();
        let config = ResolvedConfig::resolve(raw, None, &Registry::new()).unwrap();
        assert!(config.global_excludes.matches("gen/x.rb"));
        assert_eq!(config.settings["Layout/LineLength"].count("max"), Some(100));
        assert!(config.new_cops);
        assert!(!config.autocorrects("Layout/LineLength"));
        assert!(config.autocorrects("Style/HashSyntax"));
    }

    #[test]
    fn new_cops_follow_rubocop_and_a_pending_cop_follows_them() {
        let toml = |yml: &str| import_files(&[(".rubocop.yml", yml)]).unwrap().toml;
        let header = "# Written by `rustocop --import-rubocop-config` from .rubocop.yml.\n";
        for (setting, written) in [
            ("enable", "enable"),
            ("disable", "disable"),
            ("pending", "disable"),
        ] {
            assert_eq!(
                toml(&format!("AllCops:\n  NewCops: {setting}\n")),
                format!("{header}new_cops = \"{written}\"\n")
            );
        }
        // RuboCop's own pending cop needs nothing; another one made pending
        // runs as NewCops says, which is not to run them by default.
        assert_eq!(
            toml("Style/MapJoin:\n  Enabled: pending\nStyle/Alias:\n  Enabled: pending\n"),
            format!("{header}\n[cops.\"Style/Alias\"]\nenabled = false\n")
        );
        let import = import_files(&[(".rubocop.yml", "AllCops:\n  NewCops: '1.50'\n")]).unwrap();
        assert_eq!(import.dropped, ["AllCops: NewCops"]);
    }

    #[test]
    fn a_cop_include_is_carried_over_whole_or_not_at_all() {
        let import = import_files(&[(
            ".rubocop.yml",
            "Style/StringLiterals:\n  Include:\n    - 'app/**/*'\n    - ./Gemfile\n\
             Style/HashSyntax:\n  Include:\n    - 'lib/**/*'\n    - !ruby/regexp /_spec\\.rb$/\n\
             Style:\n  Include: ['a.rb']\n",
        )])
        .unwrap();
        assert!(
            import.toml.contains(
                "[cops.\"Style/StringLiterals\"]\n\
                 include = [\n  \"app/**/*\",\n  \"Gemfile\",\n]\n"
            ),
            "{}",
            import.toml
        );
        assert!(!import.toml.contains("lib/**/*"), "{}", import.toml);
        assert_eq!(
            import.dropped,
            ["Style: Include", "Style/HashSyntax: Include"]
        );
    }

    #[test]
    fn a_size_of_zero_is_carried_over() {
        let import = import_files(&[(
            ".rubocop.yml",
            "Style/WordArray:\n  MinSize: 0\nStyle/SymbolArray:\n  MinSize: -1\n",
        )])
        .unwrap();
        assert!(
            import
                .toml
                .contains("[cops.\"Style/WordArray\"]\nmin_size = 0\n"),
            "{}",
            import.toml
        );
        assert!(
            import
                .dropped
                .contains(&"Style/SymbolArray: MinSize".to_owned())
        );
        let raw: RawConfig = toml::from_str(&import.toml).unwrap();
        let config = ResolvedConfig::resolve(raw, None, &Registry::new()).unwrap();
        assert_eq!(
            config.settings["Style/WordArray"].count("min_size"),
            Some(0)
        );
    }

    #[test]
    fn delimiters_are_carried_over_as_a_table() {
        let import = import_files(&[(
            ".rubocop.yml",
            "Style/PercentLiteralDelimiters:\n  PreferredDelimiters:\n    default: '[]'\n    '%i': '()'\n",
        )])
        .unwrap();
        assert!(
            import.toml.contains(
                "[cops.\"Style/PercentLiteralDelimiters\"]\n\
                 preferred_delimiters = { \"default\" = \"[]\", \"%i\" = \"()\" }\n"
            ),
            "{}",
            import.toml
        );
        let raw: RawConfig = toml::from_str(&import.toml).unwrap();
        let config = ResolvedConfig::resolve(raw, None, &Registry::new()).unwrap();
        let values = &config.settings["Style/PercentLiteralDelimiters"];
        assert_eq!(values.delimiters("preferred_delimiters").unwrap().len(), 2);
        // A table with a key RuboCop does not know is not carried over.
        let import = import_files(&[(
            ".rubocop.yml",
            "Style/PercentLiteralDelimiters:\n  PreferredDelimiters:\n    '%z': '()'\n",
        )])
        .unwrap();
        assert_eq!(
            import.dropped,
            ["Style/PercentLiteralDelimiters: PreferredDelimiters"]
        );
    }

    #[test]
    fn a_flag_is_carried_over_as_a_boolean() {
        let import = import_files(&[(
            ".rubocop.yml",
            "Style/RedundantReturn:\n  AllowMultipleReturnValues: true\n\
             Style/Semicolon:\n  AllowAsExpressionSeparator: 'yes'\n",
        )])
        .unwrap();
        assert!(
            import.toml.contains(
                "[cops.\"Style/RedundantReturn\"]\nallow_multiple_return_values = true\n"
            ),
            "{}",
            import.toml
        );
        assert!(
            import
                .dropped
                .contains(&"Style/Semicolon: AllowAsExpressionSeparator".to_owned())
        );
        let raw: RawConfig = toml::from_str(&import.toml).unwrap();
        let config = ResolvedConfig::resolve(raw, None, &Registry::new()).unwrap();
        let values = &config.settings["Style/RedundantReturn"];
        assert_eq!(values.flag("allow_multiple_return_values"), Some(true));
    }

    #[test]
    fn an_inheriting_file_replaces_the_keys_of_the_files_it_inherits_from() {
        let todo = "Lint/Debugger:\n  Exclude:\n    - a.rb\n\
                    Lint/Void:\n  Enabled: false\n  Exclude:\n    - b.rb\n";
        let main = "inherit_from:\n  - .rubocop_todo.yml\n  - https://example.com/base.yml\n\
                    Lint/Debugger:\n  Exclude:\n    - c.rb\n";
        let import = import_files(&[(".rubocop.yml", main), (".rubocop_todo.yml", todo)]).unwrap();
        assert_eq!(import.files, [".rubocop_todo.yml", ".rubocop.yml"]);
        assert_eq!(
            import.toml,
            "# Written by `rustocop --import-rubocop-config` from .rubocop_todo.yml and .rubocop.yml.\n\
             \n\
             [cops.\"Lint/Debugger\"]\n\
             exclude = [\n  \"c.rb\",\n]\n\
             \n\
             [cops.\"Lint/Void\"]\n\
             enabled = false\n\
             exclude = [\n  \"b.rb\",\n]\n"
        );
        assert_eq!(
            import.dropped,
            ["inherit_from: https://example.com/base.yml"]
        );

        // `inherit_mode` joins the lists; a single file name is accepted too.
        let main = "inherit_mode:\n  merge:\n    - Exclude\n\
                    inherit_from: .rubocop_todo.yml\n\
                    Lint/Debugger:\n  Exclude:\n    - c.rb\n";
        let import = import_files(&[(".rubocop.yml", main), (".rubocop_todo.yml", todo)]).unwrap();
        assert!(
            import
                .toml
                .contains("[cops.\"Lint/Debugger\"]\nexclude = [\n  \"a.rb\",\n  \"c.rb\",\n]\n")
        );
    }

    #[test]
    fn nothing_to_carry_over_gives_no_config_and_bad_files_are_errors() {
        // A gem's config is not read, so no default of RuboCop is assumed.
        let import = import_files(&[(
            ".rubocop.yml",
            "inherit_gem:\n  standard: config/base.yml\n\
             Style/HashSyntax:\n  UseHashRocketsWithSymbolValues: true\n",
        )])
        .unwrap();
        assert_eq!(import.toml, "");
        assert_eq!(
            import.dropped,
            [
                "inherit_gem",
                "Style/HashSyntax: UseHashRocketsWithSymbolValues"
            ]
        );
        // RuboCop's defaults are rustocop's.
        assert_eq!(import_files(&[(".rubocop.yml", "")]).unwrap().toml, "");

        let error = |files| format!("{:#}", import_files(files).err().unwrap());
        assert!(
            error(&[(".rubocop.yml", "inherit_from: missing.yml\n")]).contains("could not read")
        );
        assert!(
            error(&[(".rubocop.yml", "inherit_from: .rubocop.yml\n")])
                .contains("nests more than 10 files deep")
        );
        assert!(error(&[(".rubocop.yml", "Style: [\n")]).contains("invalid YAML in"));
    }
}
