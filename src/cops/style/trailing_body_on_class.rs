//! `Style/TrailingBodyOnClass` — start multiline class bodies below the header.
use crate::{
    cops::{Cop, NodeContext},
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct TrailingBodyOnClass;
impl Cop for TrailingBodyOnClass {
    fn name(&self) -> &'static str {
        "Style/TrailingBodyOnClass"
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
        let body = if let Some(class) = node.as_class_node() {
            class.body()
        } else if let Some(class) = node.as_singleton_class_node() {
            class.body()
        } else {
            return;
        };
        check_body(self, node, body, cx, file, out);
    }
}

/// Namespace and method cops share the pinned trailing-body matcher/corrector.
pub(super) fn check_body<'pr>(
    cop: &dyn Cop,
    node: &Node<'pr>,
    body: Option<Node<'pr>>,
    cx: &NodeContext<'_, 'pr>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
) {
    let Some(body) = body else { return };
    let single_statement = body
        .as_statements_node()
        .is_some_and(|s| s.body().len() == 1);
    let first = body
        .as_statements_node()
        .and_then(|s| s.body().iter().next())
        .unwrap_or(body);
    let offset = if let Some(begin) = first
        .as_begin_node()
        .filter(|b| b.begin_keyword_loc().is_none())
    {
        begin
            .statements()
            .map(|s| s.location().start_offset())
            .or_else(|| {
                begin
                    .rescue_clause()
                    .map(|r| r.keyword_loc().start_offset())
            })
            .or_else(|| {
                begin
                    .ensure_clause()
                    .map(|e| e.ensure_keyword_loc().start_offset())
            })
            .unwrap_or(first.location().start_offset())
    } else {
        first.location().start_offset()
    };
    // Detection uses the body start (including an opening parenthesis), not
    // first_part_of's highlight, which can start on a later physical line.
    let body_line = file.line_of(offset);
    if file.line_of(node.location().start_offset()) != body_line
        || file.last_line_of(node.location()) == body_line
    {
        return;
    }
    // RuboCop's :begin is either a multi-expression statement list or a sole
    // parenthesized group. Unwrap exactly one of those layers, not both.
    let inner = if single_statement {
        first
            .as_parentheses_node()
            .and_then(|p| p.body())
            .and_then(|b| b.as_statements_node())
            .and_then(|s| s.body().iter().next())
    } else {
        None
    };
    let highlight = inner.as_ref().unwrap_or(&first);
    let highlight_offset = inner
        .as_ref()
        .map_or(offset, |n| n.location().start_offset());
    let (line, col) = file.line_col(highlight_offset);
    out.push(Offense {
        cop: cop.name(),
        severity: cop.severity(),
        message: format!(
            "Place the first line of {} body on its own line.",
            if node.as_def_node().is_some() {
                "a multi-line method definition's"
            } else if node.as_module_node().is_some() {
                "module"
            } else {
                "class"
            }
        ),
        line,
        col,
        end_line: file.line_of(
            super::trailing_method_end_statement::body_end_offset(highlight, file)
                .saturating_sub(1),
        ),
        correction: cx
            .corrections_requested()
            .then(|| rewrite(node, offset, highlight, file))
            .flatten(),
    });
}

/// `LineBreakCorrector.correct_trailing_body`: `offset` is where the body
/// starts and `highlight` its first statement.
fn rewrite(
    node: &Node<'_>,
    offset: usize,
    highlight: &Node<'_>,
    file: &SourceFile,
) -> Option<Correction> {
    let start = node.location().start_offset();
    let (line, col) = file.line_col(start);
    let indent = col as usize - 1;
    let first = highlight.location().start_offset()
        ..super::trailing_method_end_statement::body_end_offset(highlight, file);
    let mut edits = vec![Edit::Before(first, format!("\n{}", " ".repeat(indent + 2)))];
    let comments = file.comments();
    let comment = comments.partition_point(|c| c.start < file.line_start(line));
    if let Some(comment) = comments
        .get(comment)
        .filter(|c| file.line_of(c.start) == line)
    {
        let text = std::str::from_utf8(&file.bytes[comment.clone()]).ok()?;
        edits.push(Edit::Before(
            start..node.location().end_offset(),
            format!("{}\n{}", text.trim_end_matches('\r'), " ".repeat(indent)),
        ));
        edits.push(Edit::Replace(comment.clone(), String::new()));
    }
    // Only the first semicolon of the definition goes, even inside its
    // parameters or superclass.
    if let Some(semicolon) = file
        .parser_tokens()
        .iter()
        .filter(|t| t.kind == "tSEMI" && (start..offset).contains(&t.start))
        .map(|t| t.start..t.end)
        .min_by_key(|t| t.start)
    {
        edits.push(Edit::Replace(semicolon, String::new()));
    }
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/trailing_body_on_class_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/TrailingBodyOnClass")
            .collect()
    }
    #[test]
    fn pinned_positions_messages_and_corrections() {
        for (before, after, line, col, end_line) in [
            (
                "class Foo; body\nend\n",
                "class Foo \n  body\nend\n",
                1,
                12,
                1,
            ),
            (
                "class Foo body\nend\n",
                "class Foo \n  body\nend\n",
                1,
                11,
                1,
            ),
            (
                "class Bar; def bar; end\nend\n",
                "class Bar \n  def bar; end\nend\n",
                1,
                12,
                1,
            ),
            (
                "class Bar def bar; end\nend\n",
                "class Bar \n  def bar; end\nend\n",
                1,
                11,
                1,
            ),
            (
                "class << self; body\nend\n",
                "class << self \n  body\nend\n",
                1,
                16,
                1,
            ),
            (
                "class << self; def bar; end\nend\n",
                "class << self \n  def bar; end\nend\n",
                1,
                16,
                1,
            ),
            (
                "class Foo; body\n  def bar\n    qux\n  end\nend\n",
                "class Foo \n  body\n  def bar\n    qux\n  end\nend\n",
                1,
                12,
                1,
            ),
            (
                "class BarQux; foo # comment\nend\n",
                "# comment\nclass BarQux \n  foo \nend\n",
                1,
                15,
                1,
            ),
            (
                "\n  class Foo; body \n  end\n",
                "\n  class Foo \n    body \n  end\n",
                2,
                14,
                2,
            ),
        ] {
            let found = offenses(before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (line, col, end_line)
            );
            assert_eq!(
                found[0].message,
                "Place the first line of class body on its own line."
            );
            assert_correction(&TrailingBodyOnClass, before, after);
        }
    }
    #[test]
    fn implicit_rescue_and_ensure_ranges_exclude_the_namespace_keyword() {
        for (source, line, col, last) in [
            ("class C; foo\nrescue\nbar\nelse\nbaz\nend", 1, 10, 5),
            ("class C; foo\nensure\nbar\nend", 1, 10, 3),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1);
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (line, col, last)
            );
        }
        assert!(offenses("class C\n foo\nrescue\n bar\nend").is_empty());
    }
    #[test]
    fn the_first_semicolon_goes() {
        for header in ["class A::B", "class ::C", "class C < Base"] {
            let before = format!("{header}; body\nend\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col), (1, header.len() as u32 + 3));
            assert_correction(
                &TrailingBodyOnClass,
                &before,
                &format!("{header} \n  body\nend\n"),
            );
        }
        assert_correction(
            &TrailingBodyOnClass,
            "class C < (side_effect; Base); body\nend\n",
            "class C < (side_effect Base); \n  body\nend\n",
        );
        assert_correction(
            &TrailingBodyOnClass,
            "class C; \"a\nb\"\nend\n",
            "class C \n  \"a\nb\"\nend\n",
        );
        assert_correction(
            &TrailingBodyOnClass,
            "class C; foo\nrescue\nbar\nend\n",
            "class C \n  foo\nrescue\nbar\nend\n",
        );
    }
    #[test]
    fn a_parenthesized_body_is_reported_at_its_first_expression() {
        let module = crate::cops::style::TrailingBodyOnModule;
        for (cop, header) in [
            (&TrailingBodyOnClass as &dyn Cop, "class C"),
            (&TrailingBodyOnClass as &dyn Cop, "class << self"),
            (&module as &dyn Cop, "module M"),
        ] {
            for (body, line, col, last) in [
                ("(1)", 1, header.len() as u32 + 3, 1),
                ("(1\n)", 1, header.len() as u32 + 3, 1),
                ("(\n1\n)", 2, 1, 2),
                ("((1))", 1, header.len() as u32 + 3, 1),
                ("(1; 2)", 1, header.len() as u32 + 3, 1),
                ("(begin\n1\nend)", 1, header.len() as u32 + 3, 3),
                // A namespace with multiple expressions already has an implicit
                // begin: first_part_of selects the whole first parenthesized group.
                ("(1\n); 2", 1, header.len() as u32 + 2, 2),
            ] {
                let source = format!("{header};{body}\nend\n");
                let found: Vec<_> = lint_str(&source)
                    .into_iter()
                    .filter(|o| o.cop == cop.name())
                    .collect();
                assert_eq!(found.len(), 1, "{source}");
                assert_eq!(
                    (found[0].line, found[0].col, found[0].end_line),
                    (line, col, last),
                    "{source}"
                );
            }
            for source in [
                format!("{header}\n(1)\nend\n"),
                format!("{header};(1);end\n"),
            ] {
                assert!(lint_str(&source).iter().all(|o| o.cop != cop.name()));
            }
        }
    }
    #[test]
    fn accepts_regular_empty_single_line_and_inheritance() {
        for source in [
            "class Foo\n  def no_op; end\nend",
            "class Foo < Bar\nend",
            "class Foo; body; end",
            "class << self; body; end",
            "class Foo\nend",
            "class Foo < (Class.new do\nend)\nend",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
