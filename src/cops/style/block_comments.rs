//! `Style/BlockComments` — replace document comments with ordinary comments.
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct BlockComments;

impl Cop for BlockComments {
    fn name(&self) -> &'static str {
        "Style/BlockComments"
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
        for range in file.comments() {
            let text = &file.bytes[range.clone()];
            // The corrector raises for an empty comment that no newline ends,
            // which leaves no offense.
            if !text.starts_with(b"=begin") || matches!(text, b"=begin\n=end" | b"=begin\r\n=end") {
                continue;
            }
            let (line, col) = file.line_col(range.start);
            // The comment has the newline after `=end`.
            let end_line = file.line_of(range.end);
            let correction = cx
                .corrections_requested()
                .then(|| convert(file, range.clone()))
                .flatten();
            out.push(Offense {
                correction,
                cop: self.name(),
                severity: self.severity(),
                message: "Do not use block comments.".into(),
                line,
                end_line,
                col,
            });
        }
    }
}

/// RuboCop's corrector. It finds `=end` by the length of `"\n=end"`, so a text
/// after `=end`, or no newline after it, leaves odd remains.
fn convert(file: &SourceFile, range: std::ops::Range<usize>) -> Option<Correction> {
    let raw = std::str::from_utf8(&file.bytes[range.clone()]).ok()?;
    // A `\r\n` is one character, as in RuboCop's normalized buffer.
    let text: Vec<(usize, char)> = raw
        .char_indices()
        .filter(|&(i, char)| char != '\r' || !raw[i + 1..].starts_with('\n'))
        .collect();
    let (end, rest) = if text.last().is_some_and(|&(_, char)| char == '\n') {
        (text.len() - 5, text.len())
    } else {
        (text.len() - 6, text.len() - 2)
    };
    let begin = "=begin\n".len();
    let contents: String = text
        .get(begin..end)?
        .iter()
        .map(|&(_, char)| char)
        .collect();
    let offset = |index: usize| range.start + text.get(index).map_or(raw.len(), |&(i, _)| i);
    let mut edits = vec![(range.start..offset(begin), String::new())];
    if !contents.is_empty() {
        let mut replacement = "# ".to_owned();
        let contents = contents.replace("\n\n", "\n#\n");
        let mut chars = contents.chars().peekable();
        while let Some(char) = chars.next() {
            replacement.push(char);
            if char == '\n' && chars.peek().is_some_and(|&next| next != '#') {
                replacement.push_str("# ");
            }
        }
        edits.push((offset(begin)..offset(end), replacement));
    }
    edits.push((offset(end)..offset(rest), String::new()));
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/block_comments_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/BlockComments")
            .collect()
    }

    #[test]
    fn pinned_offense_position_message_and_lookalikes() {
        let found = offenses("x\n=begin\ncomment\n=end\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 1, 5));
        assert_eq!(found[0].message, "Do not use block comments.");
        for source in [
            "# comment",
            "\"=begin\ntext\n=end\"",
            "x = <<~H\n=begin\ntext\n=end\nH\n",
            "__END__\n=begin\ntext\n=end\n",
            "=begin\n=end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn pinned_canonical_corrections() {
        for (before, after) in [
            ("=begin\ncomment\n=end\n", "# comment\n"),
            (
                "=begin\ncomment line 1\n\ncomment line 2\n=end\ndef foo\nend\n",
                "# comment line 1\n#\n# comment line 2\ndef foo\nend\n",
            ),
            ("=begin\n=end\ndef foo\nend\n", "def foo\nend\n"),
            (
                "=begin\ncomment line 1\n\ncomment line 2\n=end\n",
                "# comment line 1\n#\n# comment line 2\n",
            ),
        ] {
            assert_correction(&BlockComments, before, after);
        }
    }

    #[test]
    fn preserves_crlf_existing_hashes_marker_suffixes_and_eof() {
        for (before, after) in [
            (
                "=begin\r\ntext\r\n\r\n# existing\r\n=end\r\n",
                "# text\n#\n# existing\n",
            ),
            (
                "=begin rdoc\ntext\n=end ignored\n",
                "# rdoc\n# text\n# =end ign",
            ),
            ("=begin\ntext\n=end", "# texnd"),
        ] {
            assert_correction(&BlockComments, before, after);
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            ("a\n=begin\ntext\nb\n=end x", "a\n# text\n# b\n x"),
            (
                "=begin frozen_string_literal: true\na\n=end\nb\n",
                "# frozen_string_literal: true\n# a\nb\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::BlockComments, before),
                after,
                "{before}"
            );
        }
    }
}
