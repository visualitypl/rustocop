# frozen_string_literal: true

# Style/PercentLiteralDelimiters' PreferredDelimiters, which the correction
# to `%w` and `%W` reads.
RSpec.describe RuboCop::Cop::Style::WordArray, :config do
  context 'with other delimiters for %w and %W' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%w' => '<>', '%W' => '{}' } } }
    end

    it 'writes the %w delimiters' do
      expect_offense(<<~RUBY)
        ['one', 'two']
        ^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~RUBY)
        %w<one two>
      RUBY
    end

    it 'writes the %W delimiters' do
      expect_offense(<<~'RUBY')
        ["one\n", 'two']
        ^^^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        %W{one\n two}
      RUBY
    end

    it 'keeps the line breaks of a multiline array' do
      expect_offense(<<~RUBY)
        [
        ^ Use `%w` or `%W` for an array of words.
          'one',
          'two'
        ]
      RUBY

      expect_correction(<<~RUBY)
        %w<
          one
          two
        >
      RUBY
    end
  end

  context 'with a default only' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '{}' } } }
    end

    it 'writes the default delimiters' do
      expect_offense(<<~RUBY)
        ['one', 'two']
        ^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~RUBY)
        %w{one two}
      RUBY
    end
  end

  context 'with a delimiter that a Ruby replacement string reads' do
    let(:cop_config) { { 'WordRegex' => /\A[\w+]+\z/ } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%w' => '++' } } }
    end

    it 'replaces it as `gsub` does' do
      expect_offense(<<~RUBY)
        ['a+b', 'c']
        ^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~RUBY)
        %w+ab c+
      RUBY
    end
  end

  context 'with the same delimiter twice' do
    let(:cop_config) { { 'WordRegex' => /\A[\w|]+\z/ } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%w' => '||' } } }
    end

    it 'escapes it twice' do
      expect_offense(<<~RUBY)
        ['a|b', 'c']
        ^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        %w|a\\|b c|
      RUBY
    end
  end

  context 'with words that hold a delimiter' do
    let(:cop_config) { { 'WordRegex' => /\A[\w()]+\z/ } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()' } } }
    end

    it 'leaves as many of each unescaped' do
      expect_offense(<<~RUBY)
        ['a(b)', 'c']
        ^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~RUBY)
        %w(a(b) c)
      RUBY
    end

    it 'escapes both delimiters otherwise' do
      expect_offense(<<~RUBY)
        ['a(', 'b)c)']
        ^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        %w(a\( b\)c\))
      RUBY
    end
  end

  context 'with Unicode escapes' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'writes a Unicode escape as its character' do
      expect_offense(<<~'RUBY')
        x = ["\u00e9", "a"]
            ^^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        x = %w[é a]
      RUBY
    end

    it 'writes a character as it is' do
      expect_offense(<<~'RUBY')
        x = ["é", "a"]
            ^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        x = %w[é a]
      RUBY
    end

    it 'escapes a Unicode escape that needs %W as inspect does' do
      expect_offense(<<~'RUBY')
        x = ["\u00e9\n", "a"]
            ^^^^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        x = %W[é\n a]
      RUBY
    end
  end

  context 'in a binary file' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'escapes a word byte by byte' do
      expect_offense(<<~'RUBY')
        # encoding: binary
        v = ["é", "a"]
            ^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        # encoding: binary
        v = %W[\xC3\xA9 a]
      RUBY
    end

    it 'escapes a Unicode escape byte by byte' do
      expect_offense(<<~'RUBY')
        # encoding: binary
        v = ["\u00e9", "b"]
            ^^^^^^^^^^^^^^^ Use `%w` or `%W` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        # encoding: binary
        v = %W[\xC3\xA9 b]
      RUBY
    end
  end

  context 'with the brackets style and words in their encodings' do
    let(:cop_config) { { 'EnforcedStyle' => 'brackets' } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%i' => '[]', '%I' => '[]', '%w' => '[]', '%W' => '[]' } } }
    end

    it 'quotes a word as UTF-8' do
      expect_offense(<<~'RUBY')
        v = %W[\x01 a]
            ^^^^^^^^^^ Use `["\u0001", 'a']` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        v = ["\u0001", 'a']
      RUBY
    end

    it 'quotes a word byte by byte in a binary file' do
      expect_offense(<<~'RUBY')
        # encoding: binary
        v = %W[\x01 a]
            ^^^^^^^^^^ Use `["\x01", 'a']` for an array of words.
      RUBY

      expect_correction(<<~'RUBY')
        # encoding: binary
        v = ["\x01", 'a']
      RUBY
    end
  end
end
