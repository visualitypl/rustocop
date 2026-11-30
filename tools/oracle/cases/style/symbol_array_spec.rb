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

  context 'with names in their encodings' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'escapes an all-ASCII name as US-ASCII' do
      expect_offense(<<~'RUBY')
        v = [:"\x01", :a]
            ^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = %I[\x01 a]
      RUBY
    end

    it 'escapes DEL in an all-ASCII name as US-ASCII' do
      expect_offense(<<~'RUBY')
        v = [:"\x7f", :b]
            ^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = %I[\x7F b]
      RUBY
    end

    it 'escapes NUL from a Unicode escape as US-ASCII' do
      expect_offense(<<~'RUBY')
        v = [:"a\u0000", :e]
            ^^^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = %I[a\x00 e]
      RUBY
    end

    it 'escapes a control in a UTF-8 name as UTF-8' do
      expect_offense(<<~'RUBY')
        v = [:"é\x01", :d]
            ^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = %I[é\u0001 d]
      RUBY
    end

    it 'escapes a Unicode escape in a binary file byte by byte' do
      expect_offense(<<~'RUBY')
        # encoding: binary
        x = [:"\u4e2d", :two]
            ^^^^^^^^^^^^^^^^^ Use `%i` or `%I` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        # encoding: binary
        x = %I[\xE4\xB8\xAD two]
      RUBY
    end
  end

  context 'with the brackets style and names in their encodings' do
    let(:cop_config) { { 'EnforcedStyle' => 'brackets' } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'quotes an all-ASCII name byte by byte' do
      expect_offense(<<~'RUBY')
        v = %I[\x01 a]
            ^^^^^^^^^^ Use `[:"\x01", :a]` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = [:"\x01", :a]
      RUBY
    end

    it 'quotes DEL byte by byte' do
      expect_offense(<<~'RUBY')
        v = %I[\x7f a]
            ^^^^^^^^^^ Use `[:"\x7F", :a]` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = [:"\x7F", :a]
      RUBY
    end

    it 'quotes NUL byte by byte' do
      expect_offense(<<~'RUBY')
        v = %I[a\x00 b]
            ^^^^^^^^^^^ Use `[:"a\x00", :b]` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = [:"a\x00", :b]
      RUBY
    end

    it 'quotes a UTF-8 name as UTF-8' do
      expect_offense(<<~'RUBY')
        v = %I[\x01é \x02]
            ^^^^^^^^^^^^^^ Use `[:"\u0001é", :"\x02"]` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        v = [:"\u0001é", :"\x02"]
      RUBY
    end

    it 'quotes an all-ASCII name byte by byte in a US-ASCII file' do
      expect_offense(<<~'RUBY')
        # encoding: US-ASCII
        v = %I[\x01 a]
            ^^^^^^^^^^ Use `[:"\x01", :a]` for an array of symbols.
      RUBY

      expect_correction(<<~'RUBY')
        # encoding: US-ASCII
        v = [:"\x01", :a]
      RUBY
    end
  end
end
