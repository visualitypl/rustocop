//! RuboCop's `ConfigValidator#validate`, which runs on every config file
//! that RuboCop loads, with its errors and warnings.

use anyhow::{Result, bail};

use super::{Map, get, obsoletion, truthy};
use crate::{config::yaml::Node, cops::Registry, offense::Department};

/// The parameters that any cop takes (`COMMON_PARAMS`).
const COMMON_PARAMS: &[&str] = &[
    "Exclude",
    "Include",
    "Severity",
    "inherit_mode",
    "AutoCorrect",
    "StyleGuide",
    "Details",
    "Enabled",
    "Reference",
    "References",
    "Safe",
    "SafeAutoCorrect",
];

/// The parameters that RuboCop does not list as supported.
const INTERNAL_PARAMS: &[&str] = &[
    "Description",
    "StyleGuide",
    "Preview",
    "VersionAdded",
    "VersionChanged",
    "VersionRemoved",
    "Reference",
    "References",
    "Safe",
    "SafeAutoCorrect",
];

const NEW_COPS_VALUES: &[&str] = &["pending", "disable", "enable"];

const SEVERITIES: &[&str] = &[
    "info",
    "refactor",
    "convention",
    "warning",
    "error",
    "fatal",
];

/// What a config file is checked against.
pub(crate) struct Checks<'a> {
    /// RuboCop's default config with the extensions' defaults.
    pub(crate) defaults: &'a Map,
    pub(crate) registry: &'a Registry,
    /// The plugins and features that the configs load.
    pub(crate) extensions: &'a [String],
    /// Whether an extension's cops are unknown, so that a name rustocop
    /// does not know may be one of them.
    pub(crate) open_extensions: bool,
}

/// Check `hash`, the config file shown as `shown`, as RuboCop does.
pub(crate) fn validate(
    hash: &Map,
    shown: &str,
    checks: &Checks,
    warnings: &mut Vec<String>,
) -> Result<()> {
    check_cop_config_value(hash, None)?;
    for (name, section) in hash {
        if let Node::Map(section) = section
            && get(section, "Safe") == Some(&Node::Bool(false))
            && get(section, "SafeAutoCorrect") == Some(&Node::Bool(true))
        {
            bail!(
                "Unsafe cops cannot have a safe autocorrection (section {} in {shown})",
                to_s(name)
            );
        }
    }
    type Entry = (Node, Node);
    let (valid, invalid): (Vec<&Entry>, Vec<&Entry>) = hash
        .iter()
        .partition(|(name, _)| super::get_node(checks.defaults, name).is_some());
    for (name, section) in &valid {
        match section {
            Node::Null => bail!("empty section {} found in {shown}", inspect(name)),
            Node::Map(_) => {}
            other => bail!(
                "The configuration for {} in {shown} is not a Hash.\n\nFound: {}",
                inspect(name),
                inspect(other)
            ),
        }
    }
    // RuboCop's default target is Ruby 2.7.
    let target_ruby = match get(hash, "AllCops").and_then(|a| a.get("TargetRubyVersion")) {
        Some(Node::Float(version)) => Some(*version),
        Some(Node::Int(version)) => Some(*version as f64),
        Some(Node::Str(version)) => version.parse().ok(),
        _ => Some(2.7),
    };
    let (errors, obsolete) = obsoletion::check(hash, shown, checks.extensions, target_ruby);
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    if !obsolete.is_empty() {
        warnings.push(format!("Warning: {}", obsolete.join("\n")));
    }
    let mut unknown = Vec::new();
    for (name, _) in &invalid {
        let Some(name) = name.as_str() else {
            unknown.push(format!(
                "unrecognized cop or department {} found in {shown}",
                to_s(name)
            ));
            continue;
        };
        if known(name, checks) || obsoletion::deprecated_cop_name(name) || name == "inherit_mode" {
            continue;
        }
        let core = Department::parse(name.rsplit_once('/').map_or(name, |(d, _)| d)).is_some();
        if checks.open_extensions {
            if core {
                warnings.push(format!(
                    "Warning: {name} in {shown} is not a rustocop cop; it is ignored."
                ));
            }
            continue;
        }
        let mut message = format!("unrecognized cop or department {name} found in {shown}");
        // RuboCop's registry has the cops of the plugins loaded so far.
        let with_plugins;
        let registry = if checks
            .extensions
            .iter()
            .any(|e| Registry::PLUGINS.contains(&e.as_str()))
        {
            with_plugins = Registry::with_plugins(checks.extensions);
            &with_plugins
        } else {
            checks.registry
        };
        if let Some(suggestion) = registry.config_suggestion(name) {
            message = format!("{message}\n{suggestion}");
        }
        unknown.push(message);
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
        && !NEW_COPS_VALUES.iter().any(|v| *value == Node::from(*v))
    {
        bail!(
            "invalid {} for `NewCops` found in {shown}\nValid choices are: {}",
            to_s(value),
            NEW_COPS_VALUES.join(", ")
        );
    }
    if let Some(value) = get(all_cops, "FailLevel")
        && !value.is_null()
        && !matches!(value, Node::Str(level) | Node::Sym(level) if SEVERITIES.contains(&level.as_str()))
    {
        bail!(
            "invalid {} for `FailLevel` found in {shown}\nValid choices are: {}",
            to_s(value),
            SEVERITIES.join(", ")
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
    for (name, section) in hash {
        let (Some(name), Node::Map(section)) = (name.as_str(), section) else {
            continue;
        };
        if name == "AllCops" || !department(name, checks) {
            continue;
        }
        let Some(value) = get(section, "NewCops") else {
            continue;
        };
        let version = match value {
            Node::Float(_) | Node::Int(_) => true,
            Node::Str(text) => {
                !text.is_empty()
                    && text
                        .split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            }
            _ => false,
        };
        if !value.is_null() && !version && !NEW_COPS_VALUES.iter().any(|v| *value == Node::from(*v))
        {
            bail!(
                "invalid {} for `NewCops` found in {shown}\nValid choices for a department are: {}, or a version string like '1.50'",
                to_s(value),
                NEW_COPS_VALUES.join(", ")
            );
        }
    }
    for (name, section) in &valid {
        let (Some(name), Node::Map(section)) = (name.as_str(), section) else {
            continue;
        };
        let Some(Node::Map(defaults)) = get(checks.defaults, name) else {
            continue;
        };
        for (param, _) in section {
            let Some(param) = param.as_str() else {
                continue;
            };
            if COMMON_PARAMS.contains(&param)
                || get(defaults, param).is_some()
                || (param == "NewCops" && department(name, checks))
            {
                continue;
            }
            let supported: Vec<&str> = defaults
                .iter()
                .filter_map(|(key, _)| key.as_str())
                .filter(|key| !INTERNAL_PARAMS.contains(key))
                .collect();
            warnings.push(format!(
                "Warning: {name} does not support {param} parameter.\n\nSupported parameters are:\n\n  - {}",
                supported.join("\n  - ")
            ));
        }
        for (style_name, style) in section {
            let Some(style_name) = style_name
                .as_str()
                .filter(|key| key.starts_with("Enforced"))
            else {
                continue;
            };
            let supported_key = style_name
                .replacen("Enforced", "Supported", 1)
                .replacen("Style", "Styles", 1);
            let Some(Node::Seq(valid_styles)) = get(defaults, &supported_key) else {
                continue;
            };
            if valid_styles.contains(style) {
                continue;
            }
            let multiple = truthy(get(defaults, "AllowMultipleStyles"))
                && matches!(style, Node::Seq(items) if items.iter().all(|i| valid_styles.contains(i)));
            if multiple {
                continue;
            }
            let choices: Vec<String> = valid_styles.iter().map(to_s).collect();
            bail!(
                "invalid {style_name} '{}' for {name} found in {shown}\nValid choices are: {}",
                to_s(style),
                choices.join(", ")
            );
        }
    }
    if let Some(syntax) = get(hash, "Lint/Syntax")
        && truthy(Some(syntax))
        && let (Some(Node::Map(own)), Some(Node::Map(default))) =
            (Some(syntax), get(checks.defaults, "Lint/Syntax"))
        && super::merge(default, own, &super::MergeOptions::default()) != *default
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

/// Whether `name` is a cop or department that RuboCop's registry would
/// know: rustocop's, or an extension's that the defaults name.
fn known(name: &str, checks: &Checks) -> bool {
    checks.registry.has_cop(name) || department(name, checks)
}

/// Whether `name` is a department of the registry or of an extension.
fn department(name: &str, checks: &Checks) -> bool {
    let prefix = format!("{name}/");
    Department::parse(name).is_some()
        || checks
            .defaults
            .iter()
            .filter_map(|(key, _)| key.as_str())
            .any(|key| key.starts_with(&prefix))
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

/// Ruby's `to_s` of a value, for messages.
pub(crate) fn to_s(node: &Node) -> String {
    match node {
        Node::Null => String::new(),
        Node::Bool(flag) => flag.to_string(),
        Node::Int(int) => int.to_string(),
        Node::Float(float) => format!("{float:?}"),
        Node::Str(text) | Node::Sym(text) => text.clone(),
        other => inspect(other),
    }
}

/// Ruby's `inspect`, for messages.
pub(crate) fn inspect(node: &Node) -> String {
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
