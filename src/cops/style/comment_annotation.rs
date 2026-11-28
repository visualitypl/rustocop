//! `Style/CommentAnnotation` — annotation keywords (`keywords`, RuboCop's six
//! by default), upper case and followed by a colon (or, without
//! `require_colon`, by no colon) and a note.
use std::sync::LazyLock;

use regex::bytes::Regex;
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

use super::correction::contains_magic_comment_key;

// Ruby's \s is ASCII whitespace, but its word boundaries are Unicode-aware.
// Byte captures retain legacy-encoding note bytes without transcoding them.
static ANNOTATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?im)^(# ?)(TODO|FIXME|OPTIMIZE|HACK|REVIEW|NOTE)\b",
        r"([ \t\r\n\x0b\x0c]*:)?([ \t\r\n\x0b\x0c]+)?",
        r"(?-u:([^ \t\r\n\x0b\x0c]+))?",
    ))
    .expect("fixed annotation pattern")
});

/// `AnnotationComment#regex` for `keywords`: the longest first, without
/// case; `None` for no keywords, which never match.
pub(crate) fn annotation_regex(keywords: &[String]) -> Option<Regex> {
    if keywords.is_empty() {
        return None;
    }
    let mut keywords: Vec<&String> = keywords.iter().collect();
    keywords.sort_by_key(|keyword| std::cmp::Reverse(keyword.chars().count()));
    let union: Vec<String> = keywords.iter().map(|k| regex::escape(k)).collect();
    Regex::new(&format!(
        r"(?im)^(# ?)(\b(?:{})\b)([ \t\r\n\x0b\x0c]*:)?([ \t\r\n\x0b\x0c]+)?(?-u:([^ \t\r\n\x0b\x0c]+))?",
        union.join("|")
    ))
    .ok()
}

/// The annotation pattern of Style/CommentAnnotation's `keywords`, shared
/// with the documentation cops: RuboCop's six keywords, or configured ones
/// (`Some(None)` for an empty list).
#[derive(Clone, Default)]
pub(crate) struct Annotations(Option<Option<Regex>>);

impl Annotations {
    pub(crate) fn new(keywords: Option<&[String]>) -> Self {
        Self(keywords.map(annotation_regex))
    }

    fn regex(&self) -> Option<&Regex> {
        match &self.0 {
            None => Some(&ANNOTATION),
            Some(regex) => regex.as_ref(),
        }
    }
}

/// Ruby's `keyword == keyword.capitalize`.
fn capitalized(keyword: &str) -> bool {
    let mut chars = keyword.chars();
    chars.next().is_some_and(|first| {
        first
            .to_uppercase()
            .chain(chars.flat_map(char::to_lowercase))
            .eq(keyword.chars())
    })
}

/// Classification shared with documentation checks.
pub(super) fn annotation_comment(text: &[u8], annotations: &Annotations) -> bool {
    let Some(regex) = annotations.regex() else {
        return false;
    };
    regex.captures(text).is_some_and(|parts| {
        let keyword = String::from_utf8_lossy(parts.get(2).expect("keyword capture").as_bytes());
        let colon = parts.get(3).is_some();
        let space = parts.get(4).is_some();
        (colon || space) && !(capitalized(&keyword) && !colon && space && parts.get(5).is_some())
    })
}

#[derive(Clone, Default)]
pub struct CommentAnnotation {
    annotations: Annotations,
    /// `RequireColon: false`.
    no_colon: bool,
}

impl Cop for CommentAnnotation {
    fn name(&self) -> &'static str {
        "Style/CommentAnnotation"
    }

    fn settings(&self) -> &'static [Setting] {
        const KEYWORDS: Setting = Setting {
            name: "keywords",
            kind: Kind::Strings,
        };
        const REQUIRE_COLON: Setting = Setting {
            name: "require_colon",
            kind: Kind::Flag,
        };
        &[KEYWORDS, REQUIRE_COLON]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(CommentAnnotation {
            annotations: values
                .strings("keywords")
                .map_or_else(|| self.annotations.clone(), |k| Annotations::new(Some(k))),
            no_colon: values
                .flag("require_colon")
                .map_or(self.no_colon, |require| !require),
        }))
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
        let mut previous = None;
        for comment in file.comments() {
            let line = file.line_of(comment.start);
            let prefix = &file.bytes[file.line_start(line)..comment.start];
            let prefix = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix);
            let text = &file.bytes[comment.clone()];
            // Upstream classifies the whole source line: a document's
            // `=begin` line is not a standalone `#` comment, even at column 1.
            let inline = !text.starts_with(b"#") || prefix.iter().any(|b| !b.is_ascii_whitespace());
            let first = previous.is_none_or(|previous| previous < line.saturating_sub(1));
            previous = Some(line);
            if !first && !inline {
                continue;
            }
            // Prism retains the CR in line-comment tokens. It belongs to
            // the CRLF terminator, not to annotation whitespace.
            let text = if text.starts_with(b"#") && file.bytes.get(comment.end) == Some(&b'\n') {
                text.strip_suffix(b"\r").unwrap_or(text)
            } else {
                text
            };
            let Some(parts) = self.annotations.regex().and_then(|r| r.captures(text)) else {
                continue;
            };
            let keyword = parts.get(2).expect("keyword capture");
            let keyword = String::from_utf8_lossy(keyword.as_bytes());
            let keyword = &*keyword;
            let colon = parts.get(3);
            let space = parts.get(4);
            let note = parts.get(5);
            if colon.is_none() && space.is_none() {
                continue;
            }
            // Capitalized words without a colon are ordinary sentences.
            if colon.is_none() && note.is_some() && capitalized(keyword) {
                continue;
            }
            // `correct?(colon: requires_colon?)`.
            let upper = keyword.to_uppercase();
            if keyword == upper
                && colon.is_some() != self.no_colon
                && space.is_some()
                && note.is_some()
            {
                continue;
            }
            // AnnotationComment#bounds is relative to the comment token,
            // even when its multiline regex matched inside a document body.
            // Preserve that pinned highlight, but never edit such a document.
            let keyword_match = parts.get(2).unwrap();
            let start = comment.start + parts.get(1).unwrap().len();
            let end =
                start + space.or(colon).unwrap_or(keyword_match).end() - keyword_match.start();
            let message = if note.is_some() && self.no_colon {
                format!(
                    "Annotation keywords like `{keyword}` should be all upper case, followed by a space, then a note describing the problem."
                )
            } else if note.is_some() {
                format!(
                    "Annotation keywords like `{keyword}` should be all upper case, followed by a colon, and a space, then a note describing the problem."
                )
            } else {
                format!("Annotation comment, with keyword `{keyword}`, is missing a note.")
            };
            let (line, col) = file.line_col(start);
            out.push(Offense {
                correction: (cx.corrections_requested() && note.is_some()
                    // A document's whitespace capture can cross lines. Do not
                    // join it or change an inert magic/directive spelling.
                    && text.starts_with(b"#")
                    && !contains_magic_comment_key(text))
                .then(|| Correction {
                    range: start..end,
                    replacement: if self.no_colon {
                        format!("{upper} ")
                    } else {
                        format!("{upper}: ")
                    },
                }),
                cop: self.name(),
                severity: self.severity(),
                message,
                line,
                end_line: file.line_of(end.saturating_sub(1)),
                col,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/comment_annotation_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/CommentAnnotation")
            .collect()
    }

    #[test]
    fn pinned_bad_annotations_have_exact_positions_messages_and_fixes() {
        for (bad, keyword, good) in [
            ("TODO make better", "TODO", "TODO: make better"),
            ("TODO:make better", "TODO", "TODO: make better"),
            ("fixme: does not work", "fixme", "FIXME: does not work"),
            (
                "Optimize: does not work",
                "Optimize",
                "OPTIMIZE: does not work",
            ),
            ("note improve this", "note", "NOTE: improve this"),
            ("REVIEW\tthis", "REVIEW", "REVIEW: this"),
        ] {
            let before = format!("  # {bad}\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!((found[0].line, found[0].col), (1, 5));
            assert_eq!(
                found[0].message,
                format!(
                    "Annotation keywords like `{keyword}` should be all upper case, followed by a colon, and a space, then a note describing the problem."
                )
            );
            assert_correction(
                &CommentAnnotation::default(),
                &before,
                &format!("  # {good}\n"),
            );
        }
    }

    #[test]
    fn missing_notes_remain_uncorrected() {
        for source in ["# HACK:\n", "# HACK \n", "# HACK:  \n"] {
            let found = correction_offenses(&CommentAnnotation::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, 3));
            assert_eq!(
                found[0].message,
                "Annotation comment, with keyword `HACK`, is missing a note."
            );
            assert!(found[0].correction.is_none());
        }
    }

    #[test]
    fn pinned_correct_comments_and_sentence_lookalikes() {
        for source in [
            "# REVIEW: not sure about this",
            "# OPTIMIZE",
            "# Todo.destroy(1)",
            "# Optimize if you want. I wouldn't recommend it.\n# Hack is a fun game.\n",
            "# Example: There are three reviews, with ranks 1, 2, and 3. A new\n# review is saved with rank 2. The two reviews that originally had\n# ranks 2 and 3 will have their ranks increased to 3 and 4.\n",
            "#  TODO missing colon",
            "## TODO missing colon",
            "# TODO_more",
            "# TODOé text",
            "# TODO : note",
            "# TODO:\t  note",
            "# FIXME.abc",
            "# ISSUE note",
            "\"# TODO text\"",
            "x = <<~H\n# TODO text\nH\n",
            "__END__\n# TODO text\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn only_first_standalone_comment_but_every_inline_comment() {
        assert_correction(
            &CommentAnnotation::default(),
            "# TODO line 1\n# TODO line 2\n# TODO line 3\n",
            "# TODO: line 1\n# TODO line 2\n# TODO line 3\n",
        );
        let source = "items = [\n  '', # TODO Item 1\n  '', # TODO Item 2\n]\n";
        let found = offenses(source);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(2, 9), (3, 9)]
        );
        assert_correction(
            &CommentAnnotation::default(),
            source,
            "items = [\n  '', # TODO: Item 1\n  '', # TODO: Item 2\n]\n",
        );
        assert!(offenses("# introductory paragraph\n# TODO something\n").is_empty());
        assert_eq!(
            offenses("# introductory paragraph\n\n# TODO something\n").len(),
            1
        );
    }

    #[test]
    fn withholds_magic_edits_and_document_annotations() {
        for source in [
            "# TODO coding: ASCII-8BIT\n",
            "# todo frozen_string_literal: true\n",
            "# todo Frozen-String-Literal: true\n",
            "=begin\n# TODO something\n=end\n",
        ] {
            let found = correction_offenses(&CommentAnnotation::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none(), "{source}");
        }
        crate::cops::testing::assert_correction(
            &CommentAnnotation::default(),
            "# TODO # rubocop:disable Lint/Debugger\n",
            "# TODO: # rubocop:disable Lint/Debugger\n",
        );
    }

    #[test]
    fn document_annotation_uses_pinned_document_relative_highlight_without_a_fix() {
        for (source, line) in [
            ("=begin\n# TODO something\n=end\n", 1),
            ("# heading\n=begin\n# TODO more\n=end\n", 2),
        ] {
            let found = correction_offenses(&CommentAnnotation::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (line, 3));
            assert_eq!(
                found[0].message,
                "Annotation keywords like `TODO` should be all upper case, followed by a colon, and a space, then a note describing the problem."
            );
            assert!(found[0].correction.is_none());
        }
    }

    #[test]
    fn crlf_terminators_are_not_annotation_whitespace() {
        for keyword in ["TODO", "FIXME", "OPTIMIZE", "HACK", "REVIEW", "NOTE"] {
            for margin in ["#", "# "] {
                let bare = format!("{margin}{keyword}\r\n");
                assert!(offenses(&bare).is_empty(), "{bare:?}");
            }
        }
        for source in ["# HACK \r\n", "# HACK:\r\n"] {
            let found = correction_offenses(&CommentAnnotation::default(), source);
            assert_eq!(found.len(), 1, "{source:?}");
            assert_eq!((found[0].line, found[0].col), (1, 3));
            assert_eq!(
                found[0].message,
                "Annotation comment, with keyword `HACK`, is missing a note."
            );
            assert!(found[0].correction.is_none());
        }
        assert_correction(
            &CommentAnnotation::default(),
            "# todo improve\r\n",
            "# TODO: improve\r\n",
        );
    }

    #[test]
    fn many_comments_share_the_main_parse_and_do_no_correction_work_in_plain_lint() {
        // 2,000 independent paragraphs/documents; one comment pass per cop,
        // not one full-source scan for every AST node or individual edit.
        let source = "x = 1 # todo improve\n=begin\ntext\n=end\n\n".repeat(2000);
        let plain = crate::pipeline::lint_str_with(
            &[&CommentAnnotation::default(), &super::super::BlockComments],
            &source,
        );
        assert_eq!(plain.len(), 4000);
        assert!(plain.iter().all(|o| o.correction.is_none()));
        let found = crate::pipeline::lint_str_with_corrections(
            &[&CommentAnnotation::default(), &super::super::BlockComments],
            &source,
        );
        assert_eq!(found.len(), 4000);
        assert!(found.iter().all(|o| o.correction.is_some()));
    }

    #[test]
    fn all_six_keywords_and_no_space_margin_work() {
        for keyword in ["TODO", "FIXME", "OPTIMIZE", "HACK", "REVIEW", "NOTE"] {
            assert_correction(
                &CommentAnnotation::default(),
                &format!("#{keyword} something\n"),
                &format!("#{keyword}: something\n"),
            );
        }
    }

    #[test]
    fn keywords_and_the_space_style() {
        let cop = |keywords: &[&str], no_colon| CommentAnnotation {
            annotations: Annotations::new(Some(
                &keywords.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
            )),
            no_colon,
        };
        let found = |cop: &CommentAnnotation, source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        let custom = cop(&["PERF"], false);
        assert_eq!(
            found(&custom, "# perf make faster\n"),
            [
                "Annotation keywords like `perf` should be all upper case, followed by a colon, and a space, then a note describing the problem."
            ]
        );
        assert_eq!(found(&custom, "# TODO make better\n"), Vec::<String>::new());
        let space = cop(&["TODO"], true);
        assert_eq!(found(&space, "# TODO make better\n"), Vec::<String>::new());
        assert_eq!(
            found(&space, "# TODO: make better\n"),
            [
                "Annotation keywords like `TODO` should be all upper case, followed by a space, then a note describing the problem."
            ]
        );
        assert_correction(&space, "# TODO: make better\n", "# TODO make better\n");
        // No keywords: nothing is an annotation.
        assert_eq!(
            found(&cop(&[], false), "# todo make better\n"),
            Vec::<String>::new()
        );
    }
}
