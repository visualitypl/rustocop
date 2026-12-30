//! A loaded `.rubocop.yml` laid over RuboCop's defaults as
//! `merge_with_default` lays it, and read as RuboCop's `Config` reads it
//! (`for_cop`, `enable_cop?`, `for_badge`), as the config of a run.

use std::collections::BTreeMap;

use anyhow::Result;
use globset::Glob;

use super::{
    Loaded, Map, MergeOptions, array, base_dir_for_path_parameters, default_config, get, merge,
    obsoletion, override_enabled_for_disabled_departments, set, smart_path, truthy, validate::to_s,
    with_preview_exclude_merge,
};
use crate::{
    config::{
        CopSettings, ExtensionCop, ExtensionCops, Parts, ResolvedConfig, RubyVersionSource,
        patterns::{Pattern, Patterns},
        ruby_version,
        yaml::Node,
    },
    cops::{
        Registry, policy,
        settings::{Kind, Values},
    },
    offense::{Department, Severity},
};

/// The `AllCops` keys that rustocop follows, or that are about output,
/// caching or other tools.
const ALL_COPS_KEYS: &[&str] = &[
    "ActiveSupportExtensionsEnabled",
    "AllowSymlinksInCacheRootDirectory",
    "CacheRootDirectory",
    "DefaultFormatter",
    "DisabledByDefault",
    "DisplayCopNames",
    "DisplayStyleGuide",
    "DocumentationBaseURL",
    "DocumentationExtension",
    "Enabled",
    "EnabledByDefault",
    "Exclude",
    "ExtraDetails",
    "FailLevel",
    "Include",
    "MaxFilesInCache",
    "MigratedSchemaVersion",
    "NewCops",
    "ParserEngine",
    "Preview",
    "ProjectIndexIncludesGems",
    "RubyInterpreters",
    "StyleGuideBaseURL",
    "StringLiteralsFrozenByDefault",
    "StyleGuideCopsOnly",
    "SuggestExtensions",
    "TargetRailsVersion",
    "TargetRubyVersion",
    "UseCache",
    "UseProjectIndex",
    "inherit_mode",
];

/// The parameters of a cop that say nothing about what it reports, or that
/// rustocop reads apart from its settings.
const OWN_KEYS: &[&str] = &[
    "AutoCorrect",
    "Safe",
    "SafeAutoCorrect",
    "Severity",
    "Description",
    "Details",
    "Enabled",
    "Exclude",
    "Include",
    "Reference",
    "References",
    "StyleGuide",
    "VersionAdded",
    "VersionChanged",
    "VersionRemoved",
    "inherit_mode",
];

/// The config of a run from `loaded`.
pub fn resolve(loaded: Loaded, registry: &Registry) -> Result<ResolvedConfig> {
    let Loaded {
        hash,
        path,
        cwd,
        home,
        mut warnings,
        defaults,
        discovered,
        open_extensions,
        plugins,
        ..
    } = loaded;
    let shown = smart_path(&path, &cwd);
    let preview = get(&hash, "AllCops").and_then(|all_cops| all_cops.get("Preview"))
        == Some(&Node::Bool(true));
    let config = merge_with_default(&defaults, hash.clone(), preview);
    let section = |config: &Map, name: &str| -> Map {
        match get(config, name) {
            Some(Node::Map(section)) => section.clone(),
            _ => Map::new(),
        }
    };
    let all_cops = section(&config, "AllCops");
    let core = default_config();
    let core_all_cops = section(core, "AllCops");

    for (key, value) in &all_cops {
        let Some(key) = key.as_str() else {
            continue;
        };
        if !ALL_COPS_KEYS.contains(&key) && get(&core_all_cops, key) != Some(value) {
            warnings.push(unsupported(&shown, "AllCops", key));
        }
    }

    // RuboCop's `TargetRuby`, which a config that is found must know
    // (`check_target_ruby`), and which its parser engine must parse.
    let root = base_dir_for_path_parameters(&path, home.as_deref(), &cwd);
    let declared = get(&all_cops, "TargetRubyVersion")
        .filter(|version| !version.is_null())
        .map(to_f);
    let engine = (get(&all_cops, "ParserEngine").and_then(Node::as_str)).unwrap_or("default");
    let prism = engine == "parser_prism";
    let target = crate::config::target_ruby::target(declared, &shown, &root, &cwd, prism);
    if discovered {
        target.check()?;
    }
    let parser_error = crate::config::target_ruby::parser_error(target.version, engine);
    let gemspec_target = format!("{:?}", target.version);
    // `RUBOCOP_TARGET_RUBY_VERSION` comes before `TargetRubyVersion`.
    let from_env = target.source.starts_with("`RUBOCOP_TARGET_RUBY_VERSION`");
    let (ruby_version, ruby_version_source) = match get(&all_cops, "TargetRubyVersion") {
        Some(version) if !version.is_null() && !from_env => {
            let version = to_f(version);
            let declared = format!("{version:?}");
            let supported =
                ruby_version::supported(&declared).unwrap_or(policy::DEFAULT_RUBY_VERSION);
            if version < 3.4 {
                warnings.push(format!(
                    "Warning: rustocop checks Ruby 3.4 or newer; TargetRubyVersion {declared} (in {shown}) is checked as {supported}, and its corrections may not run on Ruby {declared}."
                ));
            }
            (
                supported,
                RubyVersionSource::RubocopConfig {
                    path: path.clone(),
                    declared,
                },
            )
        }
        // RuboCop's target from elsewhere: the environment, the gemspec, a
        // version file.
        _ if target.source != "default" => {
            let declared = format!("{:?}", target.version);
            (
                ruby_version::supported(&declared).unwrap_or(policy::DEFAULT_RUBY_VERSION),
                RubyVersionSource::RubocopTarget {
                    source: target.source.clone(),
                    declared,
                },
            )
        }
        _ => (policy::DEFAULT_RUBY_VERSION, RubyVersionSource::Default),
    };

    let global_excludes = patterns(
        &array(get(&all_cops, "Exclude").unwrap_or(&Node::Null)),
        &shown,
        &mut warnings,
    );
    let include = get(&all_cops, "Include");
    let include = (include != get(&core_all_cops, "Include")).then(|| {
        patterns(
            &array(include.unwrap_or(&Node::Null)),
            &shown,
            &mut warnings,
        )
    });
    let new_cops = get(&all_cops, "NewCops") == Some(&Node::from("enable"));

    let mut cop_settings = BTreeMap::new();
    let mut settings = BTreeMap::new();
    for (key, value) in &config {
        let (Some(name), Node::Map(department)) = (key.as_str(), value) else {
            continue;
        };
        if Department::parse(name).is_none() {
            continue;
        }
        let enabled = match get(department, "Enabled") {
            Some(Node::Bool(enabled)) => Some(*enabled),
            _ => None,
        };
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
        let department_name = name.split('/').next().unwrap_or(name);
        let department = match get(&config, department_name) {
            Some(Node::Map(department)) => Some(department),
            _ => None,
        };
        // `Config#for_cop`: the section, with `Enabled` as `enable_cop?`
        // settles it, and the sections of the cop's old names.
        let mut options = section(&config, name);
        let enabled = enable_cop(name, &options, department, &all_cops);
        set(&mut options, "Enabled", enabled);
        for old in obsoletion::deprecated_names_for(name) {
            let Some(Node::Map(old_section)) = get(&config, old) else {
                continue;
            };
            if old_section.is_empty() {
                continue;
            }
            warnings.push(format!(
                "Warning: Using `{old}` configuration in {} for `{name}`.",
                path.display()
            ));
            for (key, value) in old_section {
                super::set_node(&mut options, key.clone(), value.clone());
            }
        }
        let badge = for_badge(department, &options);
        // A plugin's cops take their defaults from the plugin, merged in.
        let default = section(
            if get(core, name).is_some() {
                core
            } else {
                &defaults
            },
            name,
        );

        let mut own = CopSettings {
            excludes_replace_pinned: true,
            ..CopSettings::default()
        };
        match get(&options, "Enabled") {
            Some(Node::Bool(true)) => own.enabled = Some(true),
            // `enabled_preview_cop?`.
            Some(Node::Str(value)) if value == "preview" => own.enabled = Some(preview),
            Some(Node::Str(value)) if value == "pending" => {
                own.pending = true;
                own.new_cops = Some(enabled_new_cop(&options, department, &all_cops));
            }
            _ => own.enabled = Some(false),
        }
        own.excludes = patterns(
            &array(get(&badge, "Exclude").unwrap_or(&Node::Null)),
            &shown,
            &mut warnings,
        );
        let include = get(&badge, "Include");
        if include != get(&default, "Include") {
            own.includes = Some(match include {
                Some(include) => patterns(&array(include), &shown, &mut warnings),
                // Without an `Include`, every file.
                None => Patterns::globs(vec![
                    Glob::new("**").expect("a valid glob").compile_matcher(),
                ]),
            });
        }
        let autocorrect = get(&badge, "AutoCorrect");
        own.autocorrect_disabled = matches!(autocorrect, Some(Node::Bool(false)))
            || autocorrect == Some(&Node::from("disabled"));
        own.autocorrect_contextual = Some(autocorrect == Some(&Node::from("contextual")));
        // `safe_autocorrect?`: `cop_config.fetch('Safe', true) &&
        // cop_config.fetch('SafeAutoCorrect', true)`.
        let safe = |key| get(&badge, key).is_none_or(|value| truthy(Some(value)));
        let safe_autocorrect = safe("Safe") && safe("SafeAutoCorrect");
        own.safe_autocorrect = Some(safe_autocorrect);
        own.safe = Some(safe("Safe"));
        // `custom_severity`: a name, else a warning, when the cop reports,
        // and the cop's own.
        let severity = get(&badge, "Severity").filter(|value| truthy(Some(value)));
        own.severity = severity.and_then(|value| match value {
            Node::Str(name) | Node::Sym(name) => Severity::ALL
                .into_iter()
                .find(|severity| severity.as_str() == name),
            _ => None,
        });
        if let Some(value) = severity
            && own.severity.is_none()
        {
            let names = Severity::ALL.map(Severity::as_str).join(", ");
            own.severity_warning = Some(format!(
                "Warning: Invalid severity '{}'. Valid severities are {names}.",
                to_s(value)
            ));
        }
        // `MessageAnnotator`'s, from the cop's config, its department's and
        // `AllCops`.
        own.annotations = Some(super::annotations(&badge, &[department, Some(&all_cops)]));
        cop_settings.insert(name.to_owned(), own);

        // The cop's settings that differ from RuboCop's defaults.
        let declared = cop.settings();
        let mut values = Values::default();
        for setting in declared {
            let key = badge
                .iter()
                .filter_map(|(key, _)| key.as_str())
                .find(|key| setting.is_rubocop_key(key));
            let mut value = key.and_then(|key| get(&badge, key)).cloned();
            // RuboCop reads a list parameter through `Array()`.
            if matches!(setting.kind, Kind::Strings | Kind::Patterns)
                && let Some(scalar @ (Node::Str(_) | Node::Sym(_) | Node::Regexp { .. })) = &value
            {
                value = Some(Node::Seq(vec![scalar.clone()]));
            }
            match setting.name {
                "allowed_methods" => value = allowed_methods(&badge, value),
                "allowed_patterns" => value = allowed_patterns(&badge, value),
                "safe_auto_correct" => value = Some(Node::Bool(safe_autocorrect)),
                _ => {}
            }
            // A `nil` entry has removed a default one from the merged table
            // (`unset_nil`); it stays a removal, which a table read as
            // `table['key'] || fallback` tells from an entry never set.
            if setting.kind == Kind::Table
                && let (Some(Node::Map(table)), Some(Node::Map(defaults))) =
                    (&mut value, key.and_then(|key| get(&default, key)))
            {
                for (entry, _) in defaults {
                    if !table.iter().any(|(k, _)| k == entry) {
                        table.push((entry.clone(), Node::Null));
                    }
                }
            }
            let Some(value) = value else {
                continue;
            };
            if value.is_null() || key.is_some_and(|key| get(&default, key) == Some(&value)) {
                continue;
            }
            let key = key.unwrap_or(setting.name);
            // A value RuboCop takes that rustocop's setting does not is left
            // out with a warning.
            match to_toml(&value, setting.kind, &shown, name, key, &mut warnings)
                .map(|toml| setting.parse(name, &toml))
            {
                Some(Ok(parsed)) => values = values.with(setting.name, parsed),
                _ => warnings.push(format!(
                    "Warning: rustocop does not support {name}: {key}: {} (in {shown}); it is ignored.",
                    to_s(&value)
                )),
            }
        }
        if !values.is_empty() {
            settings.insert(name.to_owned(), values);
        }

        // The parameters that the config changes and rustocop does not
        // follow.
        let user = section(&hash, name);
        // RuboCop's cops read the old names of `AllowedMethods` and
        // `AllowedPatterns` too.
        let deprecated = |key: &str| {
            matches!(
                key,
                "IgnoredMethods" | "ExcludedMethods" | "IgnoredPatterns"
            )
        };
        let followed = |key: &str| {
            let read = |setting: &str| declared.iter().any(|s| s.name == setting);
            let read_deprecated = match key {
                "IgnoredPatterns" => read("allowed_patterns"),
                _ => read("allowed_methods") || read("allowed_patterns"),
            };
            OWN_KEYS.contains(&key)
                || (deprecated(key) && read_deprecated)
                || key.starts_with("Supported")
                || declared.iter().any(|s| s.is_rubocop_key(key))
        };
        // A nil removes the key, which a nil default does not change.
        let unchanged = |key: &str| {
            get(&badge, key).filter(|v| !v.is_null()) == get(&default, key).filter(|v| !v.is_null())
        };
        for (key, _) in &user {
            let Some(key) = key.as_str() else {
                continue;
            };
            // A parameter that RuboCop's defaults lack has its warning from
            // RuboCop's own check.
            let unknown = get(&default, key).is_none() && !deprecated(key);
            if followed(key) || unknown || unchanged(key) {
                continue;
            }
            warnings.push(unsupported(&shown, name, key));
        }
        // A parameter of RuboCop's own cop that an extension's defaults
        // change, and the config leaves: rubocop-rails' `AllowedReceivers`
        // of Style/CollectionCompact, say.
        if get(core, name).is_some() {
            for (key, value) in &section(&defaults, name) {
                let Some(key) = key.as_str() else {
                    continue;
                };
                if get(&user, key).is_some()
                    || get(&default, key).is_none_or(|core| core == value)
                    || followed(key)
                    || unchanged(key)
                {
                    continue;
                }
                let warning = format!(
                    "Warning: rustocop does not support {name}: {key}, which an extension's defaults set; it is ignored."
                );
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
    }

    // The extensions' cops: the sections of their defaults that name a cop
    // RuboCop's own defaults lack, run as `Registry#enabled?` says. A
    // section that other sections are under, such as rubocop-capybara's
    // `Capybara/RSpec`, is a department.
    let mut extension_cops = ExtensionCops {
        open: open_extensions,
        ..ExtensionCops::default()
    };
    for (key, _) in &defaults {
        let Some(name) = key.as_str() else {
            continue;
        };
        if !name.contains('/')
            || get(core, name).is_some()
            || registry.has_cop(name)
            || defaults
                .iter()
                .any(|(key, _)| key.as_str().and_then(department_of) == Some(name))
        {
            continue;
        }
        let department = match get(&config, department_of(name).unwrap_or(name)) {
            Some(Node::Map(department)) => Some(department),
            _ => None,
        };
        let options = section(&config, name);
        let (enabled, pending_held_back) = match enable_cop(name, &options, department, &all_cops) {
            Node::Bool(enabled) => (enabled, false),
            Node::Str(value) if value == "preview" => (preview, false),
            Node::Str(value) if value == "pending" => {
                let enabled = enabled_new_cop(&options, department, &all_cops);
                (enabled, !enabled)
            }
            _ => (false, false),
        };
        extension_cops.cops.push(ExtensionCop {
            name: intern(name),
            enabled,
            pending_held_back,
        });
    }
    // RuboCop has no config with a section for a cop that no file has defined,
    // so these are cops of the extensions that are not read.
    let configured: Vec<&'static str> = hash
        .iter()
        .filter_map(|(key, _)| key.as_str())
        .filter(|name| {
            open_extensions
                && name.contains('/')
                && get(&defaults, name).is_none()
                && !registry.has_cop(name)
                && !obsoletion::deprecated_cop_name(name)
        })
        .map(|name| &*name.to_owned().leak())
        .collect();
    // With a plugin's cops, RuboCop's registry is no longer rustocop's
    // fixed list of its own.
    if !extension_cops.cops.is_empty() || !registry.plugins().is_empty() || !configured.is_empty() {
        extension_cops.names = registry.cop_names();
        extension_cops.names.extend(
            extension_cops
                .cops
                .iter()
                .map(|cop| cop.name)
                .chain(configured),
        );
    }

    let mut config = ResolvedConfig::finish(
        Parts {
            root,
            ruby_version,
            ruby_version_source,
            new_cops,
            global_excludes,
            cop_settings,
            settings,
            gemspec_target,
        },
        registry,
    )?;
    config.include = include;
    config.cwd = cwd;
    config.warnings = warnings;
    config.rubocop_file = Some(path);
    config.extension_cops = std::sync::Arc::new(extension_cops);
    config.plugins = plugins;
    config.parser_error = parser_error;
    // `active_support_extensions_enabled?` and
    // `string_literals_frozen_by_default?`: the values, read for truth.
    config.active_support_extensions = truthy(get(&all_cops, "ActiveSupportExtensionsEnabled"));
    // RuboCop's own default, `progress`, does not take the place of `text`.
    if let Some(Node::Map(own)) = get(&hash, "AllCops")
        && let Some(name) = get(own, "DefaultFormatter").and_then(Node::as_str)
    {
        use clap::ValueEnum as _;
        match crate::output::Format::from_str(name, false) {
            Ok(format) if !format.unsupported() => config.default_formatter = format,
            _ => config.warnings.push(format!(
                "Warning: rustocop does not have the formatter {name} that `DefaultFormatter` names."
            )),
        }
    }
    config.display_cop_names = truthy(get(&all_cops, "DisplayCopNames"));
    config.extra_details = truthy(get(&all_cops, "ExtraDetails"));
    config.display_style_guide = truthy(get(&all_cops, "DisplayStyleGuide"));
    config.string_literals_frozen_by_default = get(&all_cops, "StringLiteralsFrozenByDefault")
        .filter(|value| !value.is_null())
        .map(|value| truthy(Some(value)));
    // Validated: a severity's name.
    if let Some(Node::Str(level) | Node::Sym(level)) = get(&all_cops, "FailLevel")
        && let Some(level) = Severity::parse(level)
    {
        config.fail_level = level;
    }
    Ok(config)
}

/// RuboCop's department of cop `name`: all but its last part.
fn department_of(name: &str) -> Option<&str> {
    name.rsplit_once('/').map(|(department, _)| department)
}

/// `name`, for the life of the process: the cop names of the extensions
/// that the configs of a run load, each kept once.
fn intern(name: &str) -> &'static str {
    static NAMES: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&interned) = names.get(name) {
        return interned;
    }
    let interned: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(interned);
    interned
}

/// `merge_with_default`: `config` over `defaults`, with
/// `DisabledByDefault`, `EnabledByDefault` and `Preview`.
fn merge_with_default(defaults: &Map, mut config: Map, preview: bool) -> Map {
    let base = apply_preview_defaults(defaults, preview);
    let all_cops = match get(&config, "AllCops") {
        Some(Node::Map(all_cops)) => all_cops.clone(),
        _ => Map::new(),
    };
    let disabled_by_default = truthy(get(&all_cops, "DisabledByDefault"));
    let enabled_by_default = truthy(get(&all_cops, "EnabledByDefault"));
    let mut default = base.clone();
    if disabled_by_default || enabled_by_default {
        for (_, params) in &mut default {
            if let Node::Map(params) = params {
                set(params, "Enabled", Node::Bool(!disabled_by_default));
            }
        }
    }
    if disabled_by_default {
        // `handle_disabled_by_default`.
        let departments: Vec<String> = config
            .iter()
            .filter_map(|(key, params)| {
                let key = key.as_str()?;
                (!key.contains('/') && truthy(params.get("Enabled"))).then(|| key.to_owned())
            })
            .collect();
        for department in departments {
            let prefix = format!("{department}/");
            for (cop, params) in &mut default {
                let Some(cop) = cop.as_str() else {
                    continue;
                };
                if !cop.starts_with(&prefix) {
                    continue;
                }
                let original = get(&base, cop)
                    .and_then(|params| params.get("Enabled").cloned())
                    .unwrap_or(Node::Null);
                if let Node::Map(params) = params {
                    set(params, "Enabled", original);
                }
            }
        }
        for (_, params) in &mut config {
            if let Node::Map(params) = params
                && get(params, "Enabled").is_none()
            {
                params.insert(0, (Node::from("Enabled"), Node::Bool(true)));
            }
        }
    }
    override_enabled_for_disabled_departments(&default, &mut config);
    let mode = with_preview_exclude_merge(get(&config, "inherit_mode").cloned(), preview);
    let options = MergeOptions {
        inherit_mode: mode.as_ref(),
        unset_nil: true,
    };
    merge(&default, &config, &options)
}

/// `apply_preview_defaults`: a section's `Preview` settings apply with
/// `Preview: true`, and are dropped otherwise.
fn apply_preview_defaults(defaults: &Map, preview: bool) -> Map {
    let mut defaults = defaults.clone();
    for (_, params) in &mut defaults {
        let Node::Map(params) = params else {
            continue;
        };
        if !matches!(get(params, "Preview"), Some(Node::Map(_))) {
            continue;
        }
        let Some(Node::Map(preview_params)) = super::remove(params, "Preview") else {
            continue;
        };
        if preview {
            for (key, value) in preview_params {
                super::set_node(params, key, value);
            }
        }
    }
    defaults
}

/// RuboCop's `Config#enable_cop?`.
fn enable_cop(name: &str, options: &Map, department: Option<&Map>, all_cops: &Map) -> Node {
    if get(options, "Enabled") == Some(&Node::Bool(true)) || name == "Lint/Syntax" {
        return Node::Bool(true);
    }
    let enabled = get(options, "Enabled")
        .cloned()
        .unwrap_or_else(|| Node::Bool(!truthy(get(all_cops, "DisabledByDefault"))));
    if enabled == Node::from("override_department") {
        return Node::Bool(true);
    }
    if department.is_some_and(|department| get(department, "Enabled") == Some(&Node::Bool(false))) {
        return Node::Bool(false);
    }
    enabled
}

/// RuboCop's `Config#enabled_new_cop?`: whether a pending cop runs, by the
/// `NewCops` of its department or of `AllCops`.
fn enabled_new_cop(options: &Map, department: Option<&Map>, all_cops: &Map) -> bool {
    let setting = department
        .and_then(|department| get(department, "NewCops"))
        .filter(|setting| truthy(Some(setting)))
        .or_else(|| get(all_cops, "NewCops"));
    let setting = setting.map(to_s).unwrap_or_default();
    match setting.as_str() {
        "enable" => true,
        "" | "pending" | "disable" => false,
        version => {
            let added = get(options, "VersionAdded").map(to_s).unwrap_or_default();
            match (comparable_version(&added), comparable_version(version)) {
                (Some(added), Some(pinned)) => added <= pinned,
                _ => false,
            }
        }
    }
}

/// `Gem::Version` of a version string that starts with a digit, as numbers.
fn comparable_version(text: &str) -> Option<Vec<u64>> {
    if !text.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut parts: Vec<u64> = text
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    while parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

/// RuboCop's `Config#for_badge`: the department's section under the cop's,
/// with the `Exclude` lists of both.
fn for_badge(department: Option<&Map>, options: &Map) -> Map {
    let Some(department) = department else {
        return options.clone();
    };
    let mut merged = department.clone();
    for (key, value) in options {
        super::set_node(&mut merged, key.clone(), value.clone());
    }
    if let (Some(department), Some(own)) = (get(department, "Exclude"), get(options, "Exclude")) {
        let joined = super::union(array(department), array(own));
        set(&mut merged, "Exclude", Node::Seq(joined));
    }
    merged
}

/// `AllowedMethods` with the deprecated `IgnoredMethods` and
/// `ExcludedMethods`, as RuboCop's `AllowedMethods#allowed_methods` reads
/// them.
fn allowed_methods(badge: &Map, value: Option<Node>) -> Option<Node> {
    let deprecated = deprecated_methods(badge);
    if deprecated.is_empty() || deprecated.iter().any(|v| matches!(v, Node::Regexp { .. })) {
        return value;
    }
    let mut list = array(value.as_ref().unwrap_or(&Node::Null));
    list.extend(deprecated);
    Some(Node::Seq(list))
}

/// `AllowedPatterns` with the deprecated `IgnoredPatterns`, and the
/// deprecated method lists when one of them is a regexp, as RuboCop's
/// `AllowedPattern#allowed_patterns` reads them.
fn allowed_patterns(badge: &Map, value: Option<Node>) -> Option<Node> {
    let ignored = array(get(badge, "IgnoredPatterns").unwrap_or(&Node::Null));
    let deprecated = deprecated_methods(badge);
    let regexps = deprecated.iter().any(|v| matches!(v, Node::Regexp { .. }));
    if ignored.is_empty() && !regexps {
        return value;
    }
    let mut list = array(value.as_ref().unwrap_or(&Node::Null));
    list.extend(ignored);
    if regexps {
        list.extend(deprecated);
    }
    Some(Node::Seq(list))
}

fn deprecated_methods(badge: &Map) -> Vec<Node> {
    let mut values = array(get(badge, "IgnoredMethods").unwrap_or(&Node::Null));
    values.extend(array(get(badge, "ExcludedMethods").unwrap_or(&Node::Null)));
    values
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
            let mut list = Vec::new();
            for item in items {
                match item {
                    Node::Seq(inner) => list.push(toml::Value::Array(
                        inner
                            .iter()
                            .map(|i| element(i, warnings))
                            .collect::<Option<_>>()?,
                    )),
                    other => list.push(element(other, warnings)?),
                }
            }
            Some(toml::Value::Array(list))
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
    let mut rest = source;
    let mut classes = 0_usize;
    while let Some(c) = rest.chars().next() {
        let mut length = c.len_utf8();
        let ruby = match c {
            '\\' => {
                let escaped = rest[1..].chars().next()?;
                length += escaped.len_utf8();
                // `\p{Word}`, `\u{1F600}`.
                if matches!(escaped, 'p' | 'P' | 'u' | 'x') && rest[2..].starts_with('{') {
                    length = rest.find('}')? + 1;
                }
                match &rest[..length] {
                    r"\Z" if classes == 0 => r"(?:\n?\z)",
                    r"\h" => "[0-9a-fA-F]",
                    r"\H" => "[^0-9a-fA-F]",
                    // A literal in Ruby, the edge of a word here.
                    r"\<" => "<",
                    r"\>" => ">",
                    // Ruby's `\p{Word}` is the `regex` crate's Unicode `\w`.
                    r"\p{Word}" | r"\p{word}" => r"\w",
                    r"\P{Word}" | r"\P{word}" => r"\W",
                    escape => escape,
                }
            }
            '{' if classes == 0 => {
                // `{n}`, `{n,}`, `{n,m}` and `{,m}` repeat; else a literal.
                let bounds = rest[1..].split_once('}').map_or("", |(bounds, _)| bounds);
                let (min, max) = bounds.split_once(',').unwrap_or((bounds, bounds));
                let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
                match (min, max) {
                    _ if !digits(min) || !digits(max) => r"\{",
                    ("", "") => r"\{",
                    ("", _) => "{0",
                    _ => "{",
                }
            }
            _ => {
                match c {
                    '[' => classes += 1,
                    ']' => classes = classes.saturating_sub(1),
                    _ => {}
                }
                &rest[..length]
            }
        };
        regex.push_str(ruby);
        rest = &rest[length..];
    }
    regex::bytes::Regex::new(&regex).is_ok().then_some(regex)
}

/// The warning for a setting that rustocop leaves out.
fn unsupported(shown: &str, section: &str, key: &str) -> String {
    format!("Warning: rustocop does not support {section}: {key} (in {shown}); it is ignored.")
}
