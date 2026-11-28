# frozen_string_literal: true

# Literals that span lines: the parser gem splits one into a string per line
# only when more of it follows a newline, and ConsistentQuotesInMultiline
# checks concatenations and split literals as a whole.
RSpec.describe RuboCop::Cop::Style::StringLiterals, :config do
  context 'with double quotes' do
    let(:cop_config) { { 'EnforcedStyle' => 'double_quotes' } }

    it 'registers an offense for a literal ending in its only newline' do
      expect_offense(<<~RUBY)
        x = 'a
            ^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.
        '
      RUBY

      expect_correction(<<~'RUBY')
        x = "a\n"
      RUBY
    end

    it 'registers an offense for a tab' do
      expect_offense(<<~RUBY)
        x = 'a\tb'
            ^^^^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.
      RUBY

      expect_correction(<<~'RUBY')
        x = "a\tb"
      RUBY
    end

    it 'accepts split literals' do
      expect_no_offenses(<<~'RUBY')
        x = 'a

        '
        y = 'a\
        b'
      RUBY
    end
  end

  context 'with single quotes' do
    let(:cop_config) { { 'EnforcedStyle' => 'single_quotes' } }

    it 'registers an offense for a literal ending in its only newline' do
      expect_offense(<<~RUBY)
        x = "a
            ^^ Prefer single-quoted strings when you don't need string interpolation or special symbols.
        "
      RUBY

      expect_correction(<<~'RUBY')
        x = "a\n"
      RUBY
    end

    it 'accepts a continued line' do
      expect_no_offenses(<<~'RUBY')
        x = "a\
        b"
        y = "a\\
        b"
      RUBY
    end
  end

  context 'when ConsistentQuotesInMultiline is true with double quotes' do
    let(:cop_config) { { 'EnforcedStyle' => 'double_quotes', 'ConsistentQuotesInMultiline' => true } }

    it 'checks split literals, inside interpolations too' do
      expect_offense(<<~'RUBY')
        x = 'a
            ^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.

        '
        u = 'a' \
            ^^^^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.
          'b
          ^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.
        c'
        t = %q(a) \
            ^^^^^^^ Inconsistent quote style.
          'b'
        s = "#{'a' \
               ^^^^^ Prefer double-quoted strings unless you need single quotes to avoid extra backslashes for escaping.
          'b'}"
      RUBY

      expect_no_corrections
    end

    it 'accepts split literals with a line that could not be double-quoted' do
      expect_no_offenses(<<~'RUBY')
        z = 'a\
        b'
        r = 'a
        %b'
        q = 'a
        ?b'
      RUBY
    end
  end

  context 'when ConsistentQuotesInMultiline is true with single quotes' do
    let(:cop_config) { { 'EnforcedStyle' => 'single_quotes', 'ConsistentQuotesInMultiline' => true } }

    it 'checks a split part of a concatenation on its own' do
      expect_offense(<<~'RUBY')
        x = "a" \
          "b
          ^^ Prefer single-quoted strings when you don't need string interpolation or special symbols.
        c"
      RUBY

      expect_no_corrections
    end
  end
end
