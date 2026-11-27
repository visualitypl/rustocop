//! RuboCop's `TrailingComma` mixin, shared by `Style/TrailingCommaInArguments`,
//! `Style/TrailingCommaInArrayLiteral` and `Style/TrailingCommaInHashLiteral`:
//! a comma after the last item of a list, avoided or required by
//! `EnforcedStyleForMultiline`. A comma counts when only whitespace (no line
//! break, when an item is a heredoc) separates it from the last item, and
//! it is a code token in the main parse's punctuation cache.

use std::ops::Range;

use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{self, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

/// `EnforcedStyleForMultiline`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Style {
    #[default]
    NoComma,
    Comma,
    ConsistentComma,
    DiffComma,
}

impl Style {
    pub(super) const SETTING: Setting = Setting {
        name: "enforced_style_for_multiline",
        kind: settings::Kind::Choice(&["comma", "consistent_comma", "diff_comma", "no_comma"]),
    };

    /// The style that `values` set, else `current`.
    pub(super) fn read(values: &Values, current: Self) -> Self {
        match values.choice(Self::SETTING.name) {
            Some("comma") => Style::Comma,
            Some("consistent_comma") => Style::ConsistentComma,
            Some("diff_comma") => Style::DiffComma,
            Some(_) => Style::NoComma,
            None => current,
        }
    }

    /// `extra_avoid_comma_info`.
    fn extra(self) -> &'static str {
        match self {
            Style::Comma => ", unless each item is on its own line",
            Style::ConsistentComma => ", unless items are split onto multiple lines",
            Style::DiffComma => ", unless that item immediately precedes a newline",
            Style::NoComma => "",
        }
    }
}

/// What a list holds, for the messages.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Array,
    Hash,
    Arguments,
}

impl Kind {
    fn unit(self, article: &str) -> String {
        match self {
            Kind::Array => format!("item of {article} array"),
            Kind::Hash => format!("item of {article} hash"),
            Kind::Arguments => format!("parameter of {article} method call"),
        }
    }
}

/// A list as RuboCop's mixin sees it.
pub(super) struct List<'pr> {
    pub kind: Kind,
    /// `items`: the elements, pairs or arguments (a block pass included).
    pub items: Vec<Node<'pr>>,
    /// The parser node's range: from its start to its closing delimiter.
    pub node: Range<usize>,
    /// `node_end_location`: the closing delimiter, or the node's last byte.
    pub end: usize,
    /// Where the search for a comma ends.
    pub search_end: usize,
    /// For a method call: the line of its selector (else of its start).
    pub selector_line: Option<u32>,
}

pub(super) fn check(
    cop: &dyn Cop,
    style: Style,
    list: &List<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
) {
    let Some(last) = list.items.last() else {
        return;
    };
    match comma(list, last, cx, file) {
        Some(offset) => {
            if should_have_comma(style, list, file) {
                return;
            }
            let (line, col) = file.line_col(offset);
            let article = if matches!(list.kind, Kind::Array) {
                "an"
            } else {
                "a"
            };
            out.push(Offense {
                cop: cop.name(),
                severity: cop.severity(),
                message: format!(
                    "Avoid comma after the last {}{}.",
                    list.kind.unit(article),
                    style.extra()
                ),
                line,
                col,
                end_line: line,
                correction: cx.corrections_requested().then(|| Correction {
                    range: offset..offset + 1,
                    replacement: String::new(),
                }),
            });
        }
        None if should_have_comma(style, list, file) => {
            if last.as_block_argument_node().is_some() {
                return;
            }
            // `autocorrect_range`: the last item's last line.
            let loc = last.location();
            let bytes = &file.bytes[loc.start_offset()..loc.end_offset()];
            let from = bytes.iter().rposition(|&b| b == b'\n').unwrap_or(0);
            let start = loc.start_offset()
                + bytes[from..]
                    .iter()
                    .position(|&b| !super::is_ruby_whitespace(b))
                    .map_or(0, |i| from + i);
            let (line, col) = file.line_col(start);
            let end = loc.end_offset();
            out.push(Offense {
                cop: cop.name(),
                severity: cop.severity(),
                message: format!(
                    "Put a comma after the last {}.",
                    list.kind.unit("a multiline")
                ),
                line,
                col,
                end_line: file.last_line_of(loc),
                correction: cx.corrections_requested().then(|| Correction {
                    range: end..end,
                    replacement: ",".into(),
                }),
            });
        }
        None => {}
    }
}

/// `comma_offset`: the comma right after the last item.
fn comma(
    list: &List<'_>,
    last: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<usize> {
    let start = last.location().end_offset();
    let margin = file.bytes.get(start..list.search_end)?;
    // Probe only the gap following this final item, not its AST subtree or the
    // full source. Deferred heredoc text can occupy that gap: the token cache,
    // not this whitespace probe, decides code ownership. Clean lists stay lazy.
    let relative = margin.iter().position(|&b| !super::is_ruby_whitespace(b))?;
    if margin[relative] != b','
        || (list.items.iter().any(heredoc) && margin[..relative].contains(&b'\n'))
    {
        return None;
    }
    let offset = start + relative;
    let root = cx.ancestors().next_back()?;
    let tokens = file.punctuation(root);
    let first = tokens.partition_point(|token| token.offset < offset);
    tokens
        .get(first)
        .is_some_and(|token| token.offset == offset)
        .then_some(offset)
}

/// `should_have_comma?`
fn should_have_comma(style: Style, list: &List<'_>, file: &SourceFile) -> bool {
    match style {
        Style::NoComma => false,
        Style::Comma => multiline(list, file) && no_elements_on_same_line(list, file),
        Style::ConsistentComma => {
            multiline(list, file) && !method_name_and_arguments_on_same_line(list, file)
        }
        Style::DiffComma => multiline(list, file) && last_item_precedes_newline(list, file),
    }
}

/// `multiline?`, without `allowed_multiline_argument?`.
fn multiline(list: &List<'_>, file: &SourceFile) -> bool {
    let (first, last) = lines(file, &list.node);
    if first == last {
        return false;
    }
    // `allowed_multiline_argument?`
    let one = elements(list, file).len() == 1;
    !(one && !begins_its_line(file, list.end))
}

/// `elements`: a call's multi-line braceless hash argument counts as its
/// pairs.
fn elements(list: &List<'_>, file: &SourceFile) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for item in &list.items {
        if matches!(list.kind, Kind::Arguments)
            && let Some(hash) = item.as_keyword_hash_node()
        {
            let range = span(item);
            let (first, last) = lines(file, &range);
            if first != last {
                ranges.extend(hash.elements().iter().map(|pair| span(&pair)));
                continue;
            }
        }
        ranges.push(span(item));
    }
    ranges
}

/// `no_elements_on_same_line?`
fn no_elements_on_same_line(list: &List<'_>, file: &SourceFile) -> bool {
    let mut ranges = elements(list, file);
    ranges.push(list.end..list.end + 1);
    ranges
        .windows(2)
        .all(|pair| lines(file, &pair[0]).1 != file.line_of(pair[1].start))
}

/// `method_name_and_arguments_on_same_line?`
fn method_name_and_arguments_on_same_line(list: &List<'_>, file: &SourceFile) -> bool {
    let (Some(selector_line), Some(last)) = (list.selector_line, list.items.last()) else {
        return false;
    };
    let last_line = file.last_line_of(last.location());
    if file.line_of(list.end) != last_line {
        return false;
    }
    if last.as_hash_node().is_some() {
        return true;
    }
    selector_line == last_line
}

/// `last_item_precedes_newline?`: after the last item, an optional comma,
/// whitespace and an optional comment come before a line break.
fn last_item_precedes_newline(list: &List<'_>, file: &SourceFile) -> bool {
    let Some(last) = list.items.last() else {
        return false;
    };
    let rest = &file.bytes[last.location().end_offset()..list.node.end];
    let rest = rest.strip_prefix(b",").unwrap_or(rest);
    let space = rest
        .iter()
        .position(|&b| !super::is_ruby_whitespace(b))
        .unwrap_or(rest.len());
    if rest[..space].contains(&b'\n') {
        return true;
    }
    rest[space..].starts_with(b"#") && rest[space..].contains(&b'\n')
}

/// RuboCop's `heredoc?` on an item.
fn heredoc(node: &Node<'_>) -> bool {
    match node {
        Node::StringNode { .. } => node
            .as_string_node()
            .and_then(|n| n.opening_loc())
            .is_some_and(|o| o.as_slice().starts_with(b"<<")),
        Node::InterpolatedStringNode { .. } => node
            .as_interpolated_string_node()
            .and_then(|n| n.opening_loc())
            .is_some_and(|o| o.as_slice().starts_with(b"<<")),
        Node::XStringNode { .. } => node
            .as_x_string_node()
            .is_some_and(|n| n.opening_loc().as_slice().starts_with(b"<<")),
        Node::InterpolatedXStringNode { .. } => node
            .as_interpolated_x_string_node()
            .is_some_and(|n| n.opening_loc().as_slice().starts_with(b"<<")),
        // `heredoc_send?`, for a `send` (not `&.`, not a call with a block).
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            if call.is_safe_navigation()
                || call.block().is_some_and(|b| b.as_block_node().is_some())
            {
                return false;
            }
            let mut arguments: Vec<Node<'_>> = call
                .arguments()
                .map(|a| a.arguments().iter().collect())
                .unwrap_or_default();
            arguments.extend(call.block());
            match arguments.last() {
                Some(last) => heredoc(last),
                None => call.receiver().is_some_and(|r| heredoc(&r)),
            }
        }
        Node::AssocNode { .. } => heredoc(&node.as_assoc_node().unwrap().value()),
        Node::HashNode { .. } => node
            .as_hash_node()
            .and_then(|h| h.elements().iter().last())
            .is_some_and(|last| heredoc(&last)),
        Node::KeywordHashNode { .. } => node
            .as_keyword_hash_node()
            .and_then(|h| h.elements().iter().last())
            .is_some_and(|last| heredoc(&last)),
        _ => false,
    }
}

/// `Util.begins_its_line?`
fn begins_its_line(file: &SourceFile, offset: usize) -> bool {
    let start = file.line_start(file.line_of(offset));
    file.bytes[start..offset]
        .iter()
        .all(|&b| super::is_ruby_whitespace(b))
}

fn span(node: &Node<'_>) -> Range<usize> {
    node.location().start_offset()..node.location().end_offset()
}

/// The first and last lines of a range.
fn lines(file: &SourceFile, range: &Range<usize>) -> (u32, u32) {
    (
        file.line_of(range.start),
        file.line_of(range.end.saturating_sub(1).max(range.start)),
    )
}

#[cfg(test)]
mod tests {
    use crate::cops::{
        style::{TrailingCommaInArrayLiteral, TrailingCommaInHashLiteral},
        testing::correction_offenses,
    };

    #[test]
    fn fixed_ruby_34_binding_and_decoded_literal_shapes_are_unchanged() {
        let before = "def f(*, **); sink(*, **); end\nx = 1; sink([x:,], {x:,})\nxs.map { [_1,] }; xs.map { [it,] }\nsink([\"café#{x}\",], {a: <<~X,})\n, #{[1,]} #{ {a: x,} }\nX\nxs.map { |(a,b),| [a,b,] }\n";
        let mut found = correction_offenses(&TrailingCommaInArrayLiteral::default(), before);
        found.extend(correction_offenses(
            &TrailingCommaInHashLiteral::default(),
            before,
        ));
        assert_eq!(found.len(), 9);
        let applied = crate::corrections::apply(before.as_bytes(), &found).unwrap();
        let original = ruby_prism::parse(before.as_bytes());
        let corrected = ruby_prism::parse(&applied.bytes);
        assert_eq!(original.errors().count(), 0);
        assert_eq!(corrected.errors().count(), 0);
        use crate::cops::walk::{NodeVisitor, walk};
        #[derive(Default)]
        struct Shape(Vec<String>);
        impl<'pr> NodeVisitor<'pr> for Shape {
            fn enter(&mut self, node: ruby_prism::Node<'pr>) {
                self.0.push(format!("{:?}", std::mem::discriminant(&node)));
                if let Some(call) = node.as_call_node() {
                    self.0.push(format!("call:{:?}", call.name().as_slice()));
                }
                if let Some(read) = node.as_local_variable_read_node() {
                    self.0.push(format!(
                        "local:{:?}:{}",
                        read.name().as_slice(),
                        read.depth()
                    ));
                }
                if let Some(param) = node.as_required_parameter_node() {
                    self.0.push(format!("param:{:?}", param.name().as_slice()));
                }
                if let Some(string) = node.as_string_node() {
                    self.0.push(format!("string:{:?}", string.unescaped()));
                }
                if let Some(symbol) = node.as_symbol_node() {
                    self.0.push(format!("symbol:{:?}", symbol.unescaped()));
                }
            }
            fn leave(&mut self) {
                self.0.push("end".into());
            }
        }
        let mut before_shape = Shape::default();
        let mut after_shape = Shape::default();
        walk(&mut before_shape, &original.node());
        walk(&mut after_shape, &corrected.node());
        assert_eq!(before_shape.0, after_shape.0);
        let after = std::str::from_utf8(&applied.bytes).unwrap();
        assert!(after.contains("|(a,b),|"));
        assert!(after.contains("sink([x:], {x:})"));
        let probe = std::process::Command::new("ruby")
            .args(["-rprism", "-e", "exit"])
            .output();
        if !probe.is_ok_and(|out| out.status.success()) {
            eprintln!("Ruby Prism unavailable: explicit 3.4 shape comparison not executed");
            return;
        }
        let script = r#"require 'prism'
r = Prism.parse(ARGV[0], version: '3.4')
abort r.errors.inspect unless r.success?
w = ->(n) {
  info = [n.class.name]
  info << n.name if n.respond_to?(:name)
  info << n.depth if n.respond_to?(:depth)
  info << n.unescaped if n.respond_to?(:unescaped)
  info << n.compact_child_nodes.map { |c| w.call(c) }
  info
}
p w.call(r.value)
"#;
        let snapshots: Vec<_> = [before, after]
            .into_iter()
            .map(|source| {
                let out = std::process::Command::new("ruby")
                    .args(["-e", script, source])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
                out.stdout
            })
            .collect();
        assert_eq!(snapshots[0], snapshots[1]);
    }

    #[test]
    fn multiline_styles_require_and_avoid_commas_as_rubocop_does() {
        use super::Style;
        use crate::cops::{
            style::{TrailingCommaInArguments, TrailingCommaInHashLiteral},
            testing::assert_correction,
        };
        let array = |style| TrailingCommaInArrayLiteral { style };
        let found = |cop: &dyn crate::cops::Cop, source: &str| {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect::<Vec<_>>()
        };
        let put_array = "Put a comma after the last item of a multiline array.".to_string();
        // comma: each item on its own line.
        let comma = array(Style::Comma);
        assert_eq!(
            found(&comma, "[\n  1,\n  2\n]\n"),
            [(3, 3, put_array.clone())]
        );
        assert!(found(&comma, "[\n  1, 2\n]\n").is_empty());
        assert!(found(&comma, "[1, 2]\n").is_empty());
        assert_eq!(
            found(&comma, "[1, 2,]\n"),
            [(
                1,
                6,
                "Avoid comma after the last item of an array, unless each item is on its own line."
                    .into()
            )]
        );
        assert_correction(&comma, "[\n  1,\n  2\n]\n", "[\n  1,\n  2,\n]\n");
        // consistent_comma: any multi-line list.
        let consistent = array(Style::ConsistentComma);
        assert_eq!(
            found(&consistent, "[\n  1, 2\n]\n"),
            [(2, 6, put_array.clone())]
        );
        assert_eq!(
            found(&consistent, "[1, 2,]\n"),
            [(
                1,
                6,
                "Avoid comma after the last item of an array, unless items are split onto \
                 multiple lines."
                    .into()
            )]
        );
        // A single item that ends where the bracket is.
        assert!(found(&consistent, "[foo(\n  1\n)]\n").is_empty());
        // diff_comma: the last item precedes a line break.
        let diff = array(Style::DiffComma);
        assert_eq!(found(&diff, "[\n  1, 2 # two\n]\n"), [(2, 6, put_array)]);
        assert!(found(&diff, "[\n  1, 2]\n").is_empty());
        assert_eq!(
            found(&diff, "[\n  1, 2,]\n"),
            [(
                2,
                7,
                "Avoid comma after the last item of an array, unless that item immediately \
                 precedes a newline."
                    .into()
            )]
        );
        // Hashes and arguments.
        let hash = TrailingCommaInHashLiteral {
            style: Style::Comma,
        };
        assert_eq!(
            found(&hash, "{\n  a: 1,\n  b: 2\n}\n"),
            [(
                3,
                3,
                "Put a comma after the last item of a multiline hash.".into()
            )]
        );
        let arguments = TrailingCommaInArguments {
            style: Style::ConsistentComma,
        };
        let put_call =
            "Put a comma after the last parameter of a multiline method call.".to_string();
        assert_eq!(
            found(&arguments, "foo(\n  1, 2\n)\n"),
            [(2, 6, put_call.clone())]
        );
        assert_eq!(
            found(&arguments, "foo(1,\n    2)\n"),
            [(2, 5, put_call.clone())]
        );
        assert!(found(&arguments, "foo(1, 2)\n").is_empty());
        assert!(found(&arguments, "foo(a, {\n  b: 1\n})\n").is_empty());
        assert!(found(&arguments, "foo(\n  a,\n  &b\n)\n").is_empty());
        assert_eq!(found(&arguments, "foo[\n  1\n]\n"), [(2, 3, put_call)]);
        assert_correction(
            &arguments,
            "foo(\n  a: 1,\n  b: 2\n)\n",
            "foo(\n  a: 1,\n  b: 2,\n)\n",
        );
        // A heredoc item keeps the comma search on its line.
        assert_correction(
            &arguments,
            "foo(\n  <<~X\n    text\n  X\n)\n",
            "foo(\n  <<~X,\n    text\n  X\n)\n",
        );
    }
}
