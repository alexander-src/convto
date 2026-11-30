# Changelog

All notable changes to `convto` are documented in this file.

## [0.4.0] - 2026-11-30

### Added
- Convert transform flags for images, video, audio, and GIFs (#17): `--resize <px>` (alias `--max-dim`), `--fps <rate>` (`0.1..=240`), `--audio-bitrate <rate>` (e.g. `128k`, `192k`, `320k`, `1M`), `--strip-metadata` (alias `--strip`), and `--keep-metadata`, propagated into ImageMagick (with `rsvg-convert` fallback for SVG to PNG) and `ffmpeg` filtergraphs and audio encoding.
- Extended pure-Rust binary and text header probing in `convto info` without requiring `ffprobe` (#18): TIFF (little-endian and big-endian IFD0), ICO (max entry with `0 => 256`), QOI, PSD, Netpbm (`P1`..`P6` with comments), SVG (`width`/`height`/`viewBox`), AVIF/HEIC (`ispe` box scan), JPEG `APP1` EXIF presence and orientation (`1..=8`), WAV, FLAC `STREAMINFO`, Ogg Opus/Vorbis, MP3 (with ID3v2 synchsafe skip), and PDF version and page count.
- Repeatable glob exclusions (`--exclude <glob>` supporting `*`, `?`, and `**` with directory subtree pruning), aggregate batch summaries (`--summary`, human and NDJSON), deterministic atomic JSON batch manifests (`--manifest <file>`), recursive `convto info -r`, and built-in Unix roff manpage generation (`convto man`) (#19).
- YAML literal (`|`, `|-`, `|+`) and folded (`>`, `>-`, `>+`) block scalar parsing and deterministic parser fuzzing (`tests/parser_fuzz.rs`) (#16).
- Bundled `convto.1` manual page at archive root in all 6 release targets (Linux x86_64 GNU/musl, Linux aarch64, macOS arm64/x86_64, Windows x86_64) (#20).
- Updated bash, zsh, and fish completions with `man`, `--resize`, `--fps`, `--audio-bitrate`, `--strip-metadata`, `--exclude`, `--summary`, and `--manifest` (#17, #19).

### Fixed
- Fixed stack overflow risk on deeply nested YAML block structures and TOML inline/dotted tables by enforcing the 128-level nesting depth limit across all structured data parsers, and fixed 1-column empty CSV/TSV cell round-tripping (#16).
- Fixed silent flag drop where `--strip`, `--keep-metadata`, and `--max-dim` were parsed only into shrink options and ignored during `convto to` conversions (#17).
- Eliminated redundant file opens in `inspect_file` by extracting `detect_format_from_prefix` and reusing the already-read header buffer (#18).
- Fixed recursive batch walks (`-r`) re-ingesting previously generated files when `--out-dir` (or `--manifest`) is nested inside an input directory (#19).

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
