# frozen_string_literal: true

# Lint/AssignmentInCondition's safe-assignment allowance, which the cop reads.
RSpec.describe RuboCop::Cop::Style::ParenthesesAroundCondition, :config do
  let(:cop_config) { { 'AllowSafeAssignment' => false } }

  context 'when Lint/AssignmentInCondition allows safe assignment' do
    let(:other_cops) do
      { 'Lint/AssignmentInCondition' => { 'Enabled' => true, 'AllowSafeAssignment' => true } }
    end

    it 'keeps the parentheses of a safe assignment' do
      expect_no_offenses(<<~RUBY)
        if (test = 10)
        end
      RUBY
    end
  end

  context 'when Lint/AssignmentInCondition does not allow safe assignment' do
    let(:other_cops) do
      { 'Lint/AssignmentInCondition' => { 'Enabled' => true, 'AllowSafeAssignment' => false } }
    end

    it 'registers an offense for the parentheses of a safe assignment' do
      expect_offense(<<~RUBY)
        if (test = 10)
           ^^^^^^^^^^^ Don't use parentheses around the condition of an `if`.
        end
      RUBY

      expect_correction(<<~RUBY)
        if test = 10
        end
      RUBY
    end
  end
end
