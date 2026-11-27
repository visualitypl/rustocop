//! `Style/EmptyElse` — an `else` with no body (the `empty` style), with only
//! `nil` (`nil`) or either (`both`, the default); `allow_comments` accepts
//! one with a comment from the first `else` or `elsif` to the `end`.

use crate::{
    cops::{
        Companions, Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    Empty,
    Nil,
    #[default]
    Both,
}

#[derive(Clone, Copy, Default)]
pub struct EmptyElse {
    style: Style,
    allow_comments: bool,
    /// Style/MissingElse's style while it is enabled.
    missing_else: Option<&'static str>,
}

impl Cop for EmptyElse {
    fn name(&self) -> &'static str {
        "Style/EmptyElse"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn settings(&self) -> &'static [Setting] {
        const SETTINGS: [Setting; 2] = [
            Setting {
                name: "enforced_style",
                kind: Kind::Choice(&["empty", "nil", "both"]),
            },
            Setting {
                name: "allow_comments",
                kind: Kind::Flag,
            },
        ];
        &SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            style: match values.choice("enforced_style") {
                Some("empty") => Style::Empty,
                Some("nil") => Style::Nil,
                Some(_) => Style::Both,
                None => self.style,
            },
            allow_comments: values.flag("allow_comments").unwrap_or(self.allow_comments),
            ..*self
        }))
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            missing_else: companions.missing_else,
            ..*self
        }))
    }
    fn autocorrect_incompatible_with(&self) -> &'static [&'static str] {
        // Avoid creating a finding when CLI force-selects the opt-in companion
        // without enabling it in configuration, too.
        &["Style/MissingElse"]
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_else_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(other) = node.as_else_node() else {
            return;
        };
        if other.else_keyword_loc().as_slice() != b"else" {
            return;
        }
        // ElseNode is also used by rescue and pattern matching. Only normal
        // if/unless and traditional case clauses have the implicit nil result.
        if !cx.parent().is_some_and(|p| {
            matches!(
                p,
                Node::IfNode { .. } | Node::UnlessNode { .. } | Node::CaseNode { .. }
            )
        }) {
            return;
        }
        // `empty_check` and `nil_check`.
        let reported = match other.statements() {
            None => self.style != Style::Nil,
            Some(s) => {
                self.style != Style::Empty
                    && s.body().len() == 1
                    && s.body()
                        .iter()
                        .next()
                        .is_some_and(|n| n.as_nil_node().is_some())
            }
        };
        if !reported {
            return;
        }
        let commented = comment_in_else(cx, file);
        if self.allow_comments && commented {
            return;
        }
        let (line, col) = file.line_col(other.else_keyword_loc().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: "Redundant `else`-clause.".into(),
            correction: cx
                .corrections_requested()
                .then(|| {
                    // `autocorrect_forbidden?`: MissingElse wants this else.
                    let kind = if cx.parent().is_some_and(|p| p.as_case_node().is_some()) {
                        "case"
                    } else {
                        "if"
                    };
                    if self
                        .missing_else
                        .is_some_and(|style| style == kind || style == "both")
                    {
                        return None;
                    }
                    let start = other.else_keyword_loc().start_offset();
                    let end = other.end_keyword_loc()?;
                    if commented {
                        return None;
                    }
                    // A heredoc begun in the preceding branch can have its body inside
                    // this lexical interval even though the else AST only contains nil.
                    let root = cx.ancestors().next_back()?;
                    if file.heredoc_pending_at(root, start) {
                        return None;
                    }
                    Some(Correction {
                        range: start..end.start_offset(),
                        replacement: String::new(),
                    })
                })
                .flatten(),
        });
    }
}

/// Upstream `comment_in_else?`: from an `elsif` up to the outermost `if`, a
/// comment on a line from that node's first `else` or `elsif` keyword to its
/// last line (`contains_comment?` compares lines).
fn comment_in_else(cx: &NodeContext<'_, '_>, file: &SourceFile) -> bool {
    let mut ancestors = cx.ancestors().peekable();
    let mut owner = ancestors.next();
    while let Some(Node::IfNode { .. }) = owner
        && owner
            .and_then(|o| o.as_if_node())
            .and_then(|o| o.if_keyword_loc())
            .is_some_and(|k| k.as_slice() == b"elsif")
    {
        owner = ancestors.next();
    }
    let Some(owner) = owner else {
        return false;
    };
    let keyword = if let Some(n) = owner.as_if_node() {
        n.subsequent().map(|s| match s.as_if_node() {
            Some(elsif) => elsif.location().start_offset(),
            None => s.location().start_offset(),
        })
    } else if let Some(n) = owner.as_unless_node() {
        n.else_clause().map(|e| e.else_keyword_loc().start_offset())
    } else if let Some(n) = owner.as_case_node() {
        n.else_clause().map(|e| e.else_keyword_loc().start_offset())
    } else {
        None
    };
    keyword.is_some_and(|start| {
        file.has_comment_in_lines(file.line_of(start)..file.last_line_of(owner.location()) + 1)
    })
}

#[cfg(test)]
mod tests {
    //! RuboCop empty_else_spec.rb examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/EmptyElse")
            .collect()
    }

    #[test]
    fn detects_empty_and_nil_else_in_ordinary_conditionals() {
        for source in [
            "if a\n  foo\nelse\nend\n",
            "if a\n  foo\nelse\n  nil\nend\n",
            "unless a\n  foo\nelse\n  nil\nend\n",
            "case a\nwhen 1\nelse\n  nil\nend\n",
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (3, 1, 3));
            assert_eq!(found[0].message, "Redundant `else`-clause.");
        }
    }

    #[test]
    fn canonical_removal_keeps_elsif_association_and_indentation() {
        for (before, after) in [
            (
                "if a; foo elsif b; bar else nil end\n",
                "if a; foo elsif b; bar end\n",
            ),
            (
                "x = if a\n  foo\nelsif b\n  bar\nelse\n  nil\nend\n",
                "x = if a\n  foo\nelsif b\n  bar\nend\n",
            ),
            (
                "if a\n  unless b\n    foo\n  else\n    nil\n  end\nend\n",
                "if a\n  unless b\n    foo\n  end\nend\n",
            ),
            (
                "case a\nwhen 1\n  foo\nelse\nend\n",
                "case a\nwhen 1\n  foo\nend\n",
            ),
        ] {
            crate::cops::testing::assert_correction(&super::EmptyElse::default(), before, after);
        }
    }

    #[test]
    fn comments_remain_reported_but_unmodified() {
        for source in [
            "if a; foo; else # TODO\nend\n",
            "if a; foo; else nil # TODO\nend\n",
            "if a; foo; elsif b; bar; else\n# TODO\nend\n",
            "case a; when 1; foo; else\n=begin\nTODO\n=end\nend\n",
        ] {
            let found =
                crate::cops::testing::correction_offenses(&super::EmptyElse::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none(), "{source}");
        }
    }

    #[test]
    fn all_applicable_pinned_calls_and_corrections() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/empty_else_pinned.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 20);
        for case in cases {
            let source = case["source"].as_str().unwrap();
            let cop = super::EmptyElse {
                missing_else: case["missing_else"].as_bool().unwrap().then_some("both"),
                ..super::EmptyElse::default()
            };
            let found = crate::cops::testing::correction_offenses(&cop, source);
            let expected = case["positions"].as_array().unwrap();
            assert_eq!(found.len(), expected.len(), "{case}");
            for (offense, position) in found.iter().zip(expected) {
                assert_eq!(
                    (offense.line, offense.col),
                    (
                        position[0].as_u64().unwrap() as u32,
                        position[1].as_u64().unwrap() as u32
                    ),
                    "{case}"
                );
                assert_eq!(offense.message, "Redundant `else`-clause.");
            }
            if let Some(after) = case["correction"].as_str() {
                crate::cops::testing::assert_correction(&cop, source, after);
            } else {
                assert!(found.iter().all(|o| o.correction.is_none()), "{case}");
            }
        }
    }

    #[test]
    fn pending_heredoc_is_not_deleted_with_the_else_clause() {
        let source = "if a; consume <<~TEXT; else\n  payload\nTEXT\n  nil\nend\n";
        let found = crate::cops::testing::correction_offenses(&super::EmptyElse::default(), source);
        assert_eq!(found.len(), 1);
        assert!(found[0].correction.is_none());
    }

    #[test]
    fn many_large_empty_branches_use_constant_size_edits_and_main_parse_indexes() {
        let source = format!(
            "{}{}",
            "# unrelated\n".repeat(2000),
            format!("if a\nelse\n{}end\n", "\n".repeat(2000)).repeat(100)
        );
        // Plain linting never requests the correction-only heredoc/source proofs.
        let plain = offenses(&source);
        assert_eq!(plain.len(), 100);
        assert!(plain.iter().all(|o| o.correction.is_none()));
        let found =
            crate::cops::testing::correction_offenses(&super::EmptyElse::default(), &source);
        assert_eq!(found.len(), 100);
        assert!(found.iter().all(|o| {
            o.correction
                .as_ref()
                .is_some_and(|c| c.replacement.is_empty())
        }));
        // Detection only inspects the direct ElseNode body; removal makes no
        // copies or scans of the large blank intervals, just offset edits.
    }

    #[test]
    fn ignores_side_effects_modifiers_ternaries_rescue_and_pattern_matching() {
        for source in [
            "if a; foo; else bar; nil; end",
            "unless a; foo; else x = nil; end",
            "case a; when 1; foo; else return nil; end",
            "if a; foo; end",
            "foo if a",
            "foo unless a",
            "a ? foo : nil",
            "begin; foo; rescue; bar; else nil; ensure; baz; end",
            "def f; foo; rescue; bar; else nil; end",
            "case a; in 1; foo; else nil; end",
            "if a; foo; else (nil); end",
            "if a; foo; else begin; nil; end; end",
            "if a; foo; else nil; nil; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn styles_and_comments() {
        use super::{EmptyElse, Style};
        let cop = |style, allow_comments| EmptyElse {
            style,
            allow_comments,
            ..EmptyElse::default()
        };
        let found =
            |cop: &EmptyElse, source: &str| crate::pipeline::lint_str_with(&[cop], source).len();
        let empty = "if a\n  foo\nelse\nend\n";
        let nil = "if a\n  foo\nelse\n  nil\nend\n";
        assert_eq!(found(&cop(Style::Empty, false), empty), 1);
        assert_eq!(found(&cop(Style::Empty, false), nil), 0);
        assert_eq!(found(&cop(Style::Nil, false), empty), 0);
        assert_eq!(found(&cop(Style::Nil, false), nil), 1);
        let commented = "if a\n  foo\nelsif b\n  bar # why\nelse\nend\n";
        assert_eq!(found(&cop(Style::Both, true), commented), 0);
        assert_eq!(found(&cop(Style::Both, false), commented), 1);
        // A comment on the `end` line counts too, and keeps the correction.
        let trailing = "if a\n  foo\nelse\nend # done\n";
        assert_eq!(found(&cop(Style::Both, true), trailing), 0);
        crate::cops::testing::assert_correction(&cop(Style::Both, false), trailing, trailing);
    }
}
