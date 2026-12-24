//! `Layout/HeredocIndentation` — heredoc bodies are indented one step (two
//! spaces) past their opening line, using `<<~`. Fixed default:
//! `Layout/LineLength` `AllowHeredoc: true` (no long-line exemption).
use std::ops::Range;

use ruby_prism::Node;

use super::heredoc::{indent_level, ruby_space};
use crate::{
    cops::{
        Cop, NodeContext, ast,
        naming::heredoc::{Heredoc, strip},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct HeredocIndentation;

/// `Layout/IndentationWidth` `Width`, fixed.
const WIDTH: usize = 2;

impl Cop for HeredocIndentation {
    fn name(&self) -> &'static str {
        "Layout/HeredocIndentation"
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
        let Some(heredoc) = Heredoc::of(node, file) else {
            return;
        };
        let Some(finding) = Finding::of(&heredoc, cx.parent(), file) else {
            return;
        };
        // `within_offending_heredoc?`: earlier offending bodies are those of
        // enclosing heredocs (an opener inside a body is in its interpolation),
        // evaluated outermost first like the stateful upstream callback.
        let ancestors: Vec<&Node<'pr>> = cx.ancestors().collect();
        let mut offending: Vec<Range<usize>> = Vec::new();
        let contains = |bodies: &[Range<usize>], h: &Heredoc<'_>| {
            let opening = h.opening.start_offset()..h.opening.end_offset();
            bodies
                .iter()
                .any(|b| b.start <= opening.start && opening.end <= b.end)
        };
        for (index, ancestor) in ancestors.iter().enumerate().rev() {
            if let Some(outer) = Heredoc::of(ancestor, file)
                && let Some(found) = Finding::of(&outer, ancestors.get(index + 1).copied(), file)
                && !contains(&offending, &outer)
            {
                offending.push(found.body);
            }
        }
        if contains(&offending, &heredoc) {
            return;
        }
        let message = match finding.kind {
            Kind::Squiggly => format!("Use {WIDTH} spaces for indentation in a heredoc."),
            Kind::Dash => format!(
                "Use {WIDTH} spaces for indentation in a heredoc by using `<<~` instead of `<<-`."
            ),
            Kind::Plain => format!(
                "Use {WIDTH} spaces for indentation in a heredoc by using `<<~` instead of `<<`."
            ),
        };
        let correction = if cx.corrections_requested() {
            correction(&heredoc, &finding, file)
        } else {
            None
        };
        let (line, col) = file.line_col(finding.body.start);
        out.push(Offense {
            correction,
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            end_line: file.line_of(finding.body.end.saturating_sub(1)).max(line),
            col,
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Plain,
    Dash,
    Squiggly,
}

/// The upstream `on_heredoc` predicate, before `within_offending_heredoc?`.
struct Finding {
    /// The translation's `heredoc_body` (composed parts).
    body: Range<usize>,
    kind: Kind,
    /// `indent_level(body)`.
    level: usize,
    /// `base_indent_level`: the opening line's indentation.
    base: usize,
    /// `heredoc_squish?`: a `<<-` or `<<` heredoc that Active Support's
    /// `squish` is called on, whose body is indented as a `<<~` one's.
    squish: bool,
}

impl Finding {
    /// The finding of `heredoc`, whose parent in Prism's tree is `parent`.
    fn of(heredoc: &Heredoc<'_>, parent: Option<&Node<'_>>, file: &SourceFile) -> Option<Self> {
        let body = &file.bytes[heredoc.body.clone()];
        if strip(body).is_empty() {
            return None;
        }
        let level = indent_level(body);
        let kind = match heredoc.opening.as_slice().get(2) {
            Some(b'~') => Kind::Squiggly,
            Some(b'-') => Kind::Dash,
            _ => Kind::Plain,
        };
        let opening_line = file.line_of(heredoc.opening.start_offset());
        let base = indent_level(file.line_text(opening_line));
        // `squish_method?(node.parent)`: `(send _ {:squish :squish!})`.
        let squish = kind != Kind::Squiggly
            && file.active_support_extensions()
            && parent.and_then(Node::as_call_node).is_some_and(|call| {
                matches!(call.name().as_slice(), b"squish" | b"squish!")
                    && !call.is_safe_navigation()
                    && ast::call_arguments(&call).is_empty()
                    && call.receiver().is_some_and(|r| {
                        r.location().start_offset() == heredoc.opening.start_offset()
                    })
            });
        let offending = match kind {
            Kind::Squiggly => base + WIDTH != level,
            Kind::Dash | Kind::Plain => level == 0 || squish,
        };
        offending.then(|| Self {
            body: heredoc.body.clone(),
            kind,
            level,
            base,
            squish,
        })
    }
}

/// `adjust_squiggly` and `adjust_minus`; a squished heredoc gets both.
fn correction(heredoc: &Heredoc<'_>, finding: &Finding, file: &SourceFile) -> Option<Correction> {
    let mut edits = Vec::new();
    if finding.kind != Kind::Squiggly {
        let opening = &heredoc.opening;
        let label = opening.as_slice()[if finding.kind == Kind::Dash { 3 } else { 2 }..].to_vec();
        edits.push((
            opening.start_offset()..opening.end_offset(),
            format!("<<~{}", String::from_utf8(label).ok()?),
        ));
    }
    if finding.kind == Kind::Squiggly || finding.squish {
        // `indented_body`: `/^[^\S\r\n]{level}/` becomes the wanted indentation.
        let indentation = " ".repeat(finding.base + WIDTH);
        let mut body = Vec::new();
        for line in file.bytes[finding.body.clone()].split_inclusive(|&b| b == b'\n') {
            let blanks = line.iter().take(finding.level);
            if blanks.clone().count() == finding.level
                && blanks
                    .clone()
                    .all(|&b| ruby_space(b) && !matches!(b, b'\r' | b'\n'))
            {
                body.extend_from_slice(indentation.as_bytes());
                body.extend_from_slice(&line[finding.level..]);
            } else {
                body.extend_from_slice(line);
            }
        }
        edits.push((finding.body.clone(), String::from_utf8(body).ok()?));
        // `indented_end`: the terminator is only ever moved right.
        let line = file.line_of(heredoc.closing.start_offset());
        let (start, end) = (file.line_start(line), file.line_text(line));
        let level = indent_level(end);
        let indentation = " ".repeat(level.max(finding.base));
        edits.push((
            start..start + end.len(),
            format!("{indentation}{}", std::str::from_utf8(&end[level..]).ok()?),
        ));
    }
    Correction::from_edits(file, edits)
}

#[cfg(test)]
mod tests;
