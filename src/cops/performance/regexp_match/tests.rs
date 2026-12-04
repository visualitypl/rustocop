use super::*;
use crate::cops::testing::{assert_correction, correction_offenses};

fn found(source: &str) -> Vec<(u32, u32, String)> {
    correction_offenses(&RegexpMatch, source)
        .into_iter()
        .map(|o| (o.line, o.col, o.message))
        .collect()
}

// Ported from rubocop-performance's regexp_match_spec.rb (MIT License,
// Copyright (c) 2012-26 Bozhidar Batsov).

const CONDITIONS: &[(&str, &str)] = &[
    ("\"foo\".match(re)", "\"foo\".match?(re)"),
    ("\"foo\".match(re, 1)", "\"foo\".match?(re, 1)"),
    ("/re/.match(foo)", "/re/.match?(foo)"),
    (":foo.match(re, 1)", ":foo.match?(re, 1)"),
    ("foo.match(/re/)", "foo.match?(/re/)"),
    ("/re/ =~ foo", "/re/.match?(foo)"),
    ("foo =~ /re/", "/re/.match?(foo)"),
    ("re =~ \"foo\"", "\"foo\".match?(re)"),
    ("re.=~(\"foo\")", "\"foo\".match?(re)"),
    ("re =~ :foo", ":foo.match?(re)"),
    ("re =~ foo", "re&.match?(foo)"),
    ("re =~ FOO", "FOO.match?(re)"),
    ("/re/ !~ foo", "!/re/.match?(foo)"),
    ("foo !~ /re/", "!/re/.match?(foo)"),
    ("re !~ foo", "!re&.match?(foo)"),
    ("FOO !~ re", "!FOO.match?(re)"),
    ("/re/ === foo", "/re/.match?(foo)"),
    ("/re/i === foo", "/re/i.match?(foo)"),
];

#[test]
fn rewrites_conditions_that_do_not_use_the_match() {
    for (condition, correction) in CONDITIONS {
        for (before, after) in [
            ("if C\n  do_something\nend\n", "if R\n  do_something\nend\n"),
            ("do_something unless C\n", "do_something unless R\n"),
            (
                "if cond\n  do_something\nelsif C\n  do_something2\nend\n",
                "if cond\n  do_something\nelsif R\n  do_something2\nend\n",
            ),
            (
                "case\nwhen C\n  do_something\nend\n",
                "case\nwhen R\n  do_something\nend\n",
            ),
            (
                "C ? do_something : do_something2\n",
                "R ? do_something : do_something2\n",
            ),
            (
                "def foo\n  if C\n    do_something\n  end\nend\n\ndef bar\n  do_something($~)\nend\n",
                "def foo\n  if R\n    do_something\n  end\nend\n\ndef bar\n  do_something($~)\nend\n",
            ),
            (
                "def foo\n  do_something($1)\n  if C\n    do_something2\n  end\nend\n",
                "def foo\n  do_something($1)\n  if R\n    do_something2\n  end\nend\n",
            ),
            (
                "class Foo\n  if C\n    do_something\n  end\n\n  def foo\n    $~\n  end\nend\n",
                "class Foo\n  if R\n    do_something\n  end\n\n  def foo\n    $~\n  end\nend\n",
            ),
            (
                "if C\n  do_something\n  C\n  $~\nend\n",
                "if R\n  do_something\n  C\n  $~\nend\n",
            ),
        ] {
            let before = before.replace('C', condition);
            let after = after.replace('C', condition).replace('R', correction);
            assert_eq!(found(&before).len(), 1, "{before}");
            assert_correction(&RegexpMatch, &before, &after);
        }
    }
}

#[test]
fn accepts_conditions_whose_match_is_used() {
    for (condition, _) in CONDITIONS {
        for var in [
            "$&",
            "$'",
            "$`",
            "$~",
            "$1",
            "$100",
            "$MATCH",
            "Regexp.last_match",
            "::Regexp.last_match",
            "Regexp.last_match(1)",
        ] {
            for source in [
                "def foo\n  if C\n    do_something(V)\n  end\nend\n",
                "def self.foo\n  if C\n    do_something(V)\n  end\nend\n",
                "def foo\n  return V if C\nend\n",
                "def foo\n  return V unless C\nend\n",
                "def foo\n  return if C\n\n  do_something(V)\nend\n",
                "def foo\n  bar do\n    if C\n      do_something\n    end\n  end\n  puts V\nend\n",
            ] {
                let source = source.replace('C', condition).replace('V', var);
                assert!(found(&source).is_empty(), "{source}");
            }
        }
    }
    for source in [
        "if /re/.match?(str)\n  do_something\nend\n",
        "code if match\n",
        "if /alias_(?<alias_id>.*)/ =~ something\n  do_something\nend\n",
        "if CONST.match(var)\n  do_something\nend\n",
        // Also: a condition in parentheses or negated, a subject `case`, a
        // literal block, a pattern guard, safe navigation.
        "if (foo =~ /re/)\nend\n",
        "if !(foo =~ /re/)\nend\n",
        "case x\nwhen foo =~ /re/\nend\n",
        "if foo.match(/re/) { }\nend\n",
        "case x\nin Integer if foo =~ /re/\nend\n",
        "if foo&.match(/re/)\nend\n",
        "while foo =~ /re/\nend\n",
    ] {
        assert!(found(source).is_empty(), "{source}");
    }
}

#[test]
fn messages() {
    assert_eq!(
        found("puts 1 if foo !~ /re/\n"),
        [(
            1,
            11,
            "Use `!match?` instead of `!~` when `MatchData` is not used.".to_owned()
        )]
    );
    assert_correction(
        &RegexpMatch,
        "puts 1 if foo !~ /re/\n",
        "puts 1 if !/re/.match?(foo)\n",
    );
    assert_eq!(
        found("def foo\n  /re/ === re\n\n  do_something if /re/ === re\nend\n"),
        [(
            4,
            19,
            "Use `match?` instead of `===` when `MatchData` is not used.".to_owned()
        )]
    );
}

#[test]
fn the_next_match_is_found_as_rubocop_searches() {
    // A match with a literal block ends the range; `$~` after it reads that
    // one.
    assert_eq!(
        found("def foo\n  if x =~ /re/\n    bar\n  end\n  baz.match(/a/) { }\n  puts $~\nend\n")
            .len(),
        1
    );
    // `unless … else` is `(if cond else_body body)`: the `else` branch is
    // searched first.
    assert!(found(
        "def parse(line)\n  unless line =~ /\\A#/\n    return if line.match(/\\A\\s*\\z/)\n  else\n    puts $~.pre_match\n    other = line =~ /x/\n  end\nend\n"
    )
    .is_empty());
    // RuboCop raises on an `e` or `s` option of a `match_with_lvasgn`, on
    // the way to the next match too.
    assert!(found("if /re/e =~ x\nend\n").is_empty());
    assert!(found("z = /re/e =~ q\nif x =~ /re/\nend\n").is_empty());
    assert_eq!(found("if /re/ii === x; foo; end\n").len(), 1);
}
