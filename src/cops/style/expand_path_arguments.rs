//! `Style/ExpandPathArguments` — canonical current-file expand_path arguments.
use super::file_api::{argument, no_arguments, send};
use crate::{
    cops::{Cop, NodeContext, ast, basic_literal::is_str},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct ExpandPathArguments;
impl Cop for ExpandPathArguments {
    fn name(&self) -> &'static str {
        "Style/ExpandPathArguments"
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
        let Some(call) = node
            .as_call_node()
            .filter(|c| !c.is_safe_navigation() && c.name().as_slice() == b"expand_path")
        else {
            return;
        };
        let args = ast::call_arguments(&call);
        if call
            .receiver()
            .is_some_and(|r| ast::is_global_const(&r, &["File"]))
        {
            let [path, base] = args.as_slice() else {
                return;
            };
            if base.as_source_file_node().is_none() {
                return;
            }
            if !is_str(path, file) {
                return;
            }
            // `strip_surrounded_quotes!`
            let source = String::from_utf8_lossy(path.location().as_slice());
            let mut source = source.chars();
            source.next_back();
            source.next();
            let current = source.as_str();
            let depth = components(current).iter().filter(|p| **p != ".").count();
            let parent = parent_path(current);
            let dir = if depth == 0 { "__FILE__" } else { "__dir__" };
            let new_path = if parent.is_empty() {
                String::new()
            } else {
                format!("'{parent}', ")
            };
            let message = format!(
                "Use `expand_path({new_path}{dir})` instead of `expand_path('{current}', __FILE__)`."
            );
            let (path, base) = (path.location(), base.location());
            let correct = cx.corrections_requested()
                && std::str::from_utf8(node.location().as_slice()).is_ok();
            let correction = correct
                .then(|| {
                    let path = path.start_offset()..path.end_offset();
                    let base = base.start_offset()..base.end_offset();
                    let edits = if depth < 2 {
                        vec![(path.start..base.end, dir.to_owned())]
                    } else {
                        vec![(path, format!("'{parent}'")), (base, "__dir__".to_owned())]
                    };
                    Correction::from_edits(file, edits)
                })
                .flatten();
            let selector = call.message_loc().unwrap();
            let (line, col) = file.line_col(selector.start_offset());
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                message,
                line,
                col,
                end_line: file.line_of(selector.end_offset() - 1),
                correction,
            });
            return;
        }
        if !no_arguments(&call) {
            return;
        }
        let Some(parent) = call
            .receiver()
            .and_then(|n| send(&n))
            .filter(|c| c.name().as_slice() == b"parent" && no_arguments(c))
        else {
            return;
        };
        let Some(constructor) = parent.receiver().and_then(|n| send(&n)) else {
            return;
        };
        let factory =
            constructor.name().as_slice() == b"Pathname" && constructor.receiver().is_none();
        let new = constructor.name().as_slice() == b"new"
            && constructor
                .receiver()
                .is_some_and(|n| ast::is_global_const(&n, &["Pathname"]));
        if !factory && !new {
            return;
        }
        let Some(base) = argument(&constructor).filter(|n| n.as_source_file_node().is_some())
        else {
            return;
        };
        let start = node.location().start_offset();
        let end = ast::source_end(node);
        let (line, col) = file.line_col(start);
        let name = if factory { "Pathname" } else { "Pathname.new" };
        // `__dir__` for `__FILE__`, without `.parent`.
        let correction = cx
            .corrections_requested()
            .then(|| {
                let range = |l: ruby_prism::Location<'_>| l.start_offset()..l.end_offset();
                Correction::from_edits(
                    file,
                    vec![
                        (range(base.location()), "__dir__".to_owned()),
                        (range(parent.call_operator_loc()?), String::new()),
                        (range(parent.message_loc()?), String::new()),
                    ],
                )
            })
            .flatten();
        let message = format!(
            "Use `{name}(__dir__).expand_path` instead of `{name}(__FILE__).parent.expand_path`."
        );
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            correction,
        });
    }
}
/// Ruby's `path.split("/")`: trailing empty strings are dropped.
fn components(path: &str) -> Vec<&str> {
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return Vec::new();
    }
    path.split('/').collect()
}
/// `parent_path`: without `.` and the first `..`.
fn parent_path(path: &str) -> String {
    let mut parts = components(path);
    parts.retain(|p| *p != ".");
    if let Some(index) = parts.iter().position(|p| *p == "..") {
        parts.remove(index);
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "File.expand_path('../../a.rb', __FILE__)\n",
                "File.expand_path('../a.rb', __dir__)\n",
            ),
            (
                "Pathname.new(__FILE__).parent.expand_path\n",
                "Pathname.new(__dir__).expand_path\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::ExpandPathArguments, before),
                after,
                "{before}"
            );
        }
    }
}
