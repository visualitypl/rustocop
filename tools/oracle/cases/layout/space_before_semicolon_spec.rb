# frozen_string_literal: true

# Layout/SpaceInsideBlockBraces' EnforcedStyle, which the cop reads through
# `for_cop`: `no_space` asks for no space after a lambda's `{` either.
RSpec.describe RuboCop::Cop::Layout::SpaceBeforeSemicolon, :config do
  context 'when Layout/SpaceInsideBlockBraces is no_space' do
    let(:other_cops) { { 'Layout/SpaceInsideBlockBraces' => { 'EnforcedStyle' => 'no_space' } } }

    it 'registers an offense for a space between a lambda brace and a semicolon' do
      expect_offense(<<~RUBY)
        -> { ; }
            ^ Space found before semicolon.
      RUBY

      expect_correction(<<~RUBY)
        -> {; }
      RUBY
    end
  end
end
