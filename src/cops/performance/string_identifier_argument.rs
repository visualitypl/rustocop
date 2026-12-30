//! `Performance/StringIdentifierArgument`: the name a method like `send` or
//! `attr_reader` takes, given as a string (`send('foo')`), which Ruby would
//! have to turn into a symbol. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    config::path_match::expand_path,
    cops::{
        Cop, NodeContext, ast, basic_literal::str_literal_value,
        lint::symbol_conversion::inspect_symbol,
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

/// How many of a method's arguments are names, and whether it only counts
/// without a receiver (RuboCop's `COMMAND_METHODS`).
fn names(method: &[u8]) -> Option<(usize, bool)> {
    Some(match method {
        b"alias_method" => (2, true),
        b"attr_accessor" | b"attr_reader" | b"attr_writer" | b"private" | b"private_constant"
        | b"protected" | b"public" | b"public_constant" | b"module_function" => (usize::MAX, true),
        b"autoload" | b"autoload?" => (1, true),
        b"class_variable_defined?"
        | b"const_set"
        | b"define_method"
        | b"instance_method"
        | b"method_defined?"
        | b"private_class_method?"
        | b"private_method_defined?"
        | b"protected_method_defined?"
        | b"public_class_method"
        | b"public_instance_method"
        | b"public_method_defined?"
        | b"remove_class_variable"
        | b"remove_method"
        | b"undef_method"
        | b"class_variable_get"
        | b"class_variable_set"
        | b"deprecate_constant"
        | b"remove_const"
        | b"ruby2_keywords"
        | b"define_singleton_method"
        | b"instance_variable_defined?"
        | b"instance_variable_get"
        | b"instance_variable_set"
        | b"method"
        | b"public_method"
        | b"public_send"
        | b"remove_instance_variable"
        | b"respond_to?"
        | b"send"
        | b"singleton_method"
        | b"__send__" => (1, false),
        _ => return None,
    })
}

#[derive(Default)]
pub struct StringIdentifierArgument;

impl Cop for StringIdentifierArgument {
    fn name(&self) -> &'static str {
        "Performance/StringIdentifierArgument"
    }

    fn safe_fixes(&self) -> bool {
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
        let Some(call) = node.as_call_node() else {
            return;
        };
        let Some((count, command)) = names(call.name().as_slice()) else {
            return;
        };
        if call.is_safe_navigation() || (command && call.receiver().is_some()) {
            return;
        }
        let binary = file.match_pattern_binary();
        for argument in ast::call_arguments(&call).iter().take(count) {
            // `__FILE__` is a `str` of the file's expanded path.
            let value = if argument.as_source_file_node().is_some()
                && let (Some(path), Ok(cwd)) =
                    (file.source_path().to_str(), std::env::current_dir())
            {
                expand_path(path, &cwd).into_bytes()
            } else if let Some(value) = str_literal_value(argument, file) {
                value
            } else {
                continue;
            };
            if value.contains(&b' ') || value.windows(2).any(|pair| pair == b"::") {
                continue;
            }
            // `to_sym` raises on an invalid string.
            if !binary && std::str::from_utf8(&value).is_err() {
                return;
            }
            let symbol =
                String::from_utf8_lossy(&inspect_symbol(&value, file, binary)).into_owned();
            let range = argument.location().start_offset()..argument.location().end_offset();
            let (line, col) = file.line_col(range.start);
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(range.end - 1),
                message: format!(
                    "Use `{symbol}` instead of `{}`.",
                    file.reference_source(argument.location().as_slice())
                ),
                correction: cx.corrections_requested().then(|| Correction {
                    range,
                    replacement: symbol.clone(),
                }),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&StringIdentifierArgument, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_symbols_for_names() {
        // Ported from rubocop-performance's
        // string_identifier_argument_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        let source = "alias_method 'new', 'original'\n";
        assert_eq!(
            found(source),
            [
                (1, 14, "Use `:new` instead of `'new'`.".to_owned()),
                (1, 21, "Use `:original` instead of `'original'`.".to_owned()),
            ]
        );
        for (before, after) in [
            (source, "alias_method :new, :original\n"),
            (
                "private 'one', 'two', 'three'\n",
                "private :one, :two, :three\n",
            ),
            ("send('do_something')\n", "send(:do_something)\n"),
            ("autoload? 'a'\n", "autoload? :a\n"),
            // Also: a receiver, and only the arguments that are names.
            ("x.send('a', 'b')\n", "x.send(:a, 'b')\n"),
            ("x.send 'a-b'\n", "x.send :\"a-b\"\n"),
            ("x.send('a=')\n", "x.send(:a=)\n"),
            ("x.send(\"é\\n\")\n", "x.send(:\"é\\n\")\n"),
            (
                "attr_reader :a, 'b', *c, 'd'\n",
                "attr_reader :a, :b, *c, :d\n",
            ),
            ("alias_method 'a', b, 'c'\n", "alias_method :a, b, 'c'\n"),
        ] {
            assert_correction(&StringIdentifierArgument, before, after);
        }
        // `__FILE__` is the file's path.
        assert_eq!(found("send(__FILE__)\n").len(), 1);
    }

    #[test]
    fn leaves_other_arguments_alone() {
        // Ported from rubocop-performance's
        // string_identifier_argument_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for source in [
            "alias_method :new, :original",
            "alias_method :new",
            "send(:do_something)",
            "send(\"#{module_name}class_name\")",
            "private :one, :two, :three",
            "obj.private('do_something')",
            "send",
            "send(42)",
            "Object.const_defined?('::Foo')",
            "Object.const_set('Foo::Bar')",
            "foo('do_something')",
            "send(':foo is :bar', foo, bar)",
            "attr('foo')",
            // Also: `&.`, `self`, and a string that is no symbol.
            "x&.send('a')",
            "self.private('a')",
            "send(\"\\xff\")",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
