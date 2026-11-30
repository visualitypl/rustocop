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

  context "with RuboCop's default delimiters" do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]' } } }
    end

    it 'leaves as many of each delimiter unescaped, even where a comment follows' do
      expect_offense(<<~RUBY)
        x = [:"(]#[)", :b]
            ^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~RUBY)
        x = %i[(]#[) b]
      RUBY
    end

    it 'escapes `#` for %I only as `inspect` does' do
      expect_offense(<<~'RUBY')
        z = [:"\ta#b", :c]
            ^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        z = %I[\ta#b c]
      RUBY
    end

    it 'writes %I for a symbol that `inspect` escapes' do
      expect_offense(<<~'RUBY')
        z = [:"a\#{b", :c]
            ^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        z = %I[a\#{b c]
      RUBY
    end
  end

  context 'with angle brackets' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '<>' } } }
    end

    it 'leaves as many of each delimiter unescaped' do
      expect_offense(<<~RUBY)
        y = [:"a>#<b", :c]
            ^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~RUBY)
        y = %i<a>#<b c>
      RUBY
    end
  end

  context 'with the same delimiter twice' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '||' } } }
    end

    it 'escapes it twice' do
      expect_offense(<<~RUBY)
        [:"a|b", :c]
        ^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        %i|a\\|b c|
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

  context 'with Unicode escapes and Symbol#inspect' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'writes a Unicode escape as its character' do
      expect_offense(<<~'RUBY')
        x = [:"\u00e9", :a]
            ^^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        x = %i[é a]
      RUBY
    end

    it 'writes a bracketed Unicode escape as its character' do
      expect_offense(<<~'RUBY')
        x = [:"[\u4e2d]", :two]
            ^^^^^^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        x = %i[[中] two]
      RUBY
    end

    it 'writes a character as it is' do
      expect_offense(<<~'RUBY')
        x = [:"é", :a]
            ^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        x = %i[é a]
      RUBY
    end

    it 'decides %I by Symbol#inspect, which leaves a special global unquoted' do
      expect_offense(<<~'RUBY')
        x = [:$', :a]
            ^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        x = %i[$' a]
      RUBY
    end

    it 'decides %I by Symbol#inspect for the same name quoted' do
      expect_offense(<<~'RUBY')
        x = [:"$'", :a]
            ^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        x = %i[$' a]
      RUBY
    end
  end
end
