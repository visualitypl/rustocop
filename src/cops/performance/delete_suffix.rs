//! `Performance/DeleteSuffix`: `str.sub(/suffix\z/, '')`, which
//! `str.delete_suffix('suffix')` does faster (Ruby 2.5 and newer); and
//! `gsub`, `sub!`, `gsub!`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov); the code is `DeletePrefix`'s.
use ruby_prism::Node;

use super::{
    delete_prefix::{Affix, check},
    regexp_metacharacter::SAFE_MULTILINE,
};
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};

pub struct DeleteSuffix {
    /// `SafeMultiline`: `suffix$` matches before any line break, so only
    /// `suffix\z` counts.
    safe_multiline: bool,
}

impl Default for DeleteSuffix {
    fn default() -> Self {
        DeleteSuffix {
            safe_multiline: true,
        }
    }
}

impl Cop for DeleteSuffix {
    fn name(&self) -> &'static str {
        "Performance/DeleteSuffix"
    }

    fn settings(&self) -> &'static [Setting] {
        &[SAFE_MULTILINE]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(DeleteSuffix {
            safe_multiline: values.flag("safe_multiline").unwrap_or(self.safe_multiline),
        }))
    }

    // `Safe: false`: `Pathname` has `sub` but not `delete_suffix`.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        check(
            self,
            Affix::Suffix,
            self.safe_multiline,
            node,
            cx,
            file,
            out,
        );
    }
}
