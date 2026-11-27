# frozen_string_literal: true

RSpec.describe RuboCop::Cop::Layout::MultilineMethodCallIndentation, :config do
  context 'when EnforcedStyle is indented' do
    let(:cop_config) { { 'EnforcedStyle' => 'indented' } }

    it 'indents a chain on a hash literal in a hash pair two steps from the key' do
      expect_offense(<<~RUBY)
        foo bar: {a: 1}
          .merge(b)
          ^^^^^^ Use 2 (not -4) spaces for indenting an expression spanning multiple lines.
      RUBY

      expect_correction(<<~RUBY)
        foo bar: {a: 1}
                .merge(b)
      RUBY
    end

    it 'measures later calls from the hash pair key once one was checked' do
      expect_offense(<<~RUBY)
        foo bar: {a: 1}
                .merge(b)
        x = y
            .z
            ^^ Use 2 (not -2) spaces for indenting an expression in an assignment spanning multiple lines.
      RUBY

      expect_correction(<<~RUBY)
        foo bar: {a: 1}
                .merge(b)
        x = y
          .z
      RUBY
    end
  end

  context 'when EnforcedStyle is indented_relative_to_receiver' do
    let(:cop_config) { { 'EnforcedStyle' => 'indented_relative_to_receiver' } }

    it 'indents from the call on a hash literal' do
      expect_offense(<<~RUBY)
        {a: 1}.merge(b)
          .c
          ^^ Indent `.c` 2 spaces more than `.merge` on line 1.
      RUBY

      expect_correction(<<~RUBY)
        {a: 1}.merge(b)
                .c
      RUBY
    end

    it 'indents from the call on parentheses that end on its line' do
      expect_offense(<<~RUBY)
        (a + b).foo
          .bar
          ^^^^ Indent `.bar` 2 spaces more than `.foo` on line 1.
      RUBY

      expect_correction(<<~RUBY)
        (a + b).foo
                 .bar
      RUBY
    end
  end
end
