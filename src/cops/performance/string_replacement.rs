//! `Performance/StringReplacement`: `gsub` of one literal character by one
//! character or by nothing is `tr` or `delete`. Ported from
//! rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::{
    deterministic, interpreted, literal_text, one_line, string_literal,
};
use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::{character_count, str_literal_value},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct StringReplacement;

impl Cop for StringReplacement {
    fn name(&self) -> &'static str {
        "Performance/StringReplacement"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::CallNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(call _ {:gsub :gsub!} ${regexp str (send (const nil? :Regexp)
        // {:new :compile} _)} $str)`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        let bang = match call.name().as_slice() {
            b"gsub" => false,
            b"gsub!" => true,
            _ => return,
        };
        let [pattern, replacement] = &ast::call_arguments(&call)[..] else {
            return;
        };
        let Some(selector) = call.message_loc() else {
            return;
        };
        // `accept_second_param?`: a `str` of at most one character.
        // (`__FILE__`, a `str` too, is a longer path.)
        let Some(replacement) = str_literal_value(replacement, file) else {
            return;
        };
        if character_count(&replacement, file.match_pattern_binary()) > 1 {
            return;
        }
        // `accept_first_param?`: one character, a regexp's literal text
        // interpreted as a string.
        let Some((value, literal)) = pattern_value(pattern, file) else {
            return;
        };
        if character_count(&value.0, value.1) != 1 {
            return;
        }
        let delete = replacement.is_empty();
        let method = format!(
            "{}{}",
            if delete { "delete" } else { "tr" },
            if bang { "!" } else { "" }
        );
        let end = ast::source_end(node);
        let correction = cx
            .corrections_requested()
            .then(|| {
                let span = pattern.location().start_offset()..pattern.location().end_offset();
                let mut edits = vec![(
                    selector.start_offset()..selector.end_offset(),
                    method.clone(),
                )];
                if !literal {
                    edits.push((span.clone(), string_literal(&value, file)?));
                }
                // `remove_second_param`: up to the call's `)`.
                if delete {
                    let suffix = call
                        .closing_loc()
                        .filter(|l| l.as_slice() == b")")
                        .map_or("", |_| ")");
                    edits.push((span.end..end, suffix.to_owned()));
                }
                Correction::from_edits(&file.bytes, edits)
            })
            .flatten();
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(selector.start_offset())),
            message: format!(
                "Use `{method}` instead of `{}`.",
                if bang { "gsub!" } else { "gsub" }
            ),
            correction,
        });
    }
}

/// The pattern's value as `accept_first_param?` reads it, and whether the
/// pattern is a `str` (kept as it is by the correction): a `str`'s value,
/// or the deterministic literal text of a regexp (without options, in one
/// `str`) or of `Regexp.new`/`Regexp.compile`'s one `regexp` or `str`
/// argument, `interpret_string_escapes`d. `None` where RuboCop accepts the
/// pattern, or raises.
fn pattern_value(pattern: &Node<'_>, file: &SourceFile) -> Option<((Vec<u8>, bool), bool)> {
    if matches!(
        pattern,
        Node::StringNode { .. } | Node::InterpolatedStringNode { .. } | Node::SourceFileNode { .. }
    ) {
        let value = str_literal_value(pattern, file)?;
        return Some(((value, file.match_pattern_binary()), true));
    }
    let source = if let Some(source) = regexp_source(pattern) {
        source
    } else {
        let call = pattern.as_call_node()?;
        if !matches!(call.name().as_slice(), b"new" | b"compile")
            || call.is_safe_navigation()
            || ast::has_literal_block(pattern)
            || !call
                .receiver()
                .and_then(|r| r.as_constant_read_node())
                .is_some_and(|c| c.name().as_slice() == b"Regexp")
        {
            return None;
        }
        let [argument] = &ast::call_arguments(&call)[..] else {
            return None;
        };
        match argument {
            Node::RegularExpressionNode { .. } | Node::InterpolatedRegularExpressionNode { .. } => {
                regexp_source(argument)?
            }
            Node::StringNode { .. } | Node::InterpolatedStringNode { .. } => {
                String::from_utf8(str_literal_value(argument, file)?).ok()?
            }
            _ => return None,
        }
    };
    if !deterministic(&source) {
        return None;
    }
    Some((interpreted(&source, file)?, false))
}

/// `source_from_regex_literal`: `regex, options = *node` takes the regexp's
/// first two children. Without options and in one `str`, its text;
/// otherwise RuboCop accepts it, except for a `str` followed by an empty
/// `#{}`, whose `*begin` is nil, so the options are not looked at.
fn regexp_source(node: &Node<'_>) -> Option<String> {
    if node.as_regular_expression_node().is_some() {
        return literal_text(node);
    }
    let regexp = node.as_interpolated_regular_expression_node()?;
    let mut parts = regexp.parts().iter();
    let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
        return None;
    };
    let first = first.as_string_node()?;
    let empty = second
        .as_embedded_statements_node()
        .is_some_and(|e| e.statements().is_none_or(|s| s.body().is_empty()));
    if !empty
        || first.content_loc().as_slice().is_empty()
        || !one_line(first.content_loc().as_slice())
    {
        return None;
    }
    String::from_utf8(first.unescaped().to_vec()).ok()
}

#[cfg(test)]
mod tests;
