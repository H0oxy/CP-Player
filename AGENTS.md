# CP Player

CP Player is a Rust music player for Windows with Twitch song requests and an OBS widget.

Run `cargo run --locked` for development. Check changes with `cargo test --locked` and `node --test tests/web.test.cjs`. Build both Windows packages with `build_installer.bat`.

For every GitHub release, follow the [release notes instructions](docs/development.md#github-release-notes) and compare the update with the previous stable version.

- [Development](docs/development.md) covers setup, tests, packaging and releases.
- [Bugs](docs/bugs.md) records symptoms, fixes and verification.
- [Track transitions](docs/crossfade.md) covers buffering, timing and playback.
- [Drum alignment](docs/crossfade-drums.md) covers matching active percussion before a quiet ending.
- [Automatic processing](docs/crossfade-auto.md) covers cue verification, vocal entrances and effect selection.
- [Overlap levels](docs/crossfade-levels.md) covers local normalization and gain recovery.
- [Comparing automatic transitions](docs/crossfade-selection.md) covers early rhythmic exits, unmarked intros and separate gain checks.
- [Playlist transition monitor](docs/crossfade-preview.md) covers pair previews, live graphs and the comparison with the Spotify recording.
- [Spotify](docs/spotify.md) covers public links, native sign-in and recording selection.
- [Harmonic ordering](docs/harmonic.md) covers playlist measurements, caching and pair selection.
- [Tempo checks](docs/harmonic-tempo.md) explains pulse verification and upgrades of saved measurements.
- [Review fixes](docs/review-fixes.md) summarizes the 0.7.1 review in Russian.
