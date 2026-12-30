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

/// What `rubocop -A` lists as corrected in all its passes, and the source it
/// leaves. A correction that clashes with another of its cop is left to the next
/// pass, and its offense is listed only there.
#[test]
fn an_offense_waits_with_its_correction_for_the_next_pass() {
    const REQUIRE: &str = "Style/RequireOrder";
    const START_WITH: &str = "Performance/StartWith";
    const MAGIC_COMMENT: &str = "Style/FrozenStringLiteralComment";
    const SLICE: &str = "Performance/ArraySemiInfiniteRangeSlice";
    const BIG_DECIMAL: &str = "Performance/BigDecimalWithNumericArgument";
    const QUANTIFIERS: &str = "Lint/RedundantRegexpQuantifiers";
    const SPLAT: &str = "Performance/CaseWhenSplat";
    const END: &str = "Layout/EndAlignment";
    for (before, after, corrected) in [
        // Two that belong to one place do not clash.
        (
            "require 'c'\nrequire 'd'\nrequire 'b'\nrequire 'a'\n",
            "require 'a'\nrequire 'b'\nrequire 'c'\nrequire 'd'\n",
            &[(3, 1, REQUIRE), (4, 1, REQUIRE)][..],
        ),
        (
            "/\\Aa/ =~ (x =~ /\\Ab/)\n",
            "(x.start_with?('b')).start_with?('a')\n",
            &[(1, 1, START_WITH), (1, 2, START_WITH)],
        ),
        // The outer slice first, although the inner one starts there too.
        (
            "a.slice(__LINE__..)[..2]\n",
            "# frozen_string_literal: true\na.drop(2).take(3)\n",
            &[(1, 1, SLICE), (1, 1, MAGIC_COMMENT), (2, 1, SLICE)],
        ),
        (
            "1.5.to_d(BigDecimal(1.5))\n",
            "# frozen_string_literal: true\nBigDecimal('1.5', BigDecimal('1.5'))\n",
            &[
                (1, 1, BIG_DECIMAL),
                (1, 1, MAGIC_COMMENT),
                (2, 30, BIG_DECIMAL),
            ],
        ),
        // Two pairs of quantifiers, which both lose the last one.
        (
            "x(/(?:(?:a?)+)+/)\n",
            "x(/(?:(?:a*))/)\n",
            &[
                (1, 11, QUANTIFIERS),
                (1, 11, QUANTIFIERS),
                (1, 13, QUANTIFIERS),
            ],
        ),
        // The line break before `end` goes after the text of its line, which
        // the branch that ends there clashes with.
        (
            "case a\nwhen *b\n  1\nwhen 2\n  1 end\n",
            "# frozen_string_literal: true\ncase a\nwhen 2\n  1\nwhen *b\n  1 \nend\n",
            &[
                (1, 1, MAGIC_COMMENT),
                (2, 1, SPLAT),
                (3, 1, SPLAT),
                (5, 5, END),
            ],
        ),
    ] {
        let mut cops: Vec<_> = corrected.iter().map(|(_, _, cop)| *cop).collect();
        cops.dedup();
        let config = format!("plugins: rubocop-performance\n{CONFIG}");
        let dir = bare_project(&[(".rubocop.yml", &config), ("a.rb", before)]);
        let out = Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(dir.path())
            .args(["-A", "--format", "emacs", "--only", &cops.join(","), "a.rb"])
            .output()
            .unwrap();
        let listed = String::from_utf8(out.stdout).unwrap();
        let expected: Vec<_> = (corrected.iter())
            .map(|(line, col, cop)| format!("a.rb:{line}:{col}: [Corrected] {cop}"))
            .collect();
        let listed: Vec<_> = (listed.lines())
            .map(|line| {
                let line = &line[line.rfind("a.rb:").unwrap()..];
                let (place, rest) = line.split_once(": ").unwrap();
                let cop = rest.split(": ").nth(1).unwrap();
                format!("{place}: {cop}")
            })
            .collect();
        assert_eq!(listed, expected, "{before}");
        let source = std::fs::read_to_string(dir.path().join("a.rb")).unwrap();
        assert_eq!(source, after);
    }
}
