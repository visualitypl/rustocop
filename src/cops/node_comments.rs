//! The comments that belong to each node: RuboCop's `ast_with_comments`,
//! a port of parser's `Source::Comment::Associator` (MIT; Copyright (c)
//! 2013-2024 parser project contributors, Copyright (c) 2013-2016
//! Catherine/whitequark; MIT terms in LICENSE).

use std::{collections::HashMap, ops::Range, sync::LazyLock};

use ruby_prism::Node;

use crate::{
    cops::{
        ast,
        walk::{NodeVisitor, walk},
    },
    source::{Fact, SourceFile},
};

// Parser::Source::Comment::Associator::MAGIC_COMMENT_RE, with its paired
// Emacs marker backreference expanded into alternatives (Rust has no backrefs).
static MAGIC_COMMENT: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(
        r"(?m-u)^#\s*(?:-\*-\s*(?:frozen_string_literal|warn_indent|warn_past_scope):.*-\*-|(?:frozen_string_literal|warn_indent|warn_past_scope):.*)$",
    )
    .expect("fixed Parser magic comment pattern")
});
// Parser::Source::Buffer::ENCODING_RE: the leading whitespace/# boundary,
// optional whitespace around the separator and nonempty encoding are material.
static ENCODING_COMMENT: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(
        r"(?-u)[\s#](en)?coding\s*[:=]\s*(utf8-mac|[A-Za-z0-9_-]+?(-unix|-dos|-mac)|[A-Za-z0-9_-]+)",
    )
    .expect("fixed Parser encoding comment pattern")
});

/// Comments by the byte range of the node they belong to.
type Owners = HashMap<(usize, usize), Vec<Range<usize>>>;

static OWNERS: Fact<Owners> = Fact::new();

/// `ast_with_comments[node]`: the comments before a node that no earlier node
/// has, those inside it that none of its children has, and those on its last
/// line. `node` is a `StatementsNode` for a `begin` of several statements.
pub(crate) fn comments_of<'f>(
    root: &Node<'_>,
    node: &Node<'_>,
    file: &'f SourceFile,
) -> &'f [Range<usize>] {
    let loc = node.location();
    OWNERS
        .get(file, || associate(root, file))
        .get(&(loc.start_offset(), loc.end_offset()))
        .map_or(&[], Vec::as_slice)
}

/// RuboCop's `range_with_comments`.
pub(crate) fn range_with_comments(
    root: &Node<'_>,
    node: &Node<'_>,
    file: &SourceFile,
) -> Range<usize> {
    let loc = node.location();
    comments_of(root, node, file)
        .iter()
        .fold(loc.start_offset()..loc.end_offset(), |all, comment| {
            all.start.min(comment.start)..all.end.max(comment.end)
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A node of parser's tree.
    Node,
    /// A `begin` of parser's tree, which takes no comments before it.
    Begin,
    /// Not a node of parser's tree.
    Transparent,
}

struct Entry {
    range: Range<usize>,
    kind: Kind,
    children: Vec<usize>,
}

/// An open Prism node and where its children go.
struct Frame {
    entry: usize,
    /// The `send` of a call with a literal block.
    send: Option<usize>,
    /// The `args` of a method.
    args: Option<usize>,
    /// Its statements are not a node of their own.
    owns_statements: bool,
}

#[derive(Default)]
struct Tree {
    entries: Vec<Entry>,
    stack: Vec<Frame>,
}

impl Tree {
    fn add(&mut self, parent: Option<usize>, range: Range<usize>, kind: Kind) -> usize {
        let id = self.entries.len();
        self.entries.push(Entry {
            range,
            kind,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.entries[parent].children.push(id);
        }
        id
    }
}

impl<'pr> NodeVisitor<'pr> for Tree {
    fn enter(&mut self, node: Node<'pr>) {
        let loc = node.location();
        let start = loc.start_offset();
        let mut range = start..loc.end_offset();
        let frame = self.stack.last();
        let parent = frame.map(|f| match node {
            Node::BlockNode { .. } => f.entry,
            Node::ParametersNode { .. } => f.args.unwrap_or(f.entry),
            _ => f.send.unwrap_or(f.entry),
        });
        let kind = match node {
            Node::ProgramNode { .. }
            | Node::ArgumentsNode { .. }
            | Node::BlockNode { .. }
            | Node::ElseNode { .. }
            | Node::EnsureNode { .. } => Kind::Transparent,
            Node::StatementsNode { .. } => {
                let several = node.as_statements_node().unwrap().body().len() > 1;
                if several && !frame.is_some_and(|f| f.owns_statements) {
                    Kind::Begin
                } else {
                    Kind::Transparent
                }
            }
            Node::ParametersNode { .. } if frame.is_some_and(|f| f.args.is_some()) => {
                Kind::Transparent
            }
            Node::ParenthesesNode { .. } | Node::EmbeddedStatementsNode { .. } => Kind::Begin,
            _ => Kind::Node,
        };
        let mut owns_statements = kind == Kind::Begin && node.as_statements_node().is_none();
        let begin = node.as_begin_node();
        if let Some(begin) = &begin {
            let clauses = begin.rescue_clause().is_some() || begin.ensure_clause().is_some();
            owns_statements = !clauses;
            if begin.begin_keyword_loc().is_none() {
                // Prism's range of an `ensure` reaches the `end` of the
                // definition around it.
                range.end = body_end(begin).unwrap_or(range.end);
            }
        }
        let entry = self.add(parent, range.clone(), kind);
        let send = ast::has_literal_block(&node)
            .then(|| ast::send_end(&node))
            .flatten()
            .map(|end| self.add(Some(entry), start..end, Kind::Node));
        if let Some(lambda) = node.as_lambda_node() {
            let operator = lambda.operator_loc();
            self.add(
                Some(entry),
                operator.start_offset()..operator.end_offset(),
                Kind::Node,
            );
        }
        let args = match &node {
            Node::DefNode { .. } => {
                let def = node.as_def_node().unwrap();
                match (def.lparen_loc(), def.rparen_loc()) {
                    (Some(open), Some(close)) => Some(self.add(
                        Some(entry),
                        open.start_offset()..close.end_offset(),
                        Kind::Node,
                    )),
                    _ => None,
                }
            }
            Node::BlockParametersNode { .. } => Some(entry),
            _ => None,
        };
        self.stack.push(Frame {
            entry,
            send,
            args,
            owns_statements,
        });
    }

    fn leave(&mut self) {
        self.stack.pop();
    }
}

/// The end of the last statement or clause of an implicit `begin`.
fn body_end(begin: &ruby_prism::BeginNode<'_>) -> Option<usize> {
    let end = |statements: Option<ruby_prism::StatementsNode<'_>>,
               keyword: ruby_prism::Location<'_>| {
        statements.map_or(keyword.end_offset(), |s| s.location().end_offset())
    };
    if let Some(ensure) = begin.ensure_clause() {
        return Some(end(ensure.statements(), ensure.ensure_keyword_loc()));
    }
    if let Some(other) = begin.else_clause() {
        return Some(end(other.statements(), other.else_keyword_loc()));
    }
    Some(begin.rescue_clause()?.location().end_offset())
}

fn associate(root: &Node<'_>, file: &SourceFile) -> Owners {
    let mut owners = Owners::new();
    let comments = file.comments();
    if comments.is_empty() {
        return owners;
    }
    let mut tree = Tree::default();
    walk(&mut tree, root);
    let mut entries = tree.entries;
    for id in 0..entries.len() {
        let mut children = std::mem::take(&mut entries[id].children);
        children.sort_by_key(|child| entries[*child].range.start);
        entries[id].children = children;
    }
    let mut cursor = 0;
    // `advance_through_directives`: a shebang, magic and encoding comment.
    let directives: [fn(&[u8]) -> bool; 3] = [
        |text| text.starts_with(b"#!"),
        |text| MAGIC_COMMENT.is_match(text),
        |text| ENCODING_COMMENT.is_match(text),
    ];
    for directive in directives {
        if comments
            .get(cursor)
            .is_some_and(|c| directive(&file.bytes[c.clone()]))
        {
            cursor += 1;
        }
    }
    let mut pending = vec![(0, false)];
    while let Some((id, leaving)) = pending.pop() {
        let Entry {
            range,
            kind,
            children,
        } = &entries[id];
        if *kind == Kind::Node || *kind == Kind::Begin && leaving {
            let last_line = file.line_of(range.end.saturating_sub(1).max(range.start));
            while let Some(comment) = comments.get(cursor) {
                let belongs = if leaving {
                    comment.end <= range.end || file.line_of(comment.start) == last_line
                } else {
                    comment.end <= range.start
                };
                if !belongs {
                    break;
                }
                owners
                    .entry((range.start, range.end))
                    .or_default()
                    .push(comment.clone());
                cursor += 1;
            }
        }
        if !leaving {
            pending.push((id, true));
            pending.extend(children.iter().rev().map(|child| (*child, false)));
        }
    }
    owners
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The comments of each call or `begin` of the source, by its first word.
    fn owners(source: &str) -> Vec<(String, String)> {
        let file = SourceFile::new("t.rb".into(), source.into());
        let parsed = ruby_prism::parse(&file.bytes);
        assert!(parsed.errors().next().is_none(), "{source}");
        file.record_comments(&parsed);
        let mut found: Vec<_> = associate(&parsed.node(), &file)
            .into_iter()
            .flat_map(|((start, end), comments)| {
                let node = source[start..end].replace('\n', ";");
                let text = |c: Range<usize>| source[c].to_owned();
                comments
                    .into_iter()
                    .map(move |c| (node.clone(), text(c)))
                    .collect::<Vec<_>>()
            })
            .collect();
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    fn owned(source: &str) -> Vec<String> {
        owners(source).into_iter().map(|(node, _)| node).collect()
    }

    #[test]
    fn comments_belong_to_the_nodes_parser_gives_them() {
        // Values of `Parser::Source::Comment.associate_by_identity`.
        for (source, nodes) in [
            ("# 1\nfoo # 2\n# 3\nbar\n", &["foo", "foo", "bar"][..]),
            (
                "if a # 1\n  # 2\n  b # 3\n  # 4\nend # 5\n",
                &[
                    "a",
                    "b",
                    "b",
                    "if a # 1;  # 2;  b # 3;  # 4;end",
                    "if a # 1;  # 2;  b # 3;  # 4;end",
                ],
            ),
            ("if a\n  b\n# 1\nelse\n  c\nend\n", &["c"]),
            (
                "if a\n  # 1\n  b\n  c # 2\n  # 3\nend\n",
                &["b", "c", "if a;  # 1;  b;  c # 2;  # 3;end"],
            ),
            (
                "foo do # 1\n  bar\nend # 2\n",
                &["foo", "foo do # 1;  bar;end"],
            ),
            ("foo do |x| # 1\n  bar\nend\n", &["foo"]),
            ("def foo() # 1\n  bar\nend\n", &["()"]),
            (
                "def foo\n  a\nensure\n  b\n  # 1\nend\n",
                &["def foo;  a;ensure;  b;  # 1;end"],
            ),
            (
                "#!ruby\n# frozen_string_literal: true\n# encoding: utf-8\n# 1\nfoo\n",
                &["foo"],
            ),
        ] {
            assert_eq!(owned(source), nodes, "{source}");
        }
    }
}
