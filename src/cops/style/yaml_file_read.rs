//! `Style/YAMLFileRead` — YAML convenience file readers.
use super::file_api::{argument, send};
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct YAMLFileRead;
impl Cop for YAMLFileRead {
    fn name(&self) -> &'static str {
        "Style/YAMLFileRead"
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
        _: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.is_safe_navigation()
            || !matches!(call.name().as_slice(), b"load" | b"safe_load" | b"parse")
            || !call
                .receiver()
                .is_some_and(|r| ast::is_global_const(&r, &["YAML"]))
        {
            return;
        }
        let args = ast::call_arguments(&call);
        let Some((first, rest)) = args.split_first() else {
            return;
        };
        let Some(read) = send(first) else { return };
        if read.name().as_slice() != b"read"
            || !read
                .receiver()
                .is_some_and(|r| ast::is_global_const(&r, &["File"]))
        {
            return;
        }
        let Some(path) = argument(&read) else { return };
        let method = String::from_utf8_lossy(call.name().as_slice());
        let rest_source = if rest.is_empty() {
            String::new()
        } else {
            format!(
                ", {}",
                rest.iter()
                    .map(|n| String::from_utf8_lossy(n.location().as_slice()))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let prefer = format!(
            "{method}_file({}{rest_source})",
            String::from_utf8_lossy(path.location().as_slice())
        );
        let start = call.message_loc().unwrap_or(call.location()).start_offset();
        let range = start..ast::source_end(node);
        let (line, col) = file.line_col(start);
        // The replacement is lossy where the source is not UTF-8.
        let correction = std::str::from_utf8(&file.bytes[range.clone()])
            .is_ok()
            .then(|| Correction {
                range: range.clone(),
                replacement: prefer.clone(),
            });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!("Use `{prefer}` instead."),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(start)),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/yaml_file_read_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    #[test]
    fn pinned_methods_paths_and_keywords_report_at_the_selector() {
        for yaml in ["YAML", "::YAML"] {
            for file in ["File", "::File"] {
                for method in ["load", "safe_load", "parse"] {
                    for path in [
                        "path",
                        "'file.yml'",
                        "%q(file.yml)",
                        "\"fi\\x6ce.yml\"",
                        "Rails.root.join('foo', 'bar', 'baz')",
                        "File::NULL",
                    ] {
                        for rest in ["", ", permitted_classes: [Regexp, Symbol], aliases: true"] {
                            let source =
                                format!("# header\n  {yaml}.{method}({file}.read({path}){rest})\n");
                            let found: Vec<_> = lint_str(&source)
                                .into_iter()
                                .filter(|o| o.cop == "Style/YAMLFileRead")
                                .collect();
                            assert_eq!(found.len(), 1, "{source}");
                            assert_eq!((found[0].line, found[0].col), (2, yaml.len() as u32 + 4));
                            assert_eq!(
                                found[0].message,
                                format!("Use `{method}_file({path}{rest})` instead.")
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn receiver_argument_and_block_lookalikes() {
        for source in [
            "YAML.load(yaml)",
            "YAML.load_file(File.read(path))",
            "Psych.load(File.read(path))",
            "Other::YAML.load(File.read(path))",
            "yaml.load(File.read(path))",
            "YAML&.load(File.read(path))",
            "YAML.load(Other::File.read(path))",
            "YAML.load(file.read(path))",
            "YAML.load(File&.read(path))",
            "YAML.load(File.read)",
            "YAML.load(File.read(path, 100))",
            "YAML.load(File.read(path, encoding: 'UTF-8'))",
            "YAML.load(File.read(path) {})",
            "YAML.unsafe_load(File.read(path))",
        ] {
            assert!(
                correction_offenses(&YAMLFileRead, source).is_empty(),
                "{source}"
            );
        }
    }
    #[test]
    fn corrects_from_the_selector_on() {
        for (before, after) in [
            (
                "YAML.safe_load(File.read(path))\n",
                "YAML.safe_load_file(path)\n",
            ),
            (
                "YAML.load File.read(path), aliases: true\n",
                "YAML.load_file(path, aliases: true)\n",
            ),
            (
                "YAML.parse(File.read( # c\n  path)).x\n",
                "YAML.parse_file(path).x\n",
            ),
        ] {
            assert_correction(&YAMLFileRead, before, after);
        }
    }
    #[test]
    fn corrects_reads_of_the_null_device() {
        for receiver in ["YAML", "::YAML"] {
            for method in ["load", "safe_load", "parse"] {
                for path in ["File::NULL", "::File::NULL"] {
                    let source = format!("{receiver}.{method}(::File.read({path}))\n");
                    assert_correction(
                        &YAMLFileRead,
                        &source,
                        &format!("{receiver}.{method}_file({path})\n"),
                    );
                }
            }
        }
        assert_correction(
            &YAMLFileRead,
            "\u{feff}# encoding: UTF-8\r\nx = YAML.safe_load(File.read(File::NULL), fallback: 'empty', aliases: true) # keep\r\np __LINE__\r\n__END__\r\nraw\r\n",
            "\u{feff}# encoding: UTF-8\r\nx = YAML.safe_load_file(File::NULL, fallback: 'empty', aliases: true) # keep\r\np __LINE__\r\n__END__\r\nraw\r\n",
        );
    }
}
