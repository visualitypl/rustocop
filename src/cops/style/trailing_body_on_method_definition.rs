//! `Style/TrailingBodyOnMethodDefinition` — start multiline method bodies below the header.
use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;

pub struct TrailingBodyOnMethodDefinition;
impl Cop for TrailingBodyOnMethodDefinition {
    fn name(&self) -> &'static str {
        "Style/TrailingBodyOnMethodDefinition"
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
        if def.equal_loc().is_some() {
            return;
        }
        super::trailing_body_on_class::check_body(self, node, def.body(), cx, file, out);
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/trailing_body_on_method_definition_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/TrailingBodyOnMethodDefinition")
            .collect()
    }
    #[test]
    fn pinned_positions_and_messages() {
        for (source, line, col) in [
            ("def some_method; body\nend\n", 1, 18),
            ("def extra_large; { size: 15 };\nend\n", 1, 18),
            (
                "def seven_times(stuff) 7.times { do_this(stuff) }\nend\n",
                1,
                24,
            ),
            ("def some_method; foo = {}\n  more_body(foo)\nend\n", 1, 18),
            (
                "def do_stuff(thing) process(thing)\n  8.times { thing + 9 }\n  even_more(thing)\nend\n",
                1,
                21,
            ),
            ("foo;def some_method; body\nend\n", 1, 22),
            ("  def some_method; body # stuff\n  end\n", 1, 20),
            ("  def some_method arg1, arg2; body\n  end\n", 1, 31),
            ("  def some_method; body; more_body;\n  end\n", 1, 20),
            ("\n  def some_method; body\n  end\n", 2, 20),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (line, col, line),
                "{source}"
            );
            assert_eq!(
                found[0].message,
                "Place the first line of a multi-line method definition's body on its own line."
            );
        }
    }
    #[test]
    fn all_pinned_correction_pairs() {
        for (before, after) in [
            (
                "def some_method; body\nend\ndef extra_large; { size: 15 };\nend\ndef seven_times(stuff) 7.times { do_this(stuff) }\nend\n",
                "def some_method \n  body\nend\ndef extra_large \n  { size: 15 };\nend\ndef seven_times(stuff) \n  7.times { do_this(stuff) }\nend\n",
            ),
            (
                "def some_method; foo = {}\n  more_body(foo)\nend\n",
                "def some_method \n  foo = {}\n  more_body(foo)\nend\n",
            ),
            (
                "def do_stuff(thing) process(thing)\n  8.times { thing + 9 }\n  even_more(thing)\nend\n",
                "def do_stuff(thing) \n  process(thing)\n  8.times { thing + 9 }\n  even_more(thing)\nend\n",
            ),
            (
                "foo;def some_method; body\nend\n",
                "foo;def some_method \n      body\nend\n",
            ),
            (
                "  def some_method; body # stuff\n  end\n",
                "  # stuff\n  def some_method \n    body \n  end\n",
            ),
            (
                "  def some_method arg1, arg2; body\n  end\n",
                "  def some_method arg1, arg2 \n    body\n  end\n",
            ),
            (
                "  def some_method; body; more_body;\n  end\n",
                "  def some_method \n    body; more_body;\n  end\n",
            ),
            (
                "\n  def some_method; body\n  end\n",
                "\n  def some_method \n    body\n  end\n",
            ),
        ] {
            assert_correction(&TrailingBodyOnMethodDefinition, before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
    }
    #[test]
    fn breaks_the_line_of_a_heredoc_and_moves_the_comment() {
        for (before, after) in [
            ("def f; \"a\nb\"\nend\n", "def f \n  \"a\nb\"\nend\n"),
            ("def f; (1\n); 2\nend\n", "def f \n  (1\n); 2\nend\n"),
            (
                "x = <<TXT;def f; 1\npayload\nTXT\nend\n",
                "x = <<TXT;def f \n            1\npayload\nTXT\nend\n",
            ),
            (
                "  private def f; 1 # docs\n  end\n  def g; end\n",
                "  private # docs\n          def f \n            1 \n  end\n  def g; end\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&TrailingBodyOnMethodDefinition, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn singleton_operator_setter_parameters_and_visibility_headers_are_preserved() {
        for header in [
            "def self.f",
            "def (Object.new).f",
            "def self.[]=(key, value)",
            "def f=(value)",
            "def [](key)",
            "def +(other)",
            "def !",
            "def end",
            "def f()",
            "def f(a, b = 1, *rest, k:, **kw, &block)",
            "def f(a, ...)",
            "def f arg1, arg2",
            "private def f",
            "protected def f",
            "public def f",
        ] {
            let before = format!("{header}; value\nend\n");
            let parsed = ruby_prism::parse(before.as_bytes());
            assert_eq!(parsed.errors().count(), 0, "{before}");
            let found = offenses(&before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!((found[0].line, found[0].col), (1, header.len() as u32 + 3));
            let indent = header.find("def").unwrap() + 2;
            assert_correction(
                &TrailingBodyOnMethodDefinition,
                &before,
                &format!("{header} \n{}value\nend\n", " ".repeat(indent)),
            );
        }
    }
    #[test]
    fn a_parenthesized_body_is_reported_at_its_first_expression() {
        for (body, line, col, last) in [
            ("(1)", 1, 9, 1),
            ("(1\n)", 1, 9, 1),
            ("(\n1\n)", 2, 1, 2),
            ("((1))", 1, 9, 1),
            ("(1; 2)", 1, 9, 1),
            ("(begin\n1\nend)", 1, 9, 3),
            ("(1\n); 2", 1, 8, 2),
        ] {
            let before = format!("def f; {body}\nend\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (line, col, last),
                "{before}"
            );
        }
    }
    #[test]
    fn implicit_rescue_ensure_and_explicit_begin_ranges() {
        for (body, last) in [
            ("foo\nrescue\nbar", 3),
            ("foo\nensure\nbar", 3),
            ("foo\nrescue\nbar\nelse\nbaz\nensure\nqux", 7),
            ("rescue\nbar", 2),
            ("ensure\nbar", 2),
            ("begin\nfoo\nend", 3),
        ] {
            let before = format!("def f; {body}\nend\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (1, 8, last)
            );
            assert_correction(
                &TrailingBodyOnMethodDefinition,
                &before,
                &format!("def f \n  {body}\nend\n"),
            );
            assert!(offenses(&format!("def f\n{body}\nend\n")).is_empty());
        }
    }
    #[test]
    fn removes_the_first_semicolon_and_keeps_literal_contents() {
        for body in ["\"a\nb\"", "/a\nb/", "%w[a\nb]"] {
            assert_correction(
                &TrailingBodyOnMethodDefinition,
                &format!("def f(x = (side_effect; 1)); {body}\nend\n"),
                &format!("def f(x = (side_effect 1)); \n  {body}\nend\n"),
            );
        }
        assert_correction(
            &TrailingBodyOnMethodDefinition,
            "p __LINE__\ndef f; 1\nend\n",
            "p __LINE__\ndef f \n  1\nend\n",
        );
    }
    #[test]
    fn accepts_regular_empty_single_line_endless_and_multiline_headers() {
        for source in [
            "def some_method\n  body\nend\n",
            "def stuff_method\n  stuff\n  9.times { process(stuff) }\n  more_stuff\nend\n",
            "def some_method\n  body\nfoo; end\n",
            "def some_method = (\n  body\n)\n",
            "def f = body\ndef self.f =\n  body\n",
            "def f; body; end\ndef self.f; body; end\n",
            "def f; end\ndef self.f\nend\n",
            "def f(\n  x\n); body\nend\n",
            "def f(x = (\n  1\n)); body\nend\n",
            "def f;\n body\nend\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
