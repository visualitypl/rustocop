//! A loaded `.rubocop.yml` over RuboCop's defaults (`merge_with_default`),
//! checked as `ConfigValidator` checks it, as the config of a run.

use std::collections::BTreeMap;

use anyhow::{Result, bail};

use super::{
    Loaded, Map, base_dir_for_path_parameters, file_join, get, should_union, smart_path, truthy,
};
use crate::{
    config::{
        CopSettings, Parts, ResolvedConfig, RubyVersionSource,
        path_match::expand_path,
        patterns::{Pattern, Patterns},
        ruby_version,
        yaml::Node,
    },
    cops::{
        Registry, policy,
        settings::{Kind, Values},
    },
    offense::Department,
};

/// RuboCop's default `AllCops: Exclude`, relative to the current directory.
const DEFAULT_EXCLUDE: &[&str] = &["node_modules/**/*", "tmp/**/*", "vendor/**/*", ".git/**/*"];

/// The `AllCops: Exclude` that an extension's defaults add.
const EXTENSION_EXCLUDES: &[(&str, &[&str])] = &[("rubocop-rails", &["bin/*", "db/*schema.rb"])];

/// The cops that RuboCop's defaults give an `AutoCorrect`, which a
/// department's `AutoCorrect` does not change.
const DEFAULT_AUTOCORRECT: &[&str] = &[
    "Layout/EmptyComment",
    "Lint/EmptyConditionalBody",
    "Lint/EmptyEnsure",
    "Lint/EmptyInterpolation",
    "Lint/LiteralAsCondition",
    "Lint/TrailingCommaInAttributeDeclaration",
    "Lint/UnusedBlockArgument",
    "Lint/UnusedMethodArgument",
    "Lint/UselessAccessModifier",
    "Lint/UselessAssignment",
    "Lint/UselessMethodDefinition",
    "Lint/UselessOr",
    "Lint/UselessTimes",
    "Lint/Void",
    "Style/EmptyElse",
    "Style/EmptyHeredoc",
    "Style/EmptyMethod",
    "Style/LambdaCall",
    "Style/RedundantInitialize",
];

/// The keys of a cop that say nothing about what it reports.
const DESCRIPTIVE_KEYS: &[&str] = &[
    "Description",
    "Details",
    "StyleGuide",
    "Reference",
    "References",
    "VersionAdded",
    "VersionChanged",
    "VersionRemoved",
    "inherit_mode",
];

/// The `AllCops` keys about output, caching or other tools.
const QUIET_ALL_COPS_KEYS: &[&str] = &[
    "AllowSymlinksInCacheRootDirectory",
    "CacheRootDirectory",
    "DefaultFormatter",
    "DisplayCopNames",
    "DisplayStyleGuide",
    "DocumentationBaseURL",
    "DocumentationExtension",
    "ExtraDetails",
    "FailLevel",
    "MaxFilesInCache",
    "MigratedSchemaVersion",
    "ParserEngine",
    "ProjectIndexIncludesGems",
    "RubyInterpreters",
    "StyleGuideBaseURL",
    "StyleGuideCopsOnly",
    "SuggestExtensions",
    "TargetRailsVersion",
    "UseCache",
    "UseProjectIndex",
    "inherit_mode",
];

/// The Ruby versions RuboCop 1.92 knows, and those it no longer supports
/// with the last version that did.
const KNOWN_RUBIES: &[f64] = &[
    2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 3.0, 3.1, 3.2, 3.3, 3.4, 4.0, 4.1,
];
const OBSOLETE_RUBIES: &[(f64, &str)] = &[
    (1.9, "0.41"),
    (2.0, "0.50"),
    (2.1, "0.57"),
    (2.2, "0.68"),
    (2.3, "0.81"),
    (2.4, "1.12"),
    (2.5, "1.28"),
    (2.6, "1.50"),
];

/// The config of a run from `loaded`.
pub fn resolve(loaded: Loaded, registry: &Registry) -> Result<ResolvedConfig> {
    let Loaded {
        hash,
        path,
        cwd,
        home,
        extensions,
        mut warnings,
    } = loaded;
    let shown = smart_path(&path, &cwd);
    let extended = !extensions.is_empty();
    validate(&hash, &shown, registry, extended, &mut warnings)?;

    let empty = Map::new();
    let all_cops = match get(&hash, "AllCops") {
        Some(Node::Map(all_cops)) => all_cops,
        _ => &empty,
    };
    let root_mode = get(&hash, "inherit_mode");
    let disabled_by_default = truthy(get(all_cops, "DisabledByDefault"));
    let enabled_by_default = truthy(get(all_cops, "EnabledByDefault"));
    let new_cops = get(all_cops, "NewCops") == Some(&Node::from("enable"));
    for (key, value) in all_cops {
        let Some(key) = key.as_str() else {
            continue;
        };
        let quiet = QUIET_ALL_COPS_KEYS.contains(&key)
            || matches!(
                key,
                "Exclude"
                    | "Include"
                    | "TargetRubyVersion"
                    | "NewCops"
                    | "DisabledByDefault"
                    | "EnabledByDefault"
            )
            || (matches!(
                key,
                "Preview" | "ActiveSupportExtensionsEnabled" | "StringLiteralsFrozenByDefault"
            ) && !truthy(Some(value)));
        if !quiet {
            warnings.push(unsupported(&shown, "AllCops", key));
        }
    }

    let (ruby_version, ruby_version_source) = match get(all_cops, "TargetRubyVersion") {
        Some(version) if !version.is_null() => {
            let version = to_f(version);
            check_target_ruby(version, &shown)?;
            let declared = format!("{version:?}");
            let supported =
                ruby_version::supported(&declared).unwrap_or(policy::DEFAULT_RUBY_VERSION);
            (
                supported,
                RubyVersionSource::RubocopConfig {
                    path: path.clone(),
                    declared,
                },
            )
        }
        _ => (policy::DEFAULT_RUBY_VERSION, RubyVersionSource::Default),
    };

    // `AllCops: Exclude` and `Include` over RuboCop's defaults.
    let mut default_exclude: Vec<Node> = DEFAULT_EXCLUDE.iter().map(|p| Node::from(*p)).collect();
    for (extension, excludes) in EXTENSION_EXCLUDES {
        if extensions.iter().any(|name| name == extension) {
            default_exclude.extend(excludes.iter().map(|p| Node::from(*p)));
        }
    }
    let cwd_text = cwd.to_string_lossy().into_owned();
    let default_exclude: Vec<Node> = default_exclude
        .into_iter()
        .map(|pattern| match pattern {
            Node::Str(pattern) => Node::Str(expand_path(&file_join(&cwd_text, &pattern), &cwd)),
            other => other,
        })
        .collect();
    let default_include: Vec<Node> = default_include().into_iter().map(Node::Str).collect();
    let defaults: Map = vec![
        (Node::from("Exclude"), Node::Seq(default_exclude.clone())),
        (Node::from("Include"), Node::Seq(default_include.clone())),
    ];
    let over_default = |key: &str, default: &[Node]| -> Vec<Node> {
        match get(all_cops, key) {
            None => default.to_vec(),
            Some(Node::Null) => Vec::new(),
            Some(own) => {
                let own = super::array(own);
                if should_union(all_cops, &defaults, root_mode, &Node::from(key)) {
                    super::union(default.to_vec(), own)
                } else {
                    own
                }
            }
        }
    };
    let global_excludes = patterns(
        &over_default("Exclude", &default_exclude),
        &shown,
        &mut warnings,
    );
    let include = over_default("Include", &default_include);
    let include = (include != default_include).then(|| patterns(&include, &shown, &mut warnings));

    // The cops, each with its section and its department's, as
    // `Config#for_badge` merges them.
    let mut cop_settings = BTreeMap::new();
    let mut settings = BTreeMap::new();
    for (key, value) in &hash {
        let Some(name) = key.as_str() else {
            continue;
        };
        if Department::parse(name).is_none() {
            continue;
        }
        let Node::Map(section) = value else {
            continue;
        };
        let enabled = match get(section, "Enabled") {
            Some(Node::Bool(enabled)) => Some(*enabled),
            _ => None,
        };
        for key in section.iter().filter_map(|(key, _)| key.as_str()) {
            let own_new_cops = key == "NewCops" && get(section, key) != get(all_cops, "NewCops");
            if own_new_cops || matches!(key, "Safe" | "SafeAutoCorrect" | "Severity") {
                warnings.push(unsupported(&shown, name, key));
            }
        }
        cop_settings.insert(
            name.to_owned(),
            CopSettings {
                enabled,
                ..CopSettings::default()
            },
        );
    }
    for cop in registry.cops() {
        let name = cop.name();
        let department = name.split('/').next().unwrap_or(name);
        let section = match get(&hash, name) {
            Some(Node::Map(section)) => Some(section),
            _ => None,
        };
        let department_section = match get(&hash, department) {
            Some(Node::Map(section)) => Some(section),
            _ => None,
        };
        let department_disabled =
            department_section.is_some_and(|s| get(s, "Enabled") == Some(&Node::Bool(false)));
        let mut own = CopSettings::default();
        let mut touched = false;

        // `Enabled`, as `merge_with_default` and `enable_cop?` settle it.
        let default = if policy::pending(name) {
            Node::from("pending")
        } else {
            Node::Bool(policy::default_enabled(name))
        };
        let mut default_for_all = default.clone();
        if disabled_by_default || enabled_by_default {
            default_for_all = Node::Bool(!disabled_by_default);
        }
        if disabled_by_default && department_section.is_some_and(|s| truthy(get(s, "Enabled"))) {
            default_for_all = default.clone();
        }
        let enabled = match section {
            Some(section) => match get(section, "Enabled") {
                Some(value) => Some(value.clone()),
                None if disabled_by_default => Some(Node::Bool(true)),
                None => None,
            },
            None => None,
        };
        let enabled = enabled.or_else(|| {
            (department_disabled && default_for_all == Node::Bool(true))
                .then_some(Node::Bool(false))
        });
        let explicit = enabled.is_some() || disabled_by_default || enabled_by_default;
        if explicit {
            match enabled.unwrap_or(default_for_all) {
                Node::Bool(true) => own.enabled = Some(true),
                Node::Str(value) if value == "override_department" => own.enabled = Some(true),
                Node::Str(value) if value == "pending" => own.pending = true,
                Node::Null => own.enabled = Some(!department_disabled && !disabled_by_default),
                _ => own.enabled = Some(false),
            }
            touched = true;
        }

        // `Exclude`, `Include` and `AutoCorrect`, over the defaults and
        // under the department's.
        let (pinned_include, pinned_exclude) = policy::path_patterns(name).unwrap_or((&[], &[]));
        let own_section = section.cloned().unwrap_or_default();
        let pinned: Map = vec![
            (
                Node::from("Exclude"),
                Node::Seq(
                    pinned_exclude
                        .iter()
                        .map(|p| Node::Str(expand_path(&file_join(&cwd_text, p), &cwd)))
                        .collect(),
                ),
            ),
            (
                Node::from("Include"),
                Node::Seq(pinned_include.iter().map(|p| Node::from(*p)).collect()),
            ),
        ];
        let final_list =
            |key: &str, pinned_list: &[&str], pinned_node: Vec<Node>| -> Option<Vec<Node>> {
                match get(&own_section, key) {
                    None => (!pinned_list.is_empty()).then_some(pinned_node),
                    Some(Node::Null) => None,
                    Some(value) => {
                        let value = super::array(value);
                        if should_union(&own_section, &pinned, root_mode, &Node::from(key)) {
                            Some(super::union(pinned_node, value))
                        } else {
                            Some(value)
                        }
                    }
                }
            };
        let pinned_nodes = |key: &str| match get(&pinned, key) {
            Some(Node::Seq(list)) => list.clone(),
            _ => Vec::new(),
        };
        let department_list = |key: &str| match department_section.and_then(|s| get(s, key)) {
            Some(Node::Null) | None => None,
            Some(value) => Some(super::array(value)),
        };
        let own_has = |key: &str| get(&own_section, key).is_some();
        if own_has("Exclude") || department_list("Exclude").is_some() {
            let cop_list = final_list("Exclude", pinned_exclude, pinned_nodes("Exclude"));
            let list = match (department_list("Exclude"), cop_list) {
                (Some(department), Some(cop)) => super::union(department, cop),
                (Some(department), None) => department,
                (None, cop) => cop.unwrap_or_default(),
            };
            own.excludes = patterns(&list, &shown, &mut warnings);
            own.excludes_replace_pinned = true;
            touched = true;
        }
        if own_has("Include") || (pinned_include.is_empty() && department_list("Include").is_some())
        {
            let list = final_list("Include", pinned_include, pinned_nodes("Include"))
                .or_else(|| department_list("Include"));
            own.includes = list.map(|list| patterns(&list, &shown, &mut warnings));
            touched = true;
        }
        let autocorrect = match get(&own_section, "AutoCorrect") {
            Some(value) => Some(value),
            None if !DEFAULT_AUTOCORRECT.contains(&name) => {
                department_section.and_then(|s| get(s, "AutoCorrect"))
            }
            None => None,
        };
        if let Some(value) = autocorrect {
            own.autocorrect_disabled =
                matches!(value, Node::Bool(false)) || *value == Node::from("disabled");
            touched |= own.autocorrect_disabled;
        }

        // The cop's own settings.
        let declared = cop.settings();
        let mut values = Values::default();
        for (key, value) in &own_section {
            let Some(key) = key.as_str() else {
                continue;
            };
            if let Some(setting) = declared.iter().find(|s| s.is_rubocop_key(key)) {
                if value.is_null() {
                    continue;
                }
                match to_toml(value, setting.kind, &shown, name, key, &mut warnings) {
                    Some(value) => values = values.with(setting.name, setting.parse(name, &value)?),
                    None => warnings.push(unsupported(&shown, name, key)),
                }
                continue;
            }
            let quiet = DESCRIPTIVE_KEYS.contains(&key)
                || key.starts_with("Supported")
                || matches!(key, "Enabled" | "Exclude" | "Include" | "AutoCorrect");
            if !quiet {
                warnings.push(unsupported(&shown, name, key));
            }
        }
        if !values.is_empty() {
            settings.insert(name.to_owned(), values);
        }
        if touched {
            cop_settings.insert(name.to_owned(), own);
        }
    }

    let root = base_dir_for_path_parameters(&path, home.as_deref(), &cwd);
    let mut config = ResolvedConfig::finish(
        Parts {
            root,
            ruby_version,
            ruby_version_source,
            new_cops,
            global_excludes,
            cop_settings,
            settings,
        },
        registry,
    )?;
    config.include = include;
    config.cwd = cwd;
    config.warnings = warnings;
    config.rubocop_file = Some(path);
    Ok(config)
}

/// RuboCop's default `AllCops: Include`.
fn default_include() -> Vec<String> {
    use crate::discovery::{RUBY_EXTENSIONS, RUBY_FILE_NAMES};
    let mut include: Vec<String> = RUBY_EXTENSIONS
        .iter()
        .map(|ext| format!("**/*.{ext}"))
        .collect();
    include.extend(RUBY_FILE_NAMES.iter().map(|name| format!("**/{name}")));
    include.push("**/*Fastfile".to_owned());
    include
}

/// The checks of RuboCop's `ConfigValidator#validate` that rustocop can
/// make.
fn validate(
    hash: &Map,
    shown: &str,
    registry: &Registry,
    extended: bool,
    warnings: &mut Vec<String>,
) -> Result<()> {
    check_cop_config_value(hash, None)?;
    let mut unknown = Vec::new();
    for (name, section) in hash {
        let Some(name) = name.as_str() else {
            continue;
        };
        if let Node::Map(section) = section
            && get(section, "Safe") == Some(&Node::Bool(false))
            && get(section, "SafeAutoCorrect") == Some(&Node::Bool(true))
        {
            bail!("Unsafe cops cannot have a safe autocorrection (section {name} in {shown})");
        }
        let known = name == "AllCops" || registry.has_cop(name);
        if known {
            match section {
                Node::Null => bail!("empty section {name:?} found in {shown}"),
                Node::Map(_) => {}
                other => bail!(
                    "The configuration for {name:?} in {shown} is not a Hash.\n\nFound: {}",
                    inspect(other)
                ),
            }
            continue;
        }
        if name == "inherit_mode" || Department::parse(name).is_some() {
            continue;
        }
        // An extension's cops and departments are not rustocop's. A config
        // that loads none names no cop that RuboCop does not know.
        let core_department = name
            .rsplit_once('/')
            .is_some_and(|(department, _)| Department::parse(department).is_some());
        if !extended {
            let mut message = format!("unrecognized cop or department {name} found in {shown}");
            if let Some(suggestion) = registry.config_suggestion(name) {
                message = format!("{message}\n{suggestion}");
            }
            unknown.push(message);
            continue;
        }
        if core_department {
            warnings.push(format!(
                "Warning: {name} in {shown} is not a rustocop cop; it is ignored."
            ));
        }
    }
    if !unknown.is_empty() {
        bail!("{}", unknown.join("\n"));
    }
    let all_cops = match get(hash, "AllCops") {
        Some(Node::Map(all_cops)) => all_cops.as_slice(),
        _ => &[],
    };
    if let Some(value) = get(all_cops, "NewCops")
        && !value.is_null()
        && !["pending", "disable", "enable"]
            .iter()
            .any(|v| *value == Node::from(*v))
    {
        bail!(
            "invalid {} for `NewCops` found in {shown}\nValid choices are: pending, disable, enable",
            to_s(value)
        );
    }
    if let Some(value) = get(all_cops, "Preview")
        && !matches!(value, Node::Null | Node::Bool(_))
    {
        bail!(
            "invalid {} for `Preview` found in {shown}\nValid choices are: true, false",
            to_s(value)
        );
    }
    if let Some(Node::Map(syntax)) = get(hash, "Lint/Syntax")
        && syntax.iter().any(|(key, value)| {
            !(key.as_str() == Some("Enabled") && *value == Node::Bool(true))
                && !DESCRIPTIVE_KEYS.contains(&key.as_str().unwrap_or_default())
        })
    {
        bail!(
            "configuration for Lint/Syntax cop found in {shown}\nIt's not possible to disable this cop."
        );
    }
    if truthy(get(all_cops, "DisabledByDefault")) && truthy(get(all_cops, "EnabledByDefault")) {
        bail!("Cops cannot be both enabled by default and disabled by default");
    }
    Ok(())
}

/// `check_cop_config_value`: the string values that `Enabled`,
/// `AutoCorrect` and `References` take.
fn check_cop_config_value(hash: &Map, parent: Option<&Node>) -> Result<()> {
    for (key, value) in hash {
        if let Node::Map(section) = value {
            check_cop_config_value(section, Some(key))?;
        }
        let (Some(key), Node::Str(text)) = (key.as_str(), value) else {
            continue;
        };
        let supposed = match key {
            "Enabled"
                if !["pending", "preview", "override_department"].contains(&text.as_str()) =>
            {
                "a boolean"
            }
            "AutoCorrect" if !["always", "contextual", "disabled"].contains(&text.as_str()) => {
                "`always`, `contextual`, `disabled`, or a boolean"
            }
            "References" => "an array of strings",
            _ => continue,
        };
        let parent = parent.map_or_else(String::new, to_s);
        bail!("Property {key} of {parent} cop is supposed to be {supposed} and {text} is not.");
    }
    Ok(())
}

/// `check_target_ruby` for `TargetRubyVersion`.
fn check_target_ruby(version: f64, shown: &str) -> Result<()> {
    let supported: Vec<String> = KNOWN_RUBIES.iter().map(|v| format!("{v:?}")).collect();
    let source = format!("`TargetRubyVersion` parameter (in {shown})");
    if let Some((_, last)) = OBSOLETE_RUBIES.iter().find(|(o, _)| *o == version) {
        bail!(
            "RuboCop found unsupported Ruby version {version:?} in {source}. {version:?}-compatible analysis was dropped after version {last}.\nSupported versions: {}",
            supported.join(", ")
        );
    }
    if !KNOWN_RUBIES.contains(&version) {
        bail!(
            "RuboCop found unknown Ruby version {version:?} in {source}.\nSupported versions: {}",
            supported.join(", ")
        );
    }
    Ok(())
}

/// Ruby's `to_f` of a `TargetRubyVersion`.
fn to_f(value: &Node) -> f64 {
    match value {
        Node::Int(int) => *int as f64,
        Node::Float(float) => *float,
        Node::Str(text) | Node::Sym(text) => {
            let text = text.trim_start();
            let mut end = 0;
            let mut dot = false;
            for (index, c) in text.char_indices() {
                match c {
                    '0'..='9' => end = index + 1,
                    '.' if !dot => dot = true,
                    '-' | '+' if index == 0 => {}
                    _ => break,
                }
            }
            text[..end].parse().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

/// The patterns of an `Include` or `Exclude` list.
fn patterns(list: &[Node], shown: &str, warnings: &mut Vec<String>) -> Patterns {
    let mut patterns = Patterns::default();
    for entry in list {
        match entry {
            Node::Str(path) => patterns.push(Pattern::Path(path.clone())),
            Node::Regexp { source, options } => match rust_regex(source, options)
                .and_then(|regex| regex::Regex::new(&regex).ok())
            {
                Some(regex) => patterns.push(Pattern::Regexp(regex)),
                None => warnings.push(format!(
                    "Warning: rustocop cannot match the regexp /{source}/{options} (in {shown}); it is ignored."
                )),
            },
            _ => {}
        }
    }
    patterns
}

/// `value`, of a setting of `kind`, as the TOML value that the setting
/// parses. `None` when there is none.
fn to_toml(
    value: &Node,
    kind: Kind,
    shown: &str,
    cop: &str,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<toml::Value> {
    let regexps = matches!(kind, Kind::Pattern | Kind::Patterns);
    let element = |node: &Node, warnings: &mut Vec<String>| -> Option<toml::Value> {
        Some(match node {
            // A `nil` in a table is RuboCop's way to remove an entry.
            Node::Null => toml::Value::Boolean(false),
            Node::Bool(flag) => toml::Value::Boolean(*flag),
            Node::Int(int) => toml::Value::Integer(*int),
            Node::Float(float) => toml::Value::Float(*float),
            Node::Str(text) if regexps => match rust_regex(text, "") {
                Some(regex) => toml::Value::String(regex),
                None => {
                    warnings.push(format!(
                        "Warning: rustocop cannot match the regexp `{text}` of {key} for {cop} (in {shown}); it is ignored."
                    ));
                    return None;
                }
            },
            Node::Str(text) => toml::Value::String(text.clone()),
            Node::Sym(name) if matches!(kind, Kind::Table | Kind::Groups) => {
                toml::Value::String(format!(":{name}"))
            }
            Node::Sym(name) => toml::Value::String(name.clone()),
            Node::Regexp { source, options } if regexps => match rust_regex(source, options) {
                Some(regex) => toml::Value::String(regex),
                None => {
                    warnings.push(format!(
                        "Warning: rustocop cannot match the regexp /{source}/{options} of {key} for {cop} (in {shown}); it is ignored."
                    ));
                    return None;
                }
            },
            _ => return None,
        })
    };
    match value {
        Node::Seq(items) if regexps => Some(toml::Value::Array(
            items
                .iter()
                .filter_map(|item| element(item, warnings))
                .collect(),
        )),
        Node::Seq(items) => {
            let mut array = Vec::new();
            for item in items {
                match item {
                    Node::Seq(inner) => array.push(toml::Value::Array(
                        inner
                            .iter()
                            .map(|i| element(i, warnings))
                            .collect::<Option<_>>()?,
                    )),
                    other => array.push(element(other, warnings)?),
                }
            }
            Some(toml::Value::Array(array))
        }
        Node::Map(pairs) => {
            let mut table = toml::map::Map::new();
            for (key, value) in pairs {
                let key = match key {
                    Node::Str(text) => text.clone(),
                    Node::Sym(name) => format!(":{name}"),
                    other => to_s(other),
                };
                let value = match value {
                    Node::Seq(items) => toml::Value::Array(
                        items
                            .iter()
                            .map(|i| element(i, warnings))
                            .collect::<Option<_>>()?,
                    ),
                    other => element(other, warnings)?,
                };
                table.insert(key, value);
            }
            Some(toml::Value::Table(table))
        }
        other => element(other, warnings),
    }
}

/// A Ruby regexp, its source and options, in the syntax of the `regex`
/// crate; `None` when it has none there.
// The two syntaxes share what most patterns use; the classes `\d`, `\w` and
// `\s` are ASCII in Ruby and Unicode here.
pub(crate) fn rust_regex(source: &str, options: &str) -> Option<String> {
    let mut regex = String::new();
    for option in options.chars() {
        // Ruby's `m` lets `.` match a newline, which is `s` here.
        regex.push_str(match option {
            'i' => "(?i)",
            'x' => "(?x)",
            'm' => "(?s)",
            'n' | 'e' | 's' | 'u' => "",
            _ => return None,
        });
    }
    // Ruby's `\p{Word}` is the `regex` crate's Unicode `\w`.
    regex.push_str(
        &source
            .replace(r"\p{Word}", r"\w")
            .replace(r"\p{word}", r"\w")
            .replace(r"\P{Word}", r"\W")
            .replace(r"\P{word}", r"\W"),
    );
    regex::bytes::Regex::new(&regex).is_ok().then_some(regex)
}

/// The warning for a setting that rustocop leaves out.
fn unsupported(shown: &str, section: &str, key: &str) -> String {
    format!("Warning: rustocop does not support {section}: {key} (in {shown}); it is ignored.")
}

/// Ruby's `to_s` of a scalar.
fn to_s(node: &Node) -> String {
    match node {
        Node::Null => String::new(),
        Node::Bool(flag) => flag.to_string(),
        Node::Int(int) => int.to_string(),
        Node::Float(float) => format!("{float:?}"),
        Node::Str(text) | Node::Sym(text) => text.clone(),
        other => inspect(other),
    }
}

/// Ruby's `inspect`, roughly, for messages.
fn inspect(node: &Node) -> String {
    match node {
        Node::Null => "nil".to_owned(),
        Node::Str(text) => format!("{text:?}"),
        Node::Sym(name) => format!(":{name}"),
        Node::Regexp { source, options } => format!("/{source}/{options}"),
        Node::Seq(items) => format!(
            "[{}]",
            items.iter().map(inspect).collect::<Vec<_>>().join(", ")
        ),
        Node::Map(pairs) => format!(
            "{{{}}}",
            pairs
                .iter()
                .map(|(k, v)| format!("{} => {}", inspect(k), inspect(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => to_s(other),
    }
}
