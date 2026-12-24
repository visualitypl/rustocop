//! `Style/EndlessMethod`. `enforced_style` is
//! `allow_single_line` (the default: a multi-line endless definition is
//! reported), `allow_always` (none is) or `disallow` (every one is).
//! RuboCop's `require_single_line` and `require_always`, which turn ordinary
//! definitions into endless ones, are not offered.

use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    AllowSingleLine,
    AllowAlways,
    Disallow,
}

#[derive(Default)]
pub struct EndlessMethod {
    style: Style,
}

impl Cop for EndlessMethod {
    fn name(&self) -> &'static str {
        "Style/EndlessMethod"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["allow_single_line", "allow_always", "disallow"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let style = match values.choice("enforced_style") {
            Some("allow_always") => Style::AllowAlways,
            Some("disallow") => Style::Disallow,
            Some(_) => Style::AllowSingleLine,
            None => self.style,
        };
        Some(Box::new(EndlessMethod { style }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_def_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(def) = node.as_def_node() else {
            return;
        };
        // Only endless definitions have `=` here. Ordinary setters are allowed;
        // endless setters (including []=) are syntax errors in supported Ruby.
        if def.equal_loc().is_none() {
            return;
        }
        let (line, col) = file.line_col(def.location().start_offset());
        let end_line = file.last_line_of(def.location());
        let message = match self.style {
            Style::AllowAlways => return,
            Style::AllowSingleLine if line == end_line => return,
            Style::AllowSingleLine => "Avoid endless method definitions with multiple lines.",
            Style::Disallow => "Avoid endless method definitions.",
        };
        if let Some(body) = def.body() {
            let root = cx.ancestors().next_back().unwrap_or(node);
            if file.contains_heredoc(root, &body) {
                return;
            }
        }
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: message.into(),
            line,
            col,
            end_line,
            // Not inside another endless method, which is corrected first.
            correction: (cx.corrections_requested()
                && !cx
                    .ancestors()
                    .find(|n| n.as_statements_node().is_none())
                    .and_then(Node::as_def_node)
                    .is_some_and(|d| d.equal_loc().is_some()))
            .then(|| super::correction::endless_to_multiline(&def, file))
            .flatten(),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/style/endless_method_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).

    use crate::{offense::Offense, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/EndlessMethod")
            .collect()
    }

    #[test]
    fn pinned_allow_single_line_corrections() {
        use crate::cops::testing::assert_correction;
        for (signature, padding) in [
            ("my_method()", 19),
            ("self.my_method()", 23),
            ("self::my_method()", 25),
            ("my_method(a, b)", 23),
        ] {
            let before = format!(
                "def {signature} = x.foo\n{}.bar\n{}.baz\n",
                " ".repeat(padding),
                " ".repeat(padding)
            );
            let after = format!(
                "def {}\n  x.foo\n{}.bar\n{}.baz\nend\n",
                signature.trim_end_matches("()"),
                " ".repeat(padding),
                " ".repeat(padding)
            );
            assert_correction(&super::EndlessMethod::default(), &before, &after);
        }
        assert_correction(
            &super::EndlessMethod::default(),
            "def my_method() = begin\n  foo && bar\nend\n",
            "def my_method\n  begin\n  foo && bar\nend\nend\n",
        );
    }

    #[test]
    fn literal_payloads_comments_bom_and_data_are_unchanged() {
        use crate::cops::testing::assert_correction;
        for body in [
            "\"first\nsecond\"",
            "\"#{1}\nsecond\"",
            "`printf 'first\nsecond'`",
            "/first\nsecond/",
            "%w[first\nsecond]",
            "%W[first\n#{1}]",
            "proc {\n  1\n}",
            "[ # body comment\n  1]",
            "begin\n  # ordinary comment\n  1\nend",
        ] {
            let before = format!(
                "\u{feff}# encoding: UTF-8\ndef f() = {body} # tail\n__END__\nraw\x00data\n"
            );
            let after = format!(
                "\u{feff}# encoding: UTF-8\ndef f\n  {body}\nend # tail\n__END__\nraw\x00data\n"
            );
            assert_correction(&super::EndlessMethod::default(), &before, &after);
        }
    }

    #[test]
    fn rewrites_multiline_definitions() {
        for (before, after) in [
            (
                "value = def f = [\n  1]\n",
                "value = def f\n          [\n  1]\n        end\n",
            ),
            (
                "consume(def f = [\n  1])\n",
                "consume(def f\n          [\n  1]\n        end)\n",
            ),
            (
                "def outer = def inner = [\n  1]\n",
                "def outer\n  def inner\n    [\n  1]\n  end\nend\n",
            ),
            (
                "def f = [ # frozen_string_literal: true\n  'value']\n",
                "def f\n  [ # frozen_string_literal: true\n  'value']\nend\n",
            ),
            ("def f() = # keep me\n  [1]\n", "def f\n  [1]\nend\n"),
            ("def f( # keep me\n) = [\n  1]\n", "def f\n  [\n  1]\nend\n"),
            ("def f() \\\n = [\n  1]\n", "def f\n  [\n  1]\nend\n"),
            (
                "class C\n  private def f(\n    a,\n    b: 1\n  ) = [\n    1]\nend\n",
                "class C\n  private def f(\n    a,\n    b: 1\n  )\n            [\n    1]\n          end\nend\n",
            ),
            (
                "class C\n  private def self::f(a) = [\n    1]\nend\n",
                "class C\n  private def self::f(a)\n            [\n    1]\n          end\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::EndlessMethod::default(), before),
                after,
                "{before}"
            );
        }
    }

    #[test]
    fn flags_multiline_endless_definitions() {
        for signature in [
            "my_method()",
            "self.my_method()",
            "self::my_method()",
            "my_method(a, b)",
        ] {
            let source = format!("  def {signature} = x.foo\n    .bar\n    .baz\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 3, 3));
            assert_eq!(
                found[0].message,
                "Avoid endless method definitions with multiple lines."
            );
            assert!(found[0].correction.is_none());
        }
        let found = offenses("def my_method() = begin\n  foo && bar\nend\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 1, 3));
    }

    #[test]
    fn exempts_heredocs_anywhere_in_the_body() {
        for literal in [
            "<<~TEXT",
            "<<-TEXT",
            "<<TEXT",
            "<<~'TEXT'",
            "<<~\"TEXT\"",
            "<<~`TEXT`",
        ] {
            for body in [
                format!("{literal}\nhello\nTEXT\n"),
                format!("puts({literal},\nhello\nTEXT\n  other)\n"),
                format!("[{literal},\nhello #{{world}}\nTEXT\n  other]\n"),
                format!("begin\n  {literal}\nhello\nTEXT\nend\n"),
                format!("proc {{\n  {literal}\nhello\nTEXT\n}}\n"),
                format!("def nested\n  {literal}\nhello\nTEXT\nend\n"),
            ] {
                let source = format!("def my_method = {body}");
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
    }

    #[test]
    fn counts_signature_lines_and_ignores_heredocs_outside_the_body() {
        for source in [
            "def my_method(\n  a,\n  b: 1\n) = a\n",
            "def my_method(a = <<~TEXT) = [\nhello\nTEXT\n  a]\n",
            "value = <<~TEXT\nhello\nTEXT\ndef my_method = [\n  value]\n",
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
        }
    }

    #[test]
    fn parameter_heredoc_interpolation_is_not_a_body_descendant() {
        let source = "def foo(a = <<~OUT) = [\n#{<<~INNER}\nhi\nINNER\nOUT\n a]\n";
        let found = offenses(source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 1, 6));
        assert_eq!(
            found[0].message,
            "Avoid endless method definitions with multiple lines."
        );
        assert!(found[0].correction.is_none());
    }

    #[test]
    fn reports_visibility_receivers_and_operators_at_def_keyword() {
        for (signature, body) in [
            ("self.my_method(a = 1, *rest, k:, **kw, &block)", "a"),
            ("object.my_method(...) ", "target(...)"),
            ("+(other)", "other"),
            ("==(other)", "other"),
            ("===(other)", "other"),
            ("<=(other)", "other"),
            (">=(other)", "other"),
            ("[](index)", "index"),
        ] {
            let source =
                format!("class Example\n  private def {signature} = [\n    {body}]\nend\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 11, 3));
            assert_eq!(
                found[0].message,
                "Avoid endless method definitions with multiple lines."
            );
        }
    }

    #[test]
    fn reports_nested_endless_definitions_independently() {
        let found = offenses("def a = def b = [\n  1]\n");
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 1, 2));
        assert_eq!((found[1].line, found[1].col, found[1].end_line), (1, 9, 2));
        // A heredoc in the outer method must not exempt a separate inner body.
        let found = offenses("def a = [<<~TEXT, def b = [\nhello\nTEXT\n  1]]\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 19));
    }

    #[test]
    fn checks_multiline_literals_and_blocks_but_not_lookalike_text() {
        for body in [
            "\"first\nsecond\"",
            "\"#{value}\nsecond\"",
            "`first\nsecond`",
            "/first\nsecond/",
            "%w[first\nsecond]",
            "proc {\n  value\n}",
            "foo(\n  \"<<~TEXT\")",
            "foo(\n  # <<~TEXT\n  value)",
            "[\n  __LINE__]",
        ] {
            let source = format!("def my_method = {body}\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, 1));
        }
        assert!(offenses("# def a = [\n\"def a = [\\n 1]\"\n").is_empty());
    }

    #[test]
    fn ruby_gate_uses_the_real_matcher() {
        use crate::{
            config::ResolvedConfig,
            cops::{Cop, Registry, policy::RubyVersion, select_active_for_version},
            pipeline::lint_str_with,
        };
        let registry = Registry::new();
        let config = ResolvedConfig::default();
        let only = ["Style/EndlessMethod".to_string()];
        assert!(super::EndlessMethod::default().safe_fixes());
        assert!(super::EndlessMethod::default().default_enabled());
        for (version, count) in [
            (RubyVersion(2, 7), 0),
            (RubyVersion(3, 0), 1),
            (RubyVersion(3, 4), 1),
        ] {
            let active = select_active_for_version(&registry, &config, &only, &[], version);
            assert_eq!(lint_str_with(&active, "def foo = [\n  1]\n").len(), count);
        }
    }

    #[test]
    fn accepts_single_line_endless_and_ordinary_definitions() {
        for source in [
            "def my_method() = x\n",
            "private def my_method = x\n",
            "def my_method=(arg)\n  arg.foo\n    .bar\nend\n",
            "def self.my_method=(arg); @value = arg; end\n",
            "def []=(index, value)\n  @values[index] = value\nend\n",
            "def my_method(a = 1)\n  a\nend\n",
            "def my_method\nend\n",
            "def self.my_method() = x\n",
            "def self::my_method() = x\n",
            "def my_method(a, b) = x\n",
            "def my_method\n  x\nend\n",
            "def my_method; x; end\n",
            "def my_method\n  x.foo\n    .bar\nend\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn styles_choose_the_endless_definitions_reported() {
        use super::{EndlessMethod, Style};
        let found = |style, source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&EndlessMethod { style }], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        let one = "def a = 1\n";
        let multi = "def a = foo(\n  1\n)\n";
        assert_eq!(found(Style::AllowSingleLine, one), Vec::<String>::new());
        assert_eq!(found(Style::AllowAlways, multi), Vec::<String>::new());
        assert_eq!(
            found(Style::Disallow, one),
            ["Avoid endless method definitions."]
        );
        crate::cops::testing::assert_correction(
            &EndlessMethod {
                style: Style::Disallow,
            },
            one,
            "def a\n  1\nend\n",
        );
    }
}
