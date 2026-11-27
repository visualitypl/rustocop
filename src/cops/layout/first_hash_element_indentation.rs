//! `Layout/FirstHashElementIndentation`, with `HashAlignment`'s fixed `key`
//! styles: the first pair of a multi-line braced hash that begins its line is
//! indented two columns from its base, and a `}` that begins its line is
//! aligned with the base. In the default `special_inside_parentheses` style the
//! base is the parent hash key, the first position after a `(` on the brace's
//! line, or the start of that line; `consistent` skips the parenthesis and
//! `align_braces` takes the brace.
use super::{
    element_indentation::column,
    multiline_element_indentation::{Base, Style, indent_base, left_parenthesis},
};
use crate::{
    cops::{
        Companions, Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Clone, Copy, Default)]
pub struct FirstHashElementIndentation {
    style: Style,
    /// Layout/ArgumentAlignment indents arguments to a fixed column.
    argument_alignment_fixed: bool,
}
impl Cop for FirstHashElementIndentation {
    fn name(&self) -> &'static str {
        "Layout/FirstHashElementIndentation"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["special_inside_parentheses", "consistent", "align_braces"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(FirstHashElementIndentation {
            style: values
                .choice("enforced_style")
                .map_or(self.style, Style::parse),
            ..*self
        }))
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(FirstHashElementIndentation {
            argument_alignment_fixed: companions.argument_alignment_fixed,
            ..*self
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_hash_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(hash) = node.as_hash_node() else {
            return;
        };
        let (open, close) = (hash.opening_loc(), hash.closing_loc());
        let left = open.start_offset();
        let ancestors: Vec<&Node<'pr>> = cx.ancestors().collect();
        // Upstream's `on_send` claims no hash under ArgumentAlignment's fixed
        // indentation.
        let paren = (!self.argument_alignment_fixed)
            .then(|| left_parenthesis(file, node, left, &ancestors))
            .flatten();
        // `hash_node.pairs.first`: keyword splats are not pairs.
        let first = hash.elements().iter().find_map(|e| e.as_assoc_node());
        let root = || cx.ancestors().next_back().unwrap_or(node);
        if let Some(pair) = &first {
            let loc = pair.location();
            if file.line_of(loc.start_offset()) == file.line_of(left) {
                return;
            }
            let (base, kind) = indent_base(file, left, true, &ancestors, paren, self.style);
            let delta =
                (base + super::alignment::INDENT) as i64 - column(file, loc.start_offset()) as i64;
            if super::alignment::starts_line(file, loc.start_offset()) && delta != 0 {
                // A value starting below its key moves only the key's line.
                let key_line = file.line_of(pair.key().location().start_offset());
                let end = if file.line_of(pair.value().location().start_offset()) <= key_line {
                    loc.end_offset()
                } else {
                    file.line_start(key_line) + file.line_text(key_line).len()
                };
                let (line, col) = file.line_col(loc.start_offset());
                out.push(Offense {
                    correction: cx
                        .corrections_requested()
                        .then(|| {
                            super::alignment::Alignment {
                                expression: loc.start_offset()..end,
                                delta,
                            }
                            .correction(file, root())
                        })
                        .flatten(),
                    cop: self.name(),
                    severity: self.severity(),
                    message: format!(
                        "Use 2 spaces for indentation in a hash, relative to {}.",
                        match kind {
                            Base::LeftBrace => "the position of the opening brace",
                            Base::AfterLeftParenthesis =>
                                "the first position after the preceding left parenthesis",
                            Base::ParentHashKey => "the parent hash key",
                            Base::StartOfLine =>
                                "the start of the line where the left curly brace is",
                        }
                    ),
                    line,
                    col,
                    end_line: file.last_line_of(loc),
                });
            }
        }
        // `check_right_brace`, independent of the first pair's offense.
        let right = close.start_offset();
        if !super::alignment::starts_line(file, right) {
            return;
        }
        let (expected, kind) =
            indent_base(file, left, first.is_some(), &ancestors, paren, self.style);
        let delta = expected as i64 - column(file, right) as i64;
        if delta == 0 {
            return;
        }
        let (line, col) = file.line_col(right);
        out.push(Offense {
            correction: cx
                .corrections_requested()
                .then(|| {
                    super::alignment::Alignment {
                        expression: right..close.end_offset(),
                        delta,
                    }
                    .correction(file, root())
                })
                .flatten(),
            cop: self.name(),
            severity: self.severity(),
            message: match kind {
                Base::LeftBrace => "Indent the right brace the same as the left brace.",
                Base::AfterLeftParenthesis => {
                    "Indent the right brace the same as the first position after the \
                     preceding left parenthesis."
                }
                Base::ParentHashKey => "Indent the right brace the same as the parent hash key.",
                Base::StartOfLine => {
                    "Indent the right brace the same as the start of the line where the left \
                     brace is."
                }
            }
            .into(),
            line,
            col,
            end_line: line,
        });
    }
}
#[cfg(test)]
mod tests;
