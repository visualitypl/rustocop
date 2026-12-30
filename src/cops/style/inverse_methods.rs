//! `Style/InverseMethods` — inverse predicates and blocks: `inverse_methods`
//! and `inverse_blocks` are laid over RuboCop's default tables, and each
//! entry works both ways, as RuboCop merges a table with its inversion.
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{self, Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{CallNode, Node};

/// RuboCop's default `InverseMethods` and `InverseBlocks`.
const METHODS: [(&str, &str); 6] = [
    (":any?", ":none?"),
    (":even?", ":odd?"),
    (":==", ":!="),
    (":=~", ":!~"),
    (":<", ":>="),
    (":>", ":<="),
];
const BLOCKS: [(&str, &str); 2] = [(":select", ":reject"), (":select!", ":reject!")];

pub struct InverseMethods {
    /// Each method name with its inverse, after the inversion.
    methods: Vec<(String, String)>,
    blocks: Vec<(String, String)>,
}

impl Default for InverseMethods {
    fn default() -> Self {
        InverseMethods {
            methods: both_ways(&METHODS, &[]),
            blocks: both_ways(&BLOCKS, &[]),
        }
    }
}

/// `cop_config[key].merge(cop_config[key].invert)`, its symbol entries.
fn both_ways(default: &[(&str, &str)], user: &[(String, Option<String>)]) -> Vec<(String, String)> {
    let table = settings::lay_over(default, user);
    let mut inverted: Vec<(String, Option<String>)> = Vec::new();
    for (key, value) in &table {
        let Some(value) = value else { continue };
        match inverted.iter_mut().find(|(k, _)| k == value) {
            Some(entry) => entry.1 = Some(key.clone()),
            None => inverted.push((value.clone(), Some(key.clone()))),
        }
    }
    let mut merged = table;
    for (key, value) in inverted {
        match merged.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => merged.push((key, value)),
        }
    }
    settings::symbol_entries(&merged)
}

fn lookup<'a>(table: &'a [(String, String)], method: &[u8]) -> Option<&'a str> {
    table
        .iter()
        .find(|(k, _)| k.as_bytes() == method)
        .map(|(_, v)| v.as_str())
}

impl Cop for InverseMethods {
    fn name(&self) -> &'static str {
        "Style/InverseMethods"
    }
    fn settings(&self) -> &'static [Setting] {
        const METHODS_SETTING: Setting = Setting {
            name: "inverse_methods",
            kind: Kind::Table,
        };
        const BLOCKS_SETTING: Setting = Setting {
            name: "inverse_blocks",
            kind: Kind::Table,
        };
        &[METHODS_SETTING, BLOCKS_SETTING]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(InverseMethods {
            methods: values
                .table("inverse_methods")
                .map_or_else(|| self.methods.clone(), |user| both_ways(&METHODS, user)),
            blocks: values
                .table("inverse_blocks")
                .map_or_else(|| self.blocks.clone(), |user| both_ways(&BLOCKS, user)),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        let mut edits = Vec::new();
        let pair = if let Some((method, inverse, tail)) = inverse_block(&call, &self.blocks) {
            let mut parents = cx.ancestors();
            if double_negated(&mut parents) || has_next(node, cx, file) {
                return;
            }
            if let Some(selector) = call.message_loc() {
                edits.push((range(&selector), inverse.to_owned()));
            }
            let tail = tail.as_call_node().unwrap();
            if let Some(selector) = tail.message_loc() {
                // correct_inverse_selector
                match selector.as_slice() {
                    b"!=" | b"!~" => {
                        let mut text = selector.as_slice().to_vec();
                        text[0] = b'=';
                        edits.push((
                            range(&selector),
                            String::from_utf8_lossy(&text).into_owned(),
                        ));
                    }
                    _ => {
                        let start = tail
                            .call_operator_loc()
                            .map_or(selector.start_offset(), |d| d.start_offset());
                        let end = if tail.call_operator_loc().is_some() {
                            tail.location().end_offset()
                        } else {
                            selector.end_offset()
                        };
                        edits.push((start..end, String::new()));
                    }
                }
            }
            Some((method, inverse))
        } else if call.name().as_slice() == b"!"
            && !call.is_safe_navigation()
            && ast::call_arguments(&call).is_empty()
            && call.block().is_none()
        {
            if cx.parent().is_some_and(is_not) {
                return;
            }
            // RuboCop ignores the inverted block-tail subtree, not earlier
            // siblings or every predicate in the surrounding block.
            for (i, parent) in cx.ancestors().enumerate() {
                if let Some(parent_call) = parent.as_call_node()
                    && let Some((_, _, tail)) = inverse_block(&parent_call, &self.blocks)
                {
                    let loc = tail.location();
                    // Lexical containment is not AST ownership: heredoc
                    // interpolations can be beyond the call/block's source end.
                    if std::iter::once(node)
                        .chain(cx.ancestors().take(i))
                        .any(|ancestor| {
                            ancestor.as_call_node().is_some()
                                && ancestor.location().start_offset() == loc.start_offset()
                                && ancestor.location().end_offset() == loc.end_offset()
                        })
                        && !double_negated(&mut cx.ancestors().skip(i + 1))
                        && !has_next(parent, cx, file)
                    {
                        return;
                    }
                }
            }
            let grouped = call
                .receiver()
                .is_some_and(|r| r.as_parentheses_node().is_some());
            let Some(receiver) = call.receiver().and_then(single_group) else {
                return;
            };
            let Some(candidate) = receiver.as_call_node() else {
                return;
            };
            // `(send (begin $(call ...)) :!)`: a block inside the parentheses
            // is a `block` node, not a call (verified against RuboCop 1.92.0).
            if grouped
                && candidate
                    .block()
                    .is_some_and(|b| b.as_block_node().is_some())
            {
                return;
            }
            if candidate.receiver().is_none()
                || (candidate
                    .block()
                    .is_some_and(|b| b.as_block_node().is_some())
                    && !ast::call_arguments(&candidate).is_empty())
            {
                return;
            }
            let method = candidate.name().as_slice();
            let Some(inverse) = lookup(&self.methods, method) else {
                return;
            };
            if candidate.is_safe_navigation()
                && matches!(method, b"any?" | b"none?" | b"<" | b">" | b"<=" | b">=")
            {
                return;
            }
            if matches!(method, b"<" | b">" | b"<=" | b">=")
                && (candidate.receiver().is_some_and(|n| camel_constant(&n))
                    || matches!(ast::call_arguments(&candidate).as_slice(), [rhs] if camel_constant(rhs)))
            {
                return;
            }
            match negation_edits(&call, &candidate, method, cx) {
                Some(negation) => edits = negation,
                None => {
                    let start = file.line_of(node.location().start_offset());
                    let end = file.last_line_of(node.location());
                    if file.cop_enabled_for_lines(self.name(), start, end) {
                        return;
                    }
                }
            }
            if let Some(selector) = candidate.message_loc() {
                edits.push((range(&selector), inverse.to_owned()));
            }
            Some((method, inverse))
        } else {
            None
        };
        let Some((method, inverse)) = pair else {
            return;
        };
        let loc = node.location();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.last_line_of(loc),
            message: format!(
                "Use `{}` instead of inverting `{}`.",
                inverse,
                String::from_utf8_lossy(method)
            ),
            correction: if cx.corrections_requested() {
                Correction::from_edits(file, edits)
            } else {
                None
            },
        });
    }
}

fn range(location: &ruby_prism::Location<'_>) -> std::ops::Range<usize> {
    location.start_offset()..location.end_offset()
}

/// `remove_negation`. `None` for most calls written `x.!`: the range up to the
/// receiver covers the call to correct, so RuboCop's corrections clash, and it
/// reports nothing.
fn negation_edits(
    node: &CallNode<'_>,
    method_call: &CallNode<'_>,
    method: &[u8],
    cx: &NodeContext<'_, '_>,
) -> Option<Vec<(std::ops::Range<usize>, String)>> {
    let (selector, receiver) = (node.message_loc()?, node.receiver()?);
    let mut edits = Vec::new();
    let receiver_begin = receiver.as_parentheses_node().is_some();
    let parenthesized = node.opening_loc().is_some();
    // keep_parentheses?: the parser parent (Prism's arguments list is not one).
    let parent = cx
        .ancestors()
        .find(|a| a.as_arguments_node().is_none())
        .and_then(|a| a.as_call_node());
    let keep = (receiver_begin || parenthesized)
        && ast::is_operator_method(method_call.name().as_slice())
        && parent.is_some_and(|parent| {
            (ast::is_operator_method(parent.name().as_slice())
                && parent.call_operator_loc().is_none()
                && !matches!(parent.name().as_slice(), b"[]" | b"[]="))
                || parent.receiver().is_some_and(|r| {
                    r.location().start_offset() == node.location().start_offset()
                        && r.location().end_offset() == node.location().end_offset()
                })
        });
    let call_start = method_call.location().start_offset();
    if !(keep && parenthesized) && selector.start_offset() > call_start {
        return None;
    }
    if !keep {
        edits.push((selector.start_offset()..call_start, String::new()));
        if matches!(
            method,
            b"==" | b"!=" | b"=~" | b"!~" | b"<=" | b">=" | b"<" | b">"
        ) || receiver_begin
        {
            let call_end = method_call.location().end_offset();
            edits.push((call_end..node.location().end_offset(), String::new()));
        }
    } else if parenthesized {
        edits.push((range(&selector), String::new()));
    } else {
        edits.push((
            selector.start_offset()..receiver.location().start_offset(),
            String::new(),
        ));
    }
    Some(edits)
}
fn is_not(node: &Node<'_>) -> bool {
    node.as_call_node()
        .is_some_and(|c| c.name().as_slice() == b"!")
}
fn double_negated<'a, 'pr: 'a>(parents: &mut impl Iterator<Item = &'a Node<'pr>>) -> bool {
    parents.next().is_some_and(is_not) && parents.next().is_some_and(is_not)
}
fn single_group(node: Node<'_>) -> Option<Node<'_>> {
    if let Some(p) = node.as_parentheses_node() {
        let s = p.body()?.as_statements_node()?;
        if s.body().len() != 1 {
            return None;
        }
        s.body().iter().next()
    } else {
        Some(node)
    }
}
fn camel_constant(node: &Node<'_>) -> bool {
    ast::is_const(node)
        && node
            .location()
            .as_slice()
            .windows(2)
            .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_lowercase())
}
fn inverse_block<'pr, 'a>(
    call: &CallNode<'pr>,
    blocks: &'a [(String, String)],
) -> Option<(&'pr [u8], &'a str, Node<'pr>)> {
    call.receiver()?;
    if !ast::call_arguments(call).is_empty() {
        return None;
    }
    let method = call.name().as_slice();
    let inverse = lookup(blocks, method)?;
    let block = call.block()?.as_block_node()?;
    let body = block.body()?.as_statements_node()?;
    let mut tail = body.body().last()?;
    // A sole parenthesized body is the block's `begin`; one closing a longer
    // body is a nested `begin`, which upstream's pattern does not search.
    if let Some(p) = tail.as_parentheses_node() {
        if body.body().len() != 1 {
            return None;
        }
        tail = p.body()?.as_statements_node()?.body().last()?;
    }
    let inverted = tail.as_call_node()?;
    if inverted
        .block()
        .is_some_and(|b| b.as_block_node().is_some())
        || (inverted.name().as_slice() == b"!" && !ast::call_arguments(&inverted).is_empty())
        || !matches!(inverted.name().as_slice(), b"!" | b"!=" | b"!~")
        || (inverted.is_safe_navigation() && inverted.name().as_slice() != b"!")
    {
        return None;
    }
    Some((method, inverse, tail))
}
fn has_next(node: &Node<'_>, cx: &NodeContext<'_, '_>, file: &SourceFile) -> bool {
    let root = cx.ancestors().next_back().unwrap_or(node);
    file.inverse_method_nexts(root)
        .owners
        .contains(&(node.location().start_offset(), node.location().end_offset()))
}
/// One lazy postorder main-AST pass. A block exempts even syntactically nested
/// `next` nodes, including those in its call's arguments (RuboCop block shape).
#[derive(Default)]
pub(crate) struct NextIndex {
    owners: std::collections::HashSet<(usize, usize)>,
    stack: Vec<(Option<(usize, usize)>, bool)>,
    #[cfg(test)]
    pub(crate) visits: usize,
}
impl NextIndex {
    pub(crate) fn build(root: &Node<'_>) -> Self {
        let mut index = Self::default();
        crate::cops::walk::walk(&mut index, root);
        index
    }
}
impl<'pr> crate::cops::walk::NodeVisitor<'pr> for NextIndex {
    fn enter(&mut self, node: Node<'pr>) {
        #[cfg(test)]
        {
            self.visits += 1;
        }
        let owner = node
            .as_call_node()
            .filter(|c| c.block().is_some())
            .map(|_| (node.location().start_offset(), node.location().end_offset()));
        self.stack.push((owner, node.as_next_node().is_some()));
    }
    fn leave(&mut self) {
        let (owner, next) = self.stack.pop().unwrap();
        if next {
            self.owners.extend(owner);
            if let Some(parent) = self.stack.last_mut() {
                parent.1 = true;
            }
        }
    }
}

pub(crate) static INVERSE_METHOD_NEXTS: crate::source::Fact<NextIndex> = crate::source::Fact::new();

impl crate::source::SourceFile {
    pub(crate) fn inverse_method_nexts(&self, root: &ruby_prism::Node<'_>) -> &NextIndex {
        INVERSE_METHOD_NEXTS.get(self, || NextIndex::build(root))
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/inverse_methods_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(s)
            .into_iter()
            .filter(|o| o.cop == InverseMethods::default().name())
            .collect()
    }
    #[test]
    fn fixed_inverse_pairs_and_positions() {
        for (method, inverse) in [
            ("any?", "none?"),
            ("none?", "any?"),
            ("even?", "odd?"),
            ("odd?", "even?"),
        ] {
            for receiver in [
                "foo",
                "$foo",
                "@foo",
                "@@foo",
                "FOO",
                "FOO::BAR",
                "foo[\"bar\"]",
                "foo.bar",
            ] {
                for negation in ["!", "not "] {
                    let s = format!("\n  {negation}{receiver}.{method}");
                    let o = offenses(&s);
                    assert_eq!(o.len(), 1, "{s}");
                    assert_eq!((o[0].line, o[0].col), (2, 3));
                    assert_eq!(
                        o[0].message,
                        format!("Use `{inverse}` instead of inverting `{method}`.")
                    );
                    assert_eq!(
                        crate::cops::testing::fix_until_stable(&InverseMethods::default(), &s),
                        format!("\n  {receiver}.{inverse}")
                    );
                }
            }
        }
    }
    #[test]
    fn operator_pairs_blocks_and_parent_binding() {
        for (op, inverse) in [
            ("==", "!="),
            ("!=", "=="),
            ("=~", "!~"),
            ("!~", "=~"),
            ("<", ">="),
            (">=", "<"),
            (">", "<="),
            ("<=", ">"),
        ] {
            let s = format!("foo != !(bar {op} baz)");
            let o = offenses(&s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 8));
            assert_eq!(
                o[0].message,
                format!("Use `{inverse}` instead of inverting `{op}`.")
            );
        }
        for s in [
            "!foo.none?(&:even?)",
            "!foo.none? { |f| f.even? }",
            "!foo.none? { _1.even? }",
            "!foo.none? { it.even? }",
            "!(foo.any? &:working?)",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
    }
    #[test]
    fn inverse_blocks_ignore_only_the_inverted_tail() {
        for (method, inverse) in [
            ("select", "reject"),
            ("reject", "select"),
            ("select!", "reject!"),
            ("reject!", "select!"),
        ] {
            for receiver in ["foo.", "foo&."] {
                for body in [
                    "!e",
                    "e != 2",
                    "e !~ /a/",
                    "something; !e.even?",
                    "e.bar?.!",
                    "e&.bar?&.!",
                    "!(e =~ /a/)",
                    "e.!=(&block)",
                    "e.!~(pattern, &block)",
                ] {
                    let s = format!("{receiver}{method} {{ |e| {body} }}");
                    let o = offenses(&s);
                    assert_eq!(o.len(), 1, "{s}");
                    assert_eq!((o[0].line, o[0].col), (1, 1));
                    assert_eq!(
                        o[0].message,
                        format!("Use `{inverse}` instead of inverting `{method}`.")
                    );
                }
            }
        }
        let o = offenses("foo.select { |e| !e.even?; !e }");
        assert_eq!(o.len(), 2);
    }
    #[test]
    fn implicit_receivers_negation_arity_and_literal_block_arguments_are_not_candidates() {
        for s in [
            "!none?",
            "not any?",
            "!(even?)",
            "odd?.!",
            "x.none?.!(y)",
            "x.none?.!(&b)",
            "x.select { |e| e.none?.!(x) }",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        for (s, col) in [
            ("!x.==(y) { !item.even? }", 12),
            ("!x.<(y) { !item.even? }", 11),
            ("!none? { !item.even? }", 10),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, col));
        }
    }

    #[test]
    fn argument_bearing_blocks_do_not_match_or_suppress_tail_offenses() {
        for method in ["select", "reject", "select!", "reject!"] {
            assert!(offenses(&format!("foo.{method}(1) {{ !e }}")).is_empty());
        }
        let o = offenses("foo.select(foo) { |e| !e.even? }");
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].line, o[0].col), (1, 23));
        assert_eq!(o[0].message, "Use `odd?` instead of inverting `even?`.");
        assert!(o[0].correction.is_none());
    }

    #[test]
    fn ignored_tail_ownership_includes_deferred_heredoc_children() {
        let s = "foo.select { |e| !e.any?(<<~TEXT) }\n#{!bar.even?}\nTEXT\n";
        let o = offenses(s);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!((o[0].line, o[0].col), (1, 1));
        assert_eq!(o[0].message, "Use `reject` instead of inverting `select`.");
        assert_eq!(offenses("!(foo.<(Foo, other))").len(), 1);
    }

    #[test]
    fn wide_block_checks_tail_in_constant_time_and_keeps_earlier_siblings() {
        let s = format!("foo.select do |e|\n{}!e\nend", "!e.even?\n".repeat(6000));
        let o = offenses(&s);
        assert_eq!(o.len(), 6001);
        assert_eq!(o[0].message, "Use `reject` instead of inverting `select`.");
    }

    #[test]
    fn exemptions_and_non_default_maps() {
        for s in [
            "foo.none?",
            "!!(string =~ /a/)",
            "!!foo.reject { |e| !e }",
            "!foo&.none?(&:even?)",
            "!(foo&.any? &:working?)",
            "!nullable&.<(0)",
            "!(klass < BaseClass)",
            "!(BaseClass < klass)",
            "!foo.blank?",
            "!foo.present?",
            "!foo.include?(x)",
            "!foo.exclude?(x)",
            "foo.select { |e| next if e.zero?; e != 2 }",
            "select { |e| !e }",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        assert_eq!(offenses("!(klass < FOO_BAR)").len(), 1);
        assert_eq!(offenses("!foo&.even?").len(), 1);
    }

    #[test]
    fn a_negation_after_its_receiver_is_reported_only_where_rubocop_corrects_it() {
        for source in ["x.any?.!\n", "x.any? { |y| y == 1 }.!\n", "(x == y).!\n"] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        crate::cops::testing::assert_correction(
            &InverseMethods::default(),
            "b + (x == y).!()\n",
            "b + (x != y).()\n",
        );
    }

    #[test]
    fn configured_tables_work_both_ways() {
        let cop = InverseMethods {
            methods: both_ways(
                &METHODS,
                &[(":blank?".to_owned(), Some(":present?".to_owned()))],
            ),
            ..InverseMethods::default()
        };
        let found = |source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        assert_eq!(
            found("!x.blank?\n"),
            ["Use `present?` instead of inverting `blank?`."]
        );
        assert_eq!(
            found("!x.present?\n"),
            ["Use `blank?` instead of inverting `present?`."]
        );
        assert_eq!(
            found("!x.any?\n"),
            ["Use `none?` instead of inverting `any?`."]
        );
        crate::cops::testing::assert_correction(&cop, "!x.blank?\n", "x.present?\n");
        // A string key never matches a method name; `false` drops a default.
        let cop = InverseMethods {
            methods: both_ways(
                &METHODS,
                &[
                    ("blank?".to_owned(), Some("present?".to_owned())),
                    (":any?".to_owned(), None),
                ],
            ),
            ..InverseMethods::default()
        };
        let found = |source: &str| crate::pipeline::lint_str_with(&[&cop], source).len();
        assert_eq!(found("!x.blank?\n"), 0);
        assert_eq!(found("!x.any?\n"), 0);
        assert_eq!(found("!x.even?\n"), 1);
    }
}
