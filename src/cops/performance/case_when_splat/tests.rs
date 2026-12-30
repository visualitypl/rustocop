use super::*;
use crate::cops::testing::{assert_correction, correction_offenses, fix_all_until_stable};

/// The first line, column and last line of each offense.
fn found(source: &str) -> Vec<(u32, u32, u32)> {
    correction_offenses(&CaseWhenSplat, source)
        .into_iter()
        .map(|o| {
            assert_eq!(o.message, MSG);
            (o.line, o.col, o.end_line)
        })
        .collect()
}

#[test]
fn reports_splats_before_other_conditions() {
    // Ported from rubocop-performance's case_when_splat_spec.rb (MIT License,
    // Copyright (c) 2012-26 Bozhidar Batsov).
    for (source, lines) in [
        (
            "when *cond\n  bar\nwhen 4\n  foobar\nelse\n  baz\n",
            &[2][..],
        ),
        ("when *baz\n  bar\nwhen 4\n  foobar\n", &[2]),
        ("when *cond then bar\nwhen 4 then baz\n", &[2]),
        ("when *Foo, Bar\n  nil\n", &[2]),
        (
            "when *cond1\n  bar\nwhen *cond2\n  doo\nwhen 4\n  foobar\nelse\n  baz\n",
            &[2, 4],
        ),
        (
            "when *cond1\n  bar\nwhen 8\n  barfoo\nwhen *SOME_CONSTANT\n  doo\nwhen 4\n  foobar\nelse\n  baz\n",
            &[2, 6],
        ),
        (
            "when *cond1\n  bar\nwhen 8\n  barfoo\nwhen *cond2\n  doo\nwhen 4\n  foobar\nwhen *cond3\n  doofoo\nelse\n  baz\n",
            &[2, 6],
        ),
        ("when *cond\n  bar\nwhen *[1, 2]\n  baz\n", &[2]),
        ("when cond1, *cond2\n  bar\nwhen cond3\n  baz\n", &[2]),
        ("when 1\n  bar\nelse\n  baz\n", &[]),
        ("when 4\n  foobar\nwhen *cond\n  bar\nelse\n  baz\n", &[]),
        (
            "when 4\n  foobar\nwhen *cond1\n  bar\nwhen *cond2\n  doo\nelse\n  baz\n",
            &[],
        ),
        (
            "when *[1, 2]\n  bar\nwhen *[3, 4]\n  bar\nwhen 5\n  baz\n",
            &[],
        ),
        ("when *[1, 2]\n  bar\n", &[]),
        // Also: one offense for a branch.
        ("when *a, 1, *b, 2\n  1\n", &[2]),
    ] {
        let source = format!("case foo\n{source}end\n");
        let expected: Vec<_> = lines.iter().map(|&line| (line, 1, line)).collect();
        assert_eq!(found(&source), expected, "{source}");
    }
    assert_eq!(
        found("case x\nwhen 1,\n     *a,\n     2\nend\n"),
        [(2, 1, 3)]
    );
}

#[test]
fn moves_the_branches_to_the_end() {
    // Ported from rubocop-performance's case_when_splat_spec.rb (MIT License,
    // Copyright (c) 2012-26 Bozhidar Batsov).
    for (before, after) in [
        (
            "when *cond\n  # bar\n  # bar\n    # bar\nwhen 3\n  baz\n",
            "when 3\n  baz\nwhen *cond\n  # bar\n  # bar\n    # bar\n",
        ),
        (
            "when *Foo, Bar, Baz\n  nil\n",
            "when Bar, Baz, *Foo\n  nil\n",
        ),
        (
            "when *Foo, Bar\n  nil\nwhen FooBar\n  1\n",
            "when FooBar\n  1\nwhen Bar, *Foo\n  nil\n",
        ),
        (
            "when *Foo, Bar, *Baz, Qux\n  nil\nwhen FooBar\n  1\n",
            "when FooBar\n  1\nwhen Bar, Qux, *Foo, *Baz\n  nil\n",
        ),
        (
            "when *cond\n  bar\nwhen 3\n  baz\n",
            "when 3\n  baz\nwhen *cond\n  bar\n",
        ),
        (
            "when *cond1\n  bar\nwhen *cond2\n  foobar\nwhen 5\n  baz\n",
            "when 5\n  baz\nwhen *cond1\n  bar\nwhen *cond2\n  foobar\n",
        ),
        (
            "when *cond1\n  bar\nwhen 3\n  doo\nwhen *cond2\n  foobar\nwhen 6\n  baz\n",
            "when 3\n  doo\nwhen 6\n  baz\nwhen *cond1\n  bar\nwhen *cond2\n  foobar\n",
        ),
        (
            "when *cond then bar\nwhen 4 then baz\n",
            "when 4 then baz\nwhen *cond then bar\n",
        ),
        (
            "when *cond\n  bar\nwhen *[1, 2]\n  baz\n",
            "when *[1, 2]\n  baz\nwhen *cond\n  bar\n",
        ),
        (
            "when cond1, *cond2\n  bar\nwhen cond3\n  baz\n",
            "when cond3\n  baz\nwhen cond1, *cond2\n  bar\n",
        ),
        (
            "when *[cond1, cond2], *cond3\n  bar\nwhen cond4\n  baz\n",
            "when cond4\n  baz\nwhen *[cond1, cond2], *cond3\n  bar\n",
        ),
        (
            "when *cond1, *[cond2, cond3]\n  bar\nwhen cond4\n  baz\n",
            "when cond4\n  baz\nwhen *cond1, *[cond2, cond3]\n  bar\n",
        ),
        // Also: comments after the branch or inside it end up on its last
        // line, at their columns, and `;` becomes `then`.
        (
            "when *a # c\n  1\n  # d\n  2\nwhen 3 # e\n  4 # f\n",
            "when 3 # e\n  4\nwhen *a\n  1\n  # d\n  2        # c\n  # d # f\n",
        ),
        (
            "when *a; 1\nwhen 2; 3\nelse 4\n",
            "when 2; 3\nwhen *a then 1\nelse 4\n",
        ),
        // The last branch is moved behind and has its splats sorted.
        (
            "when *a\n  1\nwhen *b, 2\n  3\n",
            "when 2, *b\n  3\nwhen *a\n  1\n",
        ),
    ] {
        assert_correction(
            &CaseWhenSplat,
            &format!("case foo\n{before}end\n"),
            &format!("case foo\n{after}end\n"),
        );
    }
    assert_correction(
        &CaseWhenSplat,
        "def check\n  case foo\n  when *cond\n    bar\n  when 3\n    baz\n  end\nend\n",
        "def check\n  case foo\n  when 3\n    baz\n  when *cond\n    bar\n  end\nend\n",
    );
}

/// RuboCop looks a branch up by what it is made of, and so takes the first of
/// equal branches for each of them.
#[test]
fn takes_the_first_of_equal_branches() {
    // The second branch is written a second time, and not removed.
    assert_correction(
        &CaseWhenSplat,
        "case x\nwhen *a\n  1\nwhen *a then 1\nwhen 2\n  3\nend\n",
        "case x\nwhen *a then 1\nwhen 2\n  3\nwhen *a\n  1\nwhen *a then 1\nend\n",
    );
    // The range to remove would end before it starts: the check stops there.
    let source =
        "case x\nwhen *a\n  1\nwhen 2\n  2\nwhen *a\n  1\nwhen *b\n  1\nwhen 3\n  3\nend\n";
    assert_eq!(found(source), [(2, 1, 2)]);
}

/// The second branch goes where it was, which alone changes nothing, and
/// still after the first.
#[test]
fn keeps_a_move_that_changes_nothing_by_itself() {
    let before = "case x\nwhen *a\n  1\nwhen 1, *b\n  1\nwhen 1, *b\n  1\nend\n";
    let after = "case x\nwhen 1, *b\n  1\nwhen *a\n  1\nwhen 1, *b\n  1\nend\n";
    assert_correction(&CaseWhenSplat, before, after);
}

/// Splats alone, one of them of an array literal, are replaced by the same,
/// which undoes what another cop removes inside them.
#[test]
fn replaces_conditions_that_are_in_order() {
    let source = "case a\nwhen 2\n  2\nwhen *(b), *[]\n  1\nend\n";
    let cops: [&dyn Cop; 2] = [
        &CaseWhenSplat,
        &crate::cops::style::RedundantParentheses::default(),
    ];
    assert_eq!(found(source), [(4, 1, 4)]);
    assert_eq!(
        fix_all_until_stable(&cops[1..], source),
        source.replace("(b)", "b")
    );
    assert_eq!(fix_all_until_stable(&cops, source), source);
}
