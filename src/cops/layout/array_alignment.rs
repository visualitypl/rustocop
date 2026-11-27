//! `Layout/ArrayAlignment`: the elements of a multi-line array are aligned
//! with the first element (`with_first_element`, the default) or indented one
//! step from the start of the array's line (`with_fixed_indentation`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct ArrayAlignment {
    fixed: bool,
}
impl Cop for ArrayAlignment {
    fn name(&self) -> &'static str {
        "Layout/ArrayAlignment"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["with_first_element", "with_fixed_indentation"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(ArrayAlignment {
            fixed: values
                .choice("enforced_style")
                .map_or(self.fixed, |style| style == "with_fixed_indentation"),
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::ArrayNode { .. } | Node::RescueNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(items) = elements(node, cx.parent()) else {
            return;
        };
        let ancestors: Vec<&Node<'pr>> = cx.ancestors().collect();
        let base = self.base(node, &ancestors, &items[0], file);
        let reserved = cx.corrections_requested() && self.enclosing_shift(node, &ancestors, file);
        for item in misaligned(file, &items, base) {
            let loc = item.location();
            let Some(alignment) =
                super::alignment::Alignment::new(file, loc.start_offset()..loc.end_offset(), base)
            else {
                continue;
            };
            let (line, col) = file.line_col(loc.start_offset());
            out.push(Offense {
                correction: (cx.corrections_requested() && !reserved)
                    .then(|| alignment.correction(file, cx.ancestors().next_back().unwrap_or(node)))
                    .flatten(),
                cop: self.name(),
                severity: self.severity(),
                message: if self.fixed {
                    "Use one level of indentation for elements following the first line of a \
                     multi-line array."
                } else {
                    "Align the elements of an array literal if they span more than one line."
                }
                .into(),
                line,
                col,
                end_line: file.last_line_of(loc),
            });
        }
    }
}
/// RuboCop's `array` nodes with at least two children: literal and implicit
/// arrays (never a multiple-assignment value) and, through the parser
/// translation, a `rescue` clause's exception list.
fn elements<'pr>(node: &Node<'pr>, parent: Option<&Node<'pr>>) -> Option<Vec<Node<'pr>>> {
    let items: Vec<_> = if let Some(array) = node.as_array_node() {
        if parent.is_some_and(|p| p.as_multi_write_node().is_some()) {
            return None;
        }
        array.elements().iter().collect()
    } else {
        node.as_rescue_node()?.exceptions().iter().collect()
    };
    (items.len() >= 2).then_some(items)
}
/// Upstream `each_bad_alignment`: an item that begins its line (and so a
/// later line than the previous item) at another display column than `base`.
fn misaligned<'a, 'pr>(
    file: &'a SourceFile,
    items: &'a [Node<'pr>],
    base: usize,
) -> impl Iterator<Item = &'a Node<'pr>> + 'a {
    items.iter().filter(move |item| {
        let start = item.location().start_offset();
        super::alignment::starts_line(file, start)
            && super::alignment::display_column(file, start) != base
    })
}
impl ArrayAlignment {
    /// Upstream `base_column`: the first element's display column, or in the
    /// fixed style the indentation of the line where a bracketed array (or
    /// else its parent) starts, plus one step. `ancestors` are the node's,
    /// innermost first.
    fn base(
        &self,
        node: &Node<'_>,
        ancestors: &[&Node<'_>],
        first: &Node<'_>,
        file: &SourceFile,
    ) -> usize {
        if !self.fixed {
            return super::alignment::display_column(file, first.location().start_offset());
        }
        let start = match node.as_array_node() {
            // An implicit array's parent: a setter's array is inside its
            // arguments. The parser's `resbody` starts at `rescue`.
            Some(array) if array.opening_loc().is_none() => ancestors
                .iter()
                .find(|a| a.as_arguments_node().is_none())
                .map_or(node.location().start_offset(), |p| {
                    p.location().start_offset()
                }),
            _ => node.location().start_offset(),
        };
        super::element_indentation::line_indentation(file, file.line_of(start))
            + super::alignment::INDENT
    }

    /// Upstream defers an element contained in an earlier offense of this cop
    /// (`within?`); those can only be misaligned items of enclosing arrays.
    /// Follow the concrete ancestor edges from NodeContext, never the root,
    /// and measure only the element on the path (no per-ancestor element
    /// scans).
    fn enclosing_shift(&self, node: &Node<'_>, ancestors: &[&Node<'_>], file: &SourceFile) -> bool {
        let mut child = node.location();
        for (i, parent) in ancestors.iter().enumerate() {
            let outer = &ancestors[i + 1..];
            let first = if let Some(array) = parent.as_array_node() {
                // Every child of an array is one of its elements.
                let masgn = outer
                    .first()
                    .is_some_and(|p| p.as_multi_write_node().is_some());
                (!masgn && array.elements().len() >= 2)
                    .then(|| array.elements().iter().next())
                    .flatten()
            } else if let Some(rescue) = parent.as_rescue_node() {
                let exceptions = rescue.exceptions();
                let member = exceptions.iter().any(|e| {
                    let loc = e.location();
                    (loc.start_offset(), loc.end_offset())
                        == (child.start_offset(), child.end_offset())
                });
                (member && exceptions.len() >= 2)
                    .then(|| exceptions.iter().next())
                    .flatten()
            } else {
                None
            };
            if let Some(first) = first {
                let start = child.start_offset();
                if super::alignment::starts_line(file, start)
                    && super::alignment::display_column(file, start)
                        != self.base(parent, outer, &first, file)
                {
                    return true;
                }
            }
            child = parent.location();
        }
        false
    }
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop array_alignment_spec.rb at 97f30c4
    //! (MIT, Copyright (c) 2012–26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    const MSG: &str = "Align the elements of an array literal if they span more than one line.";
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == ArrayAlignment::default().name())
            .collect()
    }
    fn positions(source: &str) -> Vec<(u32, u32, u32)> {
        let found = offenses(source);
        assert!(found.iter().all(|o| o.message == MSG), "{source}");
        found.iter().map(|o| (o.line, o.col, o.end_line)).collect()
    }
    #[test]
    fn registers_and_corrects_misaligned_elements() {
        let source = "array = [a,\n   b,\n  c,\n   d]\n";
        assert_eq!(positions(source), [(2, 4, 2), (3, 3, 3), (4, 4, 4)]);
        assert_correction(
            &ArrayAlignment::default(),
            source,
            "array = [a,\n         b,\n         c,\n         d]\n",
        );
    }
    #[test]
    fn misaligned_elements_with_the_first_element_on_a_new_row() {
        let source = "array = [\n  a,\n   b,\n  c,\n   d\n]\n";
        assert_eq!(positions(source), [(3, 4, 3), (5, 4, 5)]);
        assert_correction(
            &ArrayAlignment::default(),
            source,
            "array = [\n  a,\n  b,\n  c,\n  d\n]\n",
        );
    }
    #[test]
    fn nested_arrays_reserve_the_outer_shift_for_one_pass() {
        for (source, fixed, expected) in [
            (
                "[:l1,\n  [:l2,\n    [:l3,\n     [:l4]]]]\n",
                "[:l1,\n [:l2,\n   [:l3,\n    [:l4]]]]\n",
                [(2, 3, 4), (3, 5, 4)],
            ),
            (
                "[:l1,\n[:l2,\n  [:l3,\n   [:l4]]]]\n",
                "[:l1,\n [:l2,\n   [:l3,\n    [:l4]]]]\n",
                [(2, 1, 4), (3, 3, 4)],
            ),
        ] {
            assert_eq!(positions(source), expected);
            let found = correction_offenses(&ArrayAlignment::default(), source);
            assert_eq!(found.len(), 2);
            assert!(found[0].correction.is_some() && found[1].correction.is_none());
            assert_correction(&ArrayAlignment::default(), source, fixed);
        }
    }
    #[test]
    fn heredoc_bodies_are_not_indented_by_corrections() {
        let source = "var = [\n       { :type => 'something',\n         :sql => <<EOF\nSelect something\nfrom atable\nEOF\n       },\n      { :type => 'something',\n        :sql => <<EOF\nSelect something\nfrom atable\nEOF\n      }\n]\n";
        assert_eq!(positions(source), [(8, 7, 13)]);
        assert_correction(
            &ArrayAlignment::default(),
            source,
            "var = [\n       { :type => 'something',\n         :sql => <<EOF\nSelect something\nfrom atable\nEOF\n       },\n       { :type => 'something',\n         :sql => <<EOF\nSelect something\nfrom atable\nEOF\n       }\n]\n",
        );
    }
    #[test]
    fn accepted_pinned_shapes() {
        for source in [
            "array = [a,\n         b,\n         c,\n         d]\n",
            "array = [ a, b ]\n",
            "array = [ a, b,\n          c, d ]\n",
            "puts 'Ｒｕｂｙ', [ a,\n                   b ]\n",
            "array = [\n  a,\n  b,\n  c,\n  d\n]\n",
            "thing, foo =\n  1, 2\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn implicit_percent_splat_and_rescue_lists_are_arrays() {
        for (before, after, expected) in [
            (
                "var =\n     first,\n    second\n",
                "var =\n     first,\n     second\n",
                vec![(3, 5, 3)],
            ),
            ("x.y = 1,\n  2\n", "x.y = 1,\n      2\n", vec![(2, 3, 2)]),
            ("A = *a,\n  b\n", "A = *a,\n    b\n", vec![(2, 3, 2)]),
            (
                "begin\nrescue ArgumentError,\n  TypeError => e\nend\n",
                "begin\nrescue ArgumentError,\n       TypeError => e\nend\n",
                vec![(3, 3, 3)],
            ),
            (
                "[1,\n   *rest,\n **opts]\n",
                "[1,\n *rest,\n **opts]\n",
                vec![(2, 4, 2)],
            ),
        ] {
            assert_eq!(positions(before), expected, "{before}");
            assert_correction(&ArrayAlignment::default(), before, after);
            assert!(offenses(after).is_empty(), "{after}");
        }
    }
    #[test]
    fn percent_array_words_are_reported_but_their_literal_interior_is_not_edited() {
        // The shared alignment seam protects whole percent-literal interiors.
        let source = "%w[one\n  two\n    three]\n";
        assert_eq!(positions(source), [(2, 3, 2), (3, 5, 3)]);
        let found = correction_offenses(&ArrayAlignment::default(), source);
        assert!(found.iter().all(|o| o.correction.is_none()));
        assert_eq!(positions("%i[one\n    two]\n"), [(2, 5, 2)]);
        assert!(offenses("%w[one\n   two]\n").is_empty());
    }
    #[test]
    fn multiple_assignment_values_single_elements_and_lookalikes_are_ignored() {
        for source in [
            "a, b = [1,\n  2]\n",
            "a, (b, c) = 1,\n  2\n",
            "x = *a\n",
            "[a,\n b].each { }\n",
            "[\n  1\n]\n",
            "f(1,\n  2)\n",
            "case x\nin [a,\n  b]\nend\n",
            "case x\nwhen a,\n  b\nend\n",
            "begin\nrescue A\nend\n",
            "x rescue y\n",
            "[a, b,\n c].size\n",
            "[a, foo(b,\n  c)]\n",
            "[a, <<~X,\n  body\nX\n b]\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn sibling_and_inner_offenses_outside_a_reserved_shift_are_corrected() {
        let source = "x = [[1,\n  2],\n  [3,\n4]]\n";
        let found = correction_offenses(&ArrayAlignment::default(), source);
        assert_eq!(
            found
                .iter()
                .map(|o| (o.line, o.col, o.correction.is_some()))
                .collect::<Vec<_>>(),
            [(2, 3, true), (3, 3, true), (4, 1, false)]
        );
        assert_correction(
            &ArrayAlignment::default(),
            source,
            "x = [[1,\n      2],\n     [3,\n   4]]\n",
        );
    }
    #[test]
    fn tabs_and_vertical_tabs_use_display_columns_and_guard_negative_shifts() {
        // The reference display width of a tab is one column.
        assert!(offenses("[a,\n\tb]\n").is_empty());
        let source = "[a,\n\t\tb]\n";
        assert_eq!(positions(source), [(2, 3, 2)]);
        assert!(
            correction_offenses(&ArrayAlignment::default(), source)[0]
                .correction
                .is_none()
        );
        assert_correction(
            &ArrayAlignment::default(),
            "x = [1,\n\tb]\n",
            "x = [1,\n\t    b]\n",
        );
        assert_eq!(positions("[a,\n\u{b}b]\n"), [(2, 2, 2)]);
        assert_correction(
            &ArrayAlignment::default(),
            "[a,\n\u{b}b]\n",
            "[a,\n\u{b} b]\n",
        );
    }
    #[test]
    fn wide_and_deep_arrays_measure_only_the_enclosing_path() {
        let wide = format!("x = [\n{}]\n", "  [1,\n    2],\n".repeat(3000));
        let found = correction_offenses(&ArrayAlignment::default(), &wide);
        assert_eq!(found.len(), 3000);
        assert!(found.iter().all(|o| o.correction.is_some()));
        let deep = "[a,\n".repeat(24) + "b" + &"]".repeat(24) + "\n";
        let found = correction_offenses(&ArrayAlignment::default(), &deep);
        assert_eq!(found.len(), 24);
        assert_eq!(found.iter().filter(|o| o.correction.is_some()).count(), 1);
    }

    #[test]
    fn fixed_indentation_indents_from_the_start_of_the_line() {
        let fixed = ArrayAlignment { fixed: true };
        let found = |source: &str| -> Vec<(u32, u32)> {
            crate::pipeline::lint_str_with(&[&fixed], source)
                .into_iter()
                .map(|o| {
                    assert_eq!(
                        o.message,
                        "Use one level of indentation for elements following the first line of \
                         a multi-line array."
                    );
                    (o.line, o.col)
                })
                .collect()
        };
        assert_eq!(found("x = [a,\n  b]\n"), []);
        assert_eq!(found("x = [a,\n     b]\n"), [(2, 6)]);
        // An implicit array's line is its parent's; a setter's too.
        assert_eq!(found("foo = a,\n  b\n"), []);
        assert_eq!(found("obj.foo = a,\n  b\n"), []);
        assert_eq!(found("begin\nrescue A,\n  B\nend\n"), []);
        assert_correction(&fixed, "x = [a,\n     b]\n", "x = [a,\n  b]\n");
    }
}
