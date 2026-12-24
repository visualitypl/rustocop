//! `Security/YAMLLoad` — flags `YAML.load`, for which `YAML.safe_load` is
//! suggested, up to Ruby 3.0: since Ruby 3.1 (Psych 4) `YAML.load` is
//! `safe_load`. The version bound keeps the cop from running on the versions
//! rustocop checks.

use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

/// The `Security/YAMLLoad` cop.
pub struct YamlLoad;

impl Cop for YamlLoad {
    fn name(&self) -> &'static str {
        "Security/YAMLLoad"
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
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"load"
            || call.is_safe_navigation()
            || !call
                .receiver()
                .is_some_and(|receiver| ast::is_global_const(&receiver, &["YAML"]))
        {
            return;
        }
        let Some(selector) = call.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            correction: Some(Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: "safe_load".into(),
            }),
            cop: self.name(),
            severity: self.severity(),
            message: "Prefer using `YAML.safe_load` over `YAML.load`.".into(),
            line,
            end_line: line,
            col,
        });
    }
}

#[cfg(test)]
mod tests {
    //! No-offense examples are ported from RuboCop's
    //! `spec/rubocop/cop/security/yaml_load_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov): the
    //! version-independent ones and the `Ruby >= 3.1` context. The
    //! `Ruby <= 3.0` context does not apply (see the module docs).

    use crate::{
        config::{RawConfig, ResolvedConfig},
        cops::{Registry, select_active},
        pipeline::{lint_str, lint_str_with},
    };

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Security/YAMLLoad")
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn accepts_rubocop_spec_no_offenses() {
        for source in [
            "YAML.dump(\"foo\")\n::YAML.dump(\"foo\")\nModule::YAML.dump(\"foo\")\n",
            "Module::YAML.load(\"foo\")\n",
            "YAML.load(\"--- !ruby/object:Foo {}\", permitted_classes: [Foo])\n",
            "::YAML.load(\"--- !ruby/object:Foo {}\", permitted_classes: [Foo])\n",
        ] {
            assert!(found(source).is_empty(), "should not flag {source:?}");
        }
    }

    #[test]
    fn yaml_load_is_safe_on_modern_ruby() {
        // RuboCop flags these only for TargetRubyVersion <= 3.0.
        for source in [
            "YAML.load(\"--- !ruby/object:Foo {}\")\n",
            "::YAML.load(\"--- foo\")\n",
            "YAML.load(File.read(path))\n",
            "YAML.unsafe_load(data)\n",
        ] {
            assert!(found(source).is_empty(), "should not flag {source:?}");
        }
    }

    #[test]
    fn inert_even_when_selected_alone() {
        let registry = Registry::new();
        let config = ResolvedConfig::default();
        let active = select_active(&registry, &config, &["Security/YAMLLoad".into()], &[]);
        assert!(
            active.is_empty(),
            "selection cannot bypass the Ruby 3.0 maximum"
        );
        assert!(lint_str_with(&active, "YAML.load(data)\n").is_empty());
    }

    #[test]
    fn configuration_may_name_it() {
        let registry = Registry::new();
        let raw: RawConfig =
            toml::from_str("[cops.\"Security/YAMLLoad\"]\nenabled = false\n").unwrap();
        assert!(ResolvedConfig::resolve(raw, None, &registry).is_ok());
    }

    #[test]
    fn the_call_is_replaced_by_safe_load() {
        let source = "::YAML.load(x) { 1 }";
        let parsed = crate::parser::parse(source.as_bytes());
        let file = crate::source::SourceFile::new("example.rb".into(), source.into());
        let mut out = vec![];
        assert!(crate::cops::run_cops(&[&super::YamlLoad], &parsed, &file, &mut out).is_empty());
        assert_eq!((out[0].line, out[0].col), (1, 8));
        assert_eq!(
            out[0].message,
            "Prefer using `YAML.safe_load` over `YAML.load`."
        );
        let applied = crate::corrections::apply(source.as_bytes(), &out).unwrap();
        assert_eq!(applied.bytes, b"::YAML.safe_load(x) { 1 }");
    }
}
