//! Prefer keyword parameters for literal boolean positional defaults
//! (methods only), except in `allowed_methods` (`respond_to_missing?`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Default)]
pub struct OptionalBooleanParameter {
    /// `AllowedMethods`; `None` is RuboCop's `respond_to_missing?`.
    allowed_methods: Option<Vec<String>>,
}
impl Cop for OptionalBooleanParameter {
    fn name(&self) -> &'static str {
        "Style/OptionalBooleanParameter"
    }
    fn settings(&self) -> &'static [Setting] {
        const ALLOWED_METHODS: Setting = Setting {
            name: "allowed_methods",
            kind: Kind::Strings,
        };
        &[ALLOWED_METHODS]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(OptionalBooleanParameter {
            allowed_methods: values
                .strings("allowed_methods")
                .map(<[String]>::to_vec)
                .or_else(|| self.allowed_methods.clone()),
        }))
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_def_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(def) = node.as_def_node() else {
            return;
        };
        let name = def.name().as_slice();
        let allowed = match &self.allowed_methods {
            None => name == b"respond_to_missing?",
            Some(methods) => methods.iter().any(|m| m.as_bytes() == name),
        };
        if allowed {
            return;
        }
        let Some(params) = def.parameters() else {
            return;
        };
        for param in params.optionals().iter() {
            let Some(optional) = param.as_optional_parameter_node() else {
                continue;
            };
            let value = optional.value();
            if !matches!(value, Node::TrueNode { .. } | Node::FalseNode { .. }) {
                continue;
            }
            let loc = param.location();
            let (line, col) = file.line_col(loc.start_offset());
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(loc.end_offset().saturating_sub(1)),
                message: format!(
                    "Prefer keyword arguments for arguments with a boolean default value; use `{}: {}` instead of `{}`.",
                    file.reference_source(optional.name().as_slice()),
                    file.reference_source(value.location().as_slice()),
                    file.reference_source(loc.as_slice()),
                ),
                correction: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop optional_boolean_parameter_spec.rb (MIT
    //! License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::correction_offenses, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == OptionalBooleanParameter::default().name())
            .collect()
    }
    #[test]
    fn pinned_boolean_defaults_and_messages() {
        for (source, expected) in [
            (
                "def some_method(bar = false)\nend\n",
                vec![(17, "bar", "false", "bar = false")],
            ),
            (
                "def some_method(bar=false)\nend\n",
                vec![(17, "bar", "false", "bar=false")],
            ),
            (
                "def self.some_method(bar = false)\nend\n",
                vec![(22, "bar", "false", "bar = false")],
            ),
            (
                "def some_method(foo = true, bar = 1, baz = false, quux: true)\nend\n",
                vec![
                    (17, "foo", "true", "foo = true"),
                    (38, "baz", "false", "baz = false"),
                ],
            ),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), expected.len(), "{source}");
            for (o, (col, name, value, original)) in found.iter().zip(expected) {
                assert_eq!((o.line, o.col, o.end_line), (1, col, 1), "{source}");
                assert_eq!(
                    o.message,
                    format!(
                        "Prefer keyword arguments for arguments with a boolean default value; use `{name}: {value}` instead of `{original}`."
                    )
                );
                assert!(o.correction.is_none());
            }
        }
    }
    #[test]
    fn pinned_negative_lookalikes_and_fixed_exemption() {
        for source in [
            "def some_method(bar: false); end",
            "def some_method; end",
            "def some_method(bar = 'foo'); end",
            "def respond_to_missing?(method, include_all = false); end",
            "def self.respond_to_missing?(method, include_all = true); end",
            "proc { |flag=false| flag }",
            "->(flag=true) {flag}",
            "define_method(:f) { |flag=false| flag }",
            "def f(flag=(false)); end",
            "def f(flag=!true); end",
            "def f(flag = nil, hash = {}, flag2: true); end",
            "def f(...); g(...); end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        assert_eq!(offenses("def other(flag=false); end").len(), 1);
    }
    #[test]
    fn endless_post_rest_channels_and_nested_methods() {
        for source in [
            "def f(flag=true,last) = [flag,last]",
            "def obj.f((a,b), flag=false, *rest, last, key:, **kw, &blk); super; end",
            "proc { def f(flag=false); end }",
            "def respond_to_missing?(name, flag=false); def f(flag=true); end; end",
        ] {
            let found = correction_offenses(&OptionalBooleanParameter::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none());
        }
    }
    #[test]
    fn preserves_source_spelling_and_multiline_range() {
        let found = offenses("def f(\n  flag =\n    false\n)\nend");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 3));
        assert_eq!(
            found[0].message,
            "Prefer keyword arguments for arguments with a boolean default value; use `flag: false` instead of `flag =\n    false`."
        );
    }

    #[test]
    fn allowed_methods_replace_the_default() {
        let cop = OptionalBooleanParameter {
            allowed_methods: Some(vec!["foo".into()]),
        };
        let found = |source: &str| crate::pipeline::lint_str_with(&[&cop], source).len();
        assert_eq!(found("def foo(a = false); end\n"), 0);
        assert_eq!(found("def respond_to_missing?(a, b = false); end\n"), 1);
    }
}
