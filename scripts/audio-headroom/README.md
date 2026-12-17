# Reproduce repeated tool audio eviction

This standalone Rust fixture models the sampling decision in `codex-rs/core/src/compact_audio.rs` with synthetic clip sizes. It needs no media or API access. See [openai/codex#67527](https://github.com/openai/codex/issues/67527) and [the related headroom experiment](https://github.com/openai/codex/issues/67470#issuecomment-7678070016).

Run from the repository root with Rust 2024 support.

    rustc --edition=2024 --test scripts/audio-headroom/fixture.rs -o fixture
    ./fixture --nocapture

The repeated overflow case starts with 128 half-MiB clips. Adding three such clips per step for 15 steps triggers 15 replacement decisions with the original policy, two with the previous fixed 48 MiB policy and one with this adaptive policy.

The policy follows [arazorda's half-budget idea](https://github.com/arazorda/codex/commit/40bf4ebfddad4ad4d5fd4743646e7f6dfff048d6). Run the stock 64 MiB selection first. Only if it evicts sampled tool audio, reserve the surviving non-eligible recordings and give half the remaining space to sampled tool clips. Keep the newest fitting occurrence even if it exceeds the soft target. This reduces repeated eviction but can force additional listens if older audio is needed again.

The two cases from [1Pio's comparison](https://github.com/openai/codex/issues/67527#issuecomment-7807355265) also have Rust regression tests in `codex-rs/core/src/compact_audio_tests.rs`. From `codex-rs`, run `cargo test -p codex-core --lib compact_audio::tests`.

The fixture uses stand-ins for production types. It does not measure WebSocket traffic or visible compactions.
