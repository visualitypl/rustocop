//! `Lint/TripleQuotes` — redundant runs of string quotes.
use super::adjacent_strings;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

pub struct TripleQuotes;
impl Cop for TripleQuotes {
    fn name(&self) -> &'static str {
        "Lint/TripleQuotes"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(parts) = adjacent_strings::children(node) else {
            return;
        };
        let mut empty: Vec<_> = parts
            .iter()
            .filter(|n| adjacent_strings::empty(n))
            .collect();
        if empty.is_empty()
            || node
                .location()
                .as_slice()
                .iter()
                .take_while(|b| matches!(b, b'\'' | b'"'))
                .count()
                < 3
        {
            return;
        }
        if empty.len() == parts.len() {
            empty.remove(0);
        }
        let (line, col) = file.reference_line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(), severity: self.severity(), line, col,
            end_line: file.last_line_of(node.location()),
            message: "Delimiting a string with multiple quotes has no effect, use a single quote instead.".into(),
            correction: cx
                .corrections_requested()
                .then(|| {
                    Correction::from_edits(
                        file,
                        empty
                            .iter()
                            .map(|n| {
                                let loc = n.location();
                                (loc.start_offset()..loc.end_offset(), String::new())
                            })
                            .collect(),
                    )
                })
                .flatten(),
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's lint/triple_quotes_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::pipeline::lint_str;
    #[test]
    fn drops_empty_parts_on_other_lines() {
        for (before, after) in [
            (
                "\"\"\"\" \\\n\"authored\".bytes\n",
                " \\\n\"authored\".bytes\n",
            ),
            (
                "\"\"\"\" \\\n'' \\\n\"authored\"\"\"\n",
                " \\\n \\\n\"authored\"\n",
            ),
            ("\"\"\"authored\" \\\n\"\"\n", "\"authored\" \\\n\n"),
            ("\"\"\"\" \\\n\"\"\n", "\"\" \\\n\n"),
            ("\"''\" \\\n\"\"\n", "\"''\" \\\n\n"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::TripleQuotes, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn pinned_offenses_and_lookalikes() {
        for (source, col, end_line) in [
            ("\"\"\"a string\"\"\"", 1, 1),
            ("\"\"\"\n  a string\n\"\"\"", 1, 3),
            ("\"\"\"\"\"\"", 1, 1),
            ("\"\"\"\"\"\n  a string\n\"\"\"\"\"", 1, 3),
            ("str = \"#{'''abc'''}\"", 10, 1),
        ] {
            let got: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == "Lint/TripleQuotes")
                .collect();
            assert_eq!(got.len(), 1, "{source:?}");
            assert_eq!(
                (got[0].line, got[0].col, got[0].end_line),
                (1, col, end_line)
            );
            assert_eq!(
                got[0].message,
                "Delimiting a string with multiple quotes has no effect, use a single quote instead."
            );
        }
        for source in [
            "\" \" \" \" \" \"",
            "str = \"#{abc}\"",
            "str = <<~STRING\n  a string\n  #{interpolation}\nSTRING\n",
            "'' ''",
            "'a''b''c'",
            "'a''''b'",
        ] {
            assert!(
                lint_str(source)
                    .iter()
                    .all(|o| o.cop != "Lint/TripleQuotes"),
                "{source:?}"
            );
        }
    }
}
