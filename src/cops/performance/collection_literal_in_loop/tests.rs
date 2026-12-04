use super::*;
use crate::cops::testing::correction_offenses;

fn found(cop: &CollectionLiteralInLoop, source: &str) -> Vec<(u32, u32, String)> {
    correction_offenses(cop, source)
        .into_iter()
        .map(|o| (o.line, o.col, o.message))
        .collect()
}

fn message(class: &str) -> String {
    format!(
        "Avoid immutable {class} literals in loops. It is better to extract it into a local variable or a constant."
    )
}

// Ported from rubocop-performance's collection_literal_in_loop_spec.rb
// (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).

#[test]
fn reports_literals_in_loops() {
    let cop = CollectionLiteralInLoop::default();
    for (head, tail) in [
        ("while true", "end"),
        ("until i < 100", "end"),
        ("for i in 1..100", "end"),
        ("begin", "end while i < 100"),
        ("begin", "end until i < 100"),
        ("loop do", "end"),
        ("array.all? do |e|", "end"),
        ("all? do |e|", "end"),
    ] {
        for (literal, call, class) in [
            ("[1, 2, 3]", "[1, 2, 3].include?(1)", "Array"),
            ("{ foo: :bar }", "{ foo: :bar }.key?(:foo)", "Hash"),
        ] {
            let _ = literal;
            let source =
                format!("{head}\n  {call}\nend_placeholder\n").replace("end_placeholder", tail);
            assert_eq!(found(&cop, &source), [(2, 3, message(class))], "{source}");
        }
    }
    assert_eq!(
        found(&cop, "each do\n  { foo: :bar }.include?(:foo)\nend\n"),
        [(2, 3, message("Hash"))]
    );
}

#[test]
fn accepts_other_literals_and_calls() {
    let cop = CollectionLiteralInLoop::default();
    for source in [
        "[1, 2, 3].include?(e)\n",
        "{ foo: :bar }.key?(:foo)\n",
        "loop do\n  [1, 2, variable].include?(e)\nend\n",
        "loop do\n  { foo: { bar: variable } }.key?(:foo)\nend\n",
        "[[1, 2, 3] | [2, 3, 4]].each { |e| puts e }\n",
        "({ foo: :bar }.merge(baz: :quux)).each { |k, v| puts k + v }\n",
        "loop do\n  [1, nil, 3].compact!\nend\n",
        "loop do\n  { foo: :bar, baz: nil }.select! { |_k, v| !v.nil? }\nend\n",
        "loop do\n  array = [1, nil, 3]\nend\n",
        "while x < 100\n  puts x\nend\n",
        "loop do\n  array.all? { |x| x > 100 }\nend\n",
        // Ruby 3.4 optimizes `include?` of these.
        "loop do\n  [1, 2].include?(e)\nend\n",
        "loop do\n  [1, 2].include?(@a.b.c)\nend\n",
        "loop do\n  [1, 2].include?('s')\nend\n",
        "loop do\n  [1, 2].include?(self)\nend\n",
        // Also: a numbered block is no `block`, and a structurally equal
        // literal in the loop's receiver hides it.
        "x.each { _1; [1, 2].first }\n",
        "[1, 2].each { [1, 2].first }\n",
        "loop do\n  [1, 2]&.first\nend\n",
        // Keyword arguments are a `hash` too; RuboCop's equality ignores
        // number spellings and `__LINE__`'s position.
        "foo(a: 1).each do\n  { a: 1 }.key?(:a)\nend\n",
        "[__LINE__].each { [__LINE__].first }\n",
        "[0x1].each { [1].first }\n",
    ] {
        assert!(found(&cop, source).is_empty(), "{source}");
    }
    for source in [
        "loop do\n  [1, 2].include?(1)\nend\n",
        "loop do\n  [1, 2].include?(x(1))\nend\n",
        "loop do\n  [1, 2].include?(:a)\nend\n",
        "[1, 3].each { [1, 2].first }\n",
        "x.each_slice([1, 2].size) { }\n",
        // A compound index assignment's getter, and `- 1`, a literal.
        "loop do\n  [1, 2][0] += 1\nend\n",
        "loop { [- 1].first }\n",
    ] {
        assert_eq!(found(&cop, source).len(), 1, "{source}");
    }
    let two = CollectionLiteralInLoop { min_size: 2 };
    assert!(found(&two, "while true\n  [1].include?(e)\nend\n").is_empty());
    assert!(found(&two, "while i < 100\n  { foo: :bar }.key?(:foo)\nend\n").is_empty());
}
