//! `Naming/PredicatePrefix`: a method named with one of `name_prefix` should
//! end in `?`, and lose the prefix when it is one of `forbidden_prefixes`.
//! With `use_sorbet_sigs`, only a method whose Sorbet signature returns
//! `T::Boolean` is checked. Not the project index.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

pub struct PredicatePrefix {
    name_prefix: Vec<String>,
    forbidden_prefixes: Vec<String>,
    allowed_methods: Vec<String>,
    method_definition_macros: Vec<String>,
    use_sorbet_sigs: bool,
}

impl Default for PredicatePrefix {
    fn default() -> Self {
        let strings = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
        let prefixes = ["is_", "has_", "have_", "does_"];
        PredicatePrefix {
            name_prefix: strings(&prefixes),
            forbidden_prefixes: strings(&prefixes),
            allowed_methods: strings(&["is_a?"]),
            method_definition_macros: strings(&["define_method", "define_singleton_method"]),
            use_sorbet_sigs: false,
        }
    }
}

impl Cop for PredicatePrefix {
    fn name(&self) -> &'static str {
        "Naming/PredicatePrefix"
    }
    fn settings(&self) -> &'static [Setting] {
        const fn strings(name: &'static str) -> Setting {
            Setting {
                name,
                kind: Kind::Strings,
            }
        }
        const SETTINGS: [Setting; 5] = [
            strings("name_prefix"),
            strings("forbidden_prefixes"),
            strings("allowed_methods"),
            strings("method_definition_macros"),
            Setting {
                name: "use_sorbet_sigs",
                kind: Kind::Flag,
            },
        ];
        &SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let list = |name, own: &Vec<String>| {
            values
                .strings(name)
                .map_or_else(|| own.clone(), <[String]>::to_vec)
        };
        let cop = PredicatePrefix {
            name_prefix: list("name_prefix", &self.name_prefix),
            forbidden_prefixes: list("forbidden_prefixes", &self.forbidden_prefixes),
            allowed_methods: list("allowed_methods", &self.allowed_methods),
            method_definition_macros: list(
                "method_definition_macros",
                &self.method_definition_macros,
            ),
            use_sorbet_sigs: values
                .flag("use_sorbet_sigs")
                .unwrap_or(self.use_sorbet_sigs),
        };
        // Upstream `validate_config`: a forbidden prefix must be a prefix.
        cop.forbidden_prefixes
            .iter()
            .all(|prefix| cop.name_prefix.contains(prefix))
            .then(|| Box::new(cop) as Box<dyn Cop>)
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if let Some(def) = node.as_def_node() {
            if self.use_sorbet_sigs && !boolean_sig(node, cx) {
                // `offending_prefixes_for`: no offending prefix stays none.
                let name = String::from_utf8_lossy(def.name().as_slice());
                if self.name_prefix.iter().any(|p| !self.allowed(&name, p)) {
                    return;
                }
            }
            self.report(def.name().as_slice(), def.name_loc(), file, out);
        } else if let Some(call) = node.as_call_node() {
            if call.receiver().is_some()
                || !self
                    .method_definition_macros
                    .iter()
                    .any(|m| m.as_bytes() == call.name().as_slice())
            {
                return;
            }
            let Some(argument) = call.arguments().and_then(|a| a.arguments().iter().next()) else {
                return;
            };
            let Some(symbol) = argument.as_symbol_node() else {
                return;
            };
            // A physically split quoted symbol is a dsym in the reference AST.
            if crate::cops::ast::is_reference_symbol(&argument, file) {
                self.report(symbol.unescaped(), symbol.location(), file, out);
            }
        }
    }
}

/// `sorbet_sig?(node, return_type: 'T::Boolean')`: the statement before the
/// definition is `sig { ... returns(T::Boolean) }`, a block of a bare `sig`
/// whose body is one `returns` call with that one argument.
fn boolean_sig(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let Some(statements) = cx.parent().and_then(|p| p.as_statements_node()) else {
        return false;
    };
    let start = node.location().start_offset();
    let mut previous = None;
    for statement in statements.body().iter() {
        if statement.location().start_offset() == start {
            break;
        }
        previous = Some(statement);
    }
    let Some(sig) = previous.as_ref().and_then(|p| p.as_call_node()) else {
        return false;
    };
    if sig.receiver().is_some() || sig.arguments().is_some() || sig.name().as_slice() != b"sig" {
        return false;
    }
    let Some(block) = sig.block().and_then(|b| b.as_block_node()) else {
        return false;
    };
    // Numbered and `it` parameters make other parser block types.
    if block
        .parameters()
        .is_some_and(|p| p.as_block_parameters_node().is_none())
    {
        return false;
    }
    let Some(body) = block.body().and_then(|b| b.as_statements_node()) else {
        return false;
    };
    let mut body = body.body().iter();
    let (Some(returns), None) = (body.next(), body.next()) else {
        return false;
    };
    let Some(returns) = returns.as_call_node() else {
        return false;
    };
    let mut arguments = returns
        .arguments()
        .into_iter()
        .flat_map(|a| a.arguments().iter());
    let (Some(kind), None) = (arguments.next(), arguments.next()) else {
        return false;
    };
    returns.name().as_slice() == b"returns"
        && returns.block().is_none()
        && kind.location().as_slice() == b"T::Boolean"
}

impl PredicatePrefix {
    /// Upstream `allowed_method_name?`: the name does not start with the
    /// prefix and a non-digit (`/^prefix[^0-9]/`), already is the expected
    /// name, is a setter or is allowed.
    fn allowed(&self, name: &str, prefix: &str) -> bool {
        !name
            .strip_prefix(prefix)
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| !c.is_ascii_digit())
            || name == self.expected_name(name, prefix)
            || name.ends_with('=')
            || self.allowed_methods.iter().any(|m| m == name)
    }

    fn expected_name(&self, name: &str, prefix: &str) -> String {
        let mut expected = if self.forbidden_prefixes.iter().any(|p| p == prefix) {
            name.replacen(prefix, "", 1)
        } else {
            name.to_owned()
        };
        if !name.ends_with('?') {
            expected.push('?');
        }
        expected
    }

    /// One offense per name: upstream reports each offending prefix at the
    /// same location, and only the first one is kept.
    fn report(
        &self,
        name: &[u8],
        location: ruby_prism::Location<'_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let name = String::from_utf8_lossy(name);
        let Some(prefix) = self.name_prefix.iter().find(|p| !self.allowed(&name, p)) else {
            return;
        };
        let (line, col) = file.line_col(location.start_offset());
        out.push(Offense {
            correction: None,
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Rename `{name}` to `{}`.",
                self.expected_name(&name, prefix)
            ),
            line,
            col,
            end_line: file.line_of(
                location
                    .end_offset()
                    .saturating_sub(1)
                    .max(location.start_offset()),
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop naming/predicate_prefix_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov), adapted to fixed defaults.
    use super::*;
    fn offenses(source: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Naming/PredicatePrefix")
            .collect()
    }
    #[test]
    fn flags_all_four_prefixes_with_or_without_question_marks() {
        for prefix in ["is_", "has_", "have_", "does_"] {
            for suffix in ["", "?", "!"] {
                for (receiver, col) in [("", 5), ("self.", 10), ("object.", 12)] {
                    let name = format!("{prefix}ready{suffix}");
                    let found = offenses(&format!("def {receiver}{name}(arg); 'not boolean'; end"));
                    assert_eq!(found.len(), 1, "{name}");
                    assert_eq!((found[0].line, found[0].col), (1, col));
                    let expected = if suffix == "?" {
                        "ready?".to_owned()
                    } else {
                        format!("ready{suffix}?")
                    };
                    assert_eq!(
                        found[0].message,
                        format!("Rename `{name}` to `{expected}`.")
                    );
                    assert!(found[0].correction.is_none());
                }
            }
        }
    }
    #[test]
    fn macros_require_bare_call_and_first_static_symbol_not_a_block() {
        for macro_name in ["define_method", "define_singleton_method"] {
            for tail in [
                "",
                " { |value| value }",
                " do |value| value end",
                ", implementation",
            ] {
                let source = if tail.starts_with(',') {
                    format!("{macro_name}(:is_hello{tail})")
                } else {
                    format!("{macro_name}(:is_hello){tail}")
                };
                let found = offenses(&source);
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!(
                    (found[0].line, found[0].col),
                    (1, macro_name.len() as u32 + 2)
                );
                assert_eq!(found[0].message, "Rename `is_hello` to `hello?`.");
            }
        }
        for source in [
            "self.define_method(:is_hello) {}",
            "object.define_singleton_method(:has_value) {}",
            "object&.define_method(:is_hello) {}",
            "define_method('is_hello') {}",
            "define_method(name) {}",
            "define_method(:\"is_#{name}\") {}",
            "define_method",
            "define_method(:fine, :is_hello)",
            "def_node_matcher :is_hello, pattern",
            "attr_reader :is_hello",
            "alias is_hello hello",
            "is_hello",
            "def even; true; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn static_symbols_use_decoded_names_but_physically_composed_symbols_are_dynamic() {
        for (symbol, name, expected) in [
            (r#":is_ready"#, "is_ready", "ready?"),
            (r#":'has_value'"#, "has_value", "value?"),
            (r#"%s(does_work)"#, "does_work", "work?"),
            (r#":"\u0069s_ready""#, "is_ready", "ready?"),
            (r#":is_٢d"#, "is_٢d", "٢d?"),
            (r#":is_?"#, "is_?", "?"),
        ] {
            let found = offenses(&format!("define_method({symbol}) {{}}"));
            assert_eq!(found.len(), 1, "{symbol}");
            assert_eq!((found[0].line, found[0].col), (1, 15));
            assert_eq!(
                found[0].message,
                format!("Rename `{name}` to `{expected}`.")
            );
        }
        for symbol in [
            r#":"is_\u0032d""#,
            ":\"is_ready\nthere\"",
            ":'is_ready\nthere'",
            "%s(is_ready\nthere)",
        ] {
            assert!(
                offenses(&format!("define_method({symbol}) {{}}")).is_empty(),
                "{symbol}"
            );
        }
    }

    #[test]
    fn numeric_empty_writer_and_allowed_names_are_not_predicates() {
        for name in [
            "is_a?",
            "is_2d?",
            "has_0",
            "have_9lives",
            "does_1",
            "is_",
            "has_",
            "have_",
            "does_",
            "is_ready=",
            "has_value=",
            "island",
            "haste",
            "have",
            "does",
        ] {
            assert!(offenses(&format!("def {name}; end")).is_empty(), "{name}");
            assert!(
                offenses(&format!("define_method(:{name}) {{}}")).is_empty(),
                "{name}"
            );
        }
    }
    #[test]
    fn sigs_and_return_values_do_not_change_the_fixed_policy() {
        for sig in [
            "",
            "sig { returns(String) }\n",
            "sig { returns(T::Boolean) }\n",
        ] {
            let found = offenses(&format!("{sig}def is_this_thing_on?; 'yes'; end"));
            assert_eq!(found.len(), 1);
            assert_eq!(
                found[0].message,
                "Rename `is_this_thing_on?` to `this_thing_on?`."
            );
        }
    }

    #[test]
    fn configured_prefixes_and_allowed_methods() {
        let strings = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let cop = PredicatePrefix {
            name_prefix: strings(&["is_", "has_", "have_"]),
            forbidden_prefixes: strings(&["is_"]),
            allowed_methods: strings(&["has_many"]),
            ..PredicatePrefix::default()
        };
        let found = |source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        assert_eq!(
            found("def is_ready; end"),
            ["Rename `is_ready` to `ready?`."]
        );
        // A prefix that is not forbidden stays; the name needs only a `?`.
        assert_eq!(
            found("def has_value; end"),
            ["Rename `has_value` to `has_value?`."]
        );
        assert_eq!(found("def has_value?; end"), Vec::<String>::new());
        assert_eq!(found("def has_many; end"), Vec::<String>::new());
        assert_eq!(found("def does_work; end"), Vec::<String>::new());
        let macros = PredicatePrefix {
            method_definition_macros: strings(&["def_node_matcher"]),
            ..PredicatePrefix::default()
        };
        let found = crate::pipeline::lint_str_with(
            &[&macros],
            "def_node_matcher :is_send, '(send)'\ndefine_method(:is_x) {}\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].message, "Rename `is_send` to `send?`.");
    }

    #[test]
    fn a_forbidden_prefix_must_be_a_name_prefix() {
        use crate::cops::settings::Value;
        let values = Values::default()
            .with("name_prefix", Value::Strings(vec!["is_".into()]))
            .with("forbidden_prefixes", Value::Strings(vec!["has_".into()]));
        assert!(PredicatePrefix::default().configure(&values).is_none());
    }

    #[test]
    fn sorbet_sigs_select_boolean_methods() {
        let cop = PredicatePrefix {
            use_sorbet_sigs: true,
            ..PredicatePrefix::default()
        };
        let found = |source: &str| crate::pipeline::lint_str_with(&[&cop], source).len();
        assert_eq!(found("sig { returns(T::Boolean) }\ndef is_ready; end\n"), 1);
        assert_eq!(
            found("sig { params(a: Integer).returns(T::Boolean) }\ndef has_x(a); end\n"),
            1
        );
        assert_eq!(found("sig { returns(String) }\ndef is_ready; end\n"), 0);
        assert_eq!(found("def is_ready; end\n"), 0);
        // Upstream gives a method without an offending prefix no signature check.
        assert_eq!(found("sig { returns(String) }\ndef ready; end\n"), 0);
    }
}
