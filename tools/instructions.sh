#!/bin/sh
# Compares the instructions that rustocop executes on a fixed corpus, counted
# with valgrind's cachegrind, between a base revision and the checked-out
# tree. Fails when a scenario needs more than $limit % more instructions.
#
#   tools/docker-test.sh tools/instructions.sh BASE     # e.g. origin/master
#
# Unlike wall time, an instruction count barely moves between runs (about
# 0.02 %), so a small change shows even on a busy CI runner. It does not see
# everything that affects time (cache misses, threads). Both builds use the
# shipped release profile and the same toolchain, the one the checked-out
# tree asks for, so a change of `rust-version` alone measures nothing.
#
# The corpus is RuboCop's lib/ at the pinned revision ($RUBOCOP_SRC in the
# test image), with RuboCop's defaults and the pending cops on, linted on one
# thread. Scenarios: `parse` (--only Lint/Syntax: parsing and the framework
# around the cops), `lint` and `autocorrect` (-A on a copy).
set -eu

cd "$(dirname "$0")/.."

if [ $# -ne 1 ]; then
    echo "usage: $0 BASE" >&2
    exit 2
fi
limit=2
corpus=${RUBOCOP_SRC:?RUBOCOP_SRC must name a RuboCop checkout}/lib
[ -d "$corpus" ] || { echo "error: no $corpus" >&2; exit 2; }
command -v valgrind >/dev/null || { echo "error: valgrind is not installed" >&2; exit 2; }
# Absolute, and exported over any cargo config: the base is built elsewhere.
target=${CARGO_TARGET_DIR:-target}
case $target in /*) ;; *) target=$PWD/$target ;; esac
export CARGO_TARGET_DIR="$target"
# The source may be another user's checkout, mounted read-only.
base=$(git -c safe.directory='*' rev-parse --verify "$1^{commit}")

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
trap 'exit 130' INT TERM
printf 'AllCops:\n  NewCops: enable\n' >"$scratch/config.yml"

# The base revision's tree goes to a fixed path, built in a target directory
# of its own, so that cargo reuses the dependencies. Extracting with the
# current time (-m) makes cargo rebuild the tree itself: with the commit
# time, an older revision's files would look up to date.
tree=$target/instructions-base-src
rm -rf "$tree" && mkdir -p "$tree"
git -c safe.directory='*' archive "$base" | tar -x -m -C "$tree"
echo "==> building $base"
(cd "$tree" && CARGO_TARGET_DIR="$target/instructions-base" cargo build --release --locked -q)
echo "==> building the checked-out tree"
cargo build --release --locked -q

# Prints the instructions that BINARY executes with ARGS, on one thread.
count() {
    binary=$1
    shift
    out=$scratch/cachegrind.out
    rm -f "$out"
    status=0
    RAYON_NUM_THREADS=1 valgrind --tool=cachegrind --cache-sim=no \
        --cachegrind-out-file="$out" "$binary" -c "$scratch/config.yml" --format json "$@" \
        >/dev/null 2>"$scratch/stderr" || status=$?
    instructions=$(sed -n 's/^summary: //p' "$out" 2>/dev/null || true)
    # 0 or 1 (offenses). 2 would be a file error, such as a caught cop panic,
    # or a usage or config error, after which the count means nothing.
    if [ "$status" -gt 1 ] || ! [ "$instructions" -gt 0 ] 2>/dev/null; then
        echo "error: $binary $* exited with $status, counting '$instructions'" >&2
        cat "$scratch/stderr" >&2
        exit 1
    fi
    echo "$instructions"
}

echo "==> counting instructions (each run takes up to a minute)"
for revision in base head; do
    bin=$target/release/rustocop
    [ "$revision" = head ] || bin=$target/instructions-base/release/rustocop
    count "$bin" --only Lint/Syntax "$corpus" >"$scratch/$revision.parse"
    count "$bin" "$corpus" >"$scratch/$revision.lint"
    rm -rf "$scratch/corpus" && cp -R "$corpus" "$scratch/corpus"
    count "$bin" -A "$scratch/corpus" >"$scratch/$revision.autocorrect"
done

printf '%-12s %16s %16s %9s\n' scenario base head change
for scenario in parse lint autocorrect; do
    before=$(cat "$scratch/base.$scenario")
    after=$(cat "$scratch/head.$scenario")
    awk -v s="$scenario" -v a="$before" -v b="$after" -v l="$limit" 'BEGIN {
        c = (b - a) * 100 / a
        printf "%-12s %16s %16s %+7.2f %%\n", s, a, b, c
        if (c > l) printf "::error::%s: %+.2f %% instructions, more than the %s %% allowed\n", s, c, l >"/dev/stderr"
    }' 2>>"$scratch/errors"
done
if [ -s "$scratch/errors" ]; then
    cat "$scratch/errors"
    exit 1
fi
echo "No scenario rose by more than $limit %."
