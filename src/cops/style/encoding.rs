//! `Style/Encoding` — unnecessary UTF-8 declarations in the magic header.
use super::magic_comment::MagicComment;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

pub struct Encoding;
impl Cop for Encoding {
    fn name(&self) -> &'static str {
        "Style/Encoding"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_program_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        if node.as_program_node().is_none() {
            return;
        }
        let mut comments = file.comments().iter().peekable();
        for line in 1..=file.code_line_count() as u32 {
            // A comment after a BOM is not a magic comment to RuboCop.
            let start = file.line_start(line);
            while comments.peek().is_some_and(|c| c.start < start) {
                comments.next();
            }
            let text = &file.bytes[start..file.line_start(line) + file.line_text(line).len()];
            if text.starts_with(b"#!") {
                continue;
            }
            if !comments.peek().is_some_and(|c| c.start == start) {
                break;
            }
            let comment = MagicComment::parse(text);
            if !comment.valid {
                break;
            }
            if comment
                .encoding
                .is_some_and(|e| e.eq_ignore_ascii_case(b"utf-8"))
            {
                let correction = cx
                    .corrections_requested()
                    .then(|| comment.without_encoding())
                    .flatten()
                    .map(|replacement| {
                        let end = start + text.len();
                        Correction {
                            // Nothing left: the line goes with the blank lines after it.
                            range: start..if replacement.is_empty() {
                                super::correction::blank_end(&file.bytes, end)
                            } else {
                                end
                            },
                            replacement,
                        }
                    });
                out.push(Offense {
                    correction,
                    cop: self.name(),
                    severity: self.severity(),
                    message: "Unnecessary utf-8 encoding comment.".into(),
                    line,
                    end_line: line,
                    col: 1,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/encoding_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::pipeline::lint_str_with;

    #[test]
    fn pinned_detection_positions_and_message() {
        for (source, lines) in [
            ("# encoding: utf-8\ndef foo() end\n", vec![1]),
            ("# Encoding: UTF-8\n", vec![1]),
            (
                "#!/usr/bin/env ruby\n# encoding: utf-8\ndef foo() end\n",
                vec![2],
            ),
            (
                "# encoding: utf-8\n# coding: utf-8\ndef foo() end\n",
                vec![1, 2],
            ),
            (
                "# frozen_string_literal: true\n# encoding: utf-8\nx\n",
                vec![2],
            ),
            ("# vim:filetype=ruby, fileencoding=utf-8\nx\n", vec![1]),
            ("# -*- encoding : utf-8 -*-\ndef foo() 'ä' end\n", vec![1]),
            ("# -*- encoding : utf-8; mode: enh-ruby -*-\nx\n", vec![1]),
        ] {
            let found = lint_str_with(&[&Encoding], source);
            assert_eq!(
                found.iter().map(|o| o.line).collect::<Vec<_>>(),
                lines,
                "{source}"
            );
            for o in found {
                assert_eq!(o.col, 1);
                assert_eq!(o.message, "Unnecessary utf-8 encoding comment.");
            }
        }
    }

    #[test]
    fn pinned_corrections() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            ("# encoding: utf-8\ndef foo() end\n", "def foo() end\n"),
            ("# Encoding: UTF-8\n", ""),
            (
                "#!/usr/bin/env ruby\n# encoding: utf-8\ndef foo() end\n",
                "#!/usr/bin/env ruby\ndef foo() end\n",
            ),
            (
                "# encoding: utf-8\n# coding: utf-8\ndef foo() end\n",
                "def foo() end\n",
            ),
            (
                "# frozen_string_literal: true\n# encoding: utf-8\nx\n",
                "# frozen_string_literal: true\nx\n",
            ),
            (
                "# vim:filetype=ruby, fileencoding=utf-8\nx\n",
                "# vim: filetype=ruby\nx\n",
            ),
            (
                "# -*- encoding : utf-8 -*-\ndef foo() 'ä' end\n",
                "def foo() 'ä' end\n",
            ),
            (
                "# -*- encoding : utf-8; mode: enh-ruby -*-\nx\n",
                "# -*- mode: enh-ruby -*-\nx\n",
            ),
            (
                "# -*- encoding: utf-8; frozen_string_literal: true -*-\nx\n",
                "# -*- frozen_string_literal: true -*-\nx\n",
            ),
        ] {
            assert_correction(&Encoding, before, after);
        }
    }

    #[test]
    fn removes_the_encoding_before_other_comments() {
        for (before, after) in [
            (
                "# -*- encoding: utf-8; encoding: utf-8 -*-; frozen_string_literal: true -*-\np \"a\".frozen?\n",
                "# -*- frozen_string_literal: true -*-\np \"a\".frozen?\n",
            ),
            (
                "# encoding: utf-8\n#!/usr/bin/env ruby\nx\n",
                "#!/usr/bin/env ruby\nx\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&Encoding, before),
                after,
                "{before}"
            );
        }
    }

    #[test]
    fn vim_split_discards_raw_trailing_empty_fields_before_trimming() {
        for source in [
            "# vim: fileencoding=utf-8, \nx\n",
            "# vim: fileencoding=utf-8, , \nx\n",
            "# vim: fileencoding=utf-8, , , \nx\n",
        ] {
            assert!(lint_str_with(&[&Encoding], source).is_empty(), "{source}");
        }
        // Whitespace-only and interior empty fields survive Ruby's split,
        // even though strip subsequently makes those tokens empty.
        for source in [
            "# vim: fileencoding=utf-8,  \nx\n",
            "# vim: fileencoding=utf-8, , filetype=ruby, , \nx\n",
        ] {
            let found = lint_str_with(&[&Encoding], source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, 1));
        }
    }

    #[test]
    fn many_header_fixes_share_one_bounded_safety_scan() {
        let source = "# encoding: utf-8\n".repeat(5000) + "x\n";
        let plain = lint_str_with(&[&Encoding], &source);
        assert_eq!(plain.len(), 5000);
        assert!(plain.iter().all(|o| o.correction.is_none()));
        let fixed = crate::cops::testing::correction_offenses(&Encoding, &source);
        assert_eq!(fixed.len(), 5000);
        assert!(fixed.iter().all(|o| o.correction.is_some()));
        assert_eq!(
            crate::corrections::apply(source.as_bytes(), &fixed)
                .unwrap()
                .bytes,
            b"x\n"
        );
    }

    #[test]
    fn editor_vertical_tab_whitespace_is_ruby_whitespace() {
        crate::cops::testing::assert_correction(
            &Encoding,
            "# -*- \u{b}encoding: utf-8\u{b} -*-\nx\n",
            "x\n",
        );
    }

    #[test]
    fn pinned_negative_and_literal_lookalikes() {
        for source in [
            "def foo() end\n",
            "# encoding: us-ascii\nx\n",
            "# frozen_string_literal: true\nx\n",
            "# frozen_string_literal: true\n\n# encoding: utf-8\nx\n",
            "x\n# encoding: utf-8\n",
            "# ordinary\n# encoding: utf-8\n",
            "x = <<~H\n# encoding: utf-8\nH\n",
            "=begin\n# encoding: utf-8\n=end\n",
            "__END__\n# encoding: utf-8\n",
        ] {
            assert!(lint_str_with(&[&Encoding], source).is_empty(), "{source}");
        }
    }
}
