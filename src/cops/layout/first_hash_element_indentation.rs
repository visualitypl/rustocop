//! `Layout/FirstHashElementIndentation`: the first pair of a multi-line
//! braced hash that begins its line is indented two columns from its base
//! (further by the longest key when HashAlignment aligns its separators),
//! and a `}` that begins its line is aligned with the base. In the default
//! `special_inside_parentheses` style the base is the parent hash key, the
//! first position after a `(` on the brace's line, or the start of that line;
//! `consistent` skips the parenthesis and `align_braces` takes the brace.
use super::{
    element_indentation::column,
    multiline_element_indentation::{Base, Style, indent_base, left_parenthesis},
};
use crate::{
    cops::{
        Companions, Cop, HashSeparator, NodeContext,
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
    /// Layout/HashAlignment aligns these delimiters by their separators.
    separator: HashSeparator,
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
            separator: companions.hash_alignment_separator,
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
            let offset = self.longest_key_offset(file, &hash, pair);
            let delta = (base + super::alignment::INDENT + offset) as i64
                - column(file, loc.start_offset()) as i64;
            if super::alignment::starts_line(file, loc.start_offset()) && delta != 0 {
                let (line, col) = file.line_col(loc.start_offset());
                out.push(Offense {
                    correction: cx
                        .corrections_requested()
                        .then(|| {
                            let key_line = file.line_of(loc.start_offset());
                            let value = pair.value().location().start_offset();
                            if file.line_of(value) <= key_line {
                                return super::alignment::Alignment {
                                    expression: loc.start_offset()..loc.end_offset(),
                                    delta,
                                }
                                .correction(file, root());
                            }
                            // A value starting below its key moves only the
                            // key's line.
                            let start = file.line_start(key_line);
                            super::alignment::Alignment {
                                expression: start..start + file.line_text(key_line).len(),
                                delta,
                            }
                            .range_correction(file, root())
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
                    .range_correction(file, root())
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
impl FirstHashElementIndentation {
    /// `check_based_on_longest_key`: with HashAlignment's `separator` style
    /// for the first pair's delimiter, keys are right-aligned, so a short
    /// first key sits further right by the difference to the longest
    /// single-line key.
    fn longest_key_offset(
        &self,
        file: &SourceFile,
        hash: &ruby_prism::HashNode<'_>,
        first: &ruby_prism::AssocNode<'_>,
    ) -> usize {
        let rocket = first.operator_loc().is_some();
        if !(if rocket {
            self.separator.rocket
        } else {
            self.separator.colon
        }) {
            return 0;
        }
        // A label's key is the label without its colon.
        let key = |pair: &ruby_prism::AssocNode<'_>| {
            let loc = pair.key().location();
            let end = loc.end_offset() - usize::from(pair.operator_loc().is_none());
            loc.start_offset()..end
        };
        let single_line = |range: &std::ops::Range<usize>| {
            file.line_of(range.start) == file.line_of(range.end.saturating_sub(1).max(range.start))
        };
        let length = |range: std::ops::Range<usize>| {
            String::from_utf8_lossy(&file.bytes[range]).chars().count()
        };
        let first_key = key(first);
        if !single_line(&first_key) {
            return 0;
        }
        let longest = hash
            .elements()
            .iter()
            .filter_map(|e| e.as_assoc_node())
            .map(|pair| key(&pair))
            .filter(single_line)
            .map(length)
            .max()
            .unwrap_or(0);
        longest - length(first_key)
    }
}
#[cfg(test)]
mod tests;
