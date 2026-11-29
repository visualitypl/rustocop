# frozen_string_literal: true

# Style/PercentLiteralDelimiters' PreferredDelimiters, which the correction
# to `%i` and `%I` reads.
RSpec.describe RuboCop::Cop::Style::SymbolArray, :config do
  context 'with other delimiters for %i and %I' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '{}', '%I' => '<>' } } }
    end

    it 'writes the %i delimiters' do
      expect_offense(<<~RUBY)
        [:one, :two]
        ^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~RUBY)
        %i{one two}
      RUBY
    end

    it 'escapes a delimiter without its pair' do
      expect_offense(<<~RUBY)
        [:"a{b", :c]
        ^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        %i{a\{b c}
      RUBY
    end

    it 'leaves a delimiter pair unescaped' do
      expect_offense(<<~RUBY)
        [:"a{b}", :c]
        ^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~RUBY)
        %i{a{b} c}
      RUBY
    end

    it 'writes the %I delimiters' do
      expect_offense(<<~'RUBY')
        [:"\tone", :two]
        ^^^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        %I<\tone two>
      RUBY
    end
  end

  context 'with parentheses' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()' } } }
    end

    it 'leaves the parentheses of a symbol unescaped' do
      expect_offense(<<~RUBY)
        [:"a(b)", :c]
        ^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~RUBY)
        %i(a(b) c)
      RUBY
    end
  end
end
