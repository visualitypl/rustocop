//! `Layout/ArgumentAlignment`: the arguments of a multi-line call are aligned
//! with the first argument (`with_first_argument`, the default), or indented
//! one step from the start of the method's line (`with_fixed_indentation`).
//! An unbraced hash is aligned by its pairs: the first argument's in the
//! default style, the last argument's in the fixed one (unless HashAlignment
//! aligns separators, which leaves the pairs, or in the default style every
//! argument, to it).
use crate::{
    cops::{
        Companions, Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Clone, Copy, Default)]
pub struct ArgumentAlignment {
    fixed: bool,
    /// Layout/HashAlignment is enabled and aligns some separators.
    hash_separator: bool,
}
impl Cop for ArgumentAlignment {
    fn name(&self) -> &'static str {
        "Layout/ArgumentAlignment"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["with_first_argument", "with_fixed_indentation"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(ArgumentAlignment {
            fixed: values
                .choice("enforced_style")
                .map_or(self.fixed, |style| style == "with_fixed_indentation"),
            ..*self
        }))
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(ArgumentAlignment {
            hash_separator: companions.hash_argument_with_separator,
            ..*self
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::IndexAndWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexOperatorWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `autocorrect_incompatible_with_other_cops?`: HashAlignment's
        // separators leave the first argument's alignment to it.
        if !self.fixed && self.hash_separator {
            return;
        }
        let Some(arguments) = parser_arguments(node).filter(|a| multiple(a)) else {
            return;
        };
        let base = self.base_of(node, &arguments, file);
        let items = self.items(arguments);
        let enclosing = cx.corrections_requested() && self.enclosing_shift(node, cx, file);
        let mut previous = 0;
        for item in items {
            let loc = item.location();
            let line = file.line_of(loc.start_offset());
            let new_line = line > previous;
            previous = line;
            if !new_line || !super::alignment::starts_line(file, loc.start_offset()) {
                continue;
            }
            let Some(alignment) =
                super::alignment::Alignment::new(file, loc.start_offset()..loc.end_offset(), base)
            else {
                continue;
            };
            let (line, col) = file.line_col(loc.start_offset());
            out.push(Offense {
                correction: (cx.corrections_requested() && !enclosing)
                    .then(|| alignment.correction(file, cx.ancestors().next_back().unwrap_or(node)))
                    .flatten(),
                cop: self.name(),
                severity: self.severity(),
                message: if self.fixed {
                    "Use one level of indentation for arguments following the first line of a \
                     multi-line method call."
                } else {
                    "Align the arguments of a method call if they span more than one line."
                }
                .into(),
                line,
                col,
                end_line: file.last_line_of(loc),
            });
        }
    }
}
impl ArgumentAlignment {
    /// Upstream `flattened_arguments`: in the default style an unbraced first
    /// argument is replaced by its pairs, in the fixed one an unbraced last
    /// argument.
    fn items<'pr>(&self, mut arguments: Vec<Node<'pr>>) -> Vec<Node<'pr>> {
        let index = if self.fixed { arguments.len() - 1 } else { 0 };
        let Some(hash) = arguments[index].as_keyword_hash_node() else {
            return arguments;
        };
        let pairs = hash
            .elements()
            .iter()
            .filter(|n| n.as_assoc_node().is_some());
        if self.fixed {
            arguments.pop();
            // HashAlignment aligns the pairs by their separators.
            if !self.hash_separator {
                arguments.extend(pairs);
            }
            arguments
        } else {
            pairs.collect()
        }
    }

    /// Upstream `base_column`: the first item's display column, or in the
    /// fixed style (or without a first item) the indentation of the
    /// selector's line plus one step.
    fn base_of(&self, node: &Node<'_>, arguments: &[Node<'_>], file: &SourceFile) -> usize {
        let first = match arguments[0].as_keyword_hash_node() {
            Some(hash) => hash
                .elements()
                .iter()
                .find(|n| n.as_assoc_node().is_some())
                .map(|pair| pair.location().start_offset()),
            None => Some(arguments[0].location().start_offset()),
        };
        match first.filter(|_| !self.fixed) {
            Some(first) => super::alignment::display_column(file, first),
            None => {
                super::element_indentation::line_indentation(file, file.line_of(method_start(node)))
                    + super::alignment::INDENT
            }
        }
    }

    /// Reserve containing shifts even when their safety guard withholds the
    /// edit. Follow concrete argument edges using NodeContext, not repeated
    /// root scans: only the item on the path is measured.
    fn enclosing_shift(
        &self,
        node: &Node<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
    ) -> bool {
        let mut child = node;
        let mut argument = None;
        let mut pair = None;
        for parent in cx.ancestors() {
            if parent.as_keyword_hash_node().is_some() {
                pair = Some(child);
            }
            if parent.as_arguments_node().is_some() {
                argument = Some(child);
            }
            let on_path = if child.as_arguments_node().is_some() {
                argument
            } else if child.as_block_argument_node().is_some() {
                Some(child)
            } else {
                None
            };
            if let Some(on_path) = on_path
                && let Some(arguments) = parser_arguments(parent).filter(|a| multiple(a))
            {
                let index = if self.fixed { arguments.len() - 1 } else { 0 };
                let flattened = arguments[index].as_keyword_hash_node().is_some();
                let is_flattened = same(&arguments[index], on_path);
                let item = match (flattened, is_flattened) {
                    (true, true) if self.fixed && self.hash_separator => None,
                    (true, true) => pair.filter(|p| p.as_assoc_node().is_some()),
                    // In the default style only a flattened hash's pairs
                    // are items.
                    (true, false) if !self.fixed => None,
                    _ => Some(on_path),
                };
                if let Some(item) = item {
                    let start = item.location().start_offset();
                    if super::alignment::starts_line(file, start)
                        && super::alignment::display_column(file, start)
                            != self.base_of(parent, &arguments, file)
                    {
                        return true;
                    }
                }
            }
            child = parent;
        }
        false
    }
}
/// The parser's argument list: Prism's arguments, then a block pass.
fn parser_arguments<'pr>(node: &Node<'pr>) -> Option<Vec<Node<'pr>>> {
    let (arguments, block) = argument_list(node)?;
    let mut list: Vec<_> = arguments.arguments().iter().collect();
    list.extend(block);
    Some(list)
}
/// `multiple_arguments?`: two arguments, or a first argument that is a hash
/// of two pairs.
fn multiple(arguments: &[Node<'_>]) -> bool {
    let pairs = |elements: ruby_prism::NodeList<'_>| {
        elements
            .iter()
            .filter(|e| e.as_assoc_node().is_some())
            .count()
    };
    arguments.len() >= 2
        || match arguments.first() {
            Some(Node::KeywordHashNode { .. }) => {
                pairs(arguments[0].as_keyword_hash_node().unwrap().elements()) >= 2
            }
            Some(Node::HashNode { .. }) => {
                pairs(arguments[0].as_hash_node().unwrap().elements()) >= 2
            }
            _ => false,
        }
}
/// `target_method_lineno`: the selector, or the opening parenthesis of
/// `a.()`. An index assignment's is its `[`.
fn method_start(node: &Node<'_>) -> usize {
    let loc = match node {
        Node::CallNode { .. } => node
            .as_call_node()
            .and_then(|c| c.message_loc().or_else(|| c.opening_loc())),
        Node::IndexAndWriteNode { .. } => node.as_index_and_write_node().map(|n| n.opening_loc()),
        Node::IndexOrWriteNode { .. } => node.as_index_or_write_node().map(|n| n.opening_loc()),
        Node::IndexOperatorWriteNode { .. } => {
            node.as_index_operator_write_node().map(|n| n.opening_loc())
        }
        _ => None,
    };
    loc.map_or(node.location().start_offset(), |l| l.start_offset())
}
fn same(a: &Node<'_>, b: &Node<'_>) -> bool {
    let (a, b) = (a.location(), b.location());
    (a.start_offset(), a.end_offset()) == (b.start_offset(), b.end_offset())
}
/// Compound index assignments contain a real synthetic `[]` send upstream;
/// ordinary/index-target setters instead contain `[]=` and remain excluded.
fn argument_list<'pr>(
    node: &Node<'pr>,
) -> Option<(ruby_prism::ArgumentsNode<'pr>, Option<Node<'pr>>)> {
    let (arguments, block) = match node {
        Node::CallNode { .. } => {
            let call = node.as_call_node()?;
            if excluded(&call) {
                return None;
            }
            (call.arguments(), call.block())
        }
        Node::IndexAndWriteNode { .. } => {
            let n = node.as_index_and_write_node()?;
            (n.arguments(), n.block().map(|b| b.as_node()))
        }
        Node::IndexOrWriteNode { .. } => {
            let n = node.as_index_or_write_node()?;
            (n.arguments(), n.block().map(|b| b.as_node()))
        }
        Node::IndexOperatorWriteNode { .. } => {
            let n = node.as_index_operator_write_node()?;
            (n.arguments(), n.block().map(|b| b.as_node()))
        }
        _ => return None,
    };
    Some((
        arguments?,
        block.filter(|b| b.as_block_argument_node().is_some()),
    ))
}
fn excluded(call: &ruby_prism::CallNode<'_>) -> bool {
    let name = call.name();
    name.as_slice() == b"[]="
        || (crate::cops::ast::is_operator_method(name.as_slice())
            && name.as_slice() != b"[]"
            && call.call_operator_loc().is_none()
            && call
                .message_loc()
                .is_some_and(|m| m.start_offset() != call.location().start_offset()))
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop argument_alignment_spec.rb at 97f30c4
    //! (MIT, Copyright (c) 2012–26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == ArgumentAlignment::default().name())
            .collect()
    }
    #[test]
    fn ruby_vertical_tab_indentation_has_exact_positions_and_aligned_lookalikes() {
        for (before, after, col) in [
            ("f(a,\n\u{b}b)\n", "f(a,\n\u{b}  b)\n", 2),
            ("f(a,\n   \u{b}b)\n", "f(a,\n   \u{b}b)\n", 5),
        ] {
            let found = offenses(before);
            assert_eq!(found.len(), 1, "{before:?}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (2, col, 2)
            );
            assert_eq!(
                found[0].message,
                "Align the arguments of a method call if they span more than one line."
            );
            assert_correction(&ArgumentAlignment::default(), before, after);
            assert_eq!(offenses(after).is_empty(), before != after, "{after:?}");
        }
        for source in [
            "f(a,\n\u{b}  b)\n",
            "f(a,\n \u{b} b)\n",
            "f(\n\u{b}a,\n\u{b}b)\n",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
        }
    }
    #[test]
    fn literal_splat_and_keyword_containers_keep_real_canonical_corrections() {
        for (before, after) in [
            ("f(1,\n*[2, 3])\n", "f(1,\n  *[2, 3])\n"),
            (
                "f(a: 1,\n**{k: 3},\nb: 2)\n",
                "f(a: 1,\n**{k: 3},\n  b: 2)\n",
            ),
        ] {
            assert_eq!(offenses(before).len(), 1);
            assert_correction(&ArgumentAlignment::default(), before, after);
            assert!(offenses(after).is_empty());
        }
    }
    #[test]
    fn nested_shifts_reserve_the_outer_expression_but_siblings_remain_independent() {
        let source = "f(a,\ng(b,\nc),\nd)\n";
        let found =
            crate::cops::testing::correction_offenses(&ArgumentAlignment::default(), source);
        assert_eq!(found.len(), 3);
        assert_eq!(found.iter().filter(|o| o.correction.is_some()).count(), 2);
        assert_correction(
            &ArgumentAlignment::default(),
            source,
            "f(a,\n  g(b,\n  c),\n  d)\n",
        );
    }
    #[test]
    fn shifts_continuations_and_blocks_but_not_heredoc_or_literal_contents() {
        for (before, after) in [
            ("f(a,\ng do\n  b\nend)\n", "f(a,\n  g do\n    b\n  end)\n"),
            ("f(a,\n\"b\nraw\")\n", "f(a,\n  \"b\nraw\")\n"),
            (
                "f(a,\nbegin\n  x = <<~H\n raw\nH\n  __LINE__\nend)\n",
                "f(a,\n  begin\n    x = <<~H\n raw\nH\n    __LINE__\n  end)\n",
            ),
            ("f(a,\ng(b, \\\n  c))\n", "f(a,\n  g(b, \\\n    c))\n"),
        ] {
            assert_correction(&ArgumentAlignment::default(), before, after);
        }
    }
    #[test]
    fn compound_index_getters_are_real_sends_but_plain_setters_and_targets_are_not() {
        for op in ["||=", "&&=", "+="] {
            let before = format!("o[a,\nb] {op} c\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 1, 2));
            assert_correction(
                &ArgumentAlignment::default(),
                &before,
                &format!("o[a,\n  b] {op} c\n"),
            );
        }
        for source in ["o[a,\nb] = c\n", "o[a,\nb], c = values\n"] {
            assert!(offenses(source).is_empty());
        }
    }
    #[test]
    fn guarded_negative_tabs_and_document_comments_keep_findings() {
        for source in [
            "f(a,\n  \tb)\n",
            "f(a,\nbegin\n=begin\ncomment\n=end\n  1\nend)\n",
        ] {
            let found =
                crate::cops::testing::correction_offenses(&ArgumentAlignment::default(), source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(found[0].correction.is_none());
            assert_correction(&ArgumentAlignment::default(), source, source);
        }
    }
    #[test]
    fn lines_indented_less_than_a_negative_shift_stay_as_rubocop_leaves_them() {
        assert_correction(
            &ArgumentAlignment::default(),
            "f(a,\n          if true\n  1\n  end)\n",
            "f(a,\n  if true\n  1\n  end)\n",
        );
    }
    #[test]
    fn wide_and_nested_argument_shifts_do_not_rescan_root_or_nested_expressions() {
        let source = "f(a,\n".repeat(24) + "b" + &")".repeat(24) + "\n";
        let found =
            crate::cops::testing::correction_offenses(&ArgumentAlignment::default(), &source);
        assert_eq!(found.len(), 24);
        assert_eq!(found.iter().filter(|o| o.correction.is_some()).count(), 1);
        let wide = "f(a,\nb)\n".repeat(500);
        let found = crate::cops::testing::correction_offenses(&ArgumentAlignment::default(), &wide);
        assert_eq!(found.len(), 500);
        assert!(found.iter().all(|o| o.correction.is_some()));
    }
    #[test]
    fn exclusions_and_no_offense_lookalikes() {
        for source in [
            "Test.config[\"something\"] =\n true\n",
            "x[1,\n2] = 3\n",
            "x&.[]=(1,\n2)\n",
            "foo << {\n         a: 1,\n b: 2\n}\n",
            "f({a: 1,\nb: 2})\n",
            "f(a: 1,\n**kw)\n",
            "f(**kw,\na: 1)\n",
            "f()\n",
            "f(a)\n",
            "f(a, b, c)\n",
            "f(a,\n  b, c)\n",
            "f(\n a,\n b\n)\n",
            "run(collection, :entry_name => label,\n                :paginator => paginator)\n",
            "read(path, { headers: true,\n             converters: :numeric })\n",
            "f 'Ｒｕｂｙ', g(a,\n                b)\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn pinned_positional_safe_navigation_and_index_calls() {
        for (before, after, positions) in [
            (
                "function(a,\n  if b then c else d end)\n",
                "function(a,\n         if b then c else d end)\n",
                vec![(2, 3)],
            ),
            (
                "func(a,\n       b,\nc)\n",
                "func(a,\n     b,\n     c)\n",
                vec![(2, 8), (3, 1)],
            ),
            (
                "receiver&.function(a,\n  if b then c else d end)\n",
                "receiver&.function(a,\n                   if b then c else d end)\n",
                vec![(2, 3)],
            ),
            (
                "callable[\n      foo,\n    bar,\n           baz\n]\n",
                "callable[\n      foo,\n      bar,\n      baz\n]\n",
                vec![(3, 5), (4, 12)],
            ),
        ] {
            let found = offenses(before);
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{before}"
            );
            assert!(found.iter().all(|o| o.message
                == "Align the arguments of a method call if they span more than one line."));
            assert_correction(&ArgumentAlignment::default(), before, after);
            assert!(offenses(after).is_empty());
        }
    }

    #[test]
    fn fixed_indentation_indents_from_the_method_line() {
        let fixed = ArgumentAlignment {
            fixed: true,
            ..ArgumentAlignment::default()
        };
        let found = |source: &str| -> Vec<(u32, u32)> {
            crate::pipeline::lint_str_with(&[&fixed], source)
                .into_iter()
                .map(|o| {
                    assert_eq!(
                        o.message,
                        "Use one level of indentation for arguments following the first line of \
                         a multi-line method call."
                    );
                    (o.line, o.col)
                })
                .collect()
        };
        assert_eq!(found("foo(a,\n  b)\n"), []);
        assert_eq!(found("foo(a,\n    b)\n"), [(2, 5)]);
        // The selector's line, not the receiver's.
        assert_eq!(found("x\n  .foo(a,\n    b)\n"), []);
        // The last argument's pairs are items; the first argument's are not.
        assert_eq!(found("foo(a,\n  b: 1,\n  c: 2)\n"), []);
        assert_eq!(found("foo(a: 1,\n    b: 2)\n"), [(2, 5)]);
        assert_correction(&fixed, "foo(a,\n    b)\n", "foo(a,\n  b)\n");
    }
}
