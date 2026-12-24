//! `Lint/ErbNewArguments` — ERB's deprecated positional constructor arguments.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

pub struct ErbNewArguments;
impl Cop for ErbNewArguments {
    fn name(&self) -> &'static str {
        "Lint/ErbNewArguments"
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
        if call.name().as_slice() != b"new"
            || call.is_safe_navigation()
            || !call
                .receiver()
                .is_some_and(|receiver| ast::is_global_const(&receiver, &["ERB"]))
        {
            return;
        }
        // RuboCop counts an explicit &block as a block_pass argument too.
        // Braced and keyword hashes both map to its hash node, at any slot.
        let arguments = ast::call_arguments(&call);
        for (i, argument) in arguments.iter().skip(1).take(3).enumerate() {
            if matches!(
                argument,
                Node::HashNode { .. } | Node::KeywordHashNode { .. }
            ) {
                continue;
            }
            let location = argument.location();
            // Quote the reference source buffer, not UTF8-lossy raw bytes:
            // legacy argument/identifier data must survive in the suggestion.
            // The existing renderer projects declared encodings and explicitly
            // escapes bytes without a Unicode mapping; it never changes edits.
            let value = file.reference_source(location.as_slice());
            let message = match i {
                0 => "Passing safe_level with the 2nd argument of `ERB.new` is deprecated. Do not use it, and specify other arguments as keyword arguments.".into(),
                1 => format!("Passing trim_mode with the 3rd argument of `ERB.new` is deprecated. Use keyword argument like `ERB.new(str, trim_mode: {value})` instead."),
                _ => format!("Passing eoutvar with the 4th argument of `ERB.new` is deprecated. Use keyword argument like `ERB.new(str, eoutvar: {value})` instead."),
            };
            let (line, col) = file.reference_line_col(location.start_offset());
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(location.end_offset() - 1),
                message,
                correction: keyword_arguments(&arguments),
            });
        }
    }
}

fn hash<'pr>(node: &Node<'pr>) -> Option<ruby_prism::NodeList<'pr>> {
    node.as_hash_node()
        .map(|n| n.elements())
        .or_else(|| node.as_keyword_hash_node().map(|n| n.elements()))
}

/// The arguments with those after the first as keywords, as upstream
/// rewrites them: the 2nd is dropped, and so are the pairs of a hash other
/// than `trim_mode` and `eoutvar`, which the 3rd and 4th override.
fn keyword_arguments(arguments: &[Node<'_>]) -> Option<Correction> {
    let source = |node: &Node<'_>| {
        Some(
            std::str::from_utf8(node.location().as_slice())
                .ok()?
                .to_owned(),
        )
    };
    let (first, last) = (arguments.first()?, arguments.last()?);
    let mut keywords = [None, None];
    for pair in hash(last).iter().flat_map(|elements| elements.iter()) {
        let Some(pair) = pair.as_assoc_node() else {
            continue;
        };
        // `trim_mode:`, without its colon; not `"trim_mode":` or `:trim_mode =>`.
        let slot = match pair.key().location().as_slice() {
            b"trim_mode:" => 0,
            b"eoutvar:" => 1,
            _ => continue,
        };
        let name = ["trim_mode", "eoutvar"][slot];
        keywords[slot] = Some(match pair.value().as_implicit_node() {
            Some(_) => name.to_owned(),
            None => source(&pair.value())?,
        });
    }
    for (slot, keyword) in keywords.iter_mut().enumerate() {
        if let Some(argument) = arguments.get(slot + 2).filter(|n| hash(n).is_none()) {
            *keyword = Some(source(argument)?);
        }
    }
    let mut replacement = source(first)?;
    for (name, value) in ["trim_mode", "eoutvar"].iter().zip(&keywords) {
        if let Some(value) = value {
            replacement.push_str(&format!(", {name}: {value}"));
        }
    }
    Some(Correction {
        range: first.location().start_offset()..last.location().end_offset(),
        replacement,
    })
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's lint/erb_new_arguments_spec.rb
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Lint/ErbNewArguments")
            .collect()
    }
    #[test]
    fn all_pinned_source_and_control_fixtures() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/deprecated_constructors.json"
        ))
        .unwrap();
        for row in rows.iter().filter(|r| r["cop"] == "Lint/ErbNewArguments") {
            let source = row["source"].as_str().unwrap();
            let expected: Vec<(u32, u32, u32, String)> = crate::fixture::value(&row["findings"]);
            let found = offenses(source);
            assert_eq!(
                found
                    .iter()
                    .map(|o| (o.line, o.col, o.end_line, o.message.clone()))
                    .collect::<Vec<_>>(),
                expected,
                "{row}"
            );
        }
    }

    #[test]
    fn lead_legacy_argument_suggestions_preserve_trim_and_eoutvar_data() {
        for (source, col, value) in [
            (
                b"# encoding: ISO-8859-1\nERB.new(\"x\", nil, \"caf\xe9\")\n".as_slice(),
                19,
                "trim_mode: \"café\"",
            ),
            (
                b"# encoding: ISO-8859-1\nERB.new(\"x\", nil, \"-\", \"_out\xe9\")\n",
                24,
                "eoutvar: \"_outé\"",
            ),
        ] {
            let file = crate::source::SourceFile::new("example.rb".into(), source.to_vec());
            let parsed = crate::parser::parse(&file.bytes);
            assert_eq!(parsed.errors().count(), 0);
            file.record_encoding(&parsed);
            let mut found = Vec::new();
            assert!(
                crate::cops::run_cops(&[&super::ErbNewArguments], &parsed, &file, &mut found)
                    .is_empty()
            );
            let offense = found.iter().find(|o| o.col == col).unwrap();
            assert_eq!((offense.line, offense.end_line), (2, 2));
            assert!(offense.message.contains(value), "{offense:?}");
            assert!(!offense.message.contains('\u{fffd}'));
            assert!(found.iter().all(|o| o.correction.is_none()));
        }
    }

    #[test]
    fn encoded_literals_identifiers_multiline_and_binary_fallback_match_reference() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/deprecated_constructor_encodings.json"
        ))
        .unwrap();
        assert_eq!(rows.len(), 327);
        for row in rows {
            let hex = row["source_hex"].as_str().unwrap();
            let source = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let file = crate::source::SourceFile::new("example.rb".into(), source);
            let parsed = crate::parser::parse(&file.bytes);
            assert_eq!(parsed.errors().count(), 0, "{row}");
            file.record_encoding(&parsed);
            let mut found = Vec::new();
            assert!(
                crate::cops::run_cops(&[&super::ErbNewArguments], &parsed, &file, &mut found)
                    .is_empty()
            );
            let expected: Vec<(u32, u32, u32, String)> = crate::fixture::value(&row["findings"]);
            found.sort_by_key(|o| (o.line, o.col));
            assert_eq!(
                found
                    .iter()
                    .map(|o| (o.line, o.col, o.end_line, o.message.clone()))
                    .collect::<Vec<_>>(),
                expected,
                "{row}"
            );
        }
    }

    #[test]
    fn positional_arguments_have_exact_ranges_and_messages() {
        for prefix in ["", "::"] {
            for suffix in [
                "nil",
                "nil, '-'",
                "nil, '-', '@output_buffer'",
                "nil, '-', '@output_buffer', trim_mode: '-', eoutvar: '@output_buffer'",
                "nil, '-', trim_mode: '-', eoutvar: '@output_buffer'",
                "nil, trim_mode: '-'",
            ] {
                let source = format!("{prefix}ERB.new(str, {suffix})\n");
                let found = offenses(&source);
                let n = if suffix.contains("'@output_buffer', trim")
                    || suffix == "nil, '-', '@output_buffer'"
                {
                    3
                } else if suffix.starts_with("nil, '-'") {
                    2
                } else {
                    1
                };
                assert_eq!(found.len(), n, "{source}");
                for (i, o) in found.iter().enumerate() {
                    let col = [14, 19, 24][i] + prefix.len() as u32;
                    assert_eq!((o.line, o.col, o.end_line), (1, col, 1), "{source}");
                    let msg = match i {
                        0 => {
                            "Passing safe_level with the 2nd argument of `ERB.new` is deprecated. Do not use it, and specify other arguments as keyword arguments."
                        }
                        1 => {
                            "Passing trim_mode with the 3rd argument of `ERB.new` is deprecated. Use keyword argument like `ERB.new(str, trim_mode: '-')` instead."
                        }
                        _ => {
                            "Passing eoutvar with the 4th argument of `ERB.new` is deprecated. Use keyword argument like `ERB.new(str, eoutvar: '@output_buffer')` instead."
                        }
                    };
                    assert_eq!(o.message, msg);
                }
            }
        }
    }
    #[test]
    fn declared_utf8_mac_argument_columns_match_the_composed_reference_buffer() {
        for (encoding, columns) in [("UTF8-MAC", [14, 19, 24]), ("UTF-8", [15, 20, 25])] {
            for eol in ["\n", "\r\n"] {
                for (receiver, extra) in [("ERB", 0), ("::ERB", 2)] {
                    let source = format!(
                        "# coding: {encoding}{eol}{receiver}.new(\"e\u{301}\", nil, \"-\", \"_out\"){eol}"
                    );
                    let found = offenses(&source);
                    assert_eq!(found.len(), 3, "{source}");
                    for (offense, col) in found.iter().zip(columns) {
                        assert_eq!(
                            (offense.line, offense.col, offense.end_line),
                            (2, col + extra, 2),
                            "{source}"
                        );
                        assert!(offense.correction.is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn arguments_become_keywords() {
        for (before, after) in [
            ("str, nil", "str"),
            ("str, nil, '-'", "str, trim_mode: '-'"),
            (
                "str, nil, '-', '@output_buffer'",
                "str, trim_mode: '-', eoutvar: '@output_buffer'",
            ),
            ("str, nil, trim_mode: '-'", "str, trim_mode: '-'"),
            // An argument wins over a keyword, and other keywords go.
            (
                "str, nil, '-', trim_mode: '<', eoutvar: x, foo: 1, **z",
                "str, trim_mode: '-', eoutvar: x",
            ),
            ("str, nil, '-', :eoutvar => 1", "str, trim_mode: '-'"),
            ("str, nil, # c\n  '-'", "str, trim_mode: '-'"),
        ] {
            crate::cops::testing::assert_correction(
                &super::ErbNewArguments,
                &format!("ERB.new({before}).result\n"),
                &format!("ERB.new({after}).result\n"),
            );
        }
    }

    #[test]
    fn keyword_hashes_empty_calls_and_receiver_lookalikes_are_clean() {
        for source in [
            "ERB.new(str, trim_mode: '-', eoutvar: '@output_buffer')",
            "ERB.new(str)",
            "ERB.new",
            "ERB.new(str, {})",
            "ERB.new(str, {trim_mode: '-'})",
            "Other::ERB.new(str, nil)",
            "::Other::ERB.new(str, nil)",
            "(ERB).new(str, nil)",
            "ERB&.new(str, nil)",
            "erb.new(str, nil)",
            "ERB.allocate(str, nil)",
            "'ERB.new(str, nil)'",
            "# ERB.new(str, nil)\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
