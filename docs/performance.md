# Performance

Linting RuboCop's own source (revision `97f30c4`: 1,793 Ruby files, about
390,000 lines) with rustocop 1.0.0's cops (see Method):

| Command                               | Mean ± σ        |
| ------------------------------------- | --------------- |
| `rustocop .`                          | 371 ms ± 43 ms  |
| `RAYON_NUM_THREADS=1 rustocop .`      | 2.39 s ± 0.02 s |
| `rubocop --parallel`, empty cache     | 6.57 s ± 0.16 s |
| `rubocop --parallel`, warm cache      | 775 ms ± 10 ms  |

That is roughly 4,800 files or 1,000,000 lines per second. rustocop keeps no
result cache, so every run is a full lint.

## Method

Measured with hyperfine 1.18 (50 runs for rustocop, 5 and 10 for RuboCop,
files already in the page cache) on an Apple M5 Pro with 15 cores, under Linux
aarch64 in the `Dockerfile.test` image: a `--release` build of rustocop 1.0.0
with Rust 1.99.1, and RuboCop 1.92.0 on Ruby 3.2.3 with `NewCops: enable` and
no extensions. rustocop 1.0.0 ran the pending cops, and had the Metrics cops,
`Style/Documentation` and `Style/FrozenStringLiteralComment` off.

The RuboCop rows are for scale, not a like-for-like race. With the default
cops and the pending ones on (`NewCops: enable`, `new_cops = "enable"`),
RuboCop reports 5,970 offenses on this code. rustocop, now with RuboCop's
defaults, reports the same ones and 335 more, from cops for Ruby versions
newer than the 2.7 that RuboCop takes from the gemspec; rustocop checks Ruby
3.4 or newer.

## Reproducing

To reproduce the rustocop rows with 1.0.0's cops, build with
`cargo build --release` and run `hyperfine --runs 50 'rustocop .'` in a
checkout of RuboCop at the revision above, with this `rustocop.toml`:

```toml
new_cops = "enable"

[cops.Metrics]
enabled = false

[cops."Style/Documentation"]
enabled = false

[cops."Style/FrozenStringLiteralComment"]
enabled = false
```

## Release build

The table above predates the release profile in `Cargo.toml`, which uses fat
LTO and one codegen unit. On the same machine and image, at commit `5b62fee`
(after 1.8.0), that profile made linting faster than with Cargo's default
release profile, with the same output. Single-threaded, it was 4.6 % faster
on RuboCop's source at the revision above, 6.6 % on Ruby 3.4.1's standard
library and 6 % on the test image's installed gems, each with its own
configuration (hyperfine and interleaved runs, 12 to 40 rounds). With all
threads, it was about 5 % faster on the gems, 4 % on the standard library and
within the noise on RuboCop's source; CPU time fell 4 to 6 % on all three.
The price is build time: a clean release build took 110 s instead of 39 s.

Two more changes were tried on top of that profile and not kept:

- **Profile-guided optimisation**, trained on RuboCop's source: 8 % faster
  on the gems, 0 to 1 % on the other two, for a three-stage release build.
- **mimalloc** as the global allocator: 4 to 6 % faster single-threaded, no
  faster with all threads, and up to 2.6 times the peak memory.
