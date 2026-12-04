use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

fn found(cop: &RedundantMerge, source: &str) -> Vec<(u32, u32, String)> {
    correction_offenses(cop, source)
        .into_iter()
        .map(|o| (o.line, o.col, o.message))
        .collect()
}

fn corrects(before: &str, after: &str) {
    assert_correction(&RedundantMerge::default(), before, after);
}

fn accepts(source: &str) {
    assert!(
        found(&RedundantMerge::default(), source).is_empty(),
        "{source}"
    );
}

// Ported from rubocop-performance's redundant_merge_spec.rb (MIT License,
// Copyright (c) 2012-26 Bozhidar Batsov).

#[test]
fn rewrites_one_pair() {
    corrects("hash.merge!(a: 1)\n", "hash[:a] = 1\n");
    corrects(
        "hash.merge!(\"abc\" => \"value\")\n",
        "hash[\"abc\"] = \"value\"\n",
    );
    assert_eq!(
        found(&RedundantMerge::default(), "hash.merge!(a: 1)\n"),
        [(
            1,
            1,
            "Use `hash[:a] = 1` instead of `hash.merge!(a: 1)`.".to_owned()
        )]
    );
}

#[test]
fn rewrites_several_pairs_on_a_pure_receiver() {
    corrects(
        "hash = {}\nhash.merge!(a: 1, b: 2)\n",
        "hash = {}\nhash[:a] = 1\nhash[:b] = 2\n",
    );
    accepts("hash.merge!(a: 1, b: 2)\n");
    accepts("merge!(foo: 1, bar: 2)\n");
    corrects(
        "hash = {}\nbegin\n  hash.merge!(a: 1, b: 2)\nend\n",
        "hash = {}\nbegin\n  hash[:a] = 1\n  hash[:b] = 2\nend\n",
    );
    // Only the program's sole statement has no parent to indent within.
    corrects("  @h.merge!(a: 1, b: 2)\n", "  @h[:a] = 1\n@h[:b] = 2\n");
    corrects(
        "x\n  @h.merge!(a: 1, b: 2)\n",
        "x\n  @h[:a] = 1\n  @h[:b] = 2\n",
    );
    let three = "hash = {}\nhash.merge!(a: 1, b: 2, c: 3)\n";
    accepts(three);
    assert_eq!(found(&RedundantMerge { max_pairs: 3 }, three).len(), 1);
    assert!(
        found(
            &RedundantMerge { max_pairs: 1 },
            "hash = {}\nhash.merge!(a: 1, b: 2)\n"
        )
        .is_empty()
    );
}

#[test]
fn rewrites_a_modifier_condition_into_a_block() {
    for kw in ["if", "unless", "while", "until"] {
        corrects(
            &format!("hash = {{}}\nhash.merge!(a: 1, b: 2) {kw} condition1 && condition2\n"),
            &format!(
                "hash = {{}}\n{kw} condition1 && condition2\n  hash[:a] = 1\n  hash[:b] = 2\nend\n"
            ),
        );
        corrects(
            &format!("hash = {{}}\nbegin\n  hash.merge!(a: 1, b: 2) {kw} condition1\nend\n"),
            &format!(
                "hash = {{}}\nbegin\n  {kw} condition1\n    hash[:a] = 1\n    hash[:b] = 2\n  end\nend\n"
            ),
        );
    }
}

#[test]
fn accepts_splats_empty_hashes_and_used_values() {
    accepts("foo.merge!(**bar)\n");
    accepts("foo.merge!(baz: qux, **bar)\n");
    accepts("foo.merge!({})\n");
    accepts("variable = hash.merge!(a: 1)\nputs variable\n");
    accepts(
        "foo.each_with_object({}) do |f, hash|\n  changes = hash.merge!(a: 1, b: 2)\n  why_are_you_doing_this?\nend\n",
    );
    // Also: safe navigation, another argument.
    accepts("hash&.merge!(a: 1)\n");
    accepts("hash.merge!({a: 1}, b)\n");
    accepts("hash.merge!(a: 1) { }\n");
}

#[test]
fn the_object_built_by_each_with_object_is_unused() {
    for (before, after) in [
        (
            "foo.each_with_object({}) do |f, hash|\n  hash.merge!(a: 1, b: 2)\nend\n",
            "foo.each_with_object({}) do |f, hash|\n  hash[:a] = 1\n  hash[:b] = 2\nend\n",
        ),
        (
            "foo.each_with_object({}) do |f, hash|\n  some_method\n  hash.merge!(a: 1, b: 2)\nend\n",
            "foo.each_with_object({}) do |f, hash|\n  some_method\n  hash[:a] = 1\n  hash[:b] = 2\nend\n",
        ),
        (
            "foo.each_with_object({}) do |f, hash|\n  hash.merge!(a: 1, b: 2)\n  why_are_you_doing_this?\nend\n",
            "foo.each_with_object({}) do |f, hash|\n  hash[:a] = 1\n  hash[:b] = 2\n  why_are_you_doing_this?\nend\n",
        ),
        (
            "foo.each_with_object(bar) do |f, hash|\n  hash[:a].merge!(b: \"\")\nend\n",
            "foo.each_with_object(bar) do |f, hash|\n  hash[:a][:b] = \"\"\nend\n",
        ),
        (
            "foo.each_with_object(bar) do |f, hash|\n  hash[:a][:b].merge!(c: \"\")\nend\n",
            "foo.each_with_object(bar) do |f, hash|\n  hash[:a][:b][:c] = \"\"\nend\n",
        ),
        (
            "foo.each_with_object(bar) do |f, hash|\n  hash.bar.merge!(c: \"\")\nend\n",
            "foo.each_with_object(bar) do |f, hash|\n  hash.bar[:c] = \"\"\nend\n",
        ),
    ] {
        corrects(before, after);
    }
    // Not the block's object, not its body, or not `each_with_object`.
    accepts("foo.each_with_object({}) do |f, hash|\n  other.merge!(a: 1)\nend\n");
    accepts("foo.each_with_object({}) do |f, hash|\n  x(hash.merge!(a: 1))\nend\n");
    accepts("foo.each_with_object({}) { _2.merge!(a: 1) }\n");
    accepts("foo.each_with_index do |f, hash|\n  hash.merge!(a: 1)\nend\n");
    accepts("foo.each_with_object({}) do |f, (hash, x)|\n  hash.merge!(a: 1)\nend\n");
}
