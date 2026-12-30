//! What one pass writes when several cops correct the same code. The expected
//! sources are RuboCop's after one pass of `rubocop -A`.
use std::process::Command;

use crate::support::cli::bare_project;

const CONFIG: &str =
    "AllCops:\n  SuggestExtensions: false\n  TargetRubyVersion: 3.4\n  NewCops: disable\n";

#[test]
fn cops_correct_between_the_edits_of_other_cops() {
    for (cops, before, after) in [
        (
            "Style/ExplicitBlockArgument",
            "def m\n  a { |x| yield x }\n  b { |y| yield y }\nend\n",
            "def m(&block)\n  a(&block)\n  b(&block)\nend\n",
        ),
        (
            "Style/StringLiterals,Lint/AssignmentInCondition",
            "if x = y[\"a\"]\n  c\nend\n",
            "if (x = y['a'])\n  c\nend\n",
        ),
        (
            "Style/SpecialGlobalVars,Style/FrozenStringLiteralComment",
            "puts $!, $$\n",
            "# frozen_string_literal: true\nrequire 'English'\nputs $ERROR_INFO, $PROCESS_ID\n",
        ),
        (
            "Style/CommentedKeyword,Style/DefWithParentheses",
            "class A # some comment\n  def b() # other \n  end\nend\n",
            "# some comment\nclass A\n# other \n  def b\n  end\nend\n",
        ),
        (
            "Style/MutableConstant,Style/StringLiterals,Style/PercentLiteralDelimiters",
            "FOO = \"a\"\nBAR = [1, 2]\nBAZ = %w(a b)\n",
            "FOO = 'a'.freeze\nBAR = [1, 2].freeze\nBAZ = %w[a b].freeze\n",
        ),
        (
            "Style/MethodDefParentheses,Style/StringLiterals",
            "def f x, y = \"a\"\nend\n",
            "def f(x, y = 'a')\nend\n",
        ),
        (
            "Style/RedundantReturn,Style/StringLiterals,Layout/SpaceInsideHashLiteralBraces",
            "def f\n  return \"a\", {b: \"c\"}\nend\n",
            "def f\n  ['a', { b: 'c' }]\nend\n",
        ),
        (
            "Lint/AmbiguousOperatorPrecedence,Style/StringLiterals",
            "x = a && b || c && \"d\"\n",
            "x = (a && b) || (c && 'd')\n",
        ),
        (
            "Lint/AmbiguousBlockAssociation,Style/StringLiterals",
            "foo bar { \"x\" }, 1\nexpect foo { \"x\" }\n",
            "foo bar { 'x' }, 1\nexpect(foo { 'x' })\n",
        ),
        (
            "Lint/AmbiguousRegexpLiteral,Style/RegexpLiteral",
            "p /a\\//\np(/x/)\n",
            "p(%r{a/})\np(/x/)\n",
        ),
        (
            "Style/SymbolProc,Style/BlockDelimiters,Style/SingleLineDoEndBlock",
            "foo.bar { |x| x.baz }\nfoo do |x| x.baz end\n",
            "foo.bar { |x| x.baz }\nfoo { |x|\n x.baz \n}\n",
        ),
        (
            "Style/NestedTernaryOperator,Style/StringLiterals",
            "a ? b ? \"c\" : d : e\n",
            "if a\nb ? 'c' : d\nelse\ne\nend\n",
        ),
        (
            "Style/SoleNestedConditional,Style/StringLiterals",
            "if a && b\n  if c || d\n    puts \"x\"\n  end\nend\n",
            "if a && b && (c || d)\n    puts 'x'\n  end\n",
        ),
        (
            "Style/SafeNavigation,Style/StringLiterals",
            "foo && foo.bar(\"x\")\nif foo\n  foo.baz(\"x\")\nend\n",
            "foo&.bar('x')\nfoo&.baz('x')\n",
        ),
        (
            "Style/UnpackFirst,Style/StringLiterals",
            "x.unpack(\"a\").first\n",
            "x.unpack1('a')\n",
        ),
        (
            "Style/BarePercentLiterals,Style/PercentQLiterals,Style/PercentLiteralDelimiters,Style/RedundantPercentQ",
            "x = %(a \"b\")\ny = %q(it's)\nz = %Q(\"a\" 'b')\n",
            "x = %(a \"b\")\ny = \"it's\"\nz = %(\"a\" 'b')\n",
        ),
        (
            "Style/IfUnlessModifierOfIfUnless,Style/StringLiterals",
            "x = \"a\" if b unless c\n",
            "unless c\nx = 'a' if b\nend\n",
        ),
        (
            "Style/StructInheritance,Style/StringLiterals",
            "class A < Struct.new(:a, \"b\"); end\n",
            "A = Struct.new(:a, 'b')\n",
        ),
        (
            "Lint/Loop,Style/StringLiterals",
            "begin\n  a \"x\"\nend while b\n",
            "loop do\n  a 'x'\nbreak unless b\nend\n",
        ),
        (
            "Lint/AmbiguousRange,Style/StringLiterals",
            "x = 1..2 + a[\"b\"]\ny = a || b..c\n",
            "x = 1..(2 + a['b'])\ny = (a || b)..c\n",
        ),
    ] {
        let dir = bare_project(&[(".rubocop.yml", CONFIG), ("a.rb", before)]);
        let out = Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(dir.path())
            .args(["-A", "--fix-passes", "1", "--only", cops, "a.rb"])
            .output()
            .unwrap();
        let corrected = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
        assert_eq!(corrected, after, "{cops}: {out:?}");
    }
}

/// RuboCop's cop fails on a correction that clashes with an earlier one of its
/// own, and does not report that offense in the pass.
#[test]
fn an_offense_whose_correction_clashes_waits_for_the_next_pass() {
    const REQUIRE: &str = "Style/RequireOrder: Sort `require` in alphabetical order.";
    const START_WITH: &str = "Performance/StartWith: Use `String#start_with?` instead of a regex match anchored to the beginning of the string.";
    for (cop, before, after, listed) in [
        // Two that belong to one place do not clash.
        (
            "Style/RequireOrder",
            "require 'c'\nrequire 'd'\nrequire 'b'\nrequire 'a'\n",
            "require 'a'\nrequire 'b'\nrequire 'c'\nrequire 'd'\n",
            vec![(3, 1, REQUIRE), (4, 1, REQUIRE)],
        ),
        (
            "Performance/StartWith",
            "/\\Aa/ =~ (x =~ /\\Ab/)\n",
            "(x.start_with?('b')).start_with?('a')\n",
            vec![(1, 1, START_WITH), (1, 2, START_WITH)],
        ),
    ] {
        let config = format!("plugins: rubocop-performance\n{CONFIG}");
        let dir = bare_project(&[(".rubocop.yml", &config), ("a.rb", before)]);
        let out = Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(dir.path())
            .args(["-A", "--format", "emacs", "--only", cop, "a.rb"])
            .output()
            .unwrap();
        let corrected = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
        assert_eq!(corrected, after, "{out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let found: Vec<_> = (stdout.lines())
            .map(|line| line.split_once("a.rb:").unwrap().1)
            .collect();
        let listed: Vec<_> = (listed.into_iter())
            .map(|(line, col, message)| format!("{line}:{col}: C: [Corrected] {message}"))
            .collect();
        assert_eq!(found, listed);
    }
}
