//! `Performance/RegexpMatch`: a condition that matches with `=~`, `!~`,
//! `match` or `Regexp#===` and never reads the `MatchData` is `match?`.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::one_str;
use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::{is_basic_literal, is_str},
        lint::has_named_captures,
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct RegexpMatch;

impl Cop for RegexpMatch {
    fn name(&self) -> &'static str {
        "Performance/RegexpMatch"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    /// Upstream's `autocorrect_incompatible_with [ConstantRegexp]`: RuboCop's
    /// Team keeps the corrections of the cop registered first, ConstantRegexp.
    fn autocorrect_deferred_to(&self) -> &'static [&'static str] {
        &["Performance/ConstantRegexp"]
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::IfNode { .. } | Node::UnlessNode { .. } | Node::CaseNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `on_if`: the condition; `on_case` without a subject: each `when`
        // condition. A `case … in` guard is an `if_guard`, not an `if`.
        let conditions: Vec<Node<'pr>> = match node {
            Node::IfNode { .. } | Node::UnlessNode { .. } => {
                if cx
                    .parent()
                    .and_then(|p| p.as_in_node())
                    .is_some_and(|clause| same(&clause.pattern(), node))
                {
                    return;
                }
                let predicate = match node.as_if_node() {
                    Some(n) => n.predicate(),
                    None => node.as_unless_node().unwrap().predicate(),
                };
                vec![predicate]
            }
            _ => {
                let Some(case) = node.as_case_node() else {
                    return;
                };
                if case.predicate().is_some() {
                    return;
                }
                case.conditions()
                    .iter()
                    .filter_map(|w| w.as_when_node())
                    .flat_map(|w| w.conditions().iter().collect::<Vec<_>>())
                    .collect()
            }
        };
        let ancestors: Vec<&Node<'pr>> = std::iter::once(node).chain(cx.ancestors()).collect();
        for condition in &conditions {
            self.check_condition(condition, node, &ancestors, cx, file, out);
        }
    }
}

impl RegexpMatch {
    fn check_condition<'pr>(
        &self,
        condition: &Node<'pr>,
        parent: &Node<'pr>,
        ancestors: &[&Node<'pr>],
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(kind) = match_node(condition, file, false) else {
            return;
        };
        if let Kind::Raises = kind {
            return;
        }
        if last_match_used(condition, parent, ancestors, file) {
            return;
        }
        let call = condition.as_call_node().unwrap();
        let Some(selector) = call.message_loc() else {
            return;
        };
        let negation = if call.name().as_slice() == b"!~" {
            "!"
        } else {
            ""
        };
        let message = format!(
            "Use `{negation}match?` instead of `{}` when `MatchData` is not used.",
            file.reference_source(selector.as_slice())
        );
        let correction = cx
            .corrections_requested()
            .then(|| correction(&call, &kind, file))
            .flatten();
        let range = condition.location();
        let (line, col) = file.line_col(range.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(
                range
                    .end_offset()
                    .saturating_sub(1)
                    .max(range.start_offset()),
            ),
            message,
            correction,
        });
    }
}

/// Which of `MATCH_NODE_PATTERN`'s alternatives a node is.
enum Kind {
    /// `#match_method?` or `#match_with_int_arg_method?`: `match` becomes
    /// `match?`.
    Method,
    /// `#match_operator?` (`=~`, `!~`) or `#match_threequals?` (`===`).
    Operator,
    /// `#match_with_lvasgn?`: `/re/ =~ x`, without named captures.
    Lvasgn,
    /// `#match_with_lvasgn?` raises: rubocop-ast's `to_regexp` knows no
    /// `e` or `s` option.
    Raises,
}

fn same(a: &Node<'_>, b: &Node<'_>) -> bool {
    a.location().start_offset() == b.location().start_offset()
        && a.location().end_offset() == b.location().end_offset()
}

/// `{regexp str sym}`.
fn literal(node: &Node<'_>, file: &SourceFile) -> bool {
    is_regexp(node)
        || is_str(node, file)
        || node.as_symbol_node().is_some() && is_basic_literal(node, file)
}

fn is_regexp(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::RegularExpressionNode { .. } | Node::InterpolatedRegularExpressionNode { .. }
    )
}

/// `MATCH_NODE_PATTERN`. A call with a literal block is a `block` node, no
/// match, but `search_match_nodes` (`in_search`) finds the send in it.
fn match_node(node: &Node<'_>, file: &SourceFile, in_search: bool) -> Option<Kind> {
    let call = node.as_call_node()?;
    // A `csend` matches none.
    if call.is_safe_navigation()
        || !in_search && call.block().is_some_and(|b| b.as_block_node().is_some())
    {
        return None;
    }
    let receiver = call.receiver();
    let arguments = ast::call_arguments(&call);
    match (call.name().as_slice(), &arguments[..]) {
        // `(send _recv :match {regexp str sym})`, `(send {regexp str sym}
        // :match _)`.
        (b"match", [argument])
            if literal(argument, file) || receiver.as_ref().is_some_and(|r| literal(r, file)) =>
        {
            Some(Kind::Method)
        }
        // `(send _recv :match _ (int ...))`.
        (b"match", [_, index])
            if matches!(
                index,
                Node::IntegerNode { .. } | Node::SourceLineNode { .. }
            ) || ast::negated_numeric_literal(index)
                .is_some_and(|n| n.as_integer_node().is_some()) =>
        {
            Some(Kind::Method)
        }
        // A static regexp left of `=~` makes a `match_with_lvasgn`, which
        // counts without named captures.
        (b"=~", [_])
            if call.call_operator_loc().is_none()
                && receiver
                    .as_ref()
                    .is_some_and(|r| r.as_regular_expression_node().is_some()) =>
        {
            let regexp = receiver.unwrap();
            let regexp = regexp.as_regular_expression_node().unwrap();
            if regexp.closing_loc().as_slice()[1..]
                .iter()
                .any(|o| !matches!(o, b'x' | b'i' | b'm' | b'n' | b'u' | b'o'))
            {
                return Some(Kind::Raises);
            }
            (!has_named_captures(regexp.content_loc().as_slice(), regexp.is_extended()))
                .then_some(Kind::Lvasgn)
        }
        // `(send !nil? {:=~ :!~} !nil?)`.
        (b"=~" | b"!~", [_]) if receiver.is_some() => Some(Kind::Operator),
        // `(send (regexp (str _) {(regopt) (regopt _)}) :=== !nil?)`.
        (b"===", [_])
            if receiver
                .as_ref()
                .and_then(|r| r.as_regular_expression_node())
                .is_some_and(|r| one_str(&r) && options(&r) <= 1) =>
        {
            Some(Kind::Operator)
        }
        _ => None,
    }
}

/// The regexp's distinct option letters: the translator's `regopt` has
/// each once.
fn options(regexp: &ruby_prism::RegularExpressionNode<'_>) -> usize {
    let mut letters = regexp.closing_loc().as_slice()[1..].to_vec();
    letters.sort_unstable();
    letters.dedup();
    letters.len()
}

/// The correction: `match` becomes `match?`; for an operator, `recv
/// .match?(arg)` (or `arg.match?(recv)`, or `recv&.match?(arg)`, by which
/// side is a literal that implements `match?`), with `!` for `!~`.
fn correction(
    call: &ruby_prism::CallNode<'_>,
    kind: &Kind,
    file: &SourceFile,
) -> Option<Correction> {
    let selector = call.message_loc()?;
    if let Kind::Method = kind {
        return Some(Correction {
            range: selector.start_offset()..selector.end_offset(),
            replacement: "match?".to_owned(),
        });
    }
    let receiver = call.receiver()?;
    let [argument] = &ast::call_arguments(call)[..] else {
        return None;
    };
    let span = |n: &Node<'_>| n.location().start_offset()..n.location().end_offset();
    let text = |r: std::ops::Range<usize>| std::str::from_utf8(&file.bytes[r]).ok();
    let (recv, arg) = (span(&receiver), span(argument));
    let operator = recv.end..arg.start;
    // `TYPES_IMPLEMENTING_MATCH`: `const`, `regexp`, `str`, `sym`.
    let implements = |n: &Node<'_>| {
        matches!(
            n,
            Node::ConstantReadNode { .. }
                | Node::ConstantPathNode { .. }
                | Node::SourceEncodingNode { .. }
        ) || literal(n, file)
    };
    let mut edits = Vec::new();
    if implements(&receiver) {
        edits.push((operator.clone(), ".match?(".to_owned()));
    } else if implements(argument) {
        edits.push((operator.clone(), ".match?(".to_owned()));
        edits.push((recv.clone(), text(arg.clone())?.to_owned()));
        edits.push((arg.clone(), text(recv.clone())?.to_owned()));
    } else {
        edits.push((operator.clone(), "&.match?(".to_owned()));
    }
    if !file.bytes[operator].ends_with(b"(") {
        edits.push((arg.end..arg.end, ")".to_owned()));
    }
    if matches!(kind, Kind::Operator) && call.name().as_slice() == b"!~" {
        edits.push((recv.start..recv.start, "!".to_owned()));
    }
    Correction::from_edits(&file.bytes, edits)
}

/// The scope root of a node: its nearest `def`, `defs`, `class` or
/// `module`, by position.
type Scope = Option<(usize, usize)>;

fn is_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::DefNode { .. } | Node::ClassNode { .. } | Node::ModuleNode { .. }
    )
}

/// The node's begin, or for the condition of a modifier `if`/`unless` its
/// body's (`match_node.parent.if_branch`).
fn search_begin(node: &Node<'_>, parent: Option<&Node<'_>>) -> usize {
    let body = match parent {
        Some(Node::IfNode { .. }) => {
            let n = parent.unwrap().as_if_node().unwrap();
            let modifier = n.if_keyword_loc().is_some_and(|k| k.as_slice() == b"if")
                && n.end_keyword_loc().is_none();
            (modifier && same(&n.predicate(), node))
                .then(|| n.statements())
                .flatten()
        }
        Some(Node::UnlessNode { .. }) => {
            let n = parent.unwrap().as_unless_node().unwrap();
            (n.end_keyword_loc().is_none() && same(&n.predicate(), node))
                .then(|| n.statements())
                .flatten()
        }
        _ => None,
    };
    body.map_or(node.location().start_offset(), |b| {
        b.location().start_offset()
    })
}

/// `last_match_used?`: between the condition and the next match in the same
/// scope (inclusive), the scope reads `Regexp.last_match`, `$~`, `$1`, ….
fn last_match_used(
    condition: &Node<'_>,
    parent: &Node<'_>,
    ancestors: &[&Node<'_>],
    file: &SourceFile,
) -> bool {
    let scope_root = ancestors.iter().find(|a| is_scope(a));
    let scope: Scope = scope_root.map(|n| (n.location().start_offset(), n.location().end_offset()));
    let body = match scope_root {
        Some(root) => {
            let body = match root {
                Node::DefNode { .. } => root.as_def_node().unwrap().body(),
                Node::ClassNode { .. } => root.as_class_node().unwrap().body(),
                _ => root.as_module_node().unwrap().body(),
            };
            // A condition outside the scope's body (a default argument, a
            // superclass): RuboCop searches `nil` and raises.
            let Some(body) = body else {
                return true;
            };
            body
        }
        None => match ancestors.last() {
            Some(root) => root.as_program_node().unwrap().as_node(),
            None => return true,
        },
    };
    let begin = search_begin(condition, Some(parent));
    let mut scan = Scan {
        file,
        scopes: vec![scope],
        ancestors: Vec::new(),
        matches: Vec::new(),
        unless_marks: Vec::new(),
        references: Vec::new(),
    };
    walk(&mut scan, &body);
    // `search_match_nodes(body).find`: where RuboCop raises on the way, the
    // offense is lost.
    let mut next = usize::MAX;
    for entry in &scan.matches {
        match *entry {
            Entry::Raises => return true,
            Entry::Match {
                search,
                start,
                scope: s,
            } if search > begin && s == scope => {
                next = start;
                break;
            }
            Entry::Match { .. } => {}
        }
    }
    scan.references
        .iter()
        .any(|&(start, s)| (begin..=next).contains(&start) && s == scope)
}

/// A node `search_match_nodes` tests, in RuboCop's search order.
enum Entry {
    /// A match node: its search begin, begin and scope.
    Match {
        search: usize,
        start: usize,
        scope: Scope,
    },
    /// A node on which RuboCop raises: an unknown regexp option, or the
    /// file's only statement (`modifier_form?` of a node without parent).
    Raises,
}

struct Scan<'a, 'pr> {
    file: &'a SourceFile,
    /// The scope of each open node, the innermost last.
    scopes: Vec<Scope>,
    ancestors: Vec<Node<'pr>>,
    /// Match nodes in RuboCop's pre-order.
    matches: Vec<Entry>,
    /// For each open `unless … else`: where the entries of its body and of
    /// its `else` start. RuboCop's AST has the `else` branch first, `(if
    /// cond else_body body)`.
    unless_marks: Vec<(usize, Option<usize>)>,
    /// `last_matches`: their begin and scope.
    references: Vec<(usize, Scope)>,
}

/// `node` is the body (`Some(false)`) or `else` (`Some(true)`) of an
/// `unless` with both.
fn unless_branch(node: &Node<'_>, parent: Option<&Node<'_>>) -> Option<bool> {
    let unless = parent?.as_unless_node()?;
    let (statements, else_clause) = (unless.statements()?, unless.else_clause()?);
    if same(&statements.as_node(), node) {
        Some(false)
    } else {
        same(&else_clause.as_node(), node).then_some(true)
    }
}

impl<'pr> NodeVisitor<'pr> for Scan<'_, 'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        let scope = *self.scopes.last().unwrap();
        match unless_branch(&node, self.ancestors.last()) {
            Some(false) => self.unless_marks.push((self.matches.len(), None)),
            Some(true) => {
                if let Some(mark) = self.unless_marks.last_mut() {
                    mark.1 = Some(self.matches.len());
                }
            }
            None => {}
        }
        if let Some(kind) = match_node(&node, self.file, true) {
            let literal_block = ast::has_literal_block(&node);
            let root = matches!(
                self.ancestors.as_slice(),
                [Node::ProgramNode { .. }, statements] if statements.as_statements_node().is_some_and(|s| s.body().len() == 1)
            );
            self.matches.push(match kind {
                Kind::Raises => Entry::Raises,
                _ if root && !literal_block => Entry::Raises,
                _ => Entry::Match {
                    // A literal block is the send's parent, not a modifier.
                    search: if literal_block {
                        node.location().start_offset()
                    } else {
                        search_begin(&node, self.ancestors.last())
                    },
                    start: node.location().start_offset(),
                    scope,
                },
            });
        }
        if last_match(&node) {
            self.references
                .push((node.location().start_offset(), scope));
        }
        self.scopes.push(if is_scope(&node) {
            Some((node.location().start_offset(), node.location().end_offset()))
        } else {
            scope
        });
        self.ancestors.push(node);
    }

    fn leave(&mut self) {
        self.scopes.pop();
        let node = self.ancestors.pop().unwrap();
        // Leaving an `unless`'s `else`: its entries go before the body's.
        if unless_branch(&node, self.ancestors.last()) == Some(true)
            && let Some((body, Some(else_start))) = self.unless_marks.pop()
        {
            self.matches[body..].rotate_left(else_start - body);
        }
    }
}

/// `last_matches`: `Regexp.last_match` (with or without an argument),
/// `$&` and the like, `$1` and the like, and `$~` or its English names.
fn last_match(node: &Node<'_>) -> bool {
    match node {
        Node::BackReferenceReadNode { .. } | Node::NumberedReferenceReadNode { .. } => true,
        Node::GlobalVariableReadNode { .. } => matches!(
            node.as_global_variable_read_node()
                .unwrap()
                .name()
                .as_slice(),
            b"$~"
                | b"$MATCH"
                | b"$PREMATCH"
                | b"$POSTMATCH"
                | b"$LAST_PAREN_MATCH"
                | b"$LAST_MATCH_INFO"
        ),
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            call.name().as_slice() == b"last_match"
                && !call.is_safe_navigation()
                && ast::call_arguments(&call).len() <= 1
                && call.receiver().is_some_and(|r| match &r {
                    Node::ConstantReadNode { .. } => {
                        r.as_constant_read_node().unwrap().name().as_slice() == b"Regexp"
                    }
                    Node::ConstantPathNode { .. } => {
                        let path = r.as_constant_path_node().unwrap();
                        path.parent().is_none()
                            && path.name().is_some_and(|n| n.as_slice() == b"Regexp")
                    }
                    _ => false,
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
