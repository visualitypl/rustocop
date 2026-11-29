# frozen_string_literal: true

# Layout/EmptyLinesAroundBlockBody, which the cop reads through
# `for_enabled_cop`: disabled, a block's first and last statements get both
# line breaks.
RSpec.describe RuboCop::Cop::Layout::EmptyLinesAroundAccessModifier, :config do
  context 'when Layout/EmptyLinesAroundBlockBody is disabled' do
    let(:other_cops) do
      { 'Layout/EmptyLinesAroundBlockBody' => { 'Enabled' => false, 'EnforcedStyle' => 'no_empty_lines' } }
    end

    it 'corrects the sole statement of a block' do
      expect_offense(<<~RUBY)
        Module.new do
          private
          ^^^^^^^ Keep a blank line after `private`.
        end
      RUBY

      expect_correction(<<~RUBY)
        Module.new do
          private

        end
      RUBY
    end

    it 'corrects the first statement of a block after a comment' do
      expect_offense(<<~RUBY)
        Module.new do # a
          # b
          private
          ^^^^^^^ Keep a blank line before and after `private`.
          foo
        end
      RUBY

      expect_correction(<<~RUBY)
        Module.new do # a
          # b

          private

          foo
        end
      RUBY
    end
  end

  context 'when Layout/EmptyLinesAroundBlockBody is enabled with no_empty_lines' do
    let(:other_cops) do
      { 'Layout/EmptyLinesAroundBlockBody' => { 'Enabled' => true, 'EnforcedStyle' => 'no_empty_lines' } }
    end

    it 'adds no line break before the first statement of a block' do
      expect_offense(<<~RUBY)
        Module.new do # a
          # b
          private
          ^^^^^^^ Keep a blank line before and after `private`.
          foo
        end
      RUBY

      expect_correction(<<~RUBY)
        Module.new do # a
          # b
          private

          foo
        end
      RUBY
    end
  end
end
