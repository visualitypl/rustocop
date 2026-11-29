# frozen_string_literal: true

# Style/PercentLiteralDelimiters' PreferredDelimiters, which the correction
# to `%x` reads: its `%x`, else its `default`.
RSpec.describe RuboCop::Cop::Style::CommandLiteral, :config do
  let(:cop_config) { { 'EnforcedStyle' => 'percent_x' } }

  context 'with a %x entry' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%x' => '{}' } } }
    end

    it 'writes the %x delimiters' do
      expect_offense(<<~RUBY)
        foo = `ls`
              ^^^^ Use `%x` around command string.
      RUBY

      expect_correction(<<~RUBY)
        foo = %x{ls}
      RUBY
    end

    it 'writes the %x delimiters around several lines' do
      expect_offense(<<~RUBY)
        foo = `
              ^ Use `%x` around command string.
          ls
        `
      RUBY

      expect_correction(<<~RUBY)
        foo = %x{
          ls
        }
      RUBY
    end
  end

  context 'with a default only' do
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '<>' } } }
    end

    it 'writes the default delimiters' do
      expect_offense(<<~RUBY)
        `ls`
        ^^^^ Use `%x` around command string.
      RUBY

      expect_correction(<<~RUBY)
        %x<ls>
      RUBY
    end
  end

  context 'with the mixed style' do
    let(:cop_config) { { 'EnforcedStyle' => 'mixed' } }
    let(:other_cops) do
      { 'Style/PercentLiteralDelimiters' => { 'PreferredDelimiters' => { 'default' => '()', '%x' => '[]' } } }
    end

    it 'writes the %x delimiters around several lines' do
      expect_offense(<<~RUBY)
        `
        ^ Use `%x` around command string.
          ls
        `
      RUBY

      expect_correction(<<~RUBY)
        %x[
          ls
        ]
      RUBY
    end
  end
end
