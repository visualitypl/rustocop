//! `Layout/IndentationWidth` — two spaces for bodies, not continuation alignment.

use std::{collections::BTreeMap, ops::Range, sync::Mutex};

use ruby_prism::{Location, Node};

use super::alignment::{Alignment, EndAlignWith, assignment_owner, effective_column};

use crate::{
    cops::{Companions, Cop, NodeContext},
    offense::{Correction, Offense},
    source::{Fact, SourceFile},
};

#[derive(Clone, Copy, Default)]
pub struct IndentationWidth {
    /// Layout/EndAlignment's `enforced_style_align_with`: the base of the
    /// body of an `if`, `unless`, `while` or `until` that is the value of an
    /// assignment.
    end_align_with: EndAlignWith,
    /// Layout/IndentationConsistency's `indented_internal_methods` style,
    /// enabled or not: members after `private` or `protected` are indented
    /// from it, also in blocks.
    indented_internal_methods: bool,
    /// Layout/AccessModifierIndentation's `outdent` style, enabled or not: a
    /// leading access modifier is not checked.
    outdent_access_modifiers: bool,
    /// Layout/DefEndAlignment's `def` style, enabled or not: a definition
    /// after a modifier is its own base.
    def_end_align_def: bool,
}

/// `@offense_ranges`: the bodies, by start and end, that this pass corrects
/// or tried to. An offense within one of them waits for the next pass.
static CORRECTED: Fact<Mutex<BTreeMap<usize, usize>>> = Fact::new();

impl Cop for IndentationWidth {
    fn name(&self) -> &'static str {
        "Layout/IndentationWidth"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(IndentationWidth {
            end_align_with: companions.end_align_with,
            indented_internal_methods: companions.indented_internal_methods,
            outdent_access_modifiers: companions.outdent_access_modifiers,
            def_end_align_def: companions.def_end_align_def,
        }))
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let corrected = || CORRECTED.get(file, Mutex::default).lock().unwrap();
        if node.as_program_node().is_some() {
            corrected().clear();
        }
        checks(node, cx, file, self, &mut |check| {
            let (line, col) = file.line_col(check.highlight);
            // A body left of its base has a range of as many characters as
            // that is, which can go past its line.
            let left = usize::try_from(-check.indentation).unwrap_or(0);
            let body = &file.bytes[check.expression.start..];
            let body = String::from_utf8_lossy(&body[..body.len().min(4 * left)]);
            let passed = body.chars().take(left).filter(|&char| char == '\n').count();
            let mut correction = None;
            if cx.corrections_requested() {
                let Range { start, end } = check.expression;
                let root = cx.ancestors().next_back().unwrap_or(node);
                correction = Alignment {
                    expression: check.expression,
                    delta: 2 - check.indentation,
                }
                .correction(file, root);
                let mut corrected = corrected();
                let outer = corrected.range(..=start).next_back();
                if outer.is_some_and(|(_, outer_end)| end <= *outer_end) {
                    // Correctable, but left alone by this pass.
                    if let Some(correction) = &mut correction {
                        *correction = Correction {
                            range: start..start,
                            replacement: String::new(),
                        };
                    }
                } else {
                    corrected.insert(start, end);
                }
            }
            out.push(Offense {
                correction,
                cop: self.name(),
                severity: self.severity(),
                message: format!(
                    "Use 2 (not {}) spaces for{} indentation.",
                    check.indentation,
                    if check.internal {
                        " indented_internal_methods"
                    } else {
                        ""
                    }
                ),
                line,
                end_line: line + passed as u32,
                col,
            });
        });
    }
}

struct Check {
    highlight: usize,
    expression: Range<usize>,
    indentation: i64,
    /// Checked against the access modifier before it, in
    /// IndentationConsistency's `indented_internal_methods` style.
    internal: bool,
}

/// Map Prism's transparent statement lists and implicit rescue/ensure wrapper
/// to the first expression RuboCop checks. Ordinary bodies check only their
/// first statement; classes/modules check each member separately.
fn body(node: &Node<'_>) -> Option<Range<usize>> {
    if let Some(statements) = node.as_statements_node() {
        return body(&statements.body().iter().next()?);
    }
    if let Some(begin) = node.as_begin_node()
        && begin.begin_keyword_loc().is_none()
    {
        return protected_body(&begin);
    }
    Some(node.location().start_offset()..node.location().end_offset())
}

fn protected_body(begin: &ruby_prism::BeginNode<'_>) -> Option<Range<usize>> {
    let statements = begin.statements()?;
    let start = statements.location().start_offset();
    let last = |statements: Option<ruby_prism::StatementsNode<'_>>, keyword: Location<'_>| {
        statements.map_or(keyword.end_offset(), |s| s.location().end_offset())
    };
    let end = if let Some(ensure) = begin.ensure_clause() {
        last(ensure.statements(), ensure.ensure_keyword_loc())
    } else if let Some(clause) = begin.rescue_clause() {
        if let Some(other) = begin.else_clause() {
            last(other.statements(), other.else_keyword_loc())
        } else {
            let mut clause = clause;
            while let Some(next) = clause.subsequent() {
                clause = next;
            }
            clause.location().end_offset()
        }
    } else {
        return body(&statements.as_node());
    };
    Some(start..end)
}

pub(super) fn bare_access<'a, 'pr: 'a>(
    node: &Node<'pr>,
    ancestors: impl Iterator<Item = &'a Node<'pr>>,
) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.receiver().is_none()
            && call.arguments().is_none()
            && call.block().is_none()
            && matches!(
                call.name().as_slice(),
                b"public" | b"protected" | b"private" | b"module_function"
            )
            && in_macro_scope(node, ancestors)
    })
}

/// Port of RuboCop AST's `in_macro_scope?`. Statement lists and grouping
/// nodes are transparent; loops, methods, rescue and ordinary calls are not.
/// Prism puts a block inside its call, whereas RuboCop puts the call inside
/// the block, so skip that call when following a block's enclosing scope.
pub(super) fn in_macro_scope<'a, 'pr: 'a>(
    node: &Node<'pr>,
    ancestors: impl Iterator<Item = &'a Node<'pr>>,
) -> bool {
    let mut child_start = node.location().start_offset();
    let mut ancestors = ancestors.peekable();
    while let Some(parent) = ancestors.next() {
        match parent {
            Node::ProgramNode { .. }
            | Node::ClassNode { .. }
            | Node::ModuleNode { .. }
            | Node::SingletonClassNode { .. } => return true,
            Node::StatementsNode { .. }
            | Node::ParenthesesNode { .. }
            | Node::ElseNode { .. }
            | Node::LambdaNode { .. } => {}
            Node::BeginNode { .. } => {
                let begin = parent.as_begin_node().unwrap();
                if begin.rescue_clause().is_some() || begin.ensure_clause().is_some() {
                    return false;
                }
            }
            Node::IfNode { .. } => {
                if parent
                    .as_if_node()
                    .unwrap()
                    .predicate()
                    .location()
                    .start_offset()
                    == child_start
                {
                    return false;
                }
            }
            Node::UnlessNode { .. } => {
                if parent
                    .as_unless_node()
                    .unwrap()
                    .predicate()
                    .location()
                    .start_offset()
                    == child_start
                {
                    return false;
                }
            }
            Node::BlockNode { .. } => {
                if let Some(call) = ancestors.peek().and_then(|n| n.as_call_node()) {
                    if class_constructor(&call) {
                        return true;
                    }
                    child_start = ancestors.next().unwrap().location().start_offset();
                    continue;
                }
            }
            Node::CallNode { .. } if class_constructor(&parent.as_call_node().unwrap()) => {
                return true;
            }
            _ => return false,
        }
        child_start = parent.location().start_offset();
    }
    true
}

fn class_constructor(call: &ruby_prism::CallNode<'_>) -> bool {
    use crate::cops::ast::is_global_const;
    !call.is_safe_navigation()
        && call
            .receiver()
            .is_some_and(|receiver| match call.name().as_slice() {
                b"new" => is_global_const(&receiver, &["Class", "Module", "Struct"]),
                b"define" => is_global_const(&receiver, &["Data"]),
                _ => false,
            })
}

fn starts_with_access<'pr>(
    body_node: &Node<'pr>,
    node: &Node<'pr>,
    cx: &NodeContext<'_, 'pr>,
) -> bool {
    body_node.as_statements_node().is_some_and(|s| {
        s.body().len() > 1
            && s.body().iter().next().is_some_and(|first| {
                bare_access(&first, [body_node, node].into_iter().chain(cx.ancestors()))
            })
    })
}

fn starts_line(file: &SourceFile, offset: usize) -> bool {
    let start = file.line_start(file.line_of(offset));
    file.bytes[start..offset]
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\x0b' | b'\x0c'))
}

fn checks<'pr>(
    node: &Node<'pr>,
    cx: &NodeContext<'_, 'pr>,
    file: &SourceFile,
    cop: &IndentationWidth,
    emit: &mut impl FnMut(Check),
) {
    let end_align_with = cop.end_align_with;
    // `check_assignment`: a conditional or loop that is the value of an
    // assignment, or the last argument of a call (`&.` too), takes the
    // start of that assignment as the base when Layout/EndAlignment does
    // not align with the keyword and nothing breaks the line between them.
    let owner = || {
        assignment_owner(node, cx.ancestors(), false, true)
            .filter(|owner| end_align_with.aligns_with_owner(file, owner, node))
            .map(|owner| owner.location().start_offset())
    };
    let mut check_from = |base: usize, expression: Option<Range<usize>>, internal: bool| {
        let Some(expression) = expression else {
            return;
        };
        if file.line_of(base) == file.line_of(expression.start)
            || !starts_line(file, expression.start)
        {
            return;
        }
        let indentation = effective_column(file, expression.start) - effective_column(file, base);
        if indentation == 2 {
            return;
        }
        emit(Check {
            highlight: if indentation > 0 {
                expression.start - indentation as usize
            } else {
                expression.start
            },
            expression,
            indentation,
            internal,
        });
    };
    let mut check = |base: usize, body_node: Option<Node<'pr>>| {
        // A multi-statement body starting with an access modifier belongs to
        // the access-modifier/consistency cops, except class/module members.
        let skip = body_node
            .as_ref()
            .is_some_and(|b| starts_with_access(b, node, cx));
        if !skip {
            check_from(base, body_node.as_ref().and_then(body), false);
        }
    };
    match node {
        Node::IfNode { .. } => {
            let n = node.as_if_node().unwrap();
            if let Some(keyword) = n.if_keyword_loc()
                && keyword.start_offset() == n.location().start_offset()
            {
                let base = owner().unwrap_or(keyword.start_offset());
                check(base, n.statements().map(|s| s.as_node()));
            }
        }
        Node::UnlessNode { .. } => {
            let n = node.as_unless_node().unwrap();
            if n.keyword_loc().start_offset() == n.location().start_offset() {
                check(
                    owner().unwrap_or(n.keyword_loc().start_offset()),
                    n.statements().map(|s| s.as_node()),
                );
            }
        }
        Node::ElseNode { .. } => {
            let n = node.as_else_node().unwrap();
            // Ternaries also have ElseNode children, but their branches are
            // continuation expressions, not indentation-controlled bodies.
            if cx
                .parent()
                .and_then(Node::as_if_node)
                .is_some_and(|n| n.if_keyword_loc().is_none())
            {
                return;
            }
            let base = match cx.parent() {
                Some(Node::CaseNode { .. }) => cx
                    .parent()
                    .unwrap()
                    .as_case_node()
                    .unwrap()
                    .conditions()
                    .iter()
                    .last()
                    .and_then(|n| n.as_when_node().map(|n| n.keyword_loc())),
                Some(Node::CaseMatchNode { .. }) => cx
                    .parent()
                    .unwrap()
                    .as_case_match_node()
                    .unwrap()
                    .conditions()
                    .iter()
                    .last()
                    .and_then(|n| n.as_in_node().map(|n| n.in_loc())),
                _ => Some(n.else_keyword_loc()),
            };
            if let Some(base) = base {
                check(base.start_offset(), n.statements().map(|s| s.as_node()));
            }
        }
        Node::WhileNode { .. } => {
            let n = node.as_while_node().unwrap();
            if n.keyword_loc().start_offset() == n.location().start_offset()
                && file.line_of(n.keyword_loc().start_offset())
                    == file.line_of(n.predicate().location().start_offset())
            {
                check(
                    owner().unwrap_or(n.keyword_loc().start_offset()),
                    n.statements().map(|s| s.as_node()),
                );
            }
        }
        Node::UntilNode { .. } => {
            let n = node.as_until_node().unwrap();
            if n.keyword_loc().start_offset() == n.location().start_offset()
                && file.line_of(n.keyword_loc().start_offset())
                    == file.line_of(n.predicate().location().start_offset())
            {
                check(
                    owner().unwrap_or(n.keyword_loc().start_offset()),
                    n.statements().map(|s| s.as_node()),
                );
            }
        }
        Node::ForNode { .. } => {
            let n = node.as_for_node().unwrap();
            check(
                n.for_keyword_loc().start_offset(),
                n.statements().map(|s| s.as_node()),
            );
        }
        Node::WhenNode { .. } => {
            let n = node.as_when_node().unwrap();
            check(
                n.keyword_loc().start_offset(),
                n.statements().map(|s| s.as_node()),
            );
        }
        Node::InNode { .. } => {
            let n = node.as_in_node().unwrap();
            check(
                n.in_loc().start_offset(),
                n.statements().map(|s| s.as_node()),
            );
        }
        Node::RescueNode { .. } => {
            let n = node.as_rescue_node().unwrap();
            check(
                n.keyword_loc().start_offset(),
                n.statements().map(|s| s.as_node()),
            );
        }
        Node::EnsureNode { .. } => {
            let n = node.as_ensure_node().unwrap();
            check(
                n.ensure_keyword_loc().start_offset(),
                n.statements().map(|s| s.as_node()),
            );
        }
        Node::DefNode { .. } => {
            let n = node.as_def_node().unwrap();
            let mut base = n.def_keyword_loc().start_offset();
            // An adjacent modifier is a receiverless call with exactly one
            // argument, the definition (parentheses are allowed). Once found,
            // start_of_line uses its outermost enclosing send as the base;
            // DefEndAlignment's `def` style keeps the definition.
            let mut ancestors = cx.ancestors();
            if !cop.def_end_align_def
                && let Some(args) = ancestors.next().and_then(Node::as_arguments_node)
                && args.arguments().len() == 1
                && let Some(call) = ancestors.next().and_then(Node::as_call_node)
                && call.receiver().is_none()
            {
                base = call.location().start_offset();
                while let Some(parent) = ancestors.next() {
                    let parent = if parent.as_arguments_node().is_some() {
                        ancestors.next()
                    } else {
                        Some(parent)
                    };
                    let Some(call) = parent.and_then(Node::as_call_node) else {
                        break;
                    };
                    base = call.location().start_offset();
                }
            }
            let skip = n
                .body()
                .as_ref()
                .is_some_and(|b| starts_with_access(b, node, cx));
            if !skip {
                check_from(base, n.body().as_ref().and_then(body), false);
            }
        }
        Node::BlockNode { .. } => {
            let n = node.as_block_node().unwrap();
            let end = n.closing_loc().start_offset();
            if starts_line(file, end) {
                check(end, n.body());
                // `check_members(end_loc, [node.body])` for a body that has
                // an access modifier. A leading non-modifier member was
                // just checked from the same base.
                if cop.indented_internal_methods
                    && let Some(members) = n.body()
                    && let Some(statements) = members.as_statements_node()
                {
                    let list: Vec<Node<'pr>> = statements.body().iter().collect();
                    let modifier = |member: &Node<'pr>| {
                        bare_access(member, [&members, node].into_iter().chain(cx.ancestors()))
                    };
                    if list.len() > 1 && list.iter().any(&modifier) {
                        if modifier(&list[0]) && !cop.outdent_access_modifiers {
                            check_from(end, body(&list[0]), false);
                        }
                        after_special_modifiers(&list, modifier, |start, member| {
                            check_from(start, body(member), true);
                        });
                    }
                }
            }
        }
        Node::LambdaNode { .. } => {
            let n = node.as_lambda_node().unwrap();
            let end = n.closing_loc().start_offset();
            if starts_line(file, end) {
                check(end, n.body());
                // `check_members(end_loc, [node.body])` for a body that has
                // an access modifier. A leading non-modifier member was
                // just checked from the same base.
                if cop.indented_internal_methods
                    && let Some(members) = n.body()
                    && let Some(statements) = members.as_statements_node()
                {
                    let list: Vec<Node<'pr>> = statements.body().iter().collect();
                    let modifier = |member: &Node<'pr>| {
                        bare_access(member, [&members, node].into_iter().chain(cx.ancestors()))
                    };
                    if list.len() > 1 && list.iter().any(&modifier) {
                        if modifier(&list[0]) && !cop.outdent_access_modifiers {
                            check_from(end, body(&list[0]), false);
                        }
                        after_special_modifiers(&list, modifier, |start, member| {
                            check_from(start, body(member), true);
                        });
                    }
                }
            }
        }
        Node::BeginNode { .. } => {
            let n = node.as_begin_node().unwrap();
            if n.begin_keyword_loc().is_some()
                && let Some(end) = n.end_keyword_loc()
                && starts_line(file, end.start_offset())
            {
                check_from(end.start_offset(), protected_body(&n), false);
            }
        }
        Node::ParenthesesNode { .. } => {
            let n = node.as_parentheses_node().unwrap();
            if starts_line(file, n.closing_loc().start_offset()) {
                let start = file.line_start(file.line_of(n.opening_loc().start_offset()));
                let prefix = file.bytes[start..n.opening_loc().start_offset()]
                    .iter()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
                check_from(start + prefix, n.body().as_ref().and_then(body), false);
            }
        }
        Node::ClassNode { .. } | Node::ModuleNode { .. } | Node::SingletonClassNode { .. } => {
            let (base, members) = if let Some(n) = node.as_class_node() {
                (n.class_keyword_loc(), n.body())
            } else if let Some(n) = node.as_module_node() {
                (n.module_keyword_loc(), n.body())
            } else {
                let n = node.as_singleton_class_node().unwrap();
                (n.class_keyword_loc(), n.body())
            };
            let Some(members) = members else {
                return;
            };
            if body(&members)
                .is_none_or(|b| file.line_of(b.start) == file.line_of(base.start_offset()))
            {
                return;
            }
            if let Some(statements) = members.as_statements_node() {
                let list: Vec<Node<'pr>> = statements.body().iter().collect();
                let modifier = |member: &Node<'pr>| {
                    bare_access(member, [&members, node].into_iter().chain(cx.ancestors()))
                };
                // `select_check_member`: the first member, unless it is an
                // access modifier that AccessModifierIndentation outdents.
                if let Some(first) = list.first()
                    && !(cop.outdent_access_modifiers && modifier(first))
                {
                    check_from(base.start_offset(), body(first), false);
                }
                if cop.indented_internal_methods {
                    after_special_modifiers(&list, modifier, |start, member| {
                        check_from(start, body(member), true);
                    });
                } else {
                    for member in list.iter().skip(1) {
                        if !modifier(member) {
                            check_from(base.start_offset(), body(member), false);
                        }
                    }
                }
            } else {
                check_from(base.start_offset(), body(&members), false);
            }
        }
        _ => {}
    }
}

/// `each_member`: each member right after a bare `private` or `protected`,
/// with that modifier's start. Any other member (another modifier too) ends
/// the modifier's turn.
fn after_special_modifiers<'pr>(
    list: &[Node<'pr>],
    modifier: impl Fn(&Node<'pr>) -> bool,
    mut each: impl FnMut(usize, &Node<'pr>),
) {
    let mut previous = None;
    for member in list {
        if modifier(member) && matches!(member.location().as_slice(), b"private" | b"protected") {
            previous = Some(member.location().start_offset());
        } else if let Some(start) = previous.take() {
            each(start, member);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/layout/indentation_width_spec.rb`
    //! at 97f30c4 (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::pipeline::lint_str;

    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source:?}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Layout/IndentationWidth")
            .collect()
    }

    use crate::cops::testing::{assert_correction, correction_offenses};

    #[test]
    fn pinned_body_constructs_and_corrections() {
        for (before, after) in [
            (
                "if a\n   b\n     c\nelsif d\n e\nelse\n    f\nend\n",
                "if a\n  b\n     c\nelsif d\n  e\nelse\n  f\nend\n",
            ),
            (
                "unless a\n b\nelse\n   c\nend\n",
                "unless a\n  b\nelse\n  c\nend\n",
            ),
            ("while a\n b\nend\n", "while a\n  b\nend\n"),
            ("until a\n b\nend\n", "until a\n  b\nend\n"),
            ("for x in xs\n b\nend\n", "for x in xs\n  b\nend\n"),
            (
                "case a\nwhen b\n c\nwhen d\n  e\nelse\n   f\nend\n",
                "case a\nwhen b\n  c\nwhen d\n  e\nelse\n  f\nend\n",
            ),
            (
                "case a\nin b\n c\nin d\n  e\nelse\n   f\nend\n",
                "case a\nin b\n  c\nin d\n  e\nelse\n  f\nend\n",
            ),
            (
                "class A\n    def x\n    end\nend\n",
                "class A\n  def x\n  end\nend\n",
            ),
            (
                "module A\n    def x\n    end\nend\n",
                "module A\n  def x\n  end\nend\n",
            ),
            (
                "class << self\n    def x\n    end\nend\n",
                "class << self\n  def x\n  end\nend\n",
            ),
            ("def self.x\n   f\nend\n", "def self.x\n  f\nend\n"),
            ("def x =\n    foo\n", "def x =\n  foo\n"),
            (
                "public foo def x\n      f\nend\n",
                "public foo def x\n  f\nend\n",
            ),
            ("a = func do\n b\nend\n", "a = func do\n  b\nend\n"),
            ("func {\n   _1&.b\n}\n", "func {\n  _1&.b\n}\n"),
            ("func {\n   it&.b\n}\n", "func {\n  it&.b\n}\n"),
            ("f = -> do\n   x\nend\n", "f = -> do\n  x\nend\n"),
            (
                "foo\n  .bar do |x|\nx\nend\n",
                "foo\n  .bar do |x|\n  x\nend\n",
            ),
            (
                "x = (\nfoo - bar\n).freeze\n",
                "x = (\n  foo - bar\n).freeze\n",
            ),
            (
                "begin\n a\nrescue A\n b\nrescue B\n c\nelse\n   d\nensure\n    e\nend\n",
                "begin\n  a\n rescue A\n  b\n rescue B\n  c\n else\n    d\n ensure\n     e\nend\n",
            ),
            (
                "def x\n  a\nrescue A\n b\nrescue B\n c\nend\n",
                "def x\n  a\nrescue A\n  b\nrescue B\n  c\nend\n",
            ),
            (
                "something = begin\n a\n   b\nend while cond\n",
                "something = begin\n  a\n   b\nend while cond\n",
            ),
            (
                "do_something do\n    foo\nensure\n  handle_error\nend\n",
                "do_something do\n  foo\nensure\nhandle_error\nend\n",
            ),
        ] {
            assert!(!offenses(before).is_empty(), "{before}");
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    #[test]
    fn fixed_end_alignment_is_keyword_and_can_report_negative_offsets() {
        for keyword in ["if", "while", "until"] {
            let before = format!("var = {keyword} a\n  b\nend\n");
            let found = offenses(&before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!((found[0].line, found[0].col), (2, 3));
            assert_eq!(found[0].message, "Use 2 (not -4) spaces for indentation.");
            assert_correction(
                &IndentationWidth::default(),
                &before,
                &format!("var = {keyword} a\n        b\nend\n"),
            );
        }
        for source in [
            "var = if a\n        b\n      else\n        c\n      end\n",
            "var =\n  if a\n    b\n  end\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn scope_exceptions_and_alignment_are_not_depth_indentation() {
        for source in [
            "class A; foo\n      def x\n      end\n        def y\n        end\nend\n",
            "module A; foo\n      def x\n      end\nend\n",
            "foo {\ndef x\nend }\n",
            "begin\n      foo\nrescue; end\n",
            "case x\n    when a,\n         b\n      c\n    else\n      d\nend\n",
            "case x\n    in [a,\n        b]\n      c\n    else\n      d\nend\n",
            // Else body is relative to the last when/in, not the else token.
            "case x\n  when a\n    b\nelse\n    c\nend\n",
            "case x\n  in a\n    b\nelse\n    c\nend\n",
            "foo\n  .bar do\n    x\n  end\n",
            "Foo.bar.\n  baz.\n  map do\n  x\nend\n",
            "x = (foo +\n        bar)\n",
            "if a\nthen b\nelse c\nend\n",
            "case x\nwhen 1\nthen y\nelse z\nend\n",
            "begin\nrescue\n  x\nensure\n  y\nend\n",
            "def x\nrescue\n  y\nensure\n  z\nend\n",
            "x = %w(\n      a\n b\n)\n",
            "__END__\n if x\ny\n end\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        for (before, after) in [
            (
                "while foo(\n  a, b\n)\nx\nend\n",
                "while foo(\n  a, b\n)\n  x\nend\n",
            ),
            (
                "until foo &&\n    b\nx\nend\n",
                "until foo &&\n    b\n  x\nend\n",
            ),
        ] {
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    #[test]
    fn pinned_access_modifiers_check_first_and_all_nonmodifier_members() {
        let before = "class A\n      private\n\n    def x\n    end\n\n      public\n    def y\n    end\nend\n";
        let found = offenses(before);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(2, 1), (4, 1), (8, 1)]
        );
        assert_correction(
            &IndentationWidth::default(),
            before,
            "class A\n  private\n\n  def x\n  end\n\n      public\n  def y\n  end\nend\n",
        );
    }

    fn assert_unchanged(source: &str) {
        assert!(offenses(source).is_empty(), "{source}");
        let found = correction_offenses(&IndentationWidth::default(), source);
        assert!(found.is_empty(), "{source}");
        let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
        assert_eq!(applied.bytes, source.as_bytes());
    }

    #[test]
    fn multiline_ternaries_are_continuations_not_bodies() {
        for source in [
            "x = a ? b :\n  c\n",
            "x = a ?\n  b :\n  c\n",
            "x = a ? b :\n        c\n",
            "def x\n  a ? b :\n    c\nend\n",
        ] {
            assert_unchanged(source);
        }
    }

    #[test]
    fn access_modifier_exemptions_require_macro_scope() {
        for source in [
            "module M\n  def x\n  end\nmodule_function\nend\n",
            "if x\nprivate\n  work\nend\n",
            "foo do\nprivate\n  work\nend\n",
            "unless x\nmodule_function\n  work\nend\n",
            "if x\n  work\nelse\nmodule_function\n  work\nend\n",
            "def x\n  Class.new do\nprivate\n    work\n  end\nend\n",
            "def x\n  ::Struct.new(:x) do\nmodule_function\n    work\n  end\nend\n",
        ] {
            assert_unchanged(source);
        }
        for (before, after, indentation) in [
            // Grouping/kwbegin checks the first expression, not the entire
            // statement list, even when that expression is a real modifier.
            (
                "begin\nprivate\n  work\nend\n",
                "begin\n  private\n  work\nend\n",
                0,
            ),
            ("(\nprivate\n  work\n)\n", "(\n  private\n  work\n)\n", 0),
            (
                "def x\nprivate\n  work\nend\n",
                "def x\n  private\n  work\nend\n",
                0,
            ),
            (
                "def x\nmodule_function\n  work\nend\n",
                "def x\n  module_function\n  work\nend\n",
                0,
            ),
            (
                "while x\nprivate\n  work\nend\n",
                "while x\n  private\n  work\nend\n",
                0,
            ),
            (
                "def x\n  foo do\nprivate\n    work\n  end\nend\n",
                "def x\n  foo do\n    private\n    work\n  end\nend\n",
                -2,
            ),
            (
                "if (\nprivate\n  work\n)\n  body\nend\n",
                "if (\n  private\n  work\n)\n  body\nend\n",
                0,
            ),
        ] {
            let found = offenses(before);
            assert_eq!(found.len(), 1, "{before}");
            let expected_line = if before.contains("foo do") { 3 } else { 2 };
            assert_eq!((found[0].line, found[0].col), (expected_line, 1));
            assert_eq!(
                found[0].message,
                format!("Use 2 (not {indentation}) spaces for indentation.")
            );
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    #[test]
    fn adjacent_definitions_require_a_receiverless_single_argument_call() {
        for source in [
            "private(def x\n  work\nend)\n",
            "public(foo(def x\n  work\nend))\n",
            "private(\ndef x\n  work\nend)\n",
            "obj.foo private def x\n  work\nend\n",
            "private def self.x\n  work\nend\n",
        ] {
            assert_unchanged(source);
        }
        for (before, after, indentation) in [
            (
                "obj.foo def x\n  work\nend\n",
                "obj.foo def x\n          work\nend\n",
                -6,
            ),
            (
                "obj&.foo def x\n  work\nend\n",
                "obj&.foo def x\n           work\nend\n",
                -7,
            ),
            (
                "foo(def x\n  work\nend, 1)\n",
                "foo(def x\n      work\nend, 1)\n",
                -2,
            ),
            (
                "private(def x\n    work\nend)\n",
                "private(def x\n  work\nend)\n",
                4,
            ),
        ] {
            let found = offenses(before);
            assert_eq!(found.len(), 1, "{before}");
            assert_eq!(
                (found[0].line, found[0].col),
                (2, if indentation > 0 { 1 } else { 3 })
            );
            assert_eq!(
                found[0].message,
                format!("Use 2 (not {indentation}) spaces for indentation.")
            );
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    #[test]
    fn utf8_bom_crlf_and_literals_keep_their_bytes() {
        for literal in [
            "\"a\n b\"",
            "'a\n b'",
            "%q(a\n b)",
            "%Q(a\n b)",
            "/a\n b/",
            "%r(a\n b)",
            "%w(a\n b)",
            "%W(a\n b)",
            "%i(a\n b)",
            "%I(a\n b)",
            "%x(a\n b)",
            ":\"a\n b\"",
        ] {
            let before = format!("def x\n   {literal}\nend\n");
            // Only the text of strings and commands stays.
            let string =
                literal.starts_with(['"', '\'']) || matches!(&literal[..2], "%q" | "%Q" | "%x");
            let shifted = if string {
                literal.to_owned()
            } else {
                literal.replace("\n ", "\n")
            };
            let after = format!("def x\n  {shifted}\nend\n");
            assert_correction(&IndentationWidth::default(), &before, &after);
        }
        let before = "\u{feff}module M日本語\r\n    def élève\r\n      \"é\"\r\n    end\r\nend\r\n__END__\r\n  raw\r\n";
        let after = "\u{feff}module M日本語\r\n  def élève\r\n    \"é\"\r\n  end\r\nend\r\n__END__\r\n  raw\r\n";
        assert_correction(&IndentationWidth::default(), before, after);
        assert!(offenses(after).is_empty());
        assert_correction(
            &IndentationWidth::default(),
            "def x\n    1\nend",
            "def x\n  1\nend",
        );
    }

    #[test]
    fn pinned_heredoc_and_block_comment_safety() {
        let before = "module Foo\nmodule Bar\n  SOMETHING = <<GOO\ntext\nmore text\nfoo\nGOO\n  def baz\n    do_something(\"#{x}\")\n  end\nend\nend\n";
        let after = "module Foo\n  module Bar\n    SOMETHING = <<GOO\ntext\nmore text\nfoo\nGOO\n    def baz\n      do_something(\"#{x}\")\n    end\n  end\nend\n";
        assert_correction(&IndentationWidth::default(), before, after);
        let before =
            "module Foo\nclass Bar\n=begin\ncomment\n=end\ndef baz\ndo_something\nend\nend\nend\n";
        assert_eq!(offenses(before).len(), 3);
        // The outer body cannot be shifted; the bodies inside wait for it.
        assert_correction(&IndentationWidth::default(), before, before);
    }

    #[test]
    fn directives_filter_highlights_and_entire_shifted_subtrees() {
        for prefix in ["rubocop", "rustocop"] {
            for target in [
                "Layout/IndentationWidth",
                "IndentationWidth",
                "Layout",
                "all",
            ] {
                let before = format!(
                    "# {prefix}:disable {target}\nif a\n x\nend\n# {prefix}:enable {target}\nif b\n y # {prefix}:disable {target}\nend\n# {prefix}:disable-next {target}\nif c\n z\nend\nif d\n w\nend\n"
                );
                let found = offenses(&before);
                assert_eq!(found.len(), 1, "{before}");
                assert_eq!((found[0].line, found[0].col), (14, 1));
                assert_correction(
                    &IndentationWidth::default(),
                    &before,
                    &before.replace("\n w\n", "\n  w\n"),
                );
            }
            let before = format!(
                "module A\nclass B\n  # {prefix}:disable Layout/IndentationWidth\n  def x\n  end\n  # {prefix}:enable Layout/IndentationWidth\nend\nend\n"
            );
            // As in RuboCop, the enabled offense shifts its whole subtree,
            // disabled lines included.
            let found = correction_offenses(&IndentationWidth::default(), &before);
            assert_eq!(found.len(), 1);
            assert!(found[0].correction.is_some(), "{before}");
            assert_correction(
                &IndentationWidth::default(),
                &before,
                &format!(
                    "module A\n  class B\n    # {prefix}:disable Layout/IndentationWidth\n    def x\n    end\n    # {prefix}:enable Layout/IndentationWidth\n  end\nend\n"
                ),
            );
        }
    }

    #[test]
    fn nested_and_wide_correction_work_selects_disjoint_spans() {
        // Stay within the shared AST-depth budget (two nodes per module).
        let nested = format!("{}x\n{}", "module A\n".repeat(30), "end\n".repeat(30));
        assert_eq!(
            correction_offenses(&IndentationWidth::default(), &nested).len(),
            30
        );
        assert_correction(
            &IndentationWidth::default(),
            "module A\nmodule A\nmodule A\nx\nend\nend\nend\n",
            "module A\n  module A\n  module A\n  x\n  end\n  end\nend\n",
        );
        let wide = "class A\n    def x\n    end\n    def y\n    end\nend\n".repeat(2000);
        let found = correction_offenses(&IndentationWidth::default(), &wide);
        assert_eq!(found.len(), 4000);
        let mut end = 0;
        for o in found {
            let fix = o.correction.unwrap();
            assert!(fix.range.start >= end);
            end = fix.range.end;
        }
    }

    #[test]
    fn bodies_in_interpolations_are_corrected() {
        for (before, after) in [
            (
                "x = %W(a#{if true\n1\nend})\n",
                "x = %W(a#{if true\n            1\nend})\n",
            ),
            (
                "x = \"#{if true\n 1\nend}\"\n",
                "x = \"#{if true\n         1\nend}\"\n",
            ),
        ] {
            assert_correction(&IndentationWidth::default(), before, after);
        }
        // A containing shift preserves both literal text and interpolation.
        let before = "class A\nclass B\n  X = \"a\n#{\nif true\n 1\nend\n}tail\"\nend\nend\n";
        let after = "class A\n  class B\n    X = \"a\n#{\nif true\n 1\nend\n}tail\"\n  end\nend\n";
        assert_correction(&IndentationWidth::default(), before, after);
    }

    #[test]
    fn negative_shifts_leave_less_indented_lines() {
        for (before, after) in [
            (
                "if true\n          if true\n  1\n  end\nend\n",
                "if true\n  if true\n  1\n  end\nend\n",
            ),
            (
                "class A\n      def x\n  end\nend\n",
                "class A\n  def x\n  end\nend\n",
            ),
            (
                "def f\n  \t x\n \trescue\n  \t y\nend\n",
                "def f\n  x\nrescue\n\t y\nend\n",
            ),
            (
                "if a\n  \t-> do\n  \t  1\n  \tend\nend\n",
                "if a\n  -> do\n \t  1\n \tend\nend\n",
            ),
        ] {
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    /// Complete shifts, positive shifts, and partial negative shifts whose
    /// skipped lines pair no keyword with a moved line stay corrected.
    #[test]
    fn warning_neutral_negative_shifts_stay_corrected() {
        for (before, after) in [
            (
                "if true\n          if true\n            1\n          end\nend\n",
                "if true\n  if true\n    1\n  end\nend\n",
            ),
            (
                "class A\n      def x\n      end\nend\n",
                "class A\n  def x\n  end\nend\n",
            ),
            (
                "def f\n      while x\n\n        y(1,\n          2)\n      end\nend\n",
                "def f\n  while x\n\n    y(1,\n      2)\n  end\nend\n",
            ),
            // Heredoc bodies are literal text, not skipped code lines.
            (
                "def f\n      x(<<~T)\nbody\nT\nend\n",
                "def f\n  x(<<~T)\nbody\nT\nend\n",
            ),
            // Only a plain statement stays; `if` and `end` both move.
            (
                "def f\n      if x\n  y\n      end\nend\n",
                "def f\n  if x\n  y\n  end\nend\n",
            ),
            // Ruby compares no block keywords.
            (
                "foo do\n      bar do\n  end\nend\n",
                "foo do\n  bar do\n  end\nend\n",
            ),
            // The skipped clause and its opener both stay.
            (
                "def x\n      a\n  rescue\n      b\nend\n",
                "def x\n  a\n  rescue\n  b\nend\n",
            ),
            (
                "begin\n      x\n  rescue\n      y\nend\n",
                "begin\n  x\n  rescue\n  y\nend\n",
            ),
            // A complete protected-body shift is not partial: like upstream
            // it moves the clause with the body (its warning is a known gap).
            (
                "def x\n      a\n    rescue\n      b\nend\n",
                "def x\n  a\nrescue\n  b\nend\n",
            ),
        ] {
            assert_correction(&IndentationWidth::default(), before, after);
        }
        for source in [
            "if true\n  if true\n    1\n  end\nend\n",
            "class A\n  def x\n  end\nend\n",
        ] {
            assert_unchanged(source);
        }
    }

    /// A positive shift inserts its spaces before the first line's body, and
    /// at the start of the others.
    #[test]
    fn tab_indented_bodies_are_shifted() {
        for (before, after) in [
            (
                "if true\n  \t  if x\n  \t    1\n  \t  end\nend\n",
                "if true\n  if x\n    1\n  end\nend\n",
            ),
            (
                "if true\r\n  \t  if x\r\n  \t    1\r\n  \t  end\r\nend\r\n",
                "if true\r\n  if x\r\n    1\r\n  end\r\nend\r\n",
            ),
            (
                "def f\n   \tx\n  \trescue\n   \ty\nend\n",
                "def f\n  x\n\trescue\n \ty\nend\n",
            ),
            ("if a\n\tb\nend\n", "if a\n\t b\nend\n"),
            (
                "if a\n\tif b\n\t\tc\n\tend\nend\n",
                "if a\n\t if b\n \t\tc\n \tend\nend\n",
            ),
        ] {
            assert_correction(&IndentationWidth::default(), before, after);
        }
    }

    #[test]
    fn pinned_mixed_tab_character_columns() {
        assert_correction(
            &IndentationWidth::default(),
            "class A\n  def x\n \t\tbar\n  end\nend\n",
            "class A\n  def x\n \t\t bar\n  end\nend\n",
        );
        assert!(offenses("if a\n \tx\nend\n").is_empty());
    }

    #[test]
    fn pinned_first_statement_not_consistency_or_continuation() {
        let found = offenses("if a\n   b\n     c\nelsif d\n e\nelse\n    f\nend\n");
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(2, 1), (5, 1), (7, 1)]
        );
        assert_eq!(found[0].message, "Use 2 (not 3) spaces for indentation.");
        assert!(found.iter().all(|o| o.correction.is_none()));
        assert!(
            found
                .iter()
                .all(|o| o.severity == crate::offense::Severity::Convention)
        );
        for source in [
            "",
            "if a then b else c end",
            "x if y",
            "x ? y : z",
            "foo(\n      bar,\n      baz\n)\n",
            "x = [\n        1,\n        2\n]\n",
            "x = {\n        k: 1\n}\n",
            "def x\n  foo(\n       1,\n       2)\n        another\nend\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn member_styles_of_other_cops() {
        let found = |cop: &IndentationWidth, source: &str| -> Vec<(u32, u32, String)> {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect()
        };
        let internal = IndentationWidth {
            indented_internal_methods: true,
            ..IndentationWidth::default()
        };
        let source = "class A
  def a; end

  private

  def b; end
end
";
        assert_eq!(
            found(&internal, source),
            [(
                6,
                3,
                "Use 2 (not 0) spaces for indented_internal_methods indentation.".to_owned()
            )]
        );
        assert_eq!(found(&IndentationWidth::default(), source), []);
        // In a block too.
        assert_eq!(
            found(
                &internal,
                "included do
  def a; end

  private

  def b; end
end
"
            )
            .len(),
            1
        );
        // An outdented leading modifier is not checked.
        let outdent = IndentationWidth {
            outdent_access_modifiers: true,
            ..IndentationWidth::default()
        };
        let source = "class A
private
  def b; end
end
";
        assert_eq!(found(&outdent, source), []);
        assert_eq!(found(&IndentationWidth::default(), source).len(), 1);
    }

    /// `other_offense_in_same_range?`: the bodies inside a shifted range only
    /// move in a later pass.
    #[test]
    fn nested_bodies_take_several_passes() {
        let before = "module Foo\nclass Bar\ndef baz\nfoo\nend\nend\nend\n";
        assert_correction(
            &IndentationWidth::default(),
            before,
            "module Foo\n  class Bar\n  def baz\n  foo\n  end\n  end\nend\n",
        );
        assert_eq!(
            crate::cops::testing::fix_until_stable(&IndentationWidth::default(), before),
            "module Foo\n  class Bar\n    def baz\n      foo\n    end\n  end\nend\n"
        );
    }
}
