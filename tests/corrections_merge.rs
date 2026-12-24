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
