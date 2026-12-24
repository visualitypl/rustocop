//! `Layout/MultilineArrayLineBreaks` (opt-in) — an item of a multi-line
//! array that starts on a line an earlier item already occupies.
//!
//! A port of RuboCop's `on_array` (97f30c4, MIT) at the fixed
//! `AllowMultilineFinalElement: false`. Every Prism `ArrayNode` (the
//! parser's `array`): bracketed, percent (`%w`, `%i`, `%W`, `%I`) and the
//! implicit arrays of assignments (`x = 1,\n  2, 3`). Its elements are the
//! children, in source order. The shared `MultilineElementLineBreaks`
//! projection (`multiline_element_line_breaks`) decides the findings and the
//! line-break insertion before each reported item.
use ruby_prism::Node;

use super::multiline_element_line_breaks::check_line_breaks;
use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct MultilineArrayLineBreaks {
    /// `AllowMultilineFinalElement`.
    allow_multiline_final_element: bool,
}

const MSG: &str = "Each item in a multi-line array must start on a separate line.";

impl Cop for MultilineArrayLineBreaks {
    fn name(&self) -> &'static str {
        "Layout/MultilineArrayLineBreaks"
    }
    fn settings(&self) -> &'static [crate::cops::settings::Setting] {
        const ALLOW: crate::cops::settings::Setting = crate::cops::settings::Setting {
            name: "allow_multiline_final_element",
            kind: crate::cops::settings::Kind::Flag,
        };
        &[ALLOW]
    }
    fn configure(&self, values: &crate::cops::settings::Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            allow_multiline_final_element: values
                .flag("allow_multiline_final_element")
                .unwrap_or(self.allow_multiline_final_element),
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_array_node().is_some() || node.as_rescue_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // A `rescue` clause's exceptions are a parser `array` too.
        let elements: Vec<_> = if let Some(array) = node.as_array_node() {
            array.elements().iter().collect()
        } else if let Some(rescue) = node.as_rescue_node() {
            rescue.exceptions().iter().collect()
        } else {
            return;
        };
        check_line_breaks(
            self,
            MSG,
            &elements,
            self.allow_multiline_final_element,
            cx,
            file,
            out,
        );
    }
}

#[cfg(test)]
mod tests;
