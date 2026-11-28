//! The settings a cop takes in `rustocop.toml`, beyond `enabled` and
//! `exclude`.
//!
//! A cop declares its settings ([`Cop::settings`](super::Cop::settings)) and
//! builds a copy of itself from their values
//! ([`Cop::configure`](super::Cop::configure)). The config and the import of
//! a `.rubocop.yml` read the declarations, so a new setting needs no code in
//! either: declare it on the cop and read it in `configure`.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use regex::bytes::Regex;

/// A setting that a cop declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    /// The key in `rustocop.toml`: the name of the parameter in RuboCop, in
    /// snake case (`EnforcedStyle` is `enforced_style`).
    pub name: &'static str,
    /// The values that the setting takes.
    pub kind: Kind,
}

/// The values that a setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A whole number of at least 1.
    Count,
    /// A whole number, 0 or more, read as a [`Kind::Count`] value.
    Size,
    /// One of these strings.
    Choice(&'static [&'static str]),
    /// One of these strings ([`Value::Choice`]), or a list of them
    /// ([`Value::Choices`]).
    Choices(&'static [&'static str]),
    /// A list of regular expressions, in the syntax of the `regex` crate.
    Patterns,
    /// One regular expression, in the syntax of the `regex` crate.
    Pattern,
    /// `true` or `false`.
    Flag,
    /// A table from some of these keys to a pair of delimiter characters
    /// (`"()"`).
    Delimiters(&'static [&'static str]),
    /// A list of strings.
    Strings,
    /// A table from strings to strings or `false` (RuboCop's `nil`), laid
    /// over the cop's default table as a `.rubocop.yml` is. A symbol keeps
    /// its colon (`":any?"`), as RuboCop tells it from a string.
    Table,
    /// A table from group names to lists of strings (a single string is a
    /// list of one, `false` RuboCop's `nil`), laid over the cop's default
    /// groups; or a plain list of strings, which replaces them.
    Groups,
}

/// `max`, RuboCop's `Max`.
pub const MAX: Setting = Setting {
    name: "max",
    kind: Kind::Count,
};

/// The value of a setting, valid for its [`Kind`].
#[derive(Debug, Clone)]
pub enum Value {
    Count(usize),
    /// The string as the setting declares it.
    Choice(&'static str),
    /// The strings as the setting declares them, in the order given.
    Choices(Vec<&'static str>),
    Patterns(Vec<Regex>),
    Pattern(Regex),
    Flag(bool),
    /// The keys as the setting declares them, with their two characters.
    Delimiters(Vec<(&'static str, [char; 2])>),
    Strings(Vec<String>),
    Table(Vec<(String, Option<String>)>),
    /// `list` when the setting is a plain list, kept as one group.
    Groups {
        list: bool,
        groups: Vec<(String, Option<Vec<String>>)>,
    },
}

/// A [`Kind::Table`] laid over a cop's default table as RuboCop's
/// `merge_with_default` does (`unset_nil`): an entry replaces the default
/// one of its key, `false` (`nil`) removes it, and other keys follow in the
/// order given, `false` ones too.
pub fn lay_over(
    default: &[(&str, &str)],
    user: &[(String, Option<String>)],
) -> Vec<(String, Option<String>)> {
    let mut table: Vec<(String, Option<String>)> = default
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    for (key, value) in user {
        match table.iter().position(|(k, _)| k == key) {
            Some(i) if default.iter().any(|(k, _)| k == key) && value.is_none() => {
                table.remove(i);
            }
            Some(i) => table[i].1 = value.clone(),
            None => table.push((key.clone(), value.clone())),
        }
    }
    table
}

/// The entries of a table whose key is a symbol (`":any?"`), as method
/// names, with their value without a colon: RuboCop looks up a method's
/// name, a symbol, so a string key never matches. Entries without a value
/// are left out.
pub fn symbol_entries(table: &[(String, Option<String>)]) -> Vec<(String, String)> {
    table
        .iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix(':')?;
            let value = value.as_deref()?;
            Some((
                name.to_owned(),
                value.strip_prefix(':').unwrap_or(value).to_owned(),
            ))
        })
        .collect()
}

/// A TOML array of strings.
fn strings(entries: &[toml::Value]) -> Result<Vec<String>> {
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .context("not a list of strings")
        })
        .collect()
}

impl Setting {
    /// Whether `key` is the name of this setting in a `.rubocop.yml`.
    // Compares without case and underscores, which needs no table
    // of acronyms (`AllowURI`). A key in the wrong case matches too, and
    // RuboCop ignores such a key; convert the name if that ever matters.
    pub fn is_rubocop_key(&self, key: &str) -> bool {
        key.eq_ignore_ascii_case(&self.name.replace('_', ""))
    }

    /// The value that `raw` gives this setting of `cop`.
    pub fn parse(&self, cop: &str, raw: &toml::Value) -> Result<Value> {
        let name = self.name;
        match (self.kind, raw) {
            (Kind::Count, toml::Value::Integer(count)) => match usize::try_from(*count) {
                Ok(count) if count > 0 => Ok(Value::Count(count)),
                _ => bail!("`{name}` for `{cop}` must be at least 1"),
            },
            (Kind::Count, _) => bail!("`{name}` for `{cop}` must be a whole number"),
            (Kind::Size, toml::Value::Integer(size)) => match usize::try_from(*size) {
                Ok(size) => Ok(Value::Count(size)),
                _ => bail!("`{name}` for `{cop}` must be at least 0"),
            },
            (Kind::Size, _) => bail!("`{name}` for `{cop}` must be a whole number"),
            (Kind::Choice(choices), toml::Value::String(text)) => {
                if let Some(choice) = choices.iter().find(|choice| *choice == text) {
                    return Ok(Value::Choice(choice));
                }
                let known: Vec<_> = choices.iter().map(|c| format!("\"{c}\"")).collect();
                bail!(
                    "unknown `{name} = \"{text}\"` for `{cop}`; use {}",
                    known.join(" or ")
                )
            }
            (Kind::Choice(_), _) => bail!("`{name}` for `{cop}` must be a string"),
            (Kind::Choices(choices), toml::Value::String(_) | toml::Value::Array(_)) => {
                let entries = match raw {
                    toml::Value::Array(entries) => entries.iter().collect(),
                    single => vec![single],
                };
                let mut picked = Vec::new();
                for entry in entries {
                    let Some(text) = entry.as_str() else {
                        bail!("`{name}` for `{cop}` must be a string or a list of strings");
                    };
                    let Some(choice) = choices.iter().find(|choice| **choice == text) else {
                        let known: Vec<_> = choices.iter().map(|c| format!("\"{c}\"")).collect();
                        bail!(
                            "unknown `{name}` value \"{text}\" for `{cop}`; use {}",
                            known.join(" or ")
                        )
                    };
                    picked.push(*choice);
                }
                if picked.is_empty() {
                    bail!("`{name}` for `{cop}` must name at least one value");
                }
                Ok(match raw {
                    toml::Value::Array(_) => Value::Choices(picked),
                    _ => Value::Choice(picked[0]),
                })
            }
            (Kind::Choices(_), _) => {
                bail!("`{name}` for `{cop}` must be a string or a list of strings")
            }
            (Kind::Patterns, toml::Value::Array(entries)) => {
                let compile = |entry: &toml::Value| {
                    let Some(pattern) = entry.as_str() else {
                        bail!("`{name}` for `{cop}` must be a list of strings");
                    };
                    Regex::new(pattern)
                        .with_context(|| format!("invalid `{name}` entry `{pattern}` for `{cop}`"))
                };
                let patterns = entries.iter().map(compile).collect::<Result<_>>()?;
                Ok(Value::Patterns(patterns))
            }
            (Kind::Patterns, _) => bail!("`{name}` for `{cop}` must be a list of strings"),
            (Kind::Pattern, toml::Value::String(pattern)) => Regex::new(pattern)
                .map(Value::Pattern)
                .with_context(|| format!("invalid `{name}` `{pattern}` for `{cop}`")),
            (Kind::Pattern, _) => bail!("`{name}` for `{cop}` must be a string"),
            (Kind::Flag, toml::Value::Boolean(flag)) => Ok(Value::Flag(*flag)),
            (Kind::Flag, _) => bail!("`{name}` for `{cop}` must be true or false"),
            (Kind::Delimiters(keys), toml::Value::Table(table)) => {
                let mut pairs = Vec::new();
                for (key, value) in table {
                    let Some(known) = keys.iter().find(|k| **k == key.as_str()) else {
                        let known: Vec<_> = keys.iter().map(|k| format!("\"{k}\"")).collect();
                        bail!(
                            "unknown `{name}` key \"{key}\" for `{cop}`; use {}",
                            known.join(", ")
                        )
                    };
                    let chars: Vec<char> = value
                        .as_str()
                        .map_or_else(Vec::new, |v| v.chars().collect());
                    let [open, close] = chars[..] else {
                        bail!("`{name}.\"{key}\"` for `{cop}` must be two ASCII characters");
                    };
                    if !open.is_ascii() || !close.is_ascii() {
                        bail!("`{name}.\"{key}\"` for `{cop}` must be two ASCII characters");
                    }
                    pairs.push((*known, [open, close]));
                }
                Ok(Value::Delimiters(pairs))
            }
            (Kind::Delimiters(_), _) => bail!("`{name}` for `{cop}` must be a table of strings"),
            (Kind::Strings, toml::Value::Array(entries)) => entries
                .iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .map(str::to_owned)
                        .with_context(|| format!("`{name}` for `{cop}` must be a list of strings"))
                })
                .collect::<Result<_>>()
                .map(Value::Strings),
            (Kind::Strings, _) => bail!("`{name}` for `{cop}` must be a list of strings"),
            (Kind::Table, toml::Value::Table(table)) => table
                .iter()
                .map(|(key, value)| match value {
                    toml::Value::String(text) => Ok((key.clone(), Some(text.clone()))),
                    toml::Value::Boolean(false) => Ok((key.clone(), None)),
                    _ => bail!("`{name}.\"{key}\"` for `{cop}` must be a string or false"),
                })
                .collect::<Result<_>>()
                .map(Value::Table),
            (Kind::Table, _) => bail!("`{name}` for `{cop}` must be a table of strings"),
            (Kind::Groups, toml::Value::Array(entries)) => {
                let list = strings(entries)
                    .with_context(|| format!("`{name}` for `{cop}` must be a list of strings"))?;
                Ok(Value::Groups {
                    list: true,
                    groups: vec![(String::new(), Some(list))],
                })
            }
            (Kind::Groups, toml::Value::Table(table)) => table
                .iter()
                .map(|(group, value)| {
                    let entries = match value {
                        toml::Value::String(text) => Some(vec![text.clone()]),
                        toml::Value::Array(entries) => Some(strings(entries)?),
                        toml::Value::Boolean(false) => None,
                        _ => bail!("not a list of strings"),
                    };
                    Ok((group.clone(), entries))
                })
                .collect::<Result<_>>()
                .map(|groups| Value::Groups {
                    list: false,
                    groups,
                })
                .with_context(|| {
                    format!("`{name}` for `{cop}` must be a table of lists of strings, or a list")
                }),
            (Kind::Groups, _) => {
                bail!("`{name}` for `{cop}` must be a table of lists of strings, or a list")
            }
        }
    }
}

/// The values that a config gives the settings of one cop, by setting name.
/// A setting that the config does not name has no value here.
#[derive(Debug, Clone, Default)]
pub struct Values(BTreeMap<&'static str, Value>);

impl Values {
    /// These values and `value` for the setting `name`.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: Value) -> Self {
        self.0.insert(name, value);
        self
    }

    /// Whether the config names no setting.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value of the [`Kind::Count`] setting `name`.
    pub fn count(&self, name: &str) -> Option<usize> {
        match self.0.get(name)? {
            Value::Count(count) => Some(*count),
            _ => None,
        }
    }

    /// The value of the [`Kind::Choice`] setting `name`.
    pub fn choice(&self, name: &str) -> Option<&'static str> {
        match self.0.get(name)? {
            Value::Choice(choice) => Some(choice),
            _ => None,
        }
    }

    /// The value of the [`Kind::Choices`] setting `name`, a single string
    /// or a list. ([`Values::choice`] gives only a single string.)
    pub fn choices(&self, name: &str) -> Option<&[&'static str]> {
        match self.0.get(name)? {
            Value::Choices(choices) => Some(choices),
            Value::Choice(choice) => Some(std::slice::from_ref(choice)),
            _ => None,
        }
    }

    /// The value of the [`Kind::Delimiters`] setting `name`.
    pub fn delimiters(&self, name: &str) -> Option<&[(&'static str, [char; 2])]> {
        match self.0.get(name)? {
            Value::Delimiters(pairs) => Some(pairs),
            _ => None,
        }
    }

    /// The value of the [`Kind::Strings`] setting `name`.
    pub fn strings(&self, name: &str) -> Option<&[String]> {
        match self.0.get(name)? {
            Value::Strings(strings) => Some(strings),
            _ => None,
        }
    }

    /// The value of the [`Kind::Table`] setting `name`, in the order given.
    pub fn table(&self, name: &str) -> Option<&[(String, Option<String>)]> {
        match self.0.get(name)? {
            Value::Table(entries) => Some(entries),
            _ => None,
        }
    }

    /// The value of the [`Kind::Groups`] setting `name`: the strings of its
    /// groups laid over `default` (`merge_with_default` with `unset_nil`),
    /// or its plain list.
    pub fn groups(&self, name: &str, default: &[(&str, &[&str])]) -> Option<Vec<String>> {
        let Value::Groups { list, groups } = self.0.get(name)? else {
            return None;
        };
        if *list {
            return groups.first().and_then(|(_, entries)| entries.clone());
        }
        let mut merged: Vec<(String, Option<Vec<String>>)> = default
            .iter()
            .map(|(group, entries)| {
                (
                    (*group).to_owned(),
                    Some(entries.iter().map(|e| (*e).to_owned()).collect()),
                )
            })
            .collect();
        for (group, entries) in groups {
            match merged.iter().position(|(g, _)| g == group) {
                Some(i) if entries.is_none() => {
                    merged.remove(i);
                }
                Some(i) => merged[i].1 = entries.clone(),
                None => merged.push((group.clone(), entries.clone())),
            }
        }
        Some(
            merged
                .into_iter()
                .flat_map(|(_, e)| e.unwrap_or_default())
                .collect(),
        )
    }

    /// The value of the [`Kind::Flag`] setting `name`.
    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.0.get(name)? {
            Value::Flag(flag) => Some(*flag),
            _ => None,
        }
    }

    /// The value of the [`Kind::Pattern`] setting `name`.
    pub fn pattern(&self, name: &str) -> Option<&Regex> {
        match self.0.get(name)? {
            Value::Pattern(pattern) => Some(pattern),
            _ => None,
        }
    }

    /// The value of the [`Kind::Patterns`] setting `name`.
    pub fn patterns(&self, name: &str) -> Option<&[Regex]> {
        match self.0.get(name)? {
            Value::Patterns(patterns) => Some(patterns),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(kind: Kind, toml: &str) -> Result<Values, String> {
        let setting = Setting { name: "key", kind };
        let raw: toml::Table = toml::from_str(&format!("key = {toml}")).unwrap();
        match setting.parse("Dept/Cop", &raw["key"]) {
            Ok(value) => Ok(Values::default().with("key", value)),
            Err(error) => Err(error.to_string()),
        }
    }

    #[test]
    fn a_value_is_read_as_the_kind_of_its_setting() {
        assert_eq!(parse(Kind::Count, "7").unwrap().count("key"), Some(7));
        assert_eq!(parse(Kind::Size, "0").unwrap().count("key"), Some(0));
        let choice = Kind::Choice(&["one", "two"]);
        assert_eq!(parse(choice, "'two'").unwrap().choice("key"), Some("two"));
        assert_eq!(parse(Kind::Flag, "true").unwrap().flag("key"), Some(true));
        assert_eq!(parse(Kind::Flag, "false").unwrap().flag("key"), Some(false));
        let strings = parse(Kind::Strings, "['a', 'b']").unwrap();
        assert_eq!(strings.strings("key").unwrap(), ["a", "b"]);
        let patterns = parse(Kind::Patterns, r"['^a', 'b$']").unwrap();
        assert_eq!(patterns.patterns("key").unwrap().len(), 2);
        // A value is read only as its own kind, and only under its name.
        assert_eq!(patterns.count("key"), None);
        assert_eq!(patterns.choice("other"), None);

        for (kind, toml, message) in [
            (Kind::Count, "0", "`key` for `Dept/Cop` must be at least 1"),
            (Kind::Count, "-1", "`key` for `Dept/Cop` must be at least 1"),
            (Kind::Size, "-1", "`key` for `Dept/Cop` must be at least 0"),
            (
                Kind::Count,
                "'7'",
                "`key` for `Dept/Cop` must be a whole number",
            ),
            (
                choice,
                "'three'",
                "unknown `key = \"three\"` for `Dept/Cop`; use \"one\" or \"two\"",
            ),
            (choice, "1", "`key` for `Dept/Cop` must be a string"),
            (
                Kind::Flag,
                "'true'",
                "`key` for `Dept/Cop` must be true or false",
            ),
            (
                Kind::Patterns,
                "'a'",
                "`key` for `Dept/Cop` must be a list of strings",
            ),
            (
                Kind::Patterns,
                "[1]",
                "`key` for `Dept/Cop` must be a list of strings",
            ),
            (
                Kind::Strings,
                "['a', 1]",
                "`key` for `Dept/Cop` must be a list of strings",
            ),
            (
                Kind::Strings,
                "'a'",
                "`key` for `Dept/Cop` must be a list of strings",
            ),
            (
                Kind::Patterns,
                "['(?<=a)b']",
                "invalid `key` entry `(?<=a)b` for `Dept/Cop`",
            ),
        ] {
            assert_eq!(parse(kind, toml).unwrap_err(), message, "{toml}");
        }
    }

    #[test]
    fn delimiters_are_a_table_of_character_pairs() {
        let kind = Kind::Delimiters(&["default", "%w"]);
        let values = parse(kind, r#"{ default = "[]", "%w" = "||" }"#).unwrap();
        let mut pairs = values.delimiters("key").unwrap().to_vec();
        pairs.sort();
        assert_eq!(pairs, [("%w", ['|', '|']), ("default", ['[', ']'])]);
        for (toml, message) in [
            ("'()'", "`key` for `Dept/Cop` must be a table of strings"),
            (
                r#"{ "%q" = "()" }"#,
                "unknown `key` key \"%q\" for `Dept/Cop`; use \"default\", \"%w\"",
            ),
            (
                r#"{ "%w" = "(" }"#,
                "`key.\"%w\"` for `Dept/Cop` must be two ASCII characters",
            ),
            (
                r#"{ "%w" = "«»" }"#,
                "`key.\"%w\"` for `Dept/Cop` must be two ASCII characters",
            ),
        ] {
            assert_eq!(parse(kind, toml).unwrap_err(), message, "{toml}");
        }
    }

    #[test]
    fn a_rubocop_key_is_the_name_in_camel_case() {
        let named = |name| Setting {
            name,
            kind: Kind::Count,
        };
        assert!(MAX.is_rubocop_key("Max"));
        assert!(named("enforced_style").is_rubocop_key("EnforcedStyle"));
        assert!(named("allow_uri").is_rubocop_key("AllowURI"));
        assert!(!named("enforced_style").is_rubocop_key("EnforcedStyleForMultiline"));
    }
}
