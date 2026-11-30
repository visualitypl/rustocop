//! RuboCop's `ConfigObsoletion`: the cops and parameters that RuboCop
//! renamed, removed, split or moved to an extension, from its
//! `config/obsoletion.yml`, a copy of RuboCop 1.92's (MIT License, Copyright
//! (c) 2012-26 Bozhidar Batsov).

use std::sync::LazyLock;

use super::{Map, array, get};
use crate::config::yaml::{self, Node};

const RULES_YML: &str = include_str!("obsoletion.yml");

/// A rule about a cop.
enum CopRule {
    Renamed {
        old: String,
        new: String,
        warning: bool,
    },
    Removed {
        old: String,
        reason: Option<String>,
        alternatives: Vec<String>,
        warning: bool,
    },
    Split {
        old: String,
        alternatives: Vec<String>,
    },
    Extracted {
        old: String,
        gem: String,
    },
}

/// A rule about a parameter of a cop.
struct ParameterRule {
    cop: String,
    parameter: String,
    /// `changed_enforced_styles`: the value that the rule is about.
    value: Option<String>,
    alternative: Option<String>,
    alternatives: Vec<String>,
    reason: Option<String>,
    warning: bool,
    minimum_ruby_version: Option<f64>,
}

struct Rules {
    cops: Vec<CopRule>,
    parameters: Vec<ParameterRule>,
}

static RULES: LazyLock<Rules> = LazyLock::new(load_rules);

fn load_rules() -> Rules {
    let root = yaml::load(RULES_YML, "obsoletion.yml")
        .expect("RuboCop's obsoletion.yml is valid")
        .root;
    let empty = Map::new();
    let section = |name: &str| match root.get(name) {
        Some(Node::Map(section)) => section,
        _ => &empty,
    };
    let text = |node: Option<&Node>| node.and_then(Node::as_str).map(str::to_owned);
    let names = |node: Option<&Node>| -> Vec<String> {
        array(node.unwrap_or(&Node::Null))
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect()
    };
    let severity = |node: &Node| node.get("severity").and_then(Node::as_str) == Some("warning");
    let mut cops = Vec::new();
    for (name, rule) in section("renamed") {
        let (Some(old), false) = (name.as_str(), rule.is_null()) else {
            continue;
        };
        let (new, warning) = match rule {
            Node::Map(_) => (
                text(rule.get("new_name")).unwrap_or_default(),
                severity(rule),
            ),
            other => (other.as_str().unwrap_or_default().to_owned(), false),
        };
        cops.push(CopRule::Renamed {
            old: old.to_owned(),
            new,
            warning,
        });
    }
    for (name, rule) in section("removed") {
        let (Some(old), false) = (name.as_str(), rule.is_null()) else {
            continue;
        };
        cops.push(CopRule::Removed {
            old: old.to_owned(),
            reason: text(rule.get("reason")),
            alternatives: names(rule.get("alternatives")),
            warning: severity(rule),
        });
    }
    for (name, rule) in section("split") {
        let (Some(old), false) = (name.as_str(), rule.is_null()) else {
            continue;
        };
        cops.push(CopRule::Split {
            old: old.to_owned(),
            alternatives: names(rule.get("alternatives")),
        });
    }
    for (name, rule) in section("extracted") {
        let (Some(old), Some(gem)) = (name.as_str(), rule.as_str()) else {
            continue;
        };
        cops.push(CopRule::Extracted {
            old: old.to_owned(),
            gem: gem.to_owned(),
        });
    }
    let mut parameters = Vec::new();
    for (kind, styles) in [
        ("changed_parameters", false),
        ("changed_enforced_styles", true),
    ] {
        let Some(Node::Seq(entries)) = root.get(kind) else {
            continue;
        };
        for entry in entries {
            for cop in names(entry.get("cops")) {
                for parameter in names(entry.get("parameters")) {
                    parameters.push(ParameterRule {
                        cop: cop.clone(),
                        parameter,
                        value: styles.then(|| text(entry.get("value"))).flatten(),
                        alternative: text(entry.get("alternative")),
                        alternatives: names(entry.get("alternatives")),
                        reason: text(entry.get("reason")),
                        warning: severity(entry),
                        minimum_ruby_version: match entry.get("minimum_ruby_version") {
                            Some(Node::Float(version)) => Some(*version),
                            Some(Node::Int(version)) => Some(*version as f64),
                            _ => None,
                        },
                    });
                }
            }
        }
    }
    Rules { cops, parameters }
}

impl CopRule {
    fn old_name(&self) -> &str {
        match self {
            CopRule::Renamed { old, .. }
            | CopRule::Removed { old, .. }
            | CopRule::Split { old, .. }
            | CopRule::Extracted { old, .. } => old,
        }
    }
}

/// `ConfigObsoletion.deprecated_cop_name?`: a name that a cop rule is about.
pub(crate) fn deprecated_cop_name(name: &str) -> bool {
    RULES.cops.iter().any(|rule| rule.old_name() == name)
}

/// `ConfigObsoletion.deprecated_names_for`: the old names of a renamed cop.
pub(crate) fn deprecated_names_for(cop: &str) -> Vec<&'static str> {
    RULES
        .cops
        .iter()
        .filter_map(|rule| match rule {
            CopRule::Renamed { old, new, .. } if new == cop => Some(old.as_str()),
            _ => None,
        })
        .collect()
}

/// RuboCop's `ruby_version` of a rule, `minimum_ruby_version`.
fn applies(rule: &ParameterRule, target_ruby: Option<f64>) -> bool {
    match (rule.minimum_ruby_version, target_ruby) {
        (Some(minimum), Some(target)) => target >= minimum,
        _ => true,
    }
}

/// `to_sentence`.
fn to_sentence(items: &[String], connector: &str) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} {connector} {last}", init.join(", ")),
    }
}

/// The messages of the rules that `hash`, a config file shown as `shown`,
/// breaks: the errors of `reject_obsolete!` and the warnings. `extensions`
/// are the plugins and features loaded.
pub(crate) fn check(
    hash: &Map,
    shown: &str,
    extensions: &[String],
    target_ruby: Option<f64>,
) -> (Vec<String>, Vec<String>) {
    let has = |name: &str| get(hash, name).is_some();
    let quoted =
        |names: &[String]| -> Vec<String> { names.iter().map(|n| format!("`{n}`")).collect() };
    let obsolete = |message: String| {
        format!("{message}\n(obsolete configuration found in {shown}, please update it)")
    };
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for rule in &RULES.cops {
        let old = rule.old_name();
        let short = old.rsplit_once('/').map_or(old, |(_, cop)| cop);
        let (message, warning) = match rule {
            CopRule::Extracted { gem, .. } => {
                if extensions.iter().any(|name| name == gem) {
                    continue;
                }
                let department = old.rsplit_once('/').map_or("", |(d, _)| d);
                let affected = if old.ends_with('*') {
                    hash.iter()
                        .filter_map(|(key, _)| key.as_str())
                        .filter(|key| {
                            *key == department || key.starts_with(&format!("{department}/"))
                        })
                        .count()
                } else {
                    usize::from(has(old))
                };
                if affected == 0 {
                    continue;
                }
                let name = if affected > 1 {
                    format!("`{department}` cops have")
                } else {
                    format!("`{old}` has")
                };
                (format!("{name} been extracted to the `{gem}` gem."), false)
            }
            _ if !has(old) && !has(short) => continue,
            CopRule::Renamed { new, warning, .. } => {
                let department = |name: &str| {
                    name.rsplit_once('/')
                        .map(|(d, c)| (d.to_owned(), c.to_owned()))
                };
                let moved = matches!(
                    (department(old), department(new)),
                    (Some((a, x)), Some((b, y))) if a != b && x == y
                );
                let verb = if moved { "moved" } else { "renamed" };
                (
                    format!("The `{old}` cop has been {verb} to `{new}`."),
                    *warning,
                )
            }
            CopRule::Removed {
                reason,
                alternatives,
                warning,
                ..
            } => {
                let base = format!("The `{old}` cop has been removed");
                let message = if let Some(reason) = reason {
                    format!("{base} since {}.", reason.trim_end_matches('\n'))
                } else if !alternatives.is_empty() {
                    format!(
                        "{base}. Please use {} instead.",
                        to_sentence(&quoted(alternatives), "and/or")
                    )
                } else {
                    format!("{base}.")
                };
                (message, *warning)
            }
            CopRule::Split { alternatives, .. } => (
                format!(
                    "The `{old}` cop has been split into {}.",
                    to_sentence(&quoted(alternatives), "and")
                ),
                false,
            ),
        };
        if warning {
            warnings.push(obsolete(message));
        } else {
            errors.push(obsolete(message));
        }
    }
    for rule in &RULES.parameters {
        let Some(Node::Map(section)) = get(hash, &rule.cop) else {
            continue;
        };
        let Some(value) = get(section, &rule.parameter) else {
            continue;
        };
        if !applies(rule, target_ruby) {
            continue;
        }
        let (cop, parameter) = (&rule.cop, &rule.parameter);
        let message = match &rule.value {
            Some(style) => {
                if value.as_str() != Some(style.as_str()) {
                    continue;
                }
                let base =
                    format!("obsolete `{parameter}: {style}` (for `{cop}`) found in {shown}");
                match &rule.alternative {
                    Some(alternative) => format!(
                        "{base}\n`{parameter}: {style}` has been renamed to `{parameter}: {}`.",
                        alternative.trim_end_matches('\n')
                    ),
                    None => format!(
                        "{base}\n{}",
                        rule.reason
                            .as_deref()
                            .unwrap_or_default()
                            .trim_end_matches('\n')
                    ),
                }
            }
            None => {
                let base =
                    format!("obsolete parameter `{parameter}` (for `{cop}`) found in {shown}");
                if let Some(alternative) = &rule.alternative {
                    format!(
                        "{base}\n`{parameter}` has been renamed to `{}`.",
                        alternative.trim_end_matches('\n')
                    )
                } else if !rule.alternatives.is_empty() {
                    format!(
                        "{base}\n`{parameter}` has been renamed to {}.",
                        to_sentence(&quoted(&rule.alternatives), "and/or")
                    )
                } else {
                    format!(
                        "{base}\n{}",
                        rule.reason
                            .as_deref()
                            .unwrap_or_default()
                            .trim_end_matches('\n')
                    )
                }
            }
        };
        if rule.warning {
            warnings.push(message);
        } else {
            errors.push(message);
        }
    }
    (errors, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(text: &str) -> Map {
        match yaml::load(text, "x").unwrap().root {
            Node::Map(map) => map,
            _ => Map::new(),
        }
    }

    #[test]
    fn rules_give_rubocops_messages() {
        let (errors, warnings) = check(
            &hash(
                "Metrics/LineLength:\n  Max: 10\nNaming/PredicateName:\n  Enabled: false\nRails/Output:\n  Enabled: false\nStyle/IfUnlessModifier:\n  MaxLineLength: 80\nMetrics/BlockLength:\n  ExcludedMethods: [a]\n",
            ),
            ".rubocop.yml",
            &[],
            None,
        );
        assert_eq!(
            errors,
            [
                "The `Metrics/LineLength` cop has been moved to `Layout/LineLength`.\n(obsolete configuration found in .rubocop.yml, please update it)",
                "`Rails/*` has been extracted to the `rubocop-rails` gem.\n(obsolete configuration found in .rubocop.yml, please update it)",
                "obsolete parameter `MaxLineLength` (for `Style/IfUnlessModifier`) found in .rubocop.yml\n`Style/IfUnlessModifier: MaxLineLength` has been removed. Use `Layout/LineLength: Max` instead",
            ]
        );
        assert_eq!(
            warnings,
            [
                "The `Naming/PredicateName` cop has been renamed to `Naming/PredicatePrefix`.\n(obsolete configuration found in .rubocop.yml, please update it)",
                "obsolete parameter `ExcludedMethods` (for `Metrics/BlockLength`) found in .rubocop.yml\n`ExcludedMethods` has been renamed to `AllowedMethods` and/or `AllowedPatterns`.",
            ]
        );
        let (errors, _) = check(
            &hash("Rails/Output:\n  Enabled: false\n"),
            "x",
            &["rubocop-rails".into()],
            None,
        );
        assert!(errors.is_empty());
        assert!(deprecated_cop_name("Naming/PredicateName"));
        assert_eq!(
            deprecated_names_for("Naming/PredicatePrefix"),
            ["Naming/PredicateName", "Style/PredicateName"]
        );
    }
}
