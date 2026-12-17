# Reproduce repeated tool audio eviction

This standalone Rust fixture models the sampling decision in `codex-rs/core/src/compact_audio.rs` with synthetic clip sizes. It needs no media or API access. See [openai/codex#67527](https://github.com/openai/codex/issues/67527) and [the related headroom experiment](https://github.com/openai/codex/issues/67470#issuecomment-7678070016).

Run from the repository root with Rust 2024 support.

    rustc --edition=2024 --test scripts/audio-headroom/fixture.rs -o fixture
    ./fixture --nocapture

The repeated overflow case starts with 128 half-MiB clips. Adding three such clips per step for 15 steps triggers 15 replacement decisions with the original policy and two with headroom. The lower target can discard older tool clips sooner. Required results may exceed it.

The fixture uses stand-ins for production types. It does not measure WebSocket traffic or visible compactions.
