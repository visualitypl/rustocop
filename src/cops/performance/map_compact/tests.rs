use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

fn found(source: &str) -> Vec<(u32, u32)> {
    correction_offenses(&MapCompact, source)
        .into_iter()
        .map(|o| {
            assert_eq!(o.message, MSG);
            (o.line, o.col)
        })
        .collect()
}

// Ported from rubocop-performance's map_compact_spec.rb (MIT License,
// Copyright (c) 2012-26 Bozhidar Batsov).

#[test]
fn rewrites_map_compact() {
    for (before, after) in [
        (
            "collection.map(&:do_something).compact\n",
            "collection.filter_map(&:do_something)\n",
        ),
        (
            "collection.collect(&:do_something).compact\n",
            "collection.filter_map(&:do_something)\n",
        ),
        (
            "collection&.map(&:do_something)&.compact\n",
            "collection&.filter_map(&:do_something)\n",
        ),
        (
            "collection\n  .map(&:do_something).compact\n  .first\n",
            "collection\n  .filter_map(&:do_something)\n  .first\n",
        ),
        (
            "foo[1] ||= collection\n           .map(&:do_something).compact\n",
            "foo[1] ||= collection\n           .filter_map(&:do_something)\n",
        ),
        (
            "collection.map { |item| item.do_something }.compact.first\n",
            "collection.filter_map { |item| item.do_something }.first\n",
        ),
        (
            "collection\n  .map { |item| item.do_something }\n  .compact\n  .first\n",
            "collection\n  .filter_map { |item| item.do_something }\n  .first\n",
        ),
        (
            "collection.\n  map { |item| item.do_something }.\n  compact.\n  first\n",
            "collection.\n  filter_map { |item| item.do_something }.\n  first\n",
        ),
        (
            "collection.map { |item| item.do_something }.compact\n  .first\n",
            "collection.filter_map { |item| item.do_something }\n  .first\n",
        ),
        (
            "collection.map { |item|\n}.compact\n",
            "collection.filter_map { |item|\n}\n",
        ),
        (
            "collection.map { |item|\n}.compact.do_something\n",
            "collection.filter_map { |item|\n}.do_something\n",
        ),
        (
            "do_something(\n  collection.map { |item|\n  }.compact\n)\n",
            "do_something(\n  collection.filter_map { |item|\n  }\n)\n",
        ),
        // Also: the getter of a compound assignment or an assignment target
        // as the parent; a literal block on `compact` as the parent.
        (
            "x\n  .map(&:a)\n  .compact\n  .foo += 1\n",
            "x\n  .filter_map(&:a)\n  .foo += 1\n",
        ),
        (
            "x\n  .map(&:a)\n  .compact\n  .foo ||= 1\n",
            "x\n  .filter_map(&:a)\n  .foo ||= 1\n",
        ),
        (
            "x\n  .map(&:a)\n  .compact\n  .foo, b = 1, 2\n",
            "x\n  .filter_map(&:a)\n  .foo, b = 1, 2\n",
        ),
        (
            "begin\nrescue => x\n  .map(&:a)\n  .compact\n  .foo\nend\n",
            "begin\nrescue => x\n  .filter_map(&:a)\n  .foo\nend\n",
        ),
        (
            "x\n  .map { |y| y }\n  .compact { }\n  .first\n",
            "x\n  .filter_map { |y| y }\n   { }\n  .first\n",
        ),
    ] {
        assert_eq!(found(before).len(), 1, "{before}");
        assert_correction(&MapCompact, before, after);
    }
}

#[test]
fn accepts_other_shapes() {
    for source in [
        "collection.map(&:do_something).compact!\n",
        "collection.compact.map(&:do_something)\n",
        "collection.map { _1 }.compact\n",
        "collection.map { it }.compact\n",
        "collection.map(&method(:foo)).compact\n",
        "collection.map(1) { }.compact\n",
        "collection.map(&:a).compact(1)\n",
        "collection.filter_map(&:a)\n",
    ] {
        assert!(found(source).is_empty(), "{source}");
    }
}
