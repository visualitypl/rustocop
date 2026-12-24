//! Atomic corrections assembled from several edits to one source snapshot.

use crate::{cops::ast, corrections::Edit, offense::Correction, source::SourceFile};

/// The start of the spaces and tabs before `start`
/// (`range_with_surrounding_space(side: :left, newlines: false)`).
pub(crate) fn spaces_start(bytes: &[u8], start: usize) -> usize {
    bytes[..start]
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(0, |i| i + 1)
}

/// The start of the spaces and tabs, then line breaks, before `start`
/// (`range_with_surrounding_space(side: :left)`); `\r\n` is one break, as in
/// RuboCop's normalized buffer.
pub(crate) fn blank_start(bytes: &[u8], start: usize) -> usize {
    let mut pos = spaces_start(bytes, start);
    while pos > 0 && bytes[pos - 1] == b'\n' {
        pos -= 1;
        if pos > 0 && bytes[pos - 1] == b'\r' {
            pos -= 1;
        }
    }
    pos
}

/// RuboCop's `corrector.wrap`.
pub(crate) fn wrap(
    file: &SourceFile,
    range: std::ops::Range<usize>,
    before: impl Into<String>,
    after: impl Into<String>,
) -> Option<Correction> {
    let edits = vec![
        Edit::Before(range.clone(), before.into()),
        Edit::After(range, after.into()),
    ];
    Correction::from_edits(file, edits)
}

/// The end of the spaces and tabs after `end`
/// (`range_with_surrounding_space(side: :right, newlines: false)`).
pub(crate) fn spaces_end(bytes: &[u8], end: usize) -> usize {
    end + bytes[end..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

/// The end of the spaces and tabs, then line breaks, after `end`
/// (`range_with_surrounding_space(side: :right)`), the reverse of
/// [`blank_start`].
pub(crate) fn blank_end(bytes: &[u8], end: usize) -> usize {
    let mut pos = spaces_end(bytes, end);
    loop {
        match &bytes[pos..] {
            [b'\n', ..] => pos += 1,
            [b'\r', b'\n', ..] => pos += 2,
            _ => return pos,
        }
    }
}

/// RuboCop's `Util#add_parentheses` for a call, `super` or `yield`: `()`
/// after one without arguments, or else `(` in place of the character after
/// the selector and `)` at the end.
pub(crate) fn add_parentheses(
    call: &ruby_prism::Node<'_>,
    file: &SourceFile,
) -> Option<Correction> {
    let mut arguments = true;
    let (selector_end, end) = if let Some(c) = call.as_call_node() {
        arguments = !ast::call_arguments(&c).is_empty();
        (c.message_loc()?.end_offset(), ast::source_end(call))
    } else if let Some(s) = call.as_super_node() {
        let end = s
            .arguments()
            .map_or(s.keyword_loc().end_offset(), |a| a.location().end_offset());
        let end = s
            .block()
            .filter(|b| b.as_block_argument_node().is_some())
            .map_or(end, |b| b.location().end_offset().max(end));
        (s.keyword_loc().end_offset(), end)
    } else {
        let y = call.as_yield_node()?;
        (y.keyword_loc().end_offset(), y.location().end_offset())
    };
    if !arguments {
        return Some(Correction {
            range: end..end,
            replacement: "()".into(),
        });
    }
    Correction::from_edits(file, add_call_parentheses(selector_end, end).into())
}

/// The last node a cop passed to `ignore_node`. The walk goes from an outer
/// node to the ones inside it, so one is enough to answer
/// `part_of_ignored_node?`.
pub(super) struct IgnoredNode(crate::source::Fact<std::sync::Mutex<std::ops::Range<usize>>>);

impl IgnoredNode {
    pub(super) const fn new() -> Self {
        Self(crate::source::Fact::new())
    }
    pub(super) fn contains(&self, file: &SourceFile, range: &std::ops::Range<usize>) -> bool {
        let ignored = self.0.get(file, Default::default).lock().unwrap();
        ignored.start <= range.start && range.end <= ignored.end
    }
    pub(super) fn set(&self, file: &SourceFile, range: std::ops::Range<usize>) {
        *self.0.get(file, Default::default).lock().unwrap() = range;
    }
}

/// RuboCop's `EndlessMethodRewriter#correct_to_multiline`.
pub(super) fn endless_to_multiline(
    def: &ruby_prism::DefNode<'_>,
    file: &SourceFile,
) -> Option<Correction> {
    let text = |start: usize, end: usize| std::str::from_utf8(&file.bytes[start..end]).ok();
    let loc = def.location();
    let receiver = match (ast::def_receiver(def), def.operator_loc()) {
        (Some(receiver), Some(operator)) => format!(
            "{}{}",
            text(
                receiver.location().start_offset(),
                receiver.location().end_offset()
            )?,
            text(operator.start_offset(), operator.end_offset())?
        ),
        _ => String::new(),
    };
    let arguments = match (def.parameters(), def.lparen_loc(), def.rparen_loc()) {
        (Some(_), Some(left), Some(right)) => text(left.start_offset(), right.end_offset())?,
        (Some(parameters), ..) => {
            let loc = parameters.location();
            text(loc.start_offset(), loc.end_offset())?
        }
        (None, ..) => "",
    };
    let body = def.body()?.location();
    let indent = " ".repeat(file.line_col(loc.start_offset()).1 as usize - 1);
    Some(Correction {
        range: loc.start_offset()..loc.end_offset(),
        replacement: format!(
            "def {receiver}{}{arguments}\n{indent}  {}\n{indent}end",
            std::str::from_utf8(def.name_loc().as_slice()).ok()?,
            text(body.start_offset(), body.end_offset())?,
        ),
    })
}

/// RuboCop's `IfThenCorrector`: an `if` or `unless` over several lines, its
/// branches indented by `width` more than its keyword.
pub(super) fn if_then(
    node: &ruby_prism::Node<'_>,
    width: usize,
    file: &SourceFile,
) -> Option<String> {
    let source = |loc: ruby_prism::Location<'_>| {
        std::str::from_utf8(&file.bytes[loc.start_offset()..loc.end_offset()]).ok()
    };
    let indent = " ".repeat(file.line_col(node.location().start_offset()).1 as usize - 1);
    let body = |statements: Option<ruby_prism::StatementsNode<'_>>| {
        statements.map_or(Some("nil"), |s| source(s.location()))
    };
    let mut out = String::new();
    let mut other = if let Some(unless) = node.as_unless_node() {
        out.push_str(&format!(
            "unless {}\n{indent}{:width$}{}\n",
            source(unless.predicate().location())?,
            "",
            body(unless.statements())?,
        ));
        unless.else_clause().map(|e| e.as_node())
    } else {
        Some(node.as_if_node()?.as_node())
    };
    while let Some(branch) = other.as_ref().and_then(|n| n.as_if_node()) {
        if !out.is_empty() {
            out.push_str(&indent);
        }
        out.push_str(&format!(
            "{} {}\n{indent}{:width$}{}\n",
            source(branch.if_keyword_loc()?)?,
            source(branch.predicate().location())?,
            "",
            body(branch.statements())?,
        ));
        other = branch.subsequent();
    }
    match other.and_then(|n| n.as_else_node()?.statements()) {
        Some(statements) => out.push_str(&format!(
            "{indent}else\n{indent}{:width$}{}\n{indent}end",
            "",
            source(statements.location())?
        )),
        None => out.push_str("end"),
    }
    Some(out)
}

/// One correction from several edits: a cop makes all of them or none.
pub(crate) fn combine(file: &SourceFile, edits: Vec<Correction>) -> Option<Correction> {
    let edits = edits
        .into_iter()
        .map(|edit| (edit.range, edit.replacement))
        .collect();
    Correction::from_edits(file, edits)
}

/// Gives each offense a correction made of the edits at its index.
pub(crate) fn attach_edits(
    file: &SourceFile,
    offenses: &mut [crate::offense::Offense],
    edits: Vec<Vec<Edit>>,
) {
    for (offense, edits) in offenses.iter_mut().zip(edits) {
        offense.correction = Correction::from_edits(file, edits);
    }
}

/// RuboCop's `add_parentheses` for a call with arguments that ends at `end`:
/// `(` in place of the character after its selector, and `)` at its end.
pub(crate) fn add_call_parentheses(selector_end: usize, end: usize) -> [Edit; 3] {
    let begin = selector_end..selector_end + 1;
    [
        Edit::Replace(begin.clone(), String::new()),
        Edit::Before(begin, "(".into()),
        Edit::After(end..end, ")".into()),
    ]
}

/// RuboCop's `add_parentheses` for the parameters of a `def`: `(` in place
/// of the space before them, and `)` after them.
pub(crate) fn add_parameter_parentheses(
    parameters: &ruby_prism::ParametersNode<'_>,
    file: &SourceFile,
) -> [Edit; 2] {
    let location = parameters.location();
    let (start, end) = (location.start_offset(), location.end_offset());
    [
        Edit::Replace(blank_start(&file.bytes, start)..start, "(".into()),
        Edit::After(start..end, ")".into()),
    ]
}

/// Whether only whitespace precedes `offset` on its line (`begins_its_line?`).
pub(super) fn begins_its_line(file: &SourceFile, offset: usize) -> bool {
    file.bytes[file.line_start(file.line_of(offset))..offset]
        .iter()
        .all(|&b| super::is_ruby_whitespace(b))
}

/// RuboCop's `range_by_whole_lines(range, include_final_newline: true)`.
pub(crate) fn whole_lines(file: &SourceFile, r: std::ops::Range<usize>) -> std::ops::Range<usize> {
    file.line_start(file.line_of(r.start))
        ..file.line_start(file.line_of(r.end.saturating_sub(1).max(r.start)) + 1)
}

/// RuboCop's `Util#to_string_literal`: single quotes, unless the value
/// needs an escape that only double quotes can spell (`inspect` then).
pub(crate) fn to_string_literal(value: &[u8], file: &SourceFile) -> Option<String> {
    to_string_literal_as(value, file, file.match_pattern_binary())
}

/// `to_string_literal` of a value that is binary or US-ASCII (`bytewise`),
/// as a symbol that is all ASCII is, or else UTF-8.
pub(crate) fn to_string_literal_as(
    value: &[u8],
    file: &SourceFile,
    bytewise: bool,
) -> Option<String> {
    let escapes = double_quotes_required(&escape_string_as(value, file, bytewise));
    let text = if escapes && std::str::from_utf8(value).is_ok() {
        let mut inspected = Vec::new();
        crate::cops::lint::duplicate_match_pattern::inspect_as(
            value,
            file,
            bytewise,
            &mut inspected,
        );
        inspected
    } else {
        let mut text = vec![b'\''];
        text.extend(replace(&replace(value, b"\\", b"\\\\"), b"\\\"", b"\""));
        text.push(b'\'');
        text
    };
    String::from_utf8(text).ok()
}

/// `String#inspect`.
pub(super) fn inspect(value: &[u8], file: &SourceFile) -> Vec<u8> {
    let mut inspected = Vec::new();
    let bytewise = file.match_pattern_binary();
    crate::cops::lint::duplicate_match_pattern::inspect_as(value, file, bytewise, &mut inspected);
    inspected
}

/// RuboCop's `Util#escape_string`: `inspect` without its quotes, with `"`
/// unescaped.
pub(crate) fn escape_string(value: &[u8], file: &SourceFile) -> Vec<u8> {
    escape_string_as(value, file, file.match_pattern_binary())
}

/// `escape_string` of a value that is binary or US-ASCII (`bytewise`), as a
/// symbol that is all ASCII is, or else UTF-8.
pub(crate) fn escape_string_as(value: &[u8], file: &SourceFile, bytewise: bool) -> Vec<u8> {
    let mut inspected = Vec::new();
    crate::cops::lint::duplicate_match_pattern::inspect_as(value, file, bytewise, &mut inspected);
    replace(&inspected[1..inspected.len() - 1], b"\\\"", b"\"")
}

/// RuboCop's `Util#needs_escaping?`.
pub(crate) fn needs_escaping(value: &[u8], file: &SourceFile) -> bool {
    double_quotes_required(&escape_string(value, file))
}

/// RuboCop's `Util#needs_escaping?` given a Symbol, as `escape_words?` gives
/// it a symbol's value: `escape_string` takes `Symbol#inspect` without its
/// first and last characters, so a name that inspects unquoted (`:$'`)
/// loses its own last character.
pub(crate) fn symbol_needs_escaping(value: &[u8], file: &SourceFile, binary: bool) -> bool {
    let inspected = crate::cops::lint::symbol_conversion::inspect_symbol(value, file, binary);
    let inner = &inspected[1..];
    let last = std::str::from_utf8(inner)
        .ok()
        .and_then(|s| s.char_indices().last())
        .map_or(inner.len().saturating_sub(1), |(i, _)| i);
    double_quotes_required(&replace(&inner[..last], b"\\\"", b"\""))
}

/// RuboCop's `trim_string_interpolation_escape_character`: `\#{x}` becomes
/// `#{x}`.
pub(crate) fn trim_interpolation_escape(text: &str) -> String {
    use std::sync::LazyLock;
    static ESCAPED: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\\#\{(.*?)\}").unwrap());
    ESCAPED.replace_all(text, "#{$1}").into_owned()
}

/// RuboCop's `double_quotes_required?`: a `'`, or a backslash escape other
/// than `\\` and `\"`.
fn double_quotes_required(text: &[u8]) -> bool {
    if text.contains(&b'\'') {
        return true;
    }
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\\' {
            let run = text[i..].iter().take_while(|&&b| b == b'\\').count();
            if run % 2 == 1 && text.get(i + run) != Some(&b'"') {
                return true;
            }
            i += run;
        } else {
            i += 1;
        }
    }
    false
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// RuboCop's `build_bracketed_array_with_appropriate_whitespace`: the
/// whitespace before the first element, between the first two (used for
/// every separator) and after the last.
pub(crate) fn bracketed_array(
    array: &ruby_prism::ArrayNode<'_>,
    words: &[String],
    file: &SourceFile,
) -> Option<String> {
    let elements: Vec<_> = array.elements().iter().collect();
    let (Some(first), Some(last)) = (elements.first(), elements.last()) else {
        return Some("[]".into());
    };
    let text = |range: std::ops::Range<usize>| std::str::from_utf8(&file.bytes[range]).ok();
    let leading = text(array.opening_loc()?.end_offset()..first.location().start_offset())?;
    let between = match elements.get(1) {
        Some(second) => text(first.location().end_offset()..second.location().start_offset())?,
        None => " ",
    };
    let trailing = text(last.location().end_offset()..array.closing_loc()?.start_offset())?;
    Some(format!(
        "[{leading}{}{trailing}]",
        words.join(&format!(",{between}"))
    ))
}

/// RuboCop's `leading_spaces`: the whitespace (`\s*`) that starts the line
/// of `offset`.
pub(crate) fn leading_spaces(file: &SourceFile, offset: usize) -> String {
    let start = file.line_start(file.line_of(offset));
    file.bytes[start..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\x0b'))
        .map(|&b| b as char)
        .collect()
}

/// RuboCop AST's value_used? adapted to Prism's transparent statement lists.
/// Unknown contexts conservatively consume the value. Ancestor depth is bounded
/// by the pipeline; no descendant scans or reparsing are needed per offense.
pub(crate) fn value_used<'a, 'pr: 'a>(
    node: &ruby_prism::Node<'pr>,
    ancestors: impl IntoIterator<Item = &'a ruby_prism::Node<'pr>>,
) -> bool {
    let span = |n: &ruby_prism::Node<'_>| (n.location().start_offset(), n.location().end_offset());
    let mut child = span(node);
    for parent in ancestors {
        if let Some(statements) = parent.as_statements_node() {
            if !statements
                .body()
                .last()
                .is_some_and(|last| span(&last) == child)
            {
                return false;
            }
        } else if parent.as_program_node().is_some() {
            return false;
        } else if let Some(n) = parent.as_if_node() {
            if span(&n.predicate()) == child {
                return true;
            }
        } else if let Some(n) = parent.as_unless_node() {
            if span(&n.predicate()) == child {
                return true;
            }
        } else if let Some(n) = parent.as_while_node() {
            return span(&n.predicate()) == child;
        } else if let Some(n) = parent.as_until_node() {
            return span(&n.predicate()) == child;
        } else if let Some(n) = parent.as_for_node() {
            if span(&n.collection()) == child {
                return true;
            }
        } else if let Some(n) = parent.as_case_node() {
            if n.predicate().is_some_and(|p| span(&p) == child) {
                return true;
            }
        } else if let Some(n) = parent.as_begin_node() {
            if n.rescue_clause().is_some() || n.ensure_clause().is_some() {
                return true;
            }
        } else if !matches!(
            parent,
            ruby_prism::Node::ParenthesesNode { .. }
                | ruby_prism::Node::EmbeddedStatementsNode { .. }
                | ruby_prism::Node::ElseNode { .. }
                | ruby_prism::Node::WhenNode { .. }
                | ruby_prism::Node::ArrayNode { .. }
                | ruby_prism::Node::HashNode { .. }
                | ruby_prism::Node::KeywordHashNode { .. }
                | ruby_prism::Node::AssocNode { .. }
                | ruby_prism::Node::DefinedNode { .. }
                | ruby_prism::Node::InterpolatedStringNode { .. }
                | ruby_prism::Node::InterpolatedSymbolNode { .. }
                | ruby_prism::Node::InterpolatedRegularExpressionNode { .. }
                | ruby_prism::Node::InterpolatedXStringNode { .. }
                | ruby_prism::Node::RangeNode { .. }
                | ruby_prism::Node::FlipFlopNode { .. }
        ) {
            return true;
        }
        child = span(parent);
    }
    false
}

/// RuboCop's `interpret_string_escapes` (`StringInterpreter.interpret`):
/// the escapes of `text` read as in a double-quoted string (`\n`, `\x41`,
/// `\u0041`, `\u{41 42}`, `\101`), any other escaped character as itself
/// (`\.` as `.`, and `\cx`, `\C-x`, `\M-x` as RuboCop reads them); and
/// whether the result is binary, as Ruby's `gsub` encodes it: a `\x` or
/// octal byte past ASCII makes it binary, a `\u` character past ASCII UTF-8,
/// and otherwise it keeps `text`'s encoding (binary if `binary_text`).
/// `None` where Ruby raises: both kinds past ASCII, or a code point that is
/// no character.
pub(crate) fn interpret_string_escapes(text: &str, binary_text: bool) -> Option<(Vec<u8>, bool)> {
    // `String#hex` of the leading digits; 0 for none.
    let hex = |digits: &str| {
        digits
            .chars()
            .map_while(|c| c.to_digit(16))
            .fold(0u32, |n, d| n.saturating_mul(16).saturating_add(d))
    };
    let mut out = Vec::with_capacity(text.len());
    // The encoding of the first piece past ASCII, binary or not; another
    // piece past ASCII must share it.
    let mut binary: Option<bool> = None;
    let mut piece = |binary_piece: bool| match binary {
        Some(seen) => seen == binary_piece,
        None => {
            binary = Some(binary_piece);
            true
        }
    };
    let push =
        |out: &mut Vec<u8>, c: char| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        if !rest[..at].is_ascii() && !piece(binary_text) {
            return None;
        }
        out.extend_from_slice(&rest.as_bytes()[..at]);
        let escape = &rest[at + 1..];
        let Some(first) = escape.chars().next() else {
            out.push(b'\\');
            rest = "";
            break;
        };
        let digits = |max: usize, pred: fn(char) -> bool| {
            escape[1..]
                .chars()
                .take(max)
                .take_while(|&c| pred(c))
                .count()
        };
        let len = match first {
            'a' | 'b' | 'e' | 'f' | 'n' | 'r' | 's' | 't' | 'v' => {
                out.push(match first {
                    'a' => 0x07,
                    'b' => 0x08,
                    'e' => 0x1b,
                    'f' => 0x0c,
                    'n' => b'\n',
                    'r' => b'\r',
                    's' => b' ',
                    't' => b'\t',
                    _ => 0x0b,
                });
                1
            }
            '\n' => 1,
            '0'..='9' => {
                // `\d{1,3}`, read by `to_i(8)` up to a digit that is not octal.
                let len = 1 + digits(2, |c| c.is_ascii_digit());
                let value = escape[..len]
                    .chars()
                    .map_while(|c| c.to_digit(8))
                    .fold(0u32, |n, d| n * 8 + d);
                if value as u8 >= 0x80 && !piece(true) {
                    return None;
                }
                out.push(value as u8);
                len
            }
            'x' if digits(2, |c| c.is_ascii_hexdigit()) > 0 => {
                let len = 1 + digits(2, |c| c.is_ascii_hexdigit());
                let byte = hex(&escape[1..len]) as u8;
                if byte >= 0x80 && !piece(true) {
                    return None;
                }
                out.push(byte);
                len
            }
            'u' if digits(4, |c| c.is_ascii_hexdigit()) == 4 => {
                let c = char::from_u32(hex(&escape[1..5]))?;
                if !c.is_ascii() && !piece(false) {
                    return None;
                }
                push(&mut out, c);
                5
            }
            'u' if escape[1..].starts_with('{') && escape.contains('}') => {
                let close = escape.find('}').unwrap();
                // `escape[3..].split(/\s+/)`: a leading blank gives an empty
                // field, trailing ones none.
                let fields =
                    escape[2..=close].split(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
                let fields: Vec<&str> = fields.collect();
                let last = fields.iter().rposition(|f| !f.is_empty()).unwrap_or(0);
                for (n, field) in fields[..=last].iter().enumerate() {
                    if n == 0 || !field.is_empty() {
                        let c = char::from_u32(hex(field))?;
                        if !c.is_ascii() && !piece(false) {
                            return None;
                        }
                        push(&mut out, c);
                    }
                }
                close + 1
            }
            other => {
                if !other.is_ascii() && !piece(binary_text) {
                    return None;
                }
                push(&mut out, other);
                other.len_utf8()
            }
        };
        rest = &escape[len..];
    }
    if !rest.is_ascii() && !piece(binary_text) {
        return None;
    }
    out.extend_from_slice(rest.as_bytes());
    Some((out, binary.unwrap_or(binary_text)))
}
