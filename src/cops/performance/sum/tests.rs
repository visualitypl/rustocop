use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

const ONLY_WITH_INIT: Sum = Sum {
    only_sum_or_with_initial_value: true,
    safe_auto_correct: false,
};
const SAFE: Sum = Sum {
    only_sum_or_with_initial_value: false,
    safe_auto_correct: true,
};

/// The one offense of `source`, from the first `name` on: its message, and
/// whether it is correctable.
fn offense(cop: &Sum, source: &str, name: &str) -> (String, bool) {
    let offenses = correction_offenses(cop, source);
    let [offense] = &offenses[..] else {
        panic!("{source}: {offenses:?}");
    };
    let col = source.find(name).unwrap() + 1;
    assert_eq!((offense.line, offense.col as usize), (1, col), "{source}");
    (offense.message.clone(), offense.correction.is_some())
}

// Ported from rubocop-performance's sum_spec.rb (MIT License, Copyright (c)
// 2012-26 Bozhidar Batsov).

#[test]
fn rewrites_inject_with_an_initial_value() {
    for (before, bad, good) in [
        ("array.M(10, :+)", "M(10, :+)", "array.sum(10)"),
        ("array&.M(10, :+)", "M(10, :+)", "array&.sum(10)"),
        (
            "array.M(10) { |acc, elem| acc + elem }",
            "M(10) { |acc, elem| acc + elem }",
            "array.sum(10)",
        ),
        (
            "array&.M(10) { |acc, elem| acc + elem }",
            "M(10) { |acc, elem| acc + elem }",
            "array&.sum(10)",
        ),
        (
            "array.M(10) { |acc, elem| elem + acc }",
            "M(10) { |acc, elem| elem + acc }",
            "array.sum(10)",
        ),
        ("array.M(0, :+)", "M(0, :+)", "array.sum"),
        ("array.M 0, :+", "M(0, :+)", "array.sum"),
        ("array.M(0.0, :+)", "M(0.0, :+)", "array.sum(0.0)"),
        ("array.M(init, :+)", "M(init, :+)", "array.sum(init)"),
        ("array.M(0, &:+)", "M(0, &:+)", "array.sum"),
        // Also: other zeros and values, no receiver, a block of its own, and
        // a block over several lines.
        ("array.M(- 0x0, :+)", "M(- 0x0, :+)", "array.sum"),
        ("array.M(*init, :'+')", "M(*init, :+)", "array.sum(*init)"),
        ("array.M(a: 1, &:+)", "M(a: 1, &:+)", "array.sum(a: 1)"),
        ("M(1, :+)", "M(1, :+)", "sum(1)"),
        ("array.M(1, :+) { }", "M(1, :+)", "array.sum(1) { }"),
        (
            "array.M '' do |a, b,|\n  a.+ b\nend.size",
            "M('') { |a, b| a.+ b }",
            "array.sum('').size",
        ),
    ] {
        for method in ["inject", "reduce"] {
            let source = format!("{before}\n").replace('M', method);
            let bad = bad.replace('M', method);
            let sum = &good[good.find("sum").unwrap()..];
            let sum = sum.trim_end_matches(" { }").trim_end_matches(".size");
            let message = format!("Use `{sum}` instead of `{bad}`.");
            for cop in [Sum::default(), ONLY_WITH_INIT, SAFE] {
                let found = offense(&cop, &source, method);
                assert_eq!(found, (message.clone(), true), "{source}");
                assert_correction(&cop, &source, &format!("{good}\n"));
            }
        }
    }
}

#[test]
fn inject_without_an_initial_value() {
    let empty = |bad: &str| format!(", unless calling `{bad}` on an empty array.");
    for (before, bad, good) in [
        ("array.M(:+)", "M(:+)", "array.sum"),
        ("array.M(&:+)", "M(&:+)", "array.sum"),
        ("array.M :+", "M(:+)", "array.sum"),
        ("[1, 2, 3].M(:+)", "M(:+)", "[1, 2, 3].sum"),
        ("(array).M(:+)", "M(:+)", "(array).sum"),
    ] {
        for method in ["inject", "reduce"] {
            let source = format!("{before}\n").replace('M', method);
            let bad = bad.replace('M', method);
            let end = if source.starts_with('[') {
                ".".to_owned()
            } else {
                empty(&bad)
            };
            let message = format!("Use `sum` instead of `{bad}`{end}");
            let found = offense(&Sum::default(), &source, method);
            assert_eq!(found, (message.clone(), true), "{source}");
            assert_correction(&Sum::default(), &source, &format!("{good}\n"));
            assert_eq!(offense(&SAFE, &source, method), (message, false));
            assert!(correction_offenses(&ONLY_WITH_INIT, &source).is_empty());
        }
    }
    // Also: a block that adds counts whatever the setting, and on an empty
    // array.
    for cop in [Sum::default(), ONLY_WITH_INIT] {
        let source = "[].inject { |a, b| b + a }\n";
        let message = "Use `sum` instead of `inject { |a, b| b + a }`.";
        assert_eq!(offense(&cop, source, "inject"), (message.to_owned(), true));
        assert_correction(&cop, source, "[].sum\n");
    }
    // The block and the symbol are two offenses, of which the block's
    // correction is the first.
    let source = "x.inject(:+) { |a, b| a + b }\n";
    assert_eq!(correction_offenses(&Sum::default(), source).len(), 2);
    assert_correction(&Sum::default(), source, "x.sum(:+)\n");
}

#[test]
fn rewrites_the_sum_of_a_map() {
    for (before, dot, sum, after) in [
        (
            "array.M { |elem| elem ** 2 }.sum",
            ".",
            "sum",
            "array.sum { |elem| elem ** 2 }",
        ),
        (
            "array&.M { |elem| elem ** 2 }&.sum",
            "&.",
            "sum",
            "array&.sum { |elem| elem ** 2 }",
        ),
        ("array.M(&:count).sum", ".", "sum", "array.sum(&:count)"),
        ("array&.M(&:count)&.sum", "&.", "sum", "array&.sum(&:count)"),
        ("M(&:count).sum", ".", "sum", "sum(&:count)"),
        (
            "array.M(&:count).sum(10)",
            ".",
            "sum(10)",
            "array.sum(10, &:count)",
        ),
        (
            "array.M { |elem| elem ** 2 }.sum(10)",
            ".",
            "sum(10)",
            "array.sum(10) { |elem| elem ** 2 }",
        ),
        // Also: `map`'s dot in the message, 0, and what the correction drops.
        ("array.M(&f)&.sum(0)", ".", "sum", "array.sum(&f)"),
        ("array&.M { }.sum", "&.", "sum", "array&.sum { }"),
        (
            "array.M() do |a|\n  a\nend # x\n  .sum *a",
            ".",
            "sum(*a)",
            "array.sum(*a) do |a|\n  a\nend",
        ),
    ] {
        for method in ["map", "collect"] {
            let source = format!("{before}\n").replace('M', method);
            let message =
                format!("Use `{sum} {{ ... }}` instead of `{method} {{ ... }}{dot}{sum}`.");
            for cop in [Sum::default(), ONLY_WITH_INIT, SAFE] {
                let found = offense(&cop, &source, method);
                assert_eq!(found, (message.clone(), true), "{source}");
                assert_correction(&cop, &source, &format!("{after}\n"));
            }
        }
    }
    let message = "Use `sum { ... }` instead of `map { ... }.sum`.";
    let found = offense(&Sum::default(), "x.map(&:a).sum += 1\n", "map");
    assert_eq!(found.0, message);
}

#[test]
fn accepts_other_calls() {
    for source in [
        "[].inject(:+)",
        "array.reduce { |acc, elem| elem * 2 }",
        "array.sum",
        "array.map(&:count).sum { |elem| elem ** 2 }",
        "array.collect(&:count).sum(&:count)",
        // Also: other arguments, blocks and symbols.
        "%w[].inject(:+)",
        "array.inject(1, 2, :+)",
        "array.inject(:-)",
        "array.inject('+')",
        "array.inject(&plus)",
        "array.inject(1, 2) { |a, b| a + b }",
        "array.inject { _1 + _2 }",
        "array.inject { |a, b| a + b + 1 }",
        "array.inject { |a, b| (a + b) }",
        "array.inject { |a, b| a&.+(b) }",
        "array.inject { |a, (b)| a + b }",
        "array.map { _1 }.sum",
        "array.map { it }.sum",
        "array.map.sum",
        "array.map(1, &:count).sum",
        "array.map(&:count).sum(1, 2)",
        "array.map(&:count).sum(1) { }",
        "(array.map(&:count)).sum",
    ] {
        let offenses = correction_offenses(&Sum::default(), &format!("{source}\n"));
        assert!(offenses.is_empty(), "{source}");
    }
}
