# frozen_string_literal: true

# Layout/SpaceInsideBlockBraces' EnforcedStyle, which the cop reads through
# `for_cop`: `no_space` accepts a closing brace right after a semicolon.
RSpec.describe RuboCop::Cop::Layout::SpaceAfterSemicolon, :config do
  context 'when Layout/SpaceInsideBlockBraces is no_space' do
    let(:other_cops) { { 'Layout/SpaceInsideBlockBraces' => { 'EnforcedStyle' => 'no_space' } } }

    it 'accepts a lambda brace right after a semicolon' do
      expect_no_offenses(<<~RUBY)
        -> { x;}
      RUBY
    end

    it 'still registers an offense before other tokens' do
      expect_offense(<<~RUBY)
        test { x;y }
                ^ Space missing after semicolon.
      RUBY

      expect_correction(<<~RUBY)
        test { x; y }
      RUBY
    end
  end
end
