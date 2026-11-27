//! `Style/CollectionMethods` — opt-in Enumerable alias preferences.
//! Only calls with a literal/forwarded block (or a final Symbol argument for
//! `methods_accepting_symbol`, `inject` and `reduce` by default) qualify.
//! `preferred_methods` is laid over RuboCop's default table; as in RuboCop's
//! `MethodPreference`, a method that is now preferred for another is no
//! longer itself replaced.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

/// RuboCop's default `PreferredMethods`.
const DEFAULT: [(&str, &str); 7] = [
    ("collect", "map"),
    ("collect!", "map!"),
    ("collect_concat", "flat_map"),
    ("inject", "reduce"),
    ("detect", "find"),
    ("find_all", "select"),
    ("member?", "include?"),
];

pub struct CollectionMethods {
    /// The preferred method of each method, after `MethodPreference`.
    preferred: Vec<(String, Option<String>)>,
    methods_accepting_symbol: Vec<String>,
}

impl Default for CollectionMethods {
    fn default() -> Self {
        CollectionMethods {
            preferred: preferred_methods(&[]),
            methods_accepting_symbol: vec!["inject".into(), "reduce".into()],
        }
    }
}

/// A key or value as a method name: a symbol without its colon.
fn method_name(text: &str) -> &str {
    text.strip_prefix(':').unwrap_or(text)
}

/// RuboCop's `MethodPreference#preferred_methods`: the user's table laid
/// over the default one, without the methods that a user's entry prefers.
pub(super) fn merged(user: &[(String, Option<String>)]) -> Vec<(String, Option<String>)> {
    let mut merged: Vec<(String, Option<String>)> = DEFAULT
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    for (key, value) in user {
        match merged.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value.clone(),
            None => merged.push((key.clone(), value.clone())),
        }
    }
    merged
}

fn preferred_methods(user: &[(String, Option<String>)]) -> Vec<(String, Option<String>)> {
    let merged = merged(user);
    let overrides: Vec<Option<String>> = merged
        .iter()
        .map(|(_, v)| v.clone())
        .filter(|v| !DEFAULT.iter().any(|(_, d)| v.as_deref() == Some(*d)))
        .collect();
    let mut preferred: Vec<(String, Option<String>)> = Vec::new();
    for (key, value) in merged {
        if overrides.iter().any(|o| o.as_deref() == Some(key.as_str())) {
            continue;
        }
        // `transform_keys(&:to_sym)`: a later key wins.
        let name = method_name(&key).to_owned();
        preferred.retain(|(k, _)| *k != name);
        preferred.push((name, value.map(|v| method_name(&v).to_owned())));
    }
    preferred
}

impl Cop for CollectionMethods {
    fn name(&self) -> &'static str {
        "Style/CollectionMethods"
    }
    fn settings(&self) -> &'static [Setting] {
        const PREFERRED: Setting = Setting {
            name: "preferred_methods",
            kind: Kind::Table,
        };
        const ACCEPTING_SYMBOL: Setting = Setting {
            name: "methods_accepting_symbol",
            kind: Kind::Strings,
        };
        &[PREFERRED, ACCEPTING_SYMBOL]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(CollectionMethods {
            preferred: values
                .table("preferred_methods")
                .map_or_else(|| self.preferred.clone(), preferred_methods),
            methods_accepting_symbol: values
                .strings("methods_accepting_symbol")
                .map_or_else(|| self.methods_accepting_symbol.clone(), <[String]>::to_vec),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        let name = String::from_utf8_lossy(call.name().as_slice());
        let Some(prefer) = self
            .preferred
            .iter()
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| v.as_deref())
        else {
            return;
        };
        // `on_block`, or `implicit_block?`: a block pass, or a final symbol
        // for a method that accepts one.
        if call.block().is_none()
            && !(self.methods_accepting_symbol.iter().any(|m| *m == name)
                && call
                    .arguments()
                    .and_then(|a| a.arguments().iter().last())
                    .is_some_and(|n| n.as_symbol_node().is_some()))
        {
            return;
        }
        let Some(loc) = call.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!("Prefer `{prefer}` over `{name}`."),
            line,
            col,
            end_line: file.line_of(loc.end_offset().saturating_sub(1)),
            correction: cx.corrections_requested().then(|| Correction {
                range: loc.start_offset()..loc.end_offset(),
                replacement: prefer.into(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    //! RuboCop collection_methods_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::correction_offenses;
    fn offenses(s: &str) -> Vec<Offense> {
        correction_offenses(&CollectionMethods::default(), s)
    }
    #[test]
    fn all_seven_fixed_aliases_and_block_forms() {
        for (method, prefer) in [
            ("collect", "map"),
            ("collect!", "map!"),
            ("collect_concat", "flat_map"),
            ("inject", "reduce"),
            ("detect", "find"),
            ("find_all", "select"),
            ("member?", "include?"),
        ] {
            for recv in ["", "self.", "items.", "items&.", "factory()."] {
                for suffix in [
                    " { |e| e + 1 }",
                    " { _1 + 1 }",
                    " { it + 1 }",
                    "(&:test)",
                    "(0, &:test)",
                    "(&block)",
                    "(&nil)",
                    " { break :done }",
                    " { |a,b=1| a }",
                    " do |e| next e end",
                ] {
                    let s = format!("# header\n  {recv}{method}{suffix}");
                    let o = offenses(&s);
                    assert_eq!(o.len(), 1, "{s}");
                    assert_eq!(
                        (o[0].line, o[0].col, o[0].end_line),
                        (2, (3 + recv.len()) as u32, 2)
                    );
                    assert_eq!(o[0].message, format!("Prefer `{prefer}` over `{method}`."));
                    let fixed = crate::corrections::apply(s.as_bytes(), &o).unwrap();
                    assert_eq!(
                        String::from_utf8(fixed.bytes).unwrap(),
                        format!("# header\n  {recv}{prefer}{suffix}")
                    );
                }
            }
        }
    }
    #[test]
    fn bare_symbols_only_for_inject_and_real_last_argument() {
        for s in [
            "x.inject(:+)",
            "x&.inject(0, :+)",
            "inject(:+)",
            "x.inject(:\"+\")",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
        for s in [
            "x.collect",
            "x.collect!",
            "x.collect_concat",
            "x.inject",
            "x.detect",
            "x.find_all",
            "x.member?(:a)",
            "x.collect(:+)",
            "x.collect(0, :+)",
            "x.inject(:+, 0)",
            "x.inject(op: :+)",
            "x.inject(*[:+])",
            "x.inject(\"+\")",
            "x.reduce(:+)",
            "x.map(&:foo)",
            "collect = 1; collect",
            "def collect; end",
            "def f(...); collect(...); end",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn block_argument_forwarding_anonymous_and_literal_wrappers() {
        for s in [
            "def f(&); collect(&); end",
            "x.collect(&factory())",
            "x.inject(0) {}",
            "x.member?(item) { effect }",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }
    #[test]
    fn bounded_many_and_wide_calls() {
        assert_eq!(offenses(&"x.collect { it }\n".repeat(6000)).len(), 6000);
        let args = "0,".repeat(6000);
        assert_eq!(offenses(&format!("x.inject({args}:+)")).len(), 1);
    }

    #[test]
    fn preferred_methods_are_laid_over_the_default() {
        let cop = |user: &[(&str, Option<&str>)]| CollectionMethods {
            preferred: preferred_methods(
                &user
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                    .collect::<Vec<_>>(),
            ),
            ..CollectionMethods::default()
        };
        let found = |cop: &CollectionMethods, source: &str| -> Vec<String> {
            correction_offenses(cop, source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        // `reduce: inject` prefers inject, so inject is no longer replaced.
        let inject = cop(&[("reduce", Some("inject"))]);
        assert_eq!(
            found(&inject, "a.reduce { |s, x| s + x }\n"),
            ["Prefer `inject` over `reduce`."]
        );
        assert!(found(&inject, "a.inject { |s, x| s + x }\n").is_empty());
        assert_eq!(
            found(&inject, "a.collect { |x| x }\n"),
            ["Prefer `map` over `collect`."]
        );
        // A symbol key, and `false` for none.
        let symbol = cop(&[(":find", Some("detect")), ("collect", None)]);
        assert_eq!(
            found(&symbol, "a.find { |x| x }\n"),
            ["Prefer `detect` over `find`."]
        );
        assert!(found(&symbol, "a.collect { |x| x }\n").is_empty());
        // `reduce` takes a final symbol too.
        assert_eq!(
            found(&inject, "a.reduce(:+)\n"),
            ["Prefer `inject` over `reduce`."]
        );
    }
}
