use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

fn found(cop: &RedundantEqualityComparisonBlock, source: &str) -> Vec<(u32, u32, String)> {
    correction_offenses(cop, source)
        .into_iter()
        .map(|o| (o.line, o.col, o.message))
        .collect()
}

fn assert_all(cop: &RedundantEqualityComparisonBlock, cases: &[(&str, &str)]) {
    for (block, pattern) in cases {
        for method in ["all?", "any?", "one?", "none?"] {
            let source = format!("items.{method} {block}\n");
            let message = format!("Use `{method}({pattern})` instead of block.");
            assert_eq!(found(cop, &source), [(1, 7, message)], "{source}");
            assert_correction(cop, &source, &format!("items.{method}({pattern})\n"));
        }
    }
}

#[test]
fn takes_the_pattern_instead_of_a_block() {
    // Ported from rubocop-performance's
    // redundant_equality_comparison_block_spec.rb (MIT License, Copyright (c)
    // 2012-26 Bozhidar Batsov).
    assert_all(
        &RedundantEqualityComparisonBlock::default(),
        &[
            ("{ |item| pattern === item }", "pattern"),
            ("{ |item| item == other }", "other"),
            ("{ |item| item.is_a?(Klass) }", "Klass"),
            ("{ |item| item.kind_of?(Klass) }", "Klass"),
            // Also: the sides of `==` swapped, `do`, and operands that use the
            // argument elsewhere than in an argument.
            ("{ |item| other == item }", "other"),
            ("do |item|\n  item == 1 # one\nend", "1"),
            ("{ |item| item == item }", "item"),
            ("{ |item| item === item }", "item"),
            ("{ |item| item.foo === item }", "item.foo"),
            ("{ |item| item == foo&.bar(item) }", "foo&.bar(item)"),
            ("{ |item| item == foo(item) { 1 } }", "foo(item) { 1 }"),
        ],
    );
    let cop = RedundantEqualityComparisonBlock::default();
    for (before, after) in [
        (
            "items.do_something.all? { |item| item == other }\n",
            "items.do_something.all?(other)\n",
        ),
        // Also: no receiver, `&.`, and arguments, which are dropped.
        ("all? { |x| x == 1 }\n", "all?(1)\n"),
        ("a&.all? { |x| x == 1 }\n", "a&.all?(1)\n"),
        ("a.all?(2) { |x| x == 1 }\n", "a.all?(1)\n"),
        // Also: a block-local variable as the one argument.
        ("a.all? { |;x| x == 1 }\n", "a.all?(1)\n"),
    ] {
        assert_correction(&cop, before, after);
    }
}

#[test]
fn takes_regexps_unless_allowed() {
    // Ported from rubocop-performance's
    // redundant_equality_comparison_block_spec.rb (MIT License, Copyright (c)
    // 2012-26 Bozhidar Batsov).
    let disallowed = RedundantEqualityComparisonBlock {
        allow_regexp_match: false,
    };
    assert_all(
        &disallowed,
        &[
            ("{ |item| item =~ pattern }", "pattern"),
            ("{ |item| item.match?(pattern) }", "pattern"),
        ],
    );
    let cop = RedundantEqualityComparisonBlock::default();
    for source in [
        "items.all? { |item| item =~ pattern }\n",
        "items.all? { |item| item.match?(pattern) }\n",
    ] {
        assert!(found(&cop, source).is_empty(), "{source}");
    }
    // `/re/ =~ x` is no `send` in RuboCop's AST.
    assert!(found(&disallowed, "items.all? { |x| /re/ =~ x }\n").is_empty());
}

#[test]
fn leaves_other_blocks_alone() {
    // Ported from rubocop-performance's
    // redundant_equality_comparison_block_spec.rb (MIT License, Copyright (c)
    // 2012-26 Bozhidar Batsov).
    let cop = RedundantEqualityComparisonBlock::default();
    for source in [
        "items.all? { |item| item === pattern }",
        "items.all?(other)",
        "items.all? { |key, _value| key == other }",
        "klasses.all? { |klass| item.is_a?(klass) }",
        "klasses.all? { |klass| item.kind_of?(klass) }",
        "items.all? { |item| item.do_something == other }",
        "items.all? { |item,| item == other }",
        "items.all? { |item| item == item.do_something }",
        "items.do_something { |item| item == other }",
        "items.any? { |item| item == do_something(item) }",
        "items.any? { |item| do_something(item) == item }",
        "items.any? { |item| item == do_something[0..item] }",
        "items.any? { |item| do_something[0..item] == item }",
        "items.any? { |item| }",
        "items.any? { }",
        // Also: other parameters and bodies, `&.`, a comma in a comment, and
        // calls without a receiver or an argument, which RuboCop raises on.
        "items.all? { |item; x| item == other }",
        "items.all? { |;item, x| item == other }",
        "items.all? { || item == other }",
        "items.all? { |*item| item == other }",
        "items.all? { |item # a, b\n| item == other }",
        "items.all? { _1 == other }",
        "items.all? { it == other }",
        "items.all? { |item| (item == other) }",
        "items.all? { |item| foo; item == other }",
        "items.all? { |item| item&.==(other) }",
        "items.all? { |item| item != other }",
        "items.all? { |item| item == foo(a: [item]) }",
        "items.all? { |item| item == foo(item:) }",
        "items.all? { |item| item.is_a? }",
        "items.all? { |item| is_a?(String) }",
    ] {
        assert!(found(&cop, &format!("{source}\n")).is_empty(), "{source}");
    }
}
