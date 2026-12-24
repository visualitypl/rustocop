//! `Style/ClassCheck` — `is_a?` (the default) or `kind_of?`, by
//! `enforced_style`.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct ClassCheck {
    kind_of: bool,
}
impl Cop for ClassCheck {
    fn name(&self) -> &'static str {
        "Style/ClassCheck"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["is_a?", "kind_of?"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(ClassCheck {
            kind_of: values
                .choice("enforced_style")
                .map_or(self.kind_of, |style| style == "kind_of?"),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        let (current, prefer) = if self.kind_of {
            ("is_a?", "kind_of?")
        } else {
            ("kind_of?", "is_a?")
        };
        if call.name().as_slice() != current.as_bytes() {
            return;
        }
        let Some(selector) = call.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: format!("Prefer `Object#{prefer}` over `Object#{current}`."),
            correction: Some(Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: prefer.into(),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/class_check_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    #[test]
    fn pinned_selectors_and_canonical_corrections() {
        for (before, after, col) in [
            ("x.kind_of? y", "x.is_a? y", 3),
            ("x&.kind_of? y", "x&.is_a? y", 4),
            ("kind_of?(String)", "is_a?(String)", 1),
            ("x::kind_of? (String)", "x::is_a? (String)", 4),
        ] {
            let found: Vec<_> = lint_str(before)
                .into_iter()
                .filter(|o| o.cop == ClassCheck::default().name())
                .collect();
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (1, col, 1)
            );
            assert_eq!(
                found[0].message,
                "Prefer `Object#is_a?` over `Object#kind_of?`."
            );
            assert_correction(&ClassCheck::default(), before, after);
        }
    }
    #[test]
    fn ignores_lookalikes_and_local_bindings() {
        for source in [
            "x.is_a?(String)",
            "kind_of = 1; kind_of",
            "x.kind_of",
            "x.kind_of!",
            "def kind_of?(x); end",
            "'x.kind_of?(String)' # kind_of?\n",
        ] {
            assert!(
                correction_offenses(&ClassCheck::default(), source).is_empty(),
                "{source}"
            );
        }
    }
    #[test]
    fn corrects_where_the_file_defines_the_methods() {
        assert_correction(
            &ClassCheck::default(),
            "def is_a?(x); :custom; end\nx.kind_of?(String)\n",
            "def is_a?(x); :custom; end\nx.is_a?(String)\n",
        );
    }

    #[test]
    fn kind_of_style() {
        let cop = super::ClassCheck { kind_of: true };
        let found: Vec<_> = crate::pipeline::lint_str_with(&[&cop], "a.is_a?(B)\na.kind_of?(B)\n")
            .into_iter()
            .map(|o| (o.line, o.message))
            .collect();
        assert_eq!(
            found,
            [(
                1,
                "Prefer `Object#kind_of?` over `Object#is_a?`.".to_owned()
            )]
        );
    }
}
