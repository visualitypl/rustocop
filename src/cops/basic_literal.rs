//! The `str`/`dstr`, `sym`/`dsym` and `xstr` shapes of RuboCop's AST for
//! Prism's string, symbol and backtick literals. Prism's static value is not
//! enough: the adapter can emit zero/multiple str children. This mirrors its
//! child emission, never parses or decodes candidates.
use ruby_prism::Node;

use crate::{cops::ast, source::SourceFile};

pub(crate) fn is_basic_literal(node: &Node<'_>, file: &SourceFile) -> bool {
    if let Some(string) = node.as_string_node() {
        let opening = string.opening_loc();
        let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
        // Delimiter-less word-array elements are emitted as str children;
        // character literals bypass composition entirely.
        return opening.is_empty() || opening == b"?" || string_children(node, file) == 1;
    }
    if node.as_interpolated_string_node().is_some() {
        return string_children(node, file) == 1;
    }
    if let Some(symbol) = node.as_symbol_node() {
        let Some(closing) = symbol.closing_loc() else {
            return true; // bare symbols and percent-symbol-array elements
        };
        if closing.as_slice().ends_with(b":") {
            return true; // pair_quoted bypasses ordinary symbol composition
        }
        let raw = symbol.value_loc();
        let raw = raw.as_ref().map_or(symbol.unescaped(), |l| l.as_slice());
        let opening = symbol.opening_loc();
        let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
        return content_children(raw, symbol.unescaped(), opening, file) == 1;
    }
    ast::is_basic_literal(node)
}

/// The value of a static squiggly heredoc (a Prism `InterpolatedStringNode`)
/// that the adapter folds into one `str` (see [`string_children_values`]);
/// `None` unless it folds into exactly one.
pub(crate) fn folded_heredoc_value(
    heredoc: &ruby_prism::InterpolatedStringNode<'_>,
    file: &SourceFile,
) -> Option<Vec<u8>> {
    let children = string_children_values(&heredoc.as_node(), file)?;
    let [value] = &children[..] else {
        return None;
    };
    Some(value.clone())
}

/// The value of a node that [`is_str`] takes for a `str` literal, as
/// RuboCop's AST holds it; `None` for `__FILE__` (its value is the file's
/// path).
pub(crate) fn str_literal_value(node: &Node<'_>, file: &SourceFile) -> Option<Vec<u8>> {
    if !is_str(node, file) {
        return None;
    }
    if let Some(string) = node.as_string_node() {
        let opening = string.opening_loc();
        let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
        // Word-array elements and character literals bypass composition.
        if opening.is_empty() || opening == b"?" {
            return Some(
                ast::require_literal::parts(
                    string.content_loc().as_slice(),
                    string.unescaped(),
                    false,
                    file,
                )
                .concat(),
            );
        }
    }
    let children = string_children_values(node, file)?;
    let [value] = &children[..] else {
        return None;
    };
    Some(value.clone())
}

/// Ruby's `String#length` of a value: characters, or bytes in a binary
/// string; an invalid byte counts as one.
pub(crate) fn character_count(value: &[u8], binary: bool) -> usize {
    if binary {
        return value.len();
    }
    value
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + chunk.invalid().len())
        .sum()
}

/// A `str` in RuboCop's AST: a string literal without interpolation that the
/// parser adapter does not split into parts, or `__FILE__`.
pub(crate) fn is_str(node: &Node<'_>, file: &SourceFile) -> bool {
    match node {
        Node::StringNode { .. } | Node::InterpolatedStringNode { .. } => {
            is_basic_literal(node, file)
        }
        Node::SourceFileNode { .. } => true,
        _ => false,
    }
}

pub(super) fn is_dstr(node: &Node<'_>, file: &SourceFile) -> bool {
    matches!(
        node,
        Node::StringNode { .. } | Node::InterpolatedStringNode { .. }
    ) && !is_basic_literal(node, file)
}

/// The values of the `str` children the adapter emits for a delimited
/// `StringNode`, or for a static heredoc `InterpolatedStringNode`, as
/// RuboCop's AST holds them: `string_nodes_from_line_continuations` per
/// part, and for a heredoc `visit_heredoc`'s dropping of empty children and
/// gluing of fragments not ending in a newline. `None` for an interpolated
/// string other than a static heredoc.
pub(crate) fn string_children_values(node: &Node<'_>, file: &SourceFile) -> Option<Vec<Vec<u8>>> {
    let (opening, strings) = if let Some(string) = node.as_string_node() {
        (string.opening_loc(), vec![string])
    } else {
        let string = node.as_interpolated_string_node()?;
        let opening = string.opening_loc();
        // Ordinary interpolation/concatenation is dstr. Static continued
        // squiggly heredocs alone can fold to one str in the adapter.
        if !opening
            .as_ref()
            .is_some_and(|l| l.as_slice().starts_with(b"<<"))
        {
            return None;
        }
        let strings = string
            .parts()
            .iter()
            .map(|p| p.as_string_node())
            .collect::<Option<Vec<_>>>()?;
        (opening, strings)
    };
    let opening = opening.as_ref().map_or(b"".as_slice(), |l| l.as_slice());
    let heredoc = opening.starts_with(b"<<");
    let mut children: Vec<Vec<u8>> = Vec::new();
    for string in strings {
        if !heredoc && opening.starts_with(b"%") && string.unescaped().is_empty() {
            continue; // visit_string_node's explicit empty-percent branch
        }
        for value in emitted_values(
            string.content_loc().as_slice(),
            string.unescaped(),
            opening,
            file,
        ) {
            if heredoc {
                if value.is_empty() {
                    continue;
                }
                if let Some(last) = children.last_mut().filter(|last| !last.ends_with(b"\n")) {
                    last.extend(value);
                    continue;
                }
            }
            children.push(value);
        }
    }
    Some(children)
}

/// How many `str` children the adapter emits for a delimited `StringNode`:
/// one makes a `str`, none an empty `dstr`. (0 for an interpolated string
/// other than a static squiggly heredoc.)
pub(crate) fn string_children(node: &Node<'_>, file: &SourceFile) -> usize {
    string_children_values(node, file).map_or(0, |children| children.len())
}

/// How many `str` children the adapter emits for a quoted symbol or a
/// non-heredoc backtick string with this raw content and value: one makes
/// a `sym`, none an empty `dsym` or `xstr`.
pub(crate) fn content_children(
    raw: &[u8],
    value: &[u8],
    opening: &[u8],
    file: &SourceFile,
) -> usize {
    if raw.is_empty() {
        0
    } else {
        emitted_values(raw, value, opening, file).len()
    }
}

/// The values of the `str` children `string_nodes_from_line_continuations`
/// emits for one string part, from its raw source and Prism's decoded value
/// (projected as RuboCop's UTF-8 buffer reads it). The adapter iterates
/// *decoded lines*, emitting at indices calculated from escaped physical
/// lines, each child holding the decoded lines since the previous one;
/// decoded lines past the last index are dropped. For example `"a\\n\\\n"`
/// has one decoded line but emission index 1, hence emits NO children,
/// despite its nonempty value.
fn emitted_values(raw: &[u8], value: &[u8], opening: &[u8], file: &SourceFile) -> Vec<Vec<u8>> {
    let single =
        opening.ends_with(b"'") || opening.starts_with(b"%q") || opening.starts_with(b"%s");
    let value = ast::require_literal::parts(raw, value, single, file).concat();
    if !raw.contains(&b'\n') {
        return vec![value];
    }
    let decoded: Vec<_> = value.split_inclusive(|&b| b == b'\n').collect();
    let escaped = file.match_pattern_source(raw);
    if single {
        // The non-interpolating branch emits once per physical source line,
        // even if that decoded line is empty.
        return escaped
            .split_inclusive(|&b| b == b'\n')
            .enumerate()
            .map(|(i, _)| decoded.get(i).map_or_else(Vec::new, |l| l.to_vec()))
            .collect();
    }
    let mut emitted = Vec::new();
    let mut index = 0;
    // The decoded lines since the last emission are glued into the next.
    let mut start = 0;
    let mut escaped_newlines = 0;
    let mut lines = escaped.split_inclusive(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        // Match the adapter's /(\\*)n/ scan, not decoded newline counts:
        // Unicode/hex/octal escapes do not participate in this bookkeeping.
        let mut slashes = 0;
        let mut count = 0;
        for &byte in line {
            if byte == b'\\' {
                slashes += 1;
            } else {
                if byte == b'n' && slashes % 2 == 1 {
                    count += 1;
                }
                slashes = 0;
            }
        }
        if !line.ends_with(b"\n") && count > 0 {
            count -= 1;
        }
        escaped_newlines += count;
        let tail = line.strip_suffix(b"\n").unwrap_or(line);
        let tail = tail.strip_suffix(b"\r").unwrap_or(tail);
        let continued = line.ends_with(b"\n")
            && tail.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1;
        if continued && lines.peek().is_some() {
            continue;
        }
        index += escaped_newlines;
        if index < decoded.len() {
            emitted.push(decoded[start..=index].concat());
            start = index + 1;
        }
        index += 1;
        escaped_newlines = 0;
    }
    emitted
}
