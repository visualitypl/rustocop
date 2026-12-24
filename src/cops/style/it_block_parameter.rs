//! `Style/ItBlockParameter`, for Ruby 3.4 and later. `enforced_style`:
//! `allow_single_line` (the default) reports `_1` alone and a multi-line
//! block that reads `it`; `only_numbered_parameters` reports `_1` alone;
//! `always` also reports a block's only named parameter; `disallow` reports
//! every `it` read.
use super::implicit_parameters;
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    AllowSingleLine,
    OnlyNumberedParameters,
    Always,
    Disallow,
}
#[derive(Default)]
pub struct ItBlockParameter {
    style: Style,
}
impl Cop for ItBlockParameter {
    fn name(&self) -> &'static str {
        "Style/ItBlockParameter"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&[
                "allow_single_line",
                "only_numbered_parameters",
                "always",
                "disallow",
            ]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let style = match values.choice("enforced_style") {
            Some("only_numbered_parameters") => Style::OnlyNumberedParameters,
            Some("always") => Style::Always,
            Some("disallow") => Style::Disallow,
            Some(_) => Style::AllowSingleLine,
            None => self.style,
        };
        Some(Box::new(ItBlockParameter { style }))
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
        if let Some(b) = implicit_parameters::block(node) {
            let it_block = b
                .parameters
                .as_ref()
                .is_some_and(|p| p.as_it_parameters_node().is_some());
            match self.style {
                Style::AllowSingleLine
                    if it_block
                        && file.line_of(b.opening.start_offset())
                            != file.line_of(b.closing.start_offset()) =>
                {
                    implicit_parameters::report(
                        self,
                        node,
                        cx,
                        file,
                        out,
                        "Avoid using `it` block parameter for multi-line blocks.",
                    );
                }
                Style::Disallow if it_block => {
                    for read in block_variables(&b, ReadName::It).outside {
                        let (line, col) = file.line_col(read.start);
                        out.push(Offense {
                            cop: self.name(),
                            severity: self.severity(),
                            message: "Avoid using `it` block parameter.".into(),
                            line,
                            col,
                            end_line: line,
                            correction: None,
                        });
                    }
                }
                Style::Always => self.check_named(&b, cx, file, out),
                _ => {}
            }
            return;
        }
        if self.style == Style::Disallow || !numbered_read(node, cx) {
            return;
        }
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Use `it` block parameter.".into(),
            line,
            col,
            end_line: line,
            correction: Some(Correction {
                range: node.location().start_offset()..node.location().start_offset() + 2,
                replacement: "it".into(),
            }),
        });
    }
}
impl ItBlockParameter {
    /// `on_block` of the `always` style: a block whose only parameter is a
    /// plain name reads `it` instead, unless an inner block reads the name.
    fn check_named(
        &self,
        b: &implicit_parameters::Block<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(parameters) = b
            .parameters
            .as_ref()
            .and_then(|p| p.as_block_parameters_node())
        else {
            return;
        };
        let Some(list) = parameters.parameters() else {
            return;
        };
        let only = list.requireds().len() == 1
            && list.optionals().is_empty()
            && list
                .rest()
                .is_none_or(|n| n.as_implicit_rest_node().is_some())
            && list.posts().is_empty()
            && list.keywords().is_empty()
            && list.keyword_rest().is_none()
            && list.block().is_none()
            && parameters.locals().is_empty();
        let Some(name) = list
            .requireds()
            .iter()
            .next()
            .filter(|_| only)
            .and_then(|p| p.as_required_parameter_node())
            .map(|p| p.name().as_slice().to_vec())
        else {
            return;
        };
        let reads = block_variables(b, ReadName::Local(&name));
        if reads.inside {
            return;
        }
        let first = out.len();
        let mut edits = Vec::new();
        for read in &reads.outside {
            let (line, col) = file.line_col(read.start);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                message: "Use `it` block parameter.".into(),
                line,
                col,
                end_line: line,
                correction: None,
            });
            edits.push(vec![
                Correction {
                    range: parameters.location().start_offset()..parameters.location().end_offset(),
                    replacement: String::new(),
                },
                Correction {
                    range: read.clone(),
                    replacement: "it".into(),
                },
            ]);
        }
        if cx.corrections_requested() {
            super::correction::attach_edits(file, &mut out[first..], edits);
        }
    }
}
/// The variable whose reads `find_block_variables` collects.
#[derive(Clone, Copy)]
enum ReadName<'a> {
    It,
    Local(&'a [u8]),
}
/// The reads of a block's variable among the descendants of its body (not
/// the body itself), split by whether an inner block's braces or `do`...`end`
/// contain them (`inner_block_ranges`).
struct Reads {
    outside: Vec<std::ops::Range<usize>>,
    inside: bool,
}
fn block_variables(b: &implicit_parameters::Block<'_>, name: ReadName<'_>) -> Reads {
    struct Collect<'a> {
        name: ReadName<'a>,
        reads: Vec<std::ops::Range<usize>>,
        blocks: Vec<std::ops::Range<usize>>,
    }
    impl<'pr> NodeVisitor<'pr> for Collect<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            if let Some(inner) = implicit_parameters::block(&node) {
                self.blocks
                    .push(inner.opening.start_offset()..inner.closing.end_offset());
            }
            let read = match (self.name, &node) {
                (ReadName::It, Node::ItLocalVariableReadNode { .. }) => true,
                (ReadName::Local(name), Node::LocalVariableReadNode { .. }) => {
                    node.as_local_variable_read_node()
                        .unwrap()
                        .name()
                        .as_slice()
                        == name
                }
                _ => false,
            };
            if read {
                // The read of `{x:}` reaches past the name.
                let start = node.location().start_offset();
                let name = match self.name {
                    ReadName::It => b"it",
                    ReadName::Local(name) => name,
                };
                self.reads.push(start..start + name.len());
            }
        }
    }
    let Some(body) = &b.body else {
        return Reads {
            outside: Vec::new(),
            inside: false,
        };
    };
    let mut collect = Collect {
        name,
        reads: Vec::new(),
        blocks: Vec::new(),
    };
    walk(&mut collect, body);
    let root = body
        .as_statements_node()
        .and_then(|s| (s.body().len() == 1).then(|| s.body().first()).flatten())
        .map_or_else(
            || body.location().start_offset()..body.location().end_offset(),
            |r| r.location().start_offset()..r.location().end_offset(),
        );
    let mut reads = Reads {
        outside: Vec::new(),
        inside: false,
    };
    for read in collect.reads.into_iter().filter(|r| *r != root) {
        if collect
            .blocks
            .iter()
            .any(|block| block.start <= read.start && read.end <= block.end)
        {
            reads.inside = true;
        } else {
            reads.outside.push(read);
        }
    }
    reads
}
/// Pinned matching excludes inner block bodies, but includes a nested lambda's
/// header/default expressions before its opening delimiter. It deliberately
/// excludes a read that is the body's root (`each_descendant`, not `each_node`).
fn numbered_read(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    if !node
        .as_local_variable_read_node()
        .is_some_and(|r| r.name().as_slice() == b"_1")
    {
        return false;
    }
    let mut child = node;
    for ancestor in cx.ancestors() {
        if let Some(b) = implicit_parameters::block(ancestor) {
            if ancestor.as_lambda_node().is_some() && child.as_block_parameters_node().is_some() {
                child = ancestor;
                continue;
            }
            return b
                .parameters
                .and_then(|p| p.as_numbered_parameters_node())
                .is_some_and(|p| p.maximum() == 1)
                && !implicit_parameters::body_root(b.body, node);
        }
        child = ancestor;
    }
    false
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/it_block_parameter_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == ItBlockParameter::default().name())
            .collect()
    }
    #[test]
    fn pinned_multiline_it_is_detection_only() {
        let f = offenses("block do\n  do_something(it)\nend\n");
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].line, f[0].col, f[0].end_line), (1, 1, 3));
        assert_eq!(
            f[0].message,
            "Avoid using `it` block parameter for multi-line blocks."
        );
        assert!(f[0].correction.is_none());
    }
    #[test]
    fn pinned_numbered_read_positions() {
        for (source, positions) in [
            ("block { do_something(_1) }", vec![(1, 22)]),
            (
                "block do\n  foo(_1)\n  bar(_1)\nend\n",
                vec![(2, 7), (3, 7)],
            ),
            ("foo { bar(_1, _2) }.baz { qux(_1) }", vec![(1, 31)]),
        ] {
            let f = offenses(source);
            assert_eq!(
                f.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{source}"
            );
            assert!(f.iter().all(|o| o.message == "Use `it` block parameter."));
        }
    }
    #[test]
    fn implicit_parameters_have_variable_force_identities() {
        use crate::cops::variables::{ReferenceKind, ScopeAnalysis};
        let source = "foo { use(_1); def (_1).tag; end; class << _1; end }; foo { use(it) }; foo { use(_2) }";
        let parsed = ruby_prism::parse(source.as_bytes());
        assert_eq!(parsed.errors().count(), 0);
        let a = ScopeAnalysis::of(&parsed.node().as_program_node().unwrap());
        let vars: Vec<_> = a
            .scopes_in_exit_order()
            .flat_map(|s| a.scope(s).variables())
            .map(|id| a.variable(id))
            .filter(|v| [b"_1".as_slice(), b"_2", b"it"].contains(&v.name))
            .collect();
        assert_eq!(vars.len(), 4);
        let one = vars
            .iter()
            .find(|v| v.name == b"_1" && !v.references.is_empty())
            .unwrap();
        assert!(one.is_parameter());
        assert_eq!(
            one.references
                .iter()
                .filter(|&&r| a.reference(r).kind == ReferenceKind::Read)
                .count(),
            3
        );
        assert!(!one.captured_by_block);
    }
    #[test]
    fn pinned_canonical_corrections_are_atomic() {
        for (before, after) in [
            ("block { do_something(_1) }", "block { do_something(it) }"),
            (
                "block do\n  foo(_1)\n  bar(_1)\nend\n",
                "block do\n  foo(it)\n  bar(it)\nend\n",
            ),
            (
                "foo { bar(_1, _2) }.baz { qux(_1) }",
                "foo { bar(_1, _2) }.baz { qux(it) }",
            ),
        ] {
            crate::cops::testing::assert_correction(&ItBlockParameter::default(), before, after);
        }
    }
    #[test]
    fn reads_become_it_whatever_the_scopes_hold() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            (
                "outer { |it| foo { use(_1) } }; bar { use(_1) }",
                "outer { |it| foo { use(it) } }; bar { use(it) }",
            ),
            ("it = 7; foo { use(_1) }", "it = 7; foo { use(it) }"),
            (
                "define_method(:foo) { puts _1 }",
                "define_method(:foo) { puts it }",
            ),
            (
                "it=7; def f; foo { use(_1) }; end",
                "it=7; def f; foo { use(it) }; end",
            ),
            (
                "foo { use(_1); inner { |it| use(it) } }",
                "foo { use(it); inner { |it| use(it) } }",
            ),
            (
                "foo { use(_1); inner { |x=1| x } }",
                "foo { use(it); inner { |x=1| x } }",
            ),
            (
                "foo { use(_1); inner { |(it,x)| x } }",
                "foo { use(it); inner { |(it,x)| x } }",
            ),
            (
                "foo { use(_1); ->(x=1) { x } }",
                "foo { use(it); ->(x=1) { x } }",
            ),
            (
                "foo { use(_1); inner { it } }",
                "foo { use(it); inner { it } }",
            ),
            (
                "foo { use(_1); it(); self.it; :it }",
                "foo { use(it); it(); self.it; :it }",
            ),
            (
                "foo { use(_1); def f(x=it); it; end }",
                "foo { use(it); def f(x=it); it; end }",
            ),
            (
                "foo { use(_1); class C; it; end }",
                "foo { use(it); class C; it; end }",
            ),
        ] {
            assert_correction(&ItBlockParameter::default(), before, after);
        }
    }
    #[test]
    fn all_control_flow_uses_are_renamed_without_reordering() {
        use crate::cops::testing::assert_correction;
        for prefix in ["proc", "lambda", "->", "xs.map", "Proc.new", "obj&.each"] {
            for body in [
                "return _1",
                "break _1",
                "next _1",
                "use(_1); _1",
                "(_1)",
                "[_1, _1]",
                "_1.foo { |x| x }",
                "_1 ? use(_1) : other",
                "begin; use(_1); rescue; use(_1); ensure; use(_1); end",
            ] {
                let before = format!("{prefix} {{ {body} }}");
                assert_correction(
                    &ItBlockParameter::default(),
                    &before,
                    &before.replace("_1", "it"),
                );
            }
        }
    }
    #[test]
    fn deferred_headers_and_closed_defaults_have_structural_scope_ownership() {
        use crate::cops::testing::assert_correction;
        for header in [
            "def (build(<<~TXT)).tag; end",
            "class << build(<<~TXT); end",
            "class C < build(<<~TXT); end",
            "class build(<<~TXT)::C; end",
            "module build(<<~TXT)::M; end",
        ] {
            let before = format!("foo {{ use(_1); {header} }}\n#{{_1}}\nTXT\n");
            assert_correction(
                &ItBlockParameter::default(),
                &before,
                &before.replace("_1", "it"),
            );
        }
        for closed in [
            "def f(x=<<~TXT); x; end",
            "def f = <<~TXT",
            "class C; <<~TXT; end",
            "module M; <<~TXT; end",
            "class << self; <<~TXT; end",
        ] {
            let before = format!("foo {{ use(_1); {closed} }}\n#{{it=7}}\nTXT\n");
            assert_correction(
                &ItBlockParameter::default(),
                &before,
                &before.replace("use(_1)", "use(it)"),
            );
        }
    }
    #[test]
    fn invalid_nested_implicit_and_explicit_combinations_are_not_corrected() {
        for source in [
            "foo { use(_1); inner { use(_1) } }",
            "foo { use(_1); inner { |x=_1| x } }",
            "foo { use(_1); ->(x=_1) { x } }",
            "foo { |x| use(_1) }",
            "foo { || use(_1) }",
            "foo { use(_1); it }",
        ] {
            assert!(
                ruby_prism::parse(source.as_bytes()).errors().count() > 0,
                "{source}"
            );
            assert!(
                crate::cops::testing::correction_offenses(&ItBlockParameter::default(), source)
                    .is_empty(),
                "{source}"
            );
        }
    }
    #[test]
    fn pinned_clean_forms_and_body_root_quirk() {
        for source in [
            "collection.each\n          .foo { puts it }",
            "block { do_something(it) }",
            "block { |arg| do_something(arg) }",
            "block { do_something(_1, _2) }",
            "block { do_something(_2) }",
            "block { _1 }",
            "block { |arg| other { |x,y| arg } }",
            "block do |arg|\n foo(arg)\nend",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn styles_choose_what_to_report() {
        let cop = |style| ItBlockParameter { style };
        let found = |style, source: &str| -> Vec<(u32, u32, String)> {
            crate::cops::testing::correction_offenses(&cop(style), source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        let multiline = "block do\n  foo(it)\nend\n";
        assert_eq!(found(Style::AllowSingleLine, multiline).len(), 1);
        assert!(found(Style::OnlyNumberedParameters, multiline).is_empty());
        assert_eq!(
            found(Style::OnlyNumberedParameters, "block { foo(_1) }\n"),
            [(1, 13, "Use `it` block parameter.".into())]
        );
        assert_eq!(
            found(Style::Disallow, multiline),
            [(2, 7, "Avoid using `it` block parameter.".into())]
        );
        assert!(found(Style::Disallow, "block { foo(_1) }\n").is_empty());
        // The body itself is not one of its descendants.
        assert!(found(Style::Disallow, "block { it }\n").is_empty());
        assert_eq!(
            found(Style::Always, "block { |arg| foo(arg) }\n"),
            [(1, 19, "Use `it` block parameter.".into())]
        );
        crate::cops::testing::assert_correction(
            &cop(Style::Always),
            "block do |arg|\n  foo(arg)\n  bar(arg)\nend\n",
            "block do \n  foo(it)\n  bar(it)\nend\n",
        );
        crate::cops::testing::assert_correction(
            &cop(Style::Always),
            "foo { |x,| x.y }\n",
            "foo {  it.y }\n",
        );
        for accepted in [
            "block { |arg| other { |x, y| arg } }\n",
            "block { |a, b| foo(a) }\n",
            "block { |a = 1| foo(a) }\n",
            "block { |a; b| foo(a) }\n",
        ] {
            assert!(found(Style::Always, accepted).is_empty(), "{accepted}");
        }
    }
}
