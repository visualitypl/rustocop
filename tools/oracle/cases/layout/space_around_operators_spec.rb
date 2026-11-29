# frozen_string_literal: true

# Layout/HashAlignment's EnforcedHashRocketStyle, which the cop reads through
# `for_cop`: with `table`, the rockets of a hash whose pairs are not on one
# line are left to that cop.
RSpec.describe RuboCop::Cop::Layout::SpaceAroundOperators, :config do
  context 'when Layout/HashAlignment uses the table style for hash rockets' do
    let(:other_cops) { { 'Layout/HashAlignment' => { 'EnforcedHashRocketStyle' => 'table' } } }

    it 'accepts a hash with a single pair' do
      expect_no_offenses(<<~RUBY)
        { 1=>2 }
      RUBY
    end

    it 'accepts keyword arguments on separate lines' do
      expect_no_offenses(<<~RUBY)
        foo(
          1=>2,
          **bar
        )
      RUBY
    end

    it 'checks a nested hash whose pairs share a line' do
      expect_offense(<<~RUBY)
        {
          1=>{ 2=>3, 4=>5 },
                ^^ Surrounding space missing for operator `=>`.
                      ^^ Surrounding space missing for operator `=>`.
          a: b
        }
      RUBY

      expect_correction(<<~RUBY)
        {
          1=>{ 2 => 3, 4 => 5 },
          a: b
        }
      RUBY
    end

    it 'checks pairs that share a line with a heredoc opener' do
      expect_offense(<<~RUBY)
        { 1=><<~A, 2=>3 }
           ^^ Surrounding space missing for operator `=>`.
                    ^^ Surrounding space missing for operator `=>`.
          x
        A
      RUBY

      expect_correction(<<~RUBY)
        { 1 => <<~A, 2 => 3 }
          x
        A
      RUBY
    end
  end
end
