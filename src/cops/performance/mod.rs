//! The Performance department: the cops of the rubocop-performance plugin
//! (v1.27.0, MIT License, Copyright (c) 2012-26 Bozhidar Batsov), which a
//! run has when its config loads the plugin.
use super::Cop;

mod ancestors_include;
mod array_semi_infinite_range_slice;
mod big_decimal_with_numeric_argument;
mod bind_call;
mod block_given_with_explicit_block;
mod caller;
mod case_when_splat;
mod casecmp;
mod chain_array_allocation;
mod collection_literal_in_loop;
mod compare_with_block;
mod concurrent_monotonic_time;
mod constant_regexp;
mod count;
mod delete_prefix;
mod delete_suffix;
mod detect;
mod double_start_end_with;
mod end_with;
mod fixed_size;
mod flat_map;
mod inefficient_hash_search;
mod io_readlines;
mod map_compact;
mod map_method_chain;
mod method_object_as_block;
mod open_struct;
mod range_include;
mod redundant_block_call;
mod redundant_equality_comparison_block;
mod redundant_match;
mod redundant_merge;
mod redundant_sort_block;
mod redundant_split_regexp_argument;
mod redundant_string_chars;
mod regexp_match;
pub(crate) mod regexp_metacharacter;
mod reverse_each;
mod reverse_first;
mod select_map;
mod size;
mod sort_block;
mod sort_reverse;
mod squeeze;
mod start_with;
mod string_bytesize;
mod string_identifier_argument;
mod string_include;
mod string_replacement;
mod sum;
mod times_map;
mod unfreeze_string;
mod uri_default_parser;
mod zip_without_block;

pub use ancestors_include::AncestorsInclude;
pub use array_semi_infinite_range_slice::ArraySemiInfiniteRangeSlice;
pub use big_decimal_with_numeric_argument::BigDecimalWithNumericArgument;
pub use bind_call::BindCall;
pub use block_given_with_explicit_block::BlockGivenWithExplicitBlock;
pub use caller::Caller;
pub use case_when_splat::CaseWhenSplat;
pub use casecmp::Casecmp;
pub use chain_array_allocation::ChainArrayAllocation;
pub use collection_literal_in_loop::CollectionLiteralInLoop;
pub use compare_with_block::CompareWithBlock;
pub use concurrent_monotonic_time::ConcurrentMonotonicTime;
pub use constant_regexp::ConstantRegexp;
pub use count::Count;
pub use delete_prefix::DeletePrefix;
pub use delete_suffix::DeleteSuffix;
pub use detect::Detect;
pub use double_start_end_with::DoubleStartEndWith;
pub use end_with::EndWith;
pub use fixed_size::FixedSize;
pub use flat_map::FlatMap;
pub use inefficient_hash_search::InefficientHashSearch;
pub use io_readlines::IoReadlines;
pub use map_compact::MapCompact;
pub use map_method_chain::MapMethodChain;
pub use method_object_as_block::MethodObjectAsBlock;
pub use open_struct::OpenStruct;
pub use range_include::RangeInclude;
pub use redundant_block_call::RedundantBlockCall;
pub use redundant_equality_comparison_block::RedundantEqualityComparisonBlock;
pub use redundant_match::RedundantMatch;
pub use redundant_merge::RedundantMerge;
pub use redundant_sort_block::RedundantSortBlock;
pub use redundant_split_regexp_argument::RedundantSplitRegexpArgument;
pub use redundant_string_chars::RedundantStringChars;
pub use regexp_match::RegexpMatch;
pub use reverse_each::ReverseEach;
pub use reverse_first::ReverseFirst;
pub use select_map::SelectMap;
pub use size::Size;
pub use sort_reverse::SortReverse;
pub use squeeze::Squeeze;
pub use start_with::StartWith;
pub use string_bytesize::StringBytesize;
pub use string_identifier_argument::StringIdentifierArgument;
pub use string_include::StringInclude;
pub use string_replacement::StringReplacement;
pub use sum::Sum;
pub use times_map::TimesMap;
pub use unfreeze_string::UnfreezeString;
pub use uri_default_parser::UriDefaultParser;
pub use zip_without_block::ZipWithoutBlock;

/// The plugin's name, as `plugins` and `require` give it.
pub const PLUGIN: &str = "rubocop-performance";

/// All the plugin's cops, ported or not, in the order its
/// `lib/rubocop/cop/performance.rb` registers them: the order of RuboCop's
/// registry, which its name suggestions keep.
pub const NAMES: &[&str] = &[
    "Performance/AncestorsInclude",
    "Performance/ArraySemiInfiniteRangeSlice",
    "Performance/BigDecimalWithNumericArgument",
    "Performance/BindCall",
    "Performance/BlockGivenWithExplicitBlock",
    "Performance/Caller",
    "Performance/CaseWhenSplat",
    "Performance/Casecmp",
    "Performance/CollectionLiteralInLoop",
    "Performance/CompareWithBlock",
    "Performance/ConcurrentMonotonicTime",
    "Performance/ConstantRegexp",
    "Performance/Count",
    "Performance/DeletePrefix",
    "Performance/DeleteSuffix",
    "Performance/Detect",
    "Performance/DoubleStartEndWith",
    "Performance/EndWith",
    "Performance/FixedSize",
    "Performance/FlatMap",
    "Performance/InefficientHashSearch",
    "Performance/MapCompact",
    "Performance/MapMethodChain",
    "Performance/MethodObjectAsBlock",
    "Performance/OpenStruct",
    "Performance/RangeInclude",
    "Performance/IoReadlines",
    "Performance/RedundantBlockCall",
    "Performance/RedundantEqualityComparisonBlock",
    "Performance/RedundantMatch",
    "Performance/RedundantMerge",
    "Performance/RedundantSortBlock",
    "Performance/RedundantSplitRegexpArgument",
    "Performance/RedundantStringChars",
    "Performance/RegexpMatch",
    "Performance/ReverseEach",
    "Performance/ReverseFirst",
    "Performance/SelectMap",
    "Performance/Size",
    "Performance/SortReverse",
    "Performance/Squeeze",
    "Performance/StringBytesize",
    "Performance/StartWith",
    "Performance/StringIdentifierArgument",
    "Performance/StringInclude",
    "Performance/StringReplacement",
    "Performance/Sum",
    "Performance/TimesMap",
    "Performance/UnfreezeString",
    "Performance/UriDefaultParser",
    "Performance/ChainArrayAllocation",
    "Performance/ZipWithoutBlock",
];

/// `Enumerable.instance_methods + [:each]` of the Ruby RuboCop runs on
/// (3.2, with `set` loaded).
const ENUMERABLE_METHODS: &[&str] = &[
    "all?",
    "any?",
    "chain",
    "chunk",
    "chunk_while",
    "collect",
    "collect_concat",
    "compact",
    "count",
    "cycle",
    "detect",
    "drop",
    "drop_while",
    "each",
    "each_cons",
    "each_entry",
    "each_slice",
    "each_with_index",
    "each_with_object",
    "entries",
    "filter",
    "filter_map",
    "find",
    "find_all",
    "find_index",
    "first",
    "flat_map",
    "grep",
    "grep_v",
    "group_by",
    "include?",
    "inject",
    "lazy",
    "map",
    "max",
    "max_by",
    "member?",
    "min",
    "min_by",
    "minmax",
    "minmax_by",
    "none?",
    "one?",
    "partition",
    "reduce",
    "reject",
    "reverse_each",
    "select",
    "slice_after",
    "slice_before",
    "slice_when",
    "sort",
    "sort_by",
    "sum",
    "take",
    "take_while",
    "tally",
    "to_a",
    "to_h",
    "to_set",
    "uniq",
    "zip",
];

/// The department's cops.
pub(crate) fn cops() -> Vec<Box<dyn Cop>> {
    vec![
        Box::new(AncestorsInclude),
        Box::new(ArraySemiInfiniteRangeSlice),
        Box::new(BigDecimalWithNumericArgument),
        Box::new(BindCall),
        Box::new(BlockGivenWithExplicitBlock),
        Box::new(Caller),
        Box::new(ChainArrayAllocation),
        Box::new(Casecmp),
        Box::new(CaseWhenSplat),
        Box::new(CollectionLiteralInLoop::default()),
        Box::new(CompareWithBlock),
        Box::new(ConcurrentMonotonicTime),
        Box::new(ConstantRegexp),
        Box::new(Count),
        Box::new(DeletePrefix::default()),
        Box::new(DeleteSuffix::default()),
        Box::new(Detect::default()),
        Box::new(DoubleStartEndWith::default()),
        Box::new(EndWith::default()),
        Box::new(FixedSize),
        Box::new(FlatMap::default()),
        Box::new(InefficientHashSearch),
        Box::new(IoReadlines),
        Box::new(MapCompact),
        Box::new(MapMethodChain),
        Box::new(MethodObjectAsBlock),
        Box::new(OpenStruct),
        Box::new(RangeInclude),
        Box::new(RedundantBlockCall),
        Box::new(RedundantEqualityComparisonBlock::default()),
        Box::new(RedundantMatch),
        Box::new(RedundantMerge::default()),
        Box::new(RedundantSortBlock),
        Box::new(RedundantSplitRegexpArgument),
        Box::new(RedundantStringChars),
        Box::new(RegexpMatch),
        Box::new(ReverseEach),
        Box::new(ReverseFirst),
        Box::new(SelectMap),
        Box::new(Size),
        Box::new(SortReverse),
        Box::new(Squeeze),
        Box::new(StartWith::default()),
        Box::new(StringBytesize),
        Box::new(StringIdentifierArgument),
        Box::new(StringInclude),
        Box::new(StringReplacement),
        Box::new(Sum::default()),
        Box::new(TimesMap),
        Box::new(UnfreezeString),
        Box::new(UriDefaultParser),
        Box::new(ZipWithoutBlock),
    ]
}
