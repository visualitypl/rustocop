//! `Style/KeywordParametersOrder` — required keywords before optional ones.
use crate::{
    cops::{Cop, NodeContext},
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct KeywordParametersOrder;
impl Cop for KeywordParametersOrder {
    fn name(&self) -> &'static str {
        "Style/KeywordParametersOrder"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_parameters_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(params) = node.as_parameters_node() else {
            return;
        };
        let keywords: Vec<_> = params.keywords().iter().collect();
        let Some(last_required) = keywords
            .iter()
            .rposition(|k| k.as_required_keyword_parameter_node().is_some())
        else {
            return;
        };
        let bad: Vec<_> = keywords[..last_required]
            .iter()
            .filter(|k| k.as_optional_keyword_parameter_node().is_some())
            .collect();
        if bad.is_empty() {
            return;
        }
        let fix = cx
            .corrections_requested()
            .then(|| correction(node, cx, file, &keywords, bad[0]))
            .flatten();
        for (index, keyword) in bad.into_iter().enumerate() {
            let start = keyword.location().start_offset();
            let (line, col) = file.line_col(start);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file
                    .line_of(keyword.location().end_offset().saturating_sub(1).max(start)),
                message: "Place optional keyword parameters at the end of the parameters list."
                    .into(),
                correction: if index == 0 { fix.clone() } else { None },
            });
        }
    }
}
/// RuboCop's `autocorrect`: the required keywords go before the first optional
/// one, `first`.
fn correction(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    keywords: &[Node<'_>],
    first: &Node<'_>,
) -> Option<Correction> {
    // Whether the definition's arguments end in `)`, and their last one's end.
    let mut last = node.location().end_offset();
    let definition = cx.ancestors().find(|a| {
        matches!(
            a,
            Node::DefNode { .. } | Node::BlockNode { .. } | Node::LambdaNode { .. }
        )
    })?;
    let parentheses = match cx.parent()?.as_block_parameters_node() {
        Some(parameters) => {
            if let Some(local) = parameters.locals().last() {
                last = local.location().end_offset();
            }
            parameters
                .closing_loc()
                .is_some_and(|close| close.as_slice() == b")")
        }
        None => definition.as_def_node()?.rparen_loc().is_some(),
    };
    // `contains_comment?`, of every line of the arguments.
    if file.has_comment_in_lines(
        file.line_of(node.location().start_offset())..file.line_of(last - 1) + 1,
    ) {
        return None;
    }
    let start = first.location().start_offset();
    let required: Vec<_> = keywords
        .iter()
        .filter(|k| k.as_required_keyword_parameter_node().is_some())
        .map(|k| k.location())
        .filter(|loc| loc.start_offset() > start)
        .collect();
    let mut inserted = String::new();
    for loc in &required {
        inserted.push_str(std::str::from_utf8(loc.as_slice()).ok()?);
        inserted.push_str(", ");
    }
    let first = start..first.location().end_offset();
    let mut edits = vec![Edit::Before(first, inserted)];
    // `append_newline_to_last_kwoptarg`
    let ends_with_required = required.last().is_some_and(|loc| loc.end_offset() == last);
    if definition.as_def_node().is_some() && !parentheses && ends_with_required {
        let optional = keywords
            .iter()
            .rfind(|k| k.as_optional_keyword_parameter_node().is_some())?;
        let optional = optional.location();
        edits.push(Edit::After(
            optional.start_offset()..optional.end_offset(),
            "\n".to_owned(),
        ));
    }
    // `remove_kwargs`
    let removed = required.iter().map(|loc| {
        let mut begin = loc.start_offset();
        while file.bytes[begin - 1].is_ascii_whitespace() {
            begin -= 1;
        }
        while file.bytes[begin - 1] == b',' {
            begin -= 1;
        }
        let mut end = loc.end_offset();
        while matches!(file.bytes.get(end), Some(b' ' | b'\t')) {
            end += 1;
        }
        while matches!(file.bytes.get(end), Some(b'\n' | b'\r')) {
            end += 1;
        }
        begin..end
    });
    edits.extend(removed.map(|range| Edit::Replace(range, String::new())));
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop keyword_parameters_order_spec.rb (MIT, Copyright
    //! (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    #[test]
    fn pinned_comments_and_ordered_lookalikes() {
        let source = "def foo(optional: 123,\n    # Some explanation\n    required:)\nend\n";
        let found = correction_offenses(&KeywordParametersOrder, source);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 9));
        assert!(found[0].correction.is_none());
        for source in [
            "def m(arg, required:, optional: 1); end",
            "m(arg) do |block_arg, required:, optional: 1|; end",
            "def m(a = 1, b); end",
            "->(required:, optional: 1) {}",
            "def m(a: 1, b: 2); end",
            "def m(a:, b:); end",
        ] {
            assert!(
                correction_offenses(&KeywordParametersOrder, source).is_empty(),
                "{source}"
            );
        }
        assert_correction(
            &KeywordParametersOrder,
            "->(a: 1, b:) { [a, b] }",
            "->(b:, a: 1) { [a, b] }",
        );
        assert_correction(
            &KeywordParametersOrder,
            "m { |(x,y), a: 1, b:; z| [x,y,a,b,z] }",
            "m { |(x,y), b:, a: 1; z| [x,y,a,b,z] }",
        );
    }
    #[test]
    fn pinned_canonical_corrections() {
        for (before, after) in [
            (
                "def m(arg, optional: 1, required:)\nend\n",
                "def m(arg, required:, optional: 1)\nend\n",
            ),
            (
                "def m arg, optional: 1, required:\n  do_something\nend\n",
                "def m arg, required:, optional: 1\n  do_something\nend\n",
            ),
            (
                "def m arg, optional1: 1, optional2: 2, required:\n  do_something\nend\n",
                "def m arg, required:, optional1: 1, optional2: 2\n  do_something\nend\n",
            ),
            (
                "def m optional: 1, required:, other_optional: 2\n  do_something\nend\n",
                "def m required:, optional: 1, other_optional: 2\n  do_something\nend\n",
            ),
            (
                "def m(optional: 1, \n      required:, \n      other: 2)\nend\n",
                "def m(required:, optional: 1, \n      other: 2)\nend\n",
            ),
            (
                "def m(arg, optional1: 1, required1:, optional2: 2, required2:, **rest, &block)\nend\n",
                "def m(arg, required1:, required2:, optional1: 1, optional2: 2, **rest, &block)\nend\n",
            ),
            (
                "def m arg, optional1: 1, required1:, optional2: 2, required2:, **rest\n  do_something\nend\n",
                "def m arg, required1:, required2:, optional1: 1, optional2: 2, **rest\n  do_something\nend\n",
            ),
            (
                "def m arg, optional1: 1, required1:, optional2: 2, required2:, **rest, &block\n  do_something\nend\n",
                "def m arg, required1:, required2:, optional1: 1, optional2: 2, **rest, &block\n  do_something\nend\n",
            ),
            (
                "m(arg) do |block_arg, optional: 1, required:|\nend\n",
                "m(arg) do |block_arg, required:, optional: 1|\nend\n",
            ),
        ] {
            assert_correction(&KeywordParametersOrder, before, after);
        }
        let found = correction_offenses(
            &KeywordParametersOrder,
            "def m(arg, optional: 1, required:)\nend\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 12));
        assert_eq!(
            found[0].message,
            "Place optional keyword parameters at the end of the parameters list."
        );
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "def f(a: b, b:); super; end\n",
                "def f(b:, a: b); super; end\n",
            ),
            ("def f a: 1, b:\n  a\nend\n", "def f b:, a: 1\n  a\nend\n"),
            (
                "def f(a: __LINE__,\n      b:,\n      c: 2,\n      d:)\nend\n",
                "def f(b:, d:, a: __LINE__,\n      c: 2)\nend\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::KeywordParametersOrder, before),
                after,
                "{before}"
            );
        }
    }
}
