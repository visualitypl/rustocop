//! `Layout/SpaceBeforeBlockBraces` — a blank before the `{` of a block.
//!
//! A port of RuboCop's cop (97f30c4, MIT), with `enforced_style` and
//! `enforced_style_for_empty_braces` (`space`, the defaults, or `no_space`). `on_block`,
//! `on_numblock` and `on_itblock` see every brace block (numbered-parameter
//! and `it` blocks, `super` blocks and safe-navigation calls included) and
//! every brace lambda literal (`->{}`): Prism's `BlockNode` and `LambdaNode`
//! whose opening is `{`; `do ... end` is skipped. Upstream's
//! `range_with_surrounding_space` looks left of the brace over spaces and
//! tabs, then line breaks, so the brace is reported (`Space missing to the
//! left of {.`) when the byte before it is none of those. Empty braces get
//! the check of their own style, and in the `no_space` style a multi-line
//! block is left alone, as upstream does for `Style/BlockDelimiters`'
//! `line_count_based` (rustocop's fixed style there). A space is the blanks
//! and then the line breaks left of the brace, as `range_with_surrounding_space`
//! takes them; removing it joins the lines.
//!
//! The correction inserts one space before the brace: a brace binds to the
//! same call with or without a blank before it (native Prism gives the same
//! tokens and AST for `a{}`/`a {}` with a local `a`, `foo a{}`, `A{}`,
//! `A::B{}`, `f!{}`, `super{}`, `a&.b{}`, `->{}` and `->(a){}`). It is
//! withheld for the listed source observers. Upstream declares
//! `Style/BlockDelimiters` and `Style/SymbolProc` autocorrect-incompatible
//! and its Team skips this cop's corrector in a pass where one of them
//! already corrected; [`Cop::autocorrect_deferred_to`] does the same per
//! file and pass (a converted `{` becomes `do`), so default runs, where both
//! are active, still converge. `autocorrect_incompatible_with` stays empty:
//! it would withhold the edit whenever either companion is merely active.
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct SpaceBeforeBlockBraces {
    no_space: bool,
    /// `EnforcedStyleForEmptyBraces`; `None` follows `enforced_style`.
    empty_no_space: Option<bool>,
}

const MSG: &str = "Space missing to the left of {.";
const DETECTED: &str = "Space detected to the left of {.";

impl Cop for SpaceBeforeBlockBraces {
    fn name(&self) -> &'static str {
        "Layout/SpaceBeforeBlockBraces"
    }

    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["space", "no_space"]),
        };
        const EMPTY: Setting = Setting {
            name: "enforced_style_for_empty_braces",
            kind: Kind::Choice(&["space", "no_space"]),
        };
        &[STYLE, EMPTY]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SpaceBeforeBlockBraces {
            no_space: values
                .choice("enforced_style")
                .map_or(self.no_space, |style| style == "no_space"),
            empty_no_space: values
                .choice("enforced_style_for_empty_braces")
                .map(|style| style == "no_space")
                .or(self.empty_no_space),
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn autocorrect_deferred_to(&self) -> &'static [&'static str] {
        &["Style/BlockDelimiters", "Style/SymbolProc"]
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let (opening, closing) = match node {
            Node::BlockNode { .. } => {
                let n = node.as_block_node().unwrap();
                (n.opening_loc(), n.closing_loc())
            }
            Node::LambdaNode { .. } => {
                let n = node.as_lambda_node().unwrap();
                (n.opening_loc(), n.closing_loc())
            }
            _ => return,
        };
        if opening.as_slice() != b"{" {
            return;
        }
        let brace = opening.start_offset();
        // `conflict_with_block_delimiters?`: the parser's block starts at
        // its call.
        let start = match (node, cx.parent()) {
            (Node::BlockNode { .. }, Some(call)) => call.location().start_offset(),
            _ => node.location().start_offset(),
        };
        if self.no_space && file.line_of(start) != file.line_of(closing.start_offset()) {
            return;
        }
        // `range_with_surrounding_space`, to the left: blanks, then line
        // breaks.
        let mut space = brace;
        while space > 0 && matches!(file.bytes[space - 1], b' ' | b'\t') {
            space -= 1;
        }
        while space > 0 && file.bytes[space - 1] == b'\n' {
            space -= 1;
        }
        let spaced = space < brace;
        let empty = opening.end_offset() == closing.start_offset();
        let want_none = if empty {
            self.empty_no_space.unwrap_or(self.no_space)
        } else {
            self.no_space
        };
        if spaced != want_none {
            return;
        }
        let (range, message, correction) = if want_none {
            (
                space..brace,
                DETECTED,
                Correction {
                    range: space..brace,
                    replacement: String::new(),
                },
            )
        } else {
            (
                brace..brace + 1,
                MSG,
                Correction {
                    range: brace..brace,
                    replacement: " ".into(),
                },
            )
        };
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            correction: cx.corrections_requested().then_some(correction),
            cop: self.name(),
            severity: self.severity(),
            message: message.into(),
            line,
            end_line: file.line_of(range.end - 1),
            col,
        });
    }
}

#[cfg(test)]
mod tests;
