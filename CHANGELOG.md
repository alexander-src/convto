# Changelog

All notable changes to `convto` are documented in this file.

## [0.6.0] - 2026-11-30

### Added
- Pure-Rust ENV/dotenv format (`Format::Env`, detecting `.env`, `.env.<variant>`, `*.env`, and `*.dotenv`, plus `--ext env` directory matching) supporting `KEY=VALUE`, `export KEY=VALUE`, single-quoted literals, double-quoted strings with escapes and multiline CRLF/LF normalization, `#` comments (preserving `#hex` values), nested object flattening with `_` on `.env` output (rejecting non-object roots and flattened key collisions), file-manager menu registration, and `convto info` probing (`env_keys_count`, `env_exports`, `env_keys`) (#26).
- Pure-Rust XML 1.0 format (`Format::Xml`, `.xml`) supporting elements, `@attr` attributes, `#text` mixed and attributed text, CDATA sections, comments, XML declarations/PIs, DOCTYPE skipping without entity expansion (immune to Billion Laughs/XXE), entity decoding (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, decimal and hex numeric character references), repeated sibling tags promoted to arrays, strict tag matching, 128-level nesting depth guards, pretty (`--indent 1..=8`) and `--compact`/`--sort-keys` emission, file-manager menu registration, `convto info` probing (`xml_root`, `xml_elements`, `xml_max_depth`, `xml_declaration`), and `--format env|xml` output in `convto query` (#26).
- `convto validate <path>...` zero-dependency syntax and structure validator across all 9 structured data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`), auto-detecting extensions or forcing `--from <fmt>`, with `-r`/`--recursive`, `--ext`, `--exclude`, `--json` report (`path`, `format`, `valid`, `error`, `bytes`), `--fail-fast`, and `-q`/`--quiet` (#26).
- `convto merge <base> <overlay>...` deep multi-format structured-data merger across all 9 built-in formats, recursively merging nested objects left-to-right (overlay wins) with `--array-strategy replace|append|unique` (semantic deduplication in first-seen order), `--to <fmt>`, `--from <fmt>`, `--compact`/`--sort-keys`/`--indent`, and atomic `-o`/`--out <path>` writing via sibling temp file + `sync_all` + `rename` (or stdout when omitted) (#27).
- Pure-Rust binary container and executable probes in `convto info` without external tools (#27):
  - Streaming `seek`-based TAR (`ustar` and GNU tar, including GNU base-256 sizes and misnamed TAR magic sniffing via 512-byte header checksum) reporting `tar_entries`, `tar_files`, `tar_dirs`, `tar_symlinks`, and `tar_payload_bytes`.
  - SQLite 3 100-byte header probe reporting `sqlite_page_size` (mapping `1 -> 65536`), `sqlite_write_version`, `sqlite_read_version`, `sqlite_journal_mode` (`wal` vs `rollback`), `sqlite_page_count`, `sqlite_encoding` (`UTF-8`, `UTF-16le`, `UTF-16be`), `sqlite_schema_cookie`, `sqlite_user_version`, and `sqlite_application_id`.
  - Native executable and shared-library identification reporting `exec_format`, `exec_arch`, and `exec_endianness` across `ELF32`/`ELF64`, `Mach-O 32-bit`/`Mach-O 64-bit`, `Mach-O Universal Fat (N slices)` (strictly disambiguated from Java `.class` files), and `PE32`/`PE32+`/`PE ROM` (including extended-offset DOS stubs beyond 4 KiB).
- `convto fmt <path>...` canonical structured-data formatter across all 9 formats: atomic in-place writes by default (`-i`/`--in-place`/`--write`) that skip rewriting already-canonical files to preserve mtime, read-only CI `--check` gate (exit `1` when any file would change), unified line `--diff` preview without modifying disk, single-file `--stdout` mode, `--compact`/`--sort-keys`/`--indent`, `-r`/`--recursive`, `--ext`, `--exclude`, `--json`, and `-q`/`--quiet` (#28).
- `convto stats <path>...` structured-data schema and numeric summary subcommand reporting record/row or top-level key counts, maximum nesting depth, per-column/per-key inferred types (`null`, `bool`, `int`, `float`, `string`, `array`, `object`, `mixed`, with automatic cell-type inference for CSV/TSV), non-null/null/unique counts (bounded at `100,000`), and exact `min`, `max`, Kahan-summed `mean`, and `median` for numeric columns, with `--json`, `--from <fmt>`, and `-r`/`--recursive` (#28).
- Updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and deterministic parser/probe fuzz coverage for ENV, XML, `validate`, `merge`, `fmt`, `stats`, TAR, SQLite 3, and ELF/Mach-O/PE (#26, #27, #28).

### Fixed
- Fixed a UTF-8 multi-byte character boundary panic inside XML `<!DOCTYPE>` comment scanning surfaced by deterministic fuzzing (`tests/parser_fuzz.rs`) by matching `b"<!--"` on byte slices (#26).

## [0.5.0] - 2026-11-30

### Added
- Pure-Rust JSONL/NDJSON support (`Format::Jsonl`, `.jsonl` and `.ndjson`) across conversions with JSON, YAML, TOML, INI, CSV, and TSV, including streaming CSV/TSV to JSONL and JSONL to JSON/JSONL paths, line-numbered parse error reporting, file-manager menu registration, and `convto info` probing (record count, invalid line count, top-level value types, and first-record keys) (#22).
- Structured-data formatting flags for `convto to` and `convto query` (#22, #24): `--compact` (minified single-line JSON and compact YAML/TOML/INI), `--sort-keys` (recursive deterministic key sorting and sorted CSV/TSV headers), and `--indent <1-8>` (indentation width for JSON and YAML, conflicting with `--compact`).
- Pure-Rust INI format (`Format::Ini`, `.ini`) supporting root keys, `[section]`, dotted nested `[a.b]`, and quoted `["a.b"]` headers, `;` and `#` comments (preserving `#hex` color values), quoted values, typed scalar parsing, `--sort-keys`/`--compact` emission, file-manager menu registration, and `convto info` probing (section count, key count, and section names) (#24).
- Semantic cross-format structured-data diff subcommand (`convto diff [--format text|json] [--max-changes <N>] <file_a> <file_b>`) across all 7 data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `csv`, `tsv`), ignoring key ordering and whitespace, reporting `added`, `removed`, `changed`, and `type_changed` paths, with exit codes `0` (equal), `1` (differences found), and `2` (usage, parse, or I/O error) (#23, #24).
- Structured-data path query subcommand (`convto query [-r|--raw] [--format json|yaml|toml|jsonl|raw] [--compact] [--sort-keys] [--indent <1-8>] <expr> <file>`) across all 7 data formats, supporting optional `$` or `.` prefixes, dotted keys, quoted bracket keys, positive and negative array indices, and `*`/`[*]` wildcard projections, with exit codes `0` (found), `1` (missing path), and `2` (syntax, parse, or I/O error) (#24).
- Pure-Rust binary container and font probes in `convto info` without external tools (#23): tail-seeking ZIP and ZIP64 EOCD/Central Directory probing (`zip_entries`, `zip_compressed_bytes`, `zip_uncompressed_bytes`, `zip_compression_ratio`, including JAR/WHL/EPUB), RFC 1952 GZIP headers and trailer `ISIZE` (`gzip_flags`, `gzip_flag_names`, `gzip_filename`, `gzip_mtime`, `gzip_uncompressed_size_mod32`), box-seeking ISO BMFF MP4/MOV/M4A probing (`moov` -> `mvhd` duration/timescale and `trak` -> `tkhd` dimensions), and SFNT/WOFF/WOFF2 font container format and table count detection (TrueType, OpenType, WOFF, WOFF2).
- PowerShell tab completions (`convto completions powershell` / `pwsh`) plus updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and parser fuzz coverage for JSONL, INI, `diff`, `query`, and ZIP/GZIP/MP4/font probes (#22, #23, #24).

### Performance
- Eliminated `O(N^2)` UTF-8 re-validation in `JsonParser::parse_string` via bulk-sliced contiguous unescaped chunks, replaced `O(K^2)` key deduplication in large JSON/YAML objects (`>= 16` keys) with a lazy `HashMap` index (`ObjectBuilder`), removed per-line allocations in `YamlStream` and deep clones in TOML/CSV/TSV emitters, added 64 KiB buffered streaming (`convert_data_to_writer`) and a zero-AST streaming path for CSV/TSV to JSON, reduced `inspect_file` to a single `fs::metadata` call with a two-stage 4 KiB stack header probe, and scoped `$PATH` probing in `main()` (#21).
- Verified bit-for-bit identical output SHA-256 and Pareto speedups via `oa compare --check-output --pairs 11 --warmup 2 --metric pareto --pin-core 0` (#21):
  - `json -> toml` (592 KB): 62.14x faster (1164.12 ms to 18.25 ms, 95% CI `[54.30x, 69.79x]`, `p=0.0001`).
  - `json -> yaml` (592 KB): 60.08x faster (1072.40 ms to 17.97 ms, 95% CI `[52.96x, 65.68x]`, `p=0.0001`).
  - `json -> csv` (385 KB, 3,000 rows): 46.22x faster (820.28 ms to 17.73 ms, 95% CI `[42.51x, 49.17x]`, `p=0.0001`).
  - Large-object `json -> yaml` (5,000 keys): 24.92x faster (451.89 ms to 17.26 ms, 95% CI `[24.68x, 26.51x]`, `p=0.0001`).
  - `info -r --json` (1,000 x 300 KB PNG/WebP files, 300 MB corpus): 3.69x faster (71.51 ms to 19.36 ms, 95% CI `[3.58x, 3.85x]`, `p=0.0001`).
  - `csv -> json` (4.5 MB to 9.45 MB, 50,000 rows): 2.17x faster (62.98 ms to 28.87 ms, `p=0.0001`) and 2.87x lower peak RSS (66104 KiB to 23000 KiB, `-65.2%`, `p=0.0001`).
  - `yaml -> json` (2.8 MB to 3.17 MB, 20,000 objects): 1.10x lower peak RSS (28156 KiB to 25552 KiB, `-9.2%`, `p=0.0001`) and 1.07x faster wall time (39.89 ms to 36.91 ms).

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
