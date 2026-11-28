//! `Style/AccessorGrouping` — grouped declarations (`grouped`, the default)
//! or one attribute per declaration (`separated`).
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct AccessorGrouping {
    separated: bool,
}
impl Cop for AccessorGrouping {
    fn name(&self) -> &'static str {
        "Style/AccessorGrouping"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["grouped", "separated"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(AccessorGrouping {
            separated: values
                .choice("enforced_style")
                .map_or(self.separated, |style| style == "separated"),
        }))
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
        let Some(children) = super::accessors::children(node) else {
            return;
        };
        if self.separated {
            for (i, child) in children.iter().enumerate() {
                let Some(call) = child.as_call_node() else {
                    continue;
                };
                if !super::accessors::family(&call)
                    || !super::accessors::groupable(
                        child,
                        i.checked_sub(1).map(|p| &children[p]),
                        file,
                    )
                {
                    continue;
                }
                let arguments = crate::cops::ast::call_arguments(&call);
                if arguments.len() < 2 {
                    continue;
                }
                let name = String::from_utf8_lossy(call.name().as_slice()).into_owned();
                let (line, col) = file.line_col(child.location().start_offset());
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message: format!("Use one attribute per `{name}`."),
                    line,
                    col,
                    end_line: file.last_line_of(child.location()),
                    correction: cx
                        .corrections_requested()
                        .then(|| separate(child, &name, &arguments, file))
                        .flatten(),
                });
            }
            return;
        }
        let mut groups = std::collections::HashMap::<(Vec<u8>, Vec<u8>), Vec<usize>>::new();
        let mut visibility = b"public".to_vec();
        for (i, child) in children.iter().enumerate() {
            let Some(call) = child.as_call_node() else {
                continue;
            };
            if let Some(v) = super::accessors::visibility(&call) {
                visibility = v.to_vec();
            }
            if super::accessors::family(&call)
                && super::accessors::groupable(child, i.checked_sub(1).map(|p| &children[p]), file)
            {
                groups
                    .entry((call.name().as_slice().to_vec(), visibility.clone()))
                    .or_default()
                    .push(i);
            }
        }
        for ((family, _), indexes) in groups {
            if indexes.len() < 2 {
                continue;
            }
            let mut names: Vec<&[u8]> = Vec::new();
            for i in &indexes {
                for arg in crate::cops::ast::call_arguments(&children[*i].as_call_node().unwrap()) {
                    let text =
                        &file.bytes[arg.location().start_offset()..arg.location().end_offset()];
                    if !names.contains(&text) {
                        names.push(text);
                    }
                }
            }
            let grouped = format!(
                "{} {}",
                String::from_utf8_lossy(&family),
                names
                    .iter()
                    .map(|n| String::from_utf8_lossy(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            // RuboCop's `skip_for_grouping?`.
            let skip = |i: usize| {
                children[i + 1..].iter().any(|n| {
                    matches!(
                        n,
                        Node::ConstantWriteNode { .. } | Node::ConstantPathWriteNode { .. }
                    )
                }) && indexes.iter().any(|&j| j > i)
            };
            for (n, &i) in indexes.iter().enumerate() {
                let child = &children[i];
                let (line, col) = file.line_col(child.location().start_offset());
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message: format!(
                        "Group together all `{}` attributes.",
                        String::from_utf8_lossy(&family)
                    ),
                    line,
                    col,
                    end_line: file.last_line_of(child.location()),
                    correction: cx.corrections_requested().then(|| {
                        let loc = child.location();
                        if !skip(i) && (n == 0 || skip(indexes[0])) {
                            return crate::offense::Correction {
                                range: loc.start_offset()..loc.end_offset(),
                                replacement: grouped.clone(),
                            };
                        }
                        let mut start = loc.start_offset();
                        while start > 0 && matches!(file.bytes[start - 1], b' ' | b'\t') {
                            start -= 1;
                        }
                        while start > 0 && file.bytes[start - 1] == b'\n' {
                            start -= 1;
                        }
                        crate::offense::Correction {
                            range: start..loc.end_offset(),
                            replacement: String::new(),
                        }
                    }),
                });
            }
        }
    }
}
/// `separate_accessors`: one declaration per argument, each after the
/// comments the parser associates with that argument (those before it, and
/// those on its last line after it), the later ones indented to the
/// declaration's column. The replaced range reaches the end of a trailing
/// comment after the declaration.
fn separate(
    child: &Node<'_>,
    name: &str,
    arguments: &[Node<'_>],
    file: &SourceFile,
) -> Option<Correction> {
    let loc = child.location();
    let (start, end) = (loc.start_offset(), loc.end_offset());
    let comments: Vec<_> = file
        .comments()
        .iter()
        .filter(|c| c.start >= start)
        .cloned()
        .collect();
    let mut next = 0;
    let mut range_end = end;
    let indent = " ".repeat(file.line_col(start).1 as usize - 1);
    let mut lines = Vec::new();
    for (index, argument) in arguments.iter().enumerate() {
        let arg = argument.location();
        let mut own = Vec::new();
        // Leading comments, then those that decorate the argument's last line.
        while let Some(comment) = comments.get(next)
            && comment.end <= arg.start_offset()
        {
            own.push(comment.clone());
            next += 1;
        }
        let last_line = file.last_line_of(argument.location());
        while let Some(comment) = comments.get(next)
            && file.line_of(comment.start) == last_line
        {
            own.push(comment.clone());
            next += 1;
        }
        if let Some(last) = own.last()
            && last.start >= end
            && range_end == end
        {
            range_end = last.end;
        }
        let text = |range: std::ops::Range<usize>| {
            std::str::from_utf8(&file.bytes[range]).map(str::to_owned)
        };
        let mut block = Vec::new();
        for comment in own {
            block.push(text(comment).ok()?);
        }
        block.push(format!(
            "{name} {}",
            text(arg.start_offset()..arg.end_offset()).ok()?
        ));
        // `arg == node.first_argument` compares nodes structurally: a repeat
        // of the first argument is not indented either.
        let first = index == 0
            || crate::cops::ast::fingerprint(argument)
                == crate::cops::ast::fingerprint(&arguments[0]);
        for line in block {
            lines.push(if first {
                line
            } else {
                format!("{indent}{line}")
            });
        }
    }
    Some(Correction {
        range: start..range_end,
        replacement: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/accessor_grouping_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == "Style/AccessorGrouping")
            .collect()
    }
    #[test]
    fn groups_same_family_and_visibility_across_other_statements() {
        let s = "class Foo\n  attr_reader :bar1\n  attr_reader :bar2\n  attr_accessor :quux\n  private\n  attr_reader :baz\n  public\n  attr_reader :bar3\nend\n";
        let found = offenses(s);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(2, 3), (3, 3), (8, 3)]
        );
        assert!(
            found
                .iter()
                .all(|o| o.message == "Group together all `attr_reader` attributes.")
        );
    }
    #[test]
    fn docs_annotations_and_adjacent_calls_are_not_groupable() {
        for body in [
            "# docs\nattr_reader :one\nattr_reader :two",
            "sig { returns(Integer) }\nattr_reader :one\n\nattr_reader :two, :three",
            "attr_reader :one #: String\n\nattr_reader :two, :three",
            "annotation :one\nattr_reader :one\nannotation :two\nattr_reader :two",
        ] {
            assert!(
                offenses(&format!("class Foo\n{body}\nend")).is_empty(),
                "{body}"
            );
        }
    }
    #[test]
    fn multiline_annotation_blocks_use_the_unwrapped_send_location() {
        for previous in [
            "sig do\nfoo\nend",
            "sig do\nfoo\nend #: String",
            "attr_reader(\n:a\n) #: String",
        ] {
            let found = offenses(&format!(
                "class Foo\n{previous}\nattr_reader :b\nattr_reader :c\nend\n"
            ));
            assert_eq!(
                found.len(),
                if previous.starts_with("attr_reader") {
                    3
                } else {
                    2
                },
                "{previous}"
            );
        }
    }
    #[test]
    fn all_attribute_families_class_module_eigenclass_and_arguments() {
        for scope in ["class Foo", "module Foo", "class << self"] {
            for family in ["attr", "attr_reader", "attr_writer", "attr_accessor"] {
                let source = format!("{scope}\n  {family} :one\n  {family}(:two, :three)\nend\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 2, "{source}");
                assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 2));
                assert_eq!(
                    found[1].message,
                    format!("Group together all `{family}` attributes.")
                );
            }
        }
        for source in [
            "attr_reader :one\nattr_reader :two",
            "def f; attr_reader :one; attr_reader :two; end",
            "Class.new { attr_reader :one; attr_reader :two }",
            "class Foo; self.attr_reader :one; self.attr_reader :two; end",
            "class Foo; attr_reader; attr_reader; end",
            "class Foo; attr_reader(:one) {}; attr_reader(:two) {}; end",
            "class Foo; if x; attr_reader :one; attr_reader :two; end; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn pinned_documentation_and_eigenclass_corrections() {
        for (before, after) in [
            (
                "class Foo\n  # docs for one\n  attr_reader :one, :two\n\n  # docs for three\n  attr_reader :three\n\n  attr_reader :four\n  attr_reader :five\nend\n",
                "class Foo\n  # docs for one\n  attr_reader :one, :two\n\n  # docs for three\n  attr_reader :three\n\n  attr_reader :four, :five\nend\n",
            ),
            (
                "class Foo\n  attr_reader :bar\n  class << self\n    attr_reader :baz1, :baz2\n    attr_reader :baz3\n    private\n    attr_reader :quux1\n    attr_reader :quux2\n  end\nend\n",
                "class Foo\n  attr_reader :bar\n  class << self\n    attr_reader :baz1, :baz2, :baz3\n    private\n    attr_reader :quux1, :quux2\n  end\nend\n",
            ),
        ] {
            crate::cops::testing::assert_correction(
                &super::AccessorGrouping::default(),
                before,
                after,
            );
        }
    }
    #[test]
    fn one_explicit_begin_layer_is_a_direct_body_but_not_rescue_or_nested_begins() {
        let found = offenses("class Foo\nbegin\nattr_reader :a\nattr_reader :b\nend\nend");
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(3, 1), (4, 1)]
        );
        for body in [
            "begin\nattr_reader :a\nattr_reader :b\nrescue\nend",
            "((attr_reader :a; attr_reader :b))",
        ] {
            assert!(offenses(&format!("class Foo\n{body}\nend")).is_empty());
        }
    }
    #[test]
    fn safe_navigation_lambda_and_module_function_previous_siblings() {
        for (previous, count) in [
            ("self&.other", 2),
            ("self&.attr_reader :a", 2),
            ("-> {}", 0),
            ("-> do\nx\nend", 2),
            ("module_function", 2),
            ("module_function :x", 2),
        ] {
            let source = format!("class Foo\n{previous}\nattr_reader :b\nattr_reader :c\nend\n");
            assert_eq!(offenses(&source).len(), count, "{source}");
        }
    }
    #[test]
    fn canonical_grouped_correction_is_atomic() {
        crate::cops::testing::assert_correction(
            &super::AccessorGrouping::default(),
            "class Foo\n  attr_reader :one\n  attr_reader :two\nend\n",
            "class Foo\n  attr_reader :one, :two\nend\n",
        );
    }

    #[test]
    fn separated_style() {
        let cop = super::AccessorGrouping { separated: true };
        let found: Vec<_> = crate::pipeline::lint_str_with(
            &[&cop],
            "class Foo\n  attr_reader :bar, :baz\n  attr_reader :quux\nend\n",
        )
        .into_iter()
        .map(|o| (o.line, o.message))
        .collect();
        assert_eq!(
            found,
            [(2, "Use one attribute per `attr_reader`.".to_owned())]
        );
        crate::cops::testing::assert_correction(
            &cop,
            "class Foo\n  attr_reader :bar, :baz # trailing comment\nend\n",
            "class Foo\n  # trailing comment\nattr_reader :bar\n  attr_reader :baz\nend\n",
        );
    }
}
