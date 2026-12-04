use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

fn found(source: &str) -> Vec<(u32, u32, String)> {
    correction_offenses(&StringReplacement, source)
        .into_iter()
        .map(|o| (o.line, o.col, o.message))
        .collect()
}

// Ported from rubocop-performance's string_replacement_spec.rb (MIT
// License, Copyright (c) 2012-26 Bozhidar Batsov).

#[test]
fn accepts_patterns_that_are_not_one_literal_character() {
    for method in ["gsub", "gsub!"] {
        for source in [
            "'abc'.M('ab', 'de')",
            "'abc'.M(pattern, 'de')",
            "'abc'.M('a', replacement)",
            "'abc'.M('a')",
            "'abc'.M('a') { |s| s.upcase }",
            "'abc'.M(\"#{a}\", 'de')",
            "'abc'.M('a', \"#{b}\")",
            "'abc'.M(//, '1')",
            "'abc'.M(Regexp.new(''), '1')",
            "'abc'.M(Regexp.new(//), '1')",
            "'abc'.M(/a/i, '1')",
            "'abc'.M(Regexp.new(/a/i), '1')",
            "'abc'.M('', '1')",
            "'abc'.M('a', 'ab')",
            "'abc'.M('ab', 'd')",
        ] {
            let source = format!("{}\n", source.replace(".M", &format!(".{method}")));
            assert!(found(&source).is_empty(), "{source}");
        }
    }
    for source in [
        "'abc'.insert(2, 'a')",
        "'abc'.gsub(/a/, 'def')",
        "'abc'.gsub(/a+/, 'def')",
        "'abc'.gsub(/^/, '')",
        "'abc'.gsub(/./, 'a')",
        "'abc'.gsub(/[a-z]/, 'd')",
        "\"abc\".gsub(/\\s/, \"d\")",
        "\"abc\".gsub(/#{foo}/, \"d\")",
        "\"abc\".gsub(Regexp.new(\"#{foo}\"), \"d\")",
        "\"abc\".gsub(Regexp.new(/#{foo}/), \"d\")",
        // Also: a regexp in two parts, `::Regexp`, a block on the regexp.
        "'abc'.gsub(/a\n/, 'd')",
        "'abc'.gsub(::Regexp.new('a'), 'd')",
        "'abc'.gsub(Regexp.new('a') { }, 'd')",
    ] {
        let source = format!("{source}\n");
        assert!(found(&source).is_empty(), "{source}");
    }
}

#[test]
fn rewrites_one_character_replacements() {
    for (before, after, message) in [
        (
            "'abc'.gsub(/ /, '')",
            "'abc'.delete(' ')",
            "Use `delete` instead of `gsub`.",
        ),
        (
            "'abc'&.gsub(/ /, '')",
            "'abc'&.delete(' ')",
            "Use `delete` instead of `gsub`.",
        ),
        (
            "'abc'.gsub(/\\n/, ',')",
            "'abc'.tr(\"\\n\", ',')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'/abc'.gsub(%r{a}, 'd')",
            "'/abc'.tr('a', 'd')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'abc'.gsub(Regexp.new('b'), '2')",
            "'abc'.tr('b', '2')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'abc'.gsub(Regexp.new(/b/), '2')",
            "'abc'.tr('b', '2')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'123'.gsub(Regexp.compile('1'), 'a')",
            "'123'.tr('1', 'a')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'a + c'.gsub('+', '-')",
            "'a + c'.tr('+', '-')",
            "Use `tr` instead of `gsub`.",
        ),
        (
            "'abc'.gsub!('a', '1')",
            "'abc'.tr!('a', '1')",
            "Use `tr!` instead of `gsub!`.",
        ),
        (
            "'abc'.gsub!('a', '')",
            "'abc'.delete!('a')",
            "Use `delete!` instead of `gsub!`.",
        ),
        (
            "'abc'.gsub 'a', ''",
            "'abc'.delete 'a'",
            "Use `delete` instead of `gsub`.",
        ),
    ] {
        let before = format!("{before}\n");
        let col = before
            .find(".gsub")
            .or(before.find("&.gsub").map(|i| i + 1))
            .unwrap() as u32
            + 2;
        assert_eq!(found(&before), [(1, col, message.to_owned())], "{before}");
        assert_correction(&StringReplacement, &before, &format!("{after}\n"));
    }
}

#[test]
fn reads_values_as_rubocops_ast_holds_them() {
    // A static squiggly heredoc that a line continuation folds into one
    // `str`, here "\n".
    assert_correction(
        &StringReplacement,
        "x.gsub('a', <<~X)\n  \\\n\nX\n",
        "x.tr('a', <<~X)\n  \\\n\nX\n",
    );
    assert_eq!(found("x.gsub(<<~X, '')\n  \\\n\nX\n").len(), 1);
    // The adapter emits one `str` of the first decoded line only.
    assert_eq!(found("x.gsub(\"\\x0a\n\", 'b')\n").len(), 1);
    // `regex, options = *node` makes an empty `#{}` the options, so `i` is
    // not looked at.
    assert_correction(
        &StringReplacement,
        "x.gsub(/a#{}/i, '')\n",
        "x.delete('a')\n",
    );
    // A multibyte character in a file of another encoding is one character
    // in RuboCop's UTF-8 buffer.
    for source in [
        b"# encoding: euc-jp\nx.gsub(\"\xa4\xa2\", 'x')\n".to_vec(),
        b"# encoding: shift_jis\nx.gsub('a', '\x82\xa0')\n".to_vec(),
    ] {
        let file = crate::source::SourceFile::new(std::path::PathBuf::from("example.rb"), source);
        let result = crate::parser::parse(&file.bytes);
        let mut found = vec![];
        crate::cops::run_cops(&[&StringReplacement], &result, &file, &mut found);
        assert_eq!(found.len(), 1, "{:?}", file.bytes);
    }
}
