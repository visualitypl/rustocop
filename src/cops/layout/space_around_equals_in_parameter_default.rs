//! `Layout/SpaceAroundEqualsInParameterDefault` — spaces around positional
//! defaults (`space`, the default), or none (`no_space`).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct SpaceAroundEqualsInParameterDefault {
    no_space: bool,
}

impl Cop for SpaceAroundEqualsInParameterDefault {
    fn name(&self) -> &'static str {
        "Layout/SpaceAroundEqualsInParameterDefault"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["space", "no_space"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SpaceAroundEqualsInParameterDefault {
            no_space: values
                .choice("enforced_style")
                .map_or(self.no_space, |style| style == "no_space"),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_optional_parameter_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(parameter) = node.as_optional_parameter_node() else {
            return;
        };
        let start = parameter.name_loc().end_offset();
        let operator = parameter.operator_loc();
        let end = operator.end_offset();
        // The name's and the `=`'s `space_after?`.
        let before = file.bytes.get(start).is_some_and(u8::is_ascii_whitespace);
        let after = file.bytes.get(end).is_some_and(u8::is_ascii_whitespace);
        if if self.no_space {
            !before && !after
        } else {
            before && after
        } {
            return;
        }
        let (line, col) = file.line_col(start);
        let horizontal_before = file.bytes[start..operator.start_offset()]
            .iter()
            .all(|b| matches!(b, b' ' | b'\t' | 0x0b | 0x0c));
        let correction = (cx.corrections_requested() && horizontal_before).then(|| {
            let mut finish = end;
            while file
                .bytes
                .get(finish)
                .is_some_and(|b| matches!(b, b' ' | b'\t' | 0x0b | 0x0c))
            {
                finish += 1;
            }
            // Never collapse continuations, comments or line breaks.
            let suffix = if self.no_space
                || file
                    .bytes
                    .get(finish)
                    .is_some_and(|b| matches!(b, b'\r' | b'\n'))
            {
                ""
            } else {
                " "
            };
            Correction {
                range: start..finish,
                replacement: if self.no_space {
                    "=".to_owned()
                } else {
                    format!(" ={suffix}")
                },
            }
        });
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Surrounding space {} in default value assignment.",
                if self.no_space { "detected" } else { "missing" }
            ),
            line,
            end_line: file.line_of(end - 1),
            col,
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's `space_around_equals_in_parameter_default_spec.rb`
    //! at 97f30c4 (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == SpaceAroundEqualsInParameterDefault::default().name())
            .collect()
    }

    #[test]
    fn pinned_defaults_positions_messages_and_corrections() {
        for (before, after, columns) in [
            (
                "def f(x, y=0, z= 1)\nend",
                "def f(x, y = 0, z = 1)\nend",
                vec![11, 16],
            ),
            (
                "def f(x, y= 0, z=1)\nend",
                "def f(x, y = 0, z = 1)\nend",
                vec![11, 17],
            ),
            ("def f(x, y=\"\")\nend", "def f(x, y = \"\")\nend", vec![11]),
            ("def f(x, y=[])\nend", "def f(x, y = [])\nend", vec![11]),
            (
                "def f(x=-1, y= 0, z =+1)\nend",
                "def f(x = -1, y = 0, z = +1)\nend",
                vec![8, 14, 20],
            ),
        ] {
            let found = offenses(before);
            assert_eq!(
                found.iter().map(|o| o.col).collect::<Vec<_>>(),
                columns,
                "{before}"
            );
            for o in found {
                assert_eq!((o.line, o.end_line), (1, 1));
                assert_eq!(
                    o.message,
                    "Surrounding space missing in default value assignment."
                );
                assert_eq!(o.severity, crate::offense::Severity::Convention);
            }
            assert_correction(
                &SpaceAroundEqualsInParameterDefault::default(),
                before,
                after,
            );
            assert!(offenses(after).is_empty());
        }
    }

    #[test]
    fn block_lambda_singleton_and_unparenthesized_defaults() {
        for (before, after) in [
            ("def f x=1; end", "def f x = 1; end"),
            ("def self.f(x=1); end", "def self.f(x = 1); end"),
            ("f { |x=1; y| x }", "f { |x = 1; y| x }"),
            ("->(x=1) { x }", "->(x = 1) { x }"),
            ("lambda { |x=+1| x }", "lambda { |x = +1| x }"),
            (
                "def f(x=\n  __LINE__); x; end",
                "def f(x =\n  __LINE__); x; end",
            ),
            ("def f(x=# note\n  1); end", "def f(x = # note\n  1); end"),
            (
                "\u{feff}def f(é=1)\r\nend\r\n",
                "\u{feff}def f(é = 1)\r\nend\r\n",
            ),
        ] {
            assert!(!offenses(before).is_empty(), "{before}");
            assert_correction(
                &SpaceAroundEqualsInParameterDefault::default(),
                before,
                after,
            );
        }
    }

    #[test]
    fn reports_but_withholds_nonhorizontal_whitespace_before_equals() {
        for source in ["def f(x\\\n=1); end", "def f(x\\\n= 1); end"] {
            let found = crate::cops::testing::correction_offenses(
                &SpaceAroundEqualsInParameterDefault::default(),
                source,
            );
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none());
        }
    }

    #[test]
    fn accepts_spaces_keywords_literals_and_ordinary_assignments() {
        for source in [
            "",
            "def f(x, y = 0, z = {}); end",
            "def f(x, y = +1); end",
            "def f(x  =  1, y: 2, **kw); end",
            "f(x: 1)",
            "x=1",
            "'def f(x=1); end'",
            "# def f(x=1); end\n",
            "__END__\ndef f(x=1); end\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn no_space_style() {
        let cop = SpaceAroundEqualsInParameterDefault { no_space: true };
        let found: Vec<_> =
            crate::pipeline::lint_str_with(&[&cop], "def f(x=0, y = 1, z= 2)\nend\n")
                .into_iter()
                .map(|o| (o.col, o.message))
                .collect();
        let detected = "Surrounding space detected in default value assignment.".to_owned();
        assert_eq!(found, [(13, detected.clone()), (20, detected)]);
        assert_correction(
            &cop,
            "def f(x=0, y = 1, z= 2)\nend\n",
            "def f(x=0, y=1, z=2)\nend\n",
        );
    }
}
