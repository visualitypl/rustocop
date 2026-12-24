//! `Naming/BlockForwarding` (Ruby >=3.1): anonymous block forwarding (the
//! default `anonymous` style), or `explicit`, which names an anonymous `&`
//! parameter and its forwards `&block`.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
        style::correction::{add_call_parentheses, add_parameter_parentheses, attach_edits},
        variables::{binds_pattern, local_use},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
use std::collections::{HashMap, HashSet};
#[derive(Default)]
pub struct BlockForwarding {
    explicit: bool,
}
type Span = (usize, usize);
fn span(node: &Node<'_>) -> Span {
    (node.location().start_offset(), node.location().end_offset())
}
impl Cop for BlockForwarding {
    fn name(&self) -> &'static str {
        "Naming/BlockForwarding"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["anonymous", "explicit"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(BlockForwarding {
            explicit: values
                .choice("enforced_style")
                .map_or(self.explicit, |style| style == "explicit"),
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
        // Structural intervals, not byte offsets, own defaults and heredocs.
        let mut index = Index::default();
        walk(&mut index, node);
        let mut reported = HashSet::new();
        let first = out.len();
        let mut edits = Vec::new();
        for def in &index.defs {
            let method = def.location().start_offset();
            let Some(parameters) = def.parameters() else {
                continue;
            };
            let Some(parameter) = parameters.block() else {
                continue;
            };
            if parameter.name().is_none() != self.explicit {
                continue;
            }
            let source = parameter.location().as_slice();
            let ranges = &index.methods[&method];
            // Deliberately includes shadowed locals and nested closed scopes.
            // Upstream compares the raw signature minus '&', not its name.
            if !self.explicit
                && (index.keyword_methods.contains(&method)
                    || index.uses_local(source.get(1..).unwrap_or_default(), ranges.body))
            {
                continue;
            }
            let (style, replacement, correct) = if self.explicit {
                (
                    "explicit",
                    "&block",
                    !index.uses_local(b"block", ranges.body),
                )
            } else {
                ("anonymous", "&", true)
            };
            let parameter = Forward {
                span: span(&parameter.as_node()),
                call: None,
            };
            for forward in
                std::iter::once(&parameter).chain(index.matching_forwards(source, ranges.subtree))
            {
                let (start, end) = forward.span;
                // Multiple enclosing methods can match one descendant pass;
                // upstream's offense set reports that source location once.
                if !reported.insert((start, end)) {
                    continue;
                }
                let (line, col) = file.line_col(start);
                out.push(Offense {
                    cop: self.name(),
                    severity: self.severity(),
                    message: format!("Use {style} block forwarding."),
                    line,
                    col,
                    end_line: file.line_of(end.saturating_sub(1)),
                    correction: None,
                });
                let parentheses = match forward.call {
                    _ if self.explicit => None,
                    Some((selector, end)) => Some(add_call_parentheses(selector, end)),
                    None if forward.span == parameter.span && def.lparen_loc().is_none() => {
                        Some(add_parameter_parentheses(&parameters, file))
                    }
                    None => None,
                };
                let edit = Correction {
                    range: start..end,
                    replacement: replacement.into(),
                };
                edits.push(if correct {
                    std::iter::once(edit)
                        .chain(parentheses.into_iter().flatten())
                        .collect()
                } else {
                    Vec::new()
                });
            }
        }
        if cx.corrections_requested() {
            attach_edits(file, &mut out[first..], edits);
        }
    }
}

struct Forward {
    span: Span,
    /// The ends of the selector and of the call it is passed to, when that has
    /// no parentheses.
    call: Option<(usize, usize)>,
}
struct Frame<'pr> {
    node: Node<'pr>,
    enters_parameters: bool,
    ordinal: usize,
    body_range: Span,
    pattern: bool,
}
// Half-open traversal intervals. Per-name/source vectors are ordered by these
// ordinals, so each method query is logarithmic plus its matching findings.
struct MethodRanges {
    subtree: Span,
    body: Span,
}
#[derive(Default)]
struct Index<'pr> {
    frames: Vec<Frame<'pr>>,
    forwards: HashMap<Span, Forward>,
    forward_sources: HashMap<&'pr [u8], Vec<(usize, Span)>>,
    local_uses: HashMap<&'pr [u8], Vec<usize>>,
    methods: HashMap<usize, MethodRanges>,
    defs: Vec<ruby_prism::DefNode<'pr>>,
    ordinal: usize,
    parameter_owners: Vec<usize>,
    keyword_methods: HashSet<usize>,
}
impl Index<'_> {
    fn uses_local(&self, name: &[u8], (start, end): Span) -> bool {
        self.local_uses.get(name).is_some_and(|uses| {
            uses.get(uses.partition_point(|&n| n < start))
                .is_some_and(|&n| n < end)
        })
    }
    fn matching_forwards(&self, source: &[u8], (start, end): Span) -> Vec<&Forward> {
        let Some(uses) = self.forward_sources.get(source) else {
            return Vec::new();
        };
        let first = uses.partition_point(|&(n, _)| n < start);
        let last = uses.partition_point(|&(n, _)| n < end);
        let mut found: Vec<_> = uses[first..last]
            .iter()
            .map(|(_, range)| &self.forwards[range])
            .collect();
        found.sort_by_key(|f| f.span);
        found
    }
}

impl<'pr> NodeVisitor<'pr> for Index<'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let pattern = binds_pattern(&node, self.frames.last().is_some_and(|p| p.pattern));
        if let Some((name, _)) = local_use(&node, pattern)
            && !self
                .frames
                .last()
                .is_some_and(|p| p.node.as_block_argument_node().is_some())
        {
            self.local_uses.entry(name).or_default().push(ordinal);
        }
        // Upstream's keyword exception covers the entire parameter subtree,
        // including lambdas/default expressions, but not a method's body.
        let parameter_owner = node.as_parameters_node().and_then(|_| {
            self.frames
                .last()?
                .node
                .as_def_node()
                .map(|d| d.location().start_offset())
        });
        if let Some(owner) = parameter_owner {
            self.parameter_owners.push(owner);
        }
        if matches!(
            node,
            Node::RequiredKeywordParameterNode { .. } | Node::OptionalKeywordParameterNode { .. }
        ) {
            self.keyword_methods.extend(&self.parameter_owners);
        }
        if node.as_block_argument_node().is_some()
            && let Some(parent) = self.frames.last()
        {
            let range = span(&node);
            self.forwards.insert(
                range,
                Forward {
                    span: range,
                    call: without_parentheses(&parent.node),
                },
            );
            self.forward_sources
                .entry(node.location().as_slice())
                .or_default()
                .push((ordinal, range));
        }
        self.frames.push(Frame {
            node,
            enters_parameters: parameter_owner.is_some(),
            ordinal,
            body_range: (0, 0),
            pattern,
        });
    }
    fn leave(&mut self) {
        let frame = self.frames.pop().unwrap();
        if frame.enters_parameters {
            self.parameter_owners.pop();
        }
        let range = (frame.ordinal, self.ordinal);
        if let Some(def) = frame.node.as_def_node() {
            self.defs.push(def);
            self.methods.insert(
                span(&frame.node).0,
                MethodRanges {
                    subtree: range,
                    body: frame.body_range,
                },
            );
        }
        if let Some(parent) = self.frames.last_mut()
            && let Some(body) = parent.node.as_def_node().and_then(|d| d.body())
            && span(&body) == span(&frame.node)
        {
            parent.body_range = range;
        }
    }
}

/// The ends of the selector and of a call without parentheses. RuboCop's
/// `parenthesized_call?` is false for an index call, whose selector is its
/// brackets.
fn without_parentheses(call: &Node<'_>) -> Option<(usize, usize)> {
    let end = call.location().end_offset();
    if let Some(n) = call.as_call_node() {
        match n.opening_loc() {
            None => Some((n.message_loc()?.end_offset(), end)),
            Some(opening) if opening.as_slice() == b"[" => Some((end, end)),
            Some(_) => None,
        }
    } else {
        let call = call.as_super_node()?;
        (call.lparen_loc().is_none()).then(|| (call.keyword_loc().end_offset(), end))
    }
}

#[cfg(test)]
mod tests {
    //! Ported RuboCop examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str_with};
    #[test]
    fn fixed_version_gate_is_real_and_not_bypassed_by_selection() {
        use crate::cops::policy::{DEFAULT_RUBY_VERSION, RubyVersion};
        let versions = BlockForwarding::default().ruby_versions();
        assert!(!versions.supports(RubyVersion(3, 0)));
        assert!(versions.supports(RubyVersion(3, 1)));
        assert!(versions.supports(DEFAULT_RUBY_VERSION));
    }

    #[test]
    fn canonical_explicit_and_singleton_forwarding() {
        for receiver in ["", "self."] {
            let before = format!(
                "def {receiver}foo(&callback)\n  {receiver}bar(&callback)\n  {receiver}baz(qux, &callback)\nend\n"
            );
            let found = lint_str_with(&[&BlockForwarding::default()], &before);
            let shift = if receiver.is_empty() { 0 } else { 5 };
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                [(1, 9 + shift), (2, 7 + shift), (3, 12 + shift)]
            );
            assert!(
                found
                    .iter()
                    .all(|o| o.message == "Use anonymous block forwarding.")
            );
            assert_correction(
                &BlockForwarding::default(),
                &before,
                &before.replace("&callback", "&"),
            );
            let edits =
                crate::cops::testing::correction_offenses(&BlockForwarding::default(), &before);
            assert!(edits.iter().all(|o| o.correction.is_some()));
        }
    }
    #[test]
    fn empty_yield_and_command_forms() {
        for (before, after) in [
            ("def foo(&block)\nend\n", "def foo(&)\nend\n"),
            (
                "def foo(&block)\n  yield\nend\n",
                "def foo(&)\n  yield\nend\n",
            ),
            (
                "def foo(& callback); bar(& callback); end\n",
                "def foo(&); bar(&); end\n",
            ),
            (
                "def foo arg, &block\n  bar &block\n  baz qux, &block\nend\n",
                "def foo(arg, &)\n  bar(&)\n  baz(qux, &)\nend\n",
            ),
        ] {
            assert_correction(&BlockForwarding::default(), before, after);
        }
    }
    #[test]
    fn ruby34_captures_and_shadowed_bindings_keep_structural_owners() {
        for body in [
            "items.each { bar(&callback) }",
            "items.each { bar(&callback); baz(_1) }",
            "items.each { bar(&callback); baz(it) }",
            "-> { bar(&callback) }.call",
            "super",
            "super(&callback)",
            "super &callback",
        ] {
            let before = format!("def foo(&callback); {body}; end\n");
            let mut after = before.replace("&callback", "&");
            after = after.replace("super &", "super(&)");
            assert_correction(&BlockForwarding::default(), &before, &after);
        }
        for (before, after) in [
            (
                "def foo(&callback); def inner(&callback); bar(&callback); end; end\n",
                "def foo(&); def inner(&); bar(&); end; end\n",
            ),
            (
                "def foo(&callback); consume(<<~TEXT)\n#{bar(&callback)}\nTEXT\nend\n",
                "def foo(&); consume(<<~TEXT)\n#{bar(&)}\nTEXT\nend\n",
            ),
            (
                "def foo(&callback); def (factory(&callback)).inner; end; end\n",
                "def foo(&); def (factory(&)).inner; end; end\n",
            ),
            (
                "def outer(&callback)\n def (make(<<~TXT)).inner; end\n#{bar(&callback)}\nTXT\nend\n",
                "def outer(&)\n def (make(<<~TXT)).inner; end\n#{bar(&)}\nTXT\nend\n",
            ),
            (
                "def outer(&callback)\n def inner(&callback); consume(<<~TXT); end\n#{bar(&callback)}\nTXT\nend\n",
                "def outer(&)\n def inner(&); consume(<<~TXT); end\n#{bar(&)}\nTXT\nend\n",
            ),
        ] {
            assert_correction(&BlockForwarding::default(), before, after);
        }
    }
    #[test]
    fn pinned_syntactic_scope_and_exact_source_differential_regressions() {
        // Independent source-only pin differential: body names are syntactic,
        // even across shadowing/closed scopes; passes compare original source.
        for (source, positions) in [
            (
                "def foo(&callback); xs.each { |callback| callback }; bar(&callback); end",
                vec![],
            ),
            (
                "def foo(&callback); xs.each { |;callback| callback=1; callback }; bar(&callback); end",
                vec![],
            ),
            (
                "def foo(&callback); def inner(callback); callback; end; bar(&callback); end",
                vec![],
            ),
            (
                "def foo(&callback); def inner; callback=1; end; bar(&callback); end",
                vec![],
            ),
            (
                "def outer(&callback); def inner(&other); foo(&callback); end; bar(&callback); end",
                vec![(1, 11), (1, 33), (1, 46), (1, 67)],
            ),
            (
                "def foo(&callback); xs.each { |callback| bar(&callback) }; end",
                vec![(1, 9), (1, 46)],
            ),
            (
                "def foo(&callback); def inner(&callback); bar(&callback); end; end",
                vec![(1, 9), (1, 31), (1, 47)],
            ),
            ("def foo(&callback); baz(& callback); end", vec![(1, 9)]),
            ("def foo(&callback); baz(&\n callback); end", vec![(1, 9)]),
            ("def foo(&callback); baz(&(callback)); end", vec![]),
            (
                "def foo(&callback); alias value callback; bar(&callback); end",
                vec![(1, 9), (1, 47)],
            ),
        ] {
            let mut found = lint_str_with(&[&BlockForwarding::default()], source);
            found.sort_by_key(|o| (o.line, o.col));
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{source}"
            );
            assert!(
                found
                    .iter()
                    .all(|o| o.message == "Use anonymous block forwarding.")
            );
        }
    }

    #[test]
    fn pinned_syntactic_matrix_includes_defaults_patterns_and_heredoc_ownership() {
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../tests/fixtures/ns05_syntax.json")).unwrap();
        assert_eq!(rows.len(), 47);
        for row in rows {
            let source = row["source"].as_str().unwrap();
            let mut found = lint_str_with(&[&BlockForwarding::default()], source);
            found.sort_by_key(|o| (o.line, o.col));
            let positions: Vec<(u32, u32)> = crate::fixture::value(&row["positions"]);
            assert_eq!(
                found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
                positions,
                "{row}"
            );
            assert!(
                found
                    .iter()
                    .all(|o| o.message == "Use anonymous block forwarding.")
            );
        }
    }

    #[test]
    fn syntactic_index_visits_once_and_queries_only_structural_subtrees() {
        struct Count(usize);
        impl<'pr> NodeVisitor<'pr> for Count {
            fn enter(&mut self, _: Node<'pr>) {
                self.0 += 1;
            }
        }
        let source =
            "def outer(&callback); def inner(callback); callback; end; bar(&callback); end\n"
                .repeat(1000);
        let parsed = crate::parser::parse(source.as_bytes());
        assert_eq!(parsed.errors().count(), 0);
        let mut index = Index::default();
        walk(&mut index, &parsed.node());
        let mut count = Count(0);
        walk(&mut count, &parsed.node());
        assert_eq!(index.ordinal, count.0);
        assert!(count.0 < 1000 * 30);
        assert_eq!(index.methods.len(), 2000);
        assert_eq!(index.local_uses[b"callback".as_slice()].len(), 1000);
        for def in &index.defs {
            let ranges = &index.methods[&def.location().start_offset()];
            assert!(index.uses_local(b"callback", ranges.body));
            assert_eq!(
                index.matching_forwards(b"&callback", ranges.subtree).len(),
                usize::from(def.name().as_slice() == b"outer")
            );
        }
    }

    #[test]
    fn variables_keywords_and_anonymous_lookalikes() {
        for source in [
            "def foo(&); bar(&); end",
            "def foo; end",
            "def foo(arg); end",
            "def foo(&block); block; end",
            "def foo(&block); bar(&block) if block; end",
            "def foo(&block); block.call; end",
            "def foo(k:, &block); bar(&block); end",
            "def foo(k: v, &block); bar(&block); end",
            "def foo(value = ->(key:) {}, &callback); bar(&callback); end",
            "def foo(value = ->(key: 1) {}, &callback); bar(&callback); end",
            "def foo(&block); block ||= -> {}; bar(&block); end",
            "def foo(&block); block = proc {} unless block_given?; bar(&block); end",
        ] {
            assert!(
                lint_str_with(&[&BlockForwarding::default()], source).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn explicit_style_names_anonymous_forwarding() {
        let cop = BlockForwarding { explicit: true };
        let source = "def foo(&)\n  bar(&)\n  baz { qux(&) }\nend\n";
        let found = lint_str_with(&[&cop], source);
        assert_eq!(found.len(), 3);
        assert!(
            found
                .iter()
                .all(|o| o.message == "Use explicit block forwarding.")
        );
        assert_correction(
            &cop,
            source,
            "def foo(&block)\n  bar(&block)\n  baz { qux(&block) }\nend\n",
        );
        // Named parameters are what the style wants.
        assert!(lint_str_with(&[&cop], "def foo(&block)\n  bar(&block)\nend\n").is_empty());
        // A local `block` keeps the offenses but not the correction.
        let shadowed = "def foo(&)\n  block = 1\n  bar(&)\nend\n";
        assert_eq!(lint_str_with(&[&cop], shadowed).len(), 2);
        assert_correction(&cop, shadowed, shadowed);
    }
}
