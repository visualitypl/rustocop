# frozen_string_literal: true

# Layout/SpaceBeforeBlockBraces' EnforcedStyle, which the cop reads while
# that cop is enabled: `no_space` accepts a brace block right after `super`.
RSpec.describe RuboCop::Cop::Layout::SpaceAroundKeyword, :config do
  context 'when Layout/SpaceBeforeBlockBraces is no_space' do
    let(:other_cops) { { 'Layout/SpaceBeforeBlockBraces' => { 'EnforcedStyle' => 'no_space' } } }

    it 'accepts a numbered-parameter brace block right after `super`' do
      expect_no_offenses(<<~RUBY)
        def each
          super{ _1 }
        end
      RUBY
    end

    it 'accepts a brace block right after a zsuper in a condition' do
      expect_no_offenses(<<~RUBY)
        def each
          x if super{}
        end
      RUBY
    end

    it 'still registers an offense for `BEGIN`' do
      expect_offense(<<~RUBY)
        BEGIN{}
        ^^^^^ Space after keyword `BEGIN` is missing.
      RUBY

      expect_correction(<<~RUBY)
        BEGIN {}
      RUBY
    end
  end
end
