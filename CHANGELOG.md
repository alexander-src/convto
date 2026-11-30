# Changelog

All notable changes to `convto` are documented in this file.

## [0.3.0] - 2026-11-30

### Added
- `convto info` (alias `probe`) subcommand with pure-Rust binary header dimension probing (PNG, JPEG SOF0/SOF1/SOF2, GIF, WebP VP8/VP8L/VP8X, and BMP core/DIB headers), extension vs magic-byte mismatch detection, optional `ffprobe` media metadata, and NDJSON `--json` output.
- `convto completions <bash|zsh|fish>` shell tab-completion generator covering all subcommands, flags, format names, desktop targets, and shrink profiles.
- Recursive directory traversal (`-r`/`--recursive`) and extension filtering (`--ext <ext[,ext]>`, repeatable and comma-separated) in `convto` convert and shrink commands, skipping directory symlinks and preserving relative subdirectories under `--out-dir`.
- Named shrink profiles via `--profile` (and accepted by `--preset`): `discord` (10 MB), `discord-nitro` (50 MB), `email` (25 MB), `web` (1 MB, default max 1920px), and `thumbnail` (250 KB, default max 640px), with `--max-dim` override support and goal conflict checks.
- `--flag=value` syntax across all value-taking long flags, `--` end-of-options handling across commands, subcommand `--help` topics, and `"source"` fields on batch `--json` error records.
- `jpegoptim` fast path for JPEG shrinking and `jpegoptim`, `zip`, `unzip`, and `unrar` backend checks in `convto doctor`.
- Headless Python unit test suite (`tests/test_gui.py`) and tracked `Cargo.lock` with MSRV 1.80 enforcement and 6-target release packaging (Linux x86_64 GNU/musl, Linux aarch64, macOS arm64/x86_64, Windows x86_64).

### Fixed
- Prevented parallel `-j > 1` destination filename races when converting or shrinking same-stem files into a shared `--out-dir` by reserving unique destination paths atomically.
- Hardened the GTK4 shrink dialog (`src/gui.py`): gated GTK imports behind `HAS_GTK` for headless testability, drained `stderr` concurrently to avoid pipe deadlocks, wired mid-run `Stop` cancellation and window-close cleanup, added GIF target choices (MP4, WebM, WebP, AVIF, MKV), fixed progress bar pulse fighting, included source basenames and overflow counts in summaries, and allowed retry when all files fail.
- Fixed `probe_media` and `parse_ffprobe_output` to fall back to stream duration when format duration is `N/A` and scope dimensions to non-cover-art video streams.
- Validated exact archive extraction and packing tools in `planned_backend_name` so `--dry-run` reports missing tools accurately, made `--dry-run` side-effect free (never creating `--out-dir`), implemented ImageMagick PDF fallback with natural page sorting, and hardened archive extraction against traversal, drive-letter paths, and symlinks.
- Fixed BMP magic-byte false positives on plain text, expanded magic sniffing (`mif1` AVIF, Ogg vs Opus, ICO, RTF, archives), and hardened JSON (128-level nesting guard), YAML, TOML, and CSV parsers.
- Fixed shrink solver math bounds, small-file percentage targeting, and canonical same-file clobber prevention.
- Added Nautilus document group support and extension alias normalization, and quoted/delimited filenames with `--` across Dolphin, Nautilus, Nemo, and Thunar menu generators.

## [0.2.1] - 2026-11-28

### Fixed
- Enforced even output dimensions (`scale=trunc(iw/2)*2:trunc(ih/2)*2`) for `yuv420p` video conversions to MP4, MKV, and MOV so odd-dimension inputs do not fail in `ffmpeg`.
