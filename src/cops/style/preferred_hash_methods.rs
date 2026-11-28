//! `Style/PreferredHashMethods` — short names (`key?`, the default) or
//! verbose ones (`has_key?`), by `enforced_style`; unsafe corrections.
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct PreferredHashMethods {
    verbose: bool,
}
impl Cop for PreferredHashMethods {
    fn name(&self) -> &'static str {
        "Style/PreferredHashMethods"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["short", "verbose"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(PreferredHashMethods {
            verbose: values
                .choice("enforced_style")
                .map_or(self.verbose, |style| style == "verbose"),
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
        let (current, prefer) = match (self.verbose, call.name().as_slice()) {
            (false, b"has_key?") => ("has_key?", "key?"),
            (false, b"has_value?") => ("has_value?", "value?"),
            (true, b"key?") => ("key?", "has_key?"),
            (true, b"value?") => ("value?", "has_value?"),
            _ => return,
        };
        if ast::call_arguments(&call).len() != 1 {
            return;
        }
        let Some(loc) = call.message_loc() else {
            return;
        };
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!("Use `Hash#{prefer}` instead of `Hash#{current}`."),
            line,
            col,
            end_line: file.line_of(loc.end_offset() - 1),
            correction: cx
                .corrections_requested()
                .then(|| crate::offense::Correction {
                    range: loc.start_offset()..loc.end_offset(),
                    replacement: prefer.into(),
                }),
        });
    }
}
#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop preferred_hash_methods_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::pipeline::lint_str;
    #[test]
    fn keyword_positional_splat_and_block_pass_arguments_are_counted_not_rewritten() {
        for arg in [
            ":key",
            "dynamic",
            "'string'",
            "key: value",
            "{key: value}",
            "*keys",
            "**keys",
            "&block",
            "&nil",
        ] {
            for receiver in ["custom.", "custom&.", ""] {
                let s = format!("{receiver}has_key?({arg})");
                let o: Vec<_> = lint_str(&s)
                    .into_iter()
                    .filter(|o| o.cop == "Style/PreferredHashMethods")
                    .collect();
                assert_eq!(o.len(), 1, "{s}");
                assert!(o[0].correction.is_none());
            }
        }
        for s in [
            "custom.has_key?(:a) { effect }",
            "has_value?([1]) do\n effect\nend",
        ] {
            let o: Vec<_> = lint_str(s)
                .into_iter()
                .filter(|o| o.cop == "Style/PreferredHashMethods")
                .collect();
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!(o[0].end_line, 1);
        }
    }
    #[test]
    fn exact_short_selector_and_argument_policy() {
        for (s, col, current, prefer) in [
            ("o.has_key?(o)", 3, "has_key?", "key?"),
            ("o&.has_value?(o)", 4, "has_value?", "value?"),
            ("has_key?(o)", 1, "has_key?", "key?"),
        ] {
            let o: Vec<_> = lint_str(s)
                .into_iter()
                .filter(|o| o.cop == "Style/PreferredHashMethods")
                .collect();
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col, o[0].end_line), (1, col, 1));
            assert_eq!(
                o[0].message,
                format!("Use `Hash#{prefer}` instead of `Hash#{current}`.")
            );
            assert!(o[0].correction.is_none());
        }
        for s in [
            "o.has_key?",
            "o.has_value?()",
            "o.has_key?(a,b)",
            "o.has_key?(a,&b)",
            "o.key?(a)",
            "o.value?(a)",
        ] {
            assert!(
                !lint_str(s)
                    .iter()
                    .any(|o| o.cop == "Style/PreferredHashMethods"),
                "{s}"
            );
        }
    }

    #[test]
    fn verbose_style() {
        let cop = super::PreferredHashMethods { verbose: true };
        let found: Vec<_> = crate::pipeline::lint_str_with(&[&cop], "h.key?(a)\nh.has_key?(a)\n")
            .into_iter()
            .map(|o| (o.line, o.message))
            .collect();
        assert_eq!(
            found,
            [(1, "Use `Hash#has_key?` instead of `Hash#key?`.".to_owned())]
        );
    }
}
