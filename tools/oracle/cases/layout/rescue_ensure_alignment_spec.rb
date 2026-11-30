# frozen_string_literal: true

# A lambda block's anchor without Layout/BeginEndAlignment's start_of_line:
# the start of its send node's last line, the line of `->`.
RSpec.describe RuboCop::Cop::Layout::RescueEnsureAlignment, :config do
  context 'when Layout/BeginEndAlignment is disabled' do
    let(:other_cops) do
      { 'Layout/BeginEndAlignment' => { 'Enabled' => false, 'EnforcedStyleAlignWith' => 'start_of_line' } }
    end

    it 'registers an offense for a clause of a lambda block not aligned with its line' do
      expect_offense(<<~RUBY)
        f = 1; -> do
          a
          rescue
          ^^^^^^ `rescue` at 3, 2 is not aligned with `f = 1; -> do` at 1, 0.
        end
      RUBY

      expect_correction(<<~RUBY)
        f = 1; -> do
          a
        rescue
        end
      RUBY
    end

    it 'accepts a clause aligned with the line of `->` of a multi-line lambda' do
      expect_no_offenses(<<~RUBY)
        foo ->(a,
              b) do
          a
        rescue
        end
      RUBY
    end

    it 'accepts a clause aligned with an indented `->`' do
      expect_no_offenses(<<~RUBY)
        foo(
          ->(a,
            b) do
            a
          ensure
            b
          end
        )
      RUBY
    end
  end
end
