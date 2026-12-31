# Changelog

All notable changes to `convto` are documented in this file.

## [0.16.0] - 2026-12-31

### Added
- `convto stats` now supports reading structured data from standard input (`-` with `--from <fmt>`, defaulting to `json` via `stats_reader()`), `--format <text|json|md|markdown|csv>` (`StatsOutputFormat`, `format_stats_markdown()`, and RFC 4180 `format_stats_csv()` with non-finite float safety), and atomic `-o`/`--out <FILE>` report writes.
- Updated CLI help, shell completions, `convto(1)` man page, `README.md`, and unit and CLI integration tests (`tests/stats_formats_and_stdin.rs`).

## [0.15.0] - 2026-12-28

### Added
- `convto query --group-by <field>` now supports `--stddev <field>` (sample numeric standard deviation via Welford's online algorithm, emitting `null` when fewer than 2 numeric values are present) and `--count-distinct <field>` (per-group count of distinct non-null values across all 9 structured formats).
- Updated CLI help, all 4 shell completions (`bash`, `zsh`, `fish`, `powershell`), the `convto(1)` man page, `README.md`, and unit and CLI integration tests (`tests/query_distinct_and_median.rs`).

## [0.14.0] - 2026-12-23

### Added
- `convto query --where` now supports `^=` (prefix match), `$=` (suffix match), and `~*=` (case-insensitive substring and array-element match) alongside `==`, `!=`, `<`, `<=`, `>`, `>=`, and `~=` (`src/query.rs`), keeping `$==val` intact for scalar root comparisons.
- Updated CLI help, zsh completions, the `convto(1)` man page, `README.md`, and added unit and CLI integration tests (`tests/where_string_ops.rs`).

## [0.13.0] - 2026-12-20

### Added
- `convto query` now supports `--distinct` (alias `--unique`) and `--distinct-by <field>` to deduplicate array elements or rows by dotted field path in deterministic first-seen order (after `--where` and `--sort-by`, before `--offset`, `--limit`, `--select`, and `--count`), handling numeric equivalence (`1 == 1.0`, `-0.0 == 0.0`), key-order-independent nested objects, and string-only CSV/TSV/XML/ENV coercion, and defaulting `<expr>` to `$` when omitted.
- `convto query --group-by <field>` now supports `--median <field>` alongside `--sum`, `--avg`, `--min`, and `--max`, computing exact per-group numeric medians (`Int` when exact, `Float` midpoint for even counts with half-splits to avoid overflow, `null` when a group has no finite numeric values).
- Updated CLI help, all 4 shell completions (`bash`, `zsh`, `fish`, `powershell`), the `convto(1)` man page, `README.md`, and added `tests/query_distinct_and_median.rs`.

## [0.12.0] - 2026-12-16

### Added
- `convto diff` now generates RFC 7396 JSON Merge Patch documents via `--merge-patch` (alias `--rfc7396`) or `--format merge-patch` (aliases `json-merge-patch` and `rfc7396`) across all 9 structured data formats, with atomic `-o`/`--out` writes, `--compact`/`--indent`/`--sort-keys`, deterministic sorted keys, round-trip-safe handling of equal non-object roots, and exit-2 rejection when an added or modified object member has a literal `null` value (since RFC 7396 reserves `null` for key deletion; unchanged `null` members, root `null`, and `null` elements inside arrays remain valid).
- `convto patch` now applies RFC 7396 JSON Merge Patch documents via `--merge-patch` (alias `--rfc7396`) from JSON, YAML, plain TOML tables, or stdin (`-`), supporting `--check`, `-i`/`--in-place`, `-o`/`--out`, `--from`, `-t`/`--to`/`--format`, `--json` status output, duplicate-key last-wins normalization, and the existing `MAX_PATCH_DEPTH = 128` nesting guard.
- Exported `DiffOutputFormat::MergePatch`, `FileMergePatchDiff`, `diff_to_merge_patch`, `diff_files_to_merge_patch`, `format_merge_patch_json`, `PatchOptions::merge_patch`, `apply_merge_patch`, and `load_merge_patch_file`.
- Updated CLI help, all 4 shell completions (`bash`, `zsh`, `fish`, `powershell`), the `convto(1)` man page, `README.md`, and added `tests/merge_patch.rs` covering all RFC 7396 Appendix A vectors and CLI round-trips.

### Changed
- Replaced the long README feature-dump bullets with a compact command table (`bb6218e`).

## [0.11.0] - 2026-12-05

### Added
- `convto diff` can now generate an RFC 6902 JSON Patch (`--format patch`, aliases `json-patch` and `rfc6902`, shorthand `--patch`) for any of the supported structured data formats, with `--test-ops` optionally inserting `test` operations before `replace` and `remove` operations, plus atomic `-o`/`--out` file writes ready to pipe straight into `convto patch` (#41).
- Updated shell completions, man pages, and integration tests (#41), and switched macOS CI and release workflows to `macos-15-intel` (#42).

## [0.10.0] - 2026-11-30

### Added
- Pure-Rust secret and PII redaction subcommand (`convto redact <path|->`) across all 9 structured data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`) and stdin (`-`, with `--from <fmt>`) (#39):
  - Supports repeatable case-insensitive exact key matching (`--keys <k1,k2,...>`, also matching XML `@attr` attributes), key substring matching (`--key-contains <s1,s2,...>`), and explicit target paths (`--paths <p1,p2,...>`) accepting both dot/bracket/wildcard selectors (`db.password`, `users[*].ssn`) and RFC 6901 JSON Pointers (`/auth/token`).
  - Built-in `--default-secrets` (alias `--presets`, enabled automatically when no explicit `--keys`, `--key-contains`, or `--paths` are provided) detects common credential key names (`password`, `passwd`, `secret`, `token`, `api_key`, `apikey`, `access_key`, `private_key`, `client_secret`, `authorization`, `cookie`, `session_id`, `connection_string`, `bearer`, plus segment-boundary `dsn`) and secret value prefixes (`ghp_`, `github_pat_`, `gho_`/`ghu_`/`ghs_`/`ghr_`, `sk-`, `AKIA`, `-----BEGIN `, `Bearer `, `xoxb-`/`xoxp-`/`xoxa-`, `glpat-`), skipping empty, null, and already-redacted values for idempotent re-scans.
  - Supports customizable `--replacement <str>` (default `[REDACTED]`), UTF-8 char-boundary-safe `--keep-prefix <N>`, zero-leak `--report` (text or `--json` listing only redacted paths and matched rules), `--fail-if-found` (exiting `1` when one or more values are redacted and `0` when clean for CI leak checks), atomic `-o`/`--output`/`--out <file>` writes, `-t`/`--to`/`--format <fmt>`, `--pretty`/`--compact`/`--sort-keys`/`--indent`, and a 128-level nesting depth guard (`MAX_REDACT_DEPTH = 128`).
- Updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and unit, CLI integration, and fuzz tests covering `redact` (#39).

## [0.9.0] - 2026-11-30

### Added
- Pure-Rust `convto flatten <path|->` and `convto unflatten <path|->` subcommands across all 9 structured data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`) and stdin (`-`, with `--from <fmt>`) (#36):
  - `convto flatten` turns nested objects and arrays into deterministic delimited key-value pairs (`server.ports.0 = 8080`, `db.host = "localhost"`), supporting `--delimiter <str>` (rejecting empty delimiter with exit `2`), `--preserve-empty` (retaining empty `{}` and `[]` for exact round-trips), `--to`/`--format <json|yaml|toml|env|csv|tsv|ini>` (`env` emits flat `KEY=VAL`; `csv`/`tsv` emit `key,value` rows), `--compact`/`--sort-keys`/`--indent`, atomic `-o`/`--out <file>` writes, and `MAX_FLATTEN_DEPTH = 128`.
  - `convto unflatten` reconstructs nested objects and arrays from flat delimited key-value objects and CSV/TSV `key,value` rows, supporting `--delimiter <str>`, `--no-arrays` (keeping numeric path segments as object keys; leading-zero multi-digit segments such as `"00123"` stay object keys), `--to`/`--format` across all 9 data formats, atomic `-o`/`--out <file>` writes, structural conflict detection (scalar vs container, array index vs object key), `MAX_FLATTEN_DEPTH = 128`, and a `MAX_UNFLATTEN_INDEX = 10_000` sparse-index DoS guard.
- Pure-Rust transactional RFC 6902 JSON Patch subcommand (`convto patch <doc|-> <patch>`) across all 9 structured data formats and stdin (`-`) (#37):
  - Implements all 6 RFC 6902 operations (`add`, `remove`, `replace`, `move`, `copy`, `test`) with strict RFC 6901 JSON Pointer decoding (single-pass `~1` to `/` and `~0` to `~`, invalid `~` escape rejection, leading-zero-free array indices, `-` array append, `move` proper-prefix cycle rejection, and `MAX_PATCH_DEPTH = 128`), accepting JSON, YAML, or TOML (`[[ops]]`/`[[patch]]`/`[[items]]`) patch files.
  - Executes all operations on an isolated working copy so a failing `test` or error never partially modifies `-o`/`--out` or `-i`/`--in-place`, with dry-run `--check`, `--to`/`--format`, `--from <fmt>`, `--compact`/`--sort-keys`/`--indent`, `--json` status output, and exit codes `0` (applied), `1` (`test` mismatch with op index, path, expected, and actual values), and `2` (invalid patch, pointer, missing target, self-move cycle, or CLI error).
- Updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and unit, CLI integration, and fuzz tests covering `flatten`, `unflatten`, and `patch` (#36, #37).

## [0.8.0] - 2026-11-30

### Added
- Pure-Rust JSON Schema (Draft 2020-12) validation in `convto validate --schema <file>` across all 9 structured data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`) and stdin (`-`, defaulting to `json` unless `--from <fmt>` is passed), accepting JSON, YAML, or TOML schema files (#33):
  - Enforces `type` (single string or union array, distinguishing `integer` and `number`), `required`, `properties`, `additionalProperties` (`bool` or subschema), `items`, `enum`, `const` (with numeric `1 == 1.0` and key-order-independent object equality), numeric bounds (`minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`), string bounds (`minLength`, `maxLength` counted in Unicode scalar values) and `format` (`date-time`, `date`, `uuid`, `uri`, `email`, `ipv4`), array bounds (`minItems`, `maxItems`, `uniqueItems`), object bounds (`minProperties`, `maxProperties`), boolean combinators (`allOf`, `anyOf`, `oneOf`, `not`), boolean schemas (`true`/`false`), upfront schema pre-validation (exit `2` on malformed or missing schemas), and a 128-level nesting depth guard (`MAX_SCHEMA_DEPTH = 128`).
  - Preserves exact canonical violation paths (such as `$.users[2].email` and `$["weird.key"]`) in indented text output and structured `--json` reports (`schema` plus per-file `violations: [{path, keyword, message}]`), automatically excludes `--schema` when walking directories with `-r`, and round-trips cleanly with schemas inferred by `convto schema --strict` across all 9 formats (including CSV/TSV cell coercion).
- Composable grouping and numeric aggregations in `convto query --group-by <field>` (#34):
  - Groups matching array, JSONL, CSV, TSV, or YAML rows by dot-path `<field>` in deterministic first-seen order (collapsing `null`, missing fields, and empty CSV cells into a `null` bucket and unifying integer-equivalent `int`/`float` keys) and emits an array of group objects (`[{"key": ..., "count": ..., ...}]`).
  - Supports `--sum <field>` and `--avg <field>` via Neumaier/Kahan compensated summation (preserving exact checked `i64` integer sums when all samples are integers) alongside exact `--min <field>` and `--max <field>` comparisons, CSV/TSV string-to-number coercion, and composable `--where`, `--sort-by` (`key|count|sum|avg|min|max`, nulls last), `--desc`, `--offset`, and `--limit` stages.
  - Adds single-positional root shorthand (`convto query <path|-> --group-by <field>`), stdin (`-`) with `--from <fmt>`, `--format csv|tsv` output alongside `json`, `yaml`, `toml`, `jsonl`, `env`, `xml`, and `raw`, and exit-2 guards when `--sum`/`--avg`/`--min`/`--max` is passed without `--group-by` or when `--group-by` is combined with `--count` or `--select`.
- Updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and unit, CLI integration, and fuzz tests covering `--schema`, `--group-by`, `--sum`, `--avg`, `--min`, `--max`, `--format csv|tsv`, and stdin (`-`) (#33, #34).

### Fixed
- Cleared inferred string `format` masks in `convto schema` when an empty string `""` appears alongside formatted strings, preventing false `"format"` assertions on mixed columns during round-trip validation (#33).

## [0.7.0] - 2026-11-30

### Added
- Composable pipeline flags for `convto query` across all 9 structured data formats (`json`, `jsonl`/`ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`) (#30):
  - `--where <expr>` (repeatable, AND-combined) supporting `==`, `!=`, `<`, `<=`, `>`, `>=`, and `~=` (substring and array-contains match) on dotted and bracket-quoted field paths against string, quoted string, integer, float, boolean, and `null` literals, with exact `i64`/`f64` boundary comparison, numeric string coercion for string-only formats (CSV, TSV, XML, ENV), and clear exit-2 errors for malformed operators.
  - `--select <f1,f2,...>` (repeatable) projecting top-level or dotted fields from array elements or single objects while preserving user-specified field order (emitting `null` for missing keys).
  - `--sort-by <field>` and `--desc` performing deterministic stable sorts with `null` and missing fields always last, numeric ordering for numbers, and lexicographic ordering for strings.
  - `--offset <N>`, `--limit <N>`, and `--count` (emitting integer counts in `--format json`, `-r`/`--raw`, `yaml`, or `jsonl`).
- Pure-Rust streaming binary probes in `convto info` without external tools (#30):
  - WebAssembly (`.wasm`): validates `\0asm` magic and version `1`, seeks across LEB128 section headers with strict 5-byte overflow, truncation, and custom-section bounds guards, and reports `wasm_version`, `wasm_sections` (per-section counts for `Type`, `Import`, `Function`, `Table`, `Memory`, `Global`, `Export`, `Start`, `Element`, `Code`, `Data`, `DataCount`, and `Custom`), and `wasm_custom_sections`.
  - Zstandard (`.zst`): parses RFC 8878 `28 B5 2F FD` `Frame_Header_Descriptor` headers to report `zstd_content_size`, `zstd_window_size`, `zstd_single_segment`, `zstd_checksum`, and `zstd_dict_id`.
  - XZ (`.xz`): validates `FD 37 7A 58 5A 00` header IEEE CRC32 to report `xz_check` (`None`, `CRC32`, `CRC64`, `SHA-256`) plus tail-seek `xz_footer_valid` and `xz_padding_bytes` sanity checks.
  - Bzip2 (`.bz2`): validates `BZh[1-9]` plus the 48-bit block (`1AY&SY`) or empty-stream (`17 72 45 38 50 90`) signature and reports `bzip2_level` and `bzip2_block_size_kb` (`100..=900 KB`).
  - Apache Parquet (`.parquet`): validates leading and tail-seek trailing `PAR1` magic plus strict `u32` little-endian footer metadata length bounds (`parquet_footer_bytes`).
- Pure-Rust JSON Schema (Draft 2020-12) inference subcommand (`convto schema <path|->`) across all 9 structured data formats plus stdin (`-`), merging heterogeneous object records across arrays, JSONL, and CSV/TSV rows into unified `properties`, exact `required` lists (keys present in 100% of observed objects), union `type` arrays (such as `["string", "null"]`, widening `integer` + `number` to `number`), and pure-Rust string `format` hints (`date-time`, `date`, `uuid`, `uri`, `email`, `ipv4` when all non-empty string samples match), with `--title`, `--strict` (`"additionalProperties": false`), `--no-formats`, `--format json|yaml|toml`, `--from <fmt>`, `--compact`, and atomic `-o`/`--out <file>` writes (#31).
- Updated bash, zsh, fish, and PowerShell completions, `convto man` manual page, and deterministic fuzz coverage for `--where`/`--select`, `convto schema` format validators and tree inference, and Wasm/Zstd/XZ/Bzip2/Parquet probes (#30, #31).

### Performance
- Eliminated `O(N^2)` per-element `line_at()` scans in `XmlParser` (deferring line calculation strictly to error paths), added ASCII byte fast paths for XML names, borrowed `&str` tag/attribute/child keys with lazy `HashMap`/`HashSet` promotion, single-pass text/entity/indentation scanning, pure element-only XML emission, and reduced key cloning in ENV emission (#31).
- Replaced per-cell `format!()` heap allocations in `convto stats` with typed zero-allocation unique buckets, single-pass aligned-column fast paths, and streaming JSONL (`for_each_jsonl_value`) and CSV/TSV (`for_each_delimited_row`) execution (#31).
- Verified bit-for-bit identical output SHA-256 and Pareto speedups via `oa compare --pairs 9 --warmup 2 --check-output --metric pareto` (#31):
  - XML `fmt --stdout` (1.5 MB, 42,000 elements): 642.26x faster (14,815.50 ms to 23.05 ms, 95% CI `[624.18x, 689.09x]`, `p=0.0004`).
  - CSV `stats --json` (4.9 MB, 80,000 rows): 2.12x faster (115.07 ms to 52.14 ms, `p=0.0004`) and 2.73x lower peak RSS (76,136 KiB to 27,872 KiB, `-63.4%`, `p=0.0004`).
  - JSONL `stats --json` (8.8 MB, 60,000 records): 1.90x faster (95.96 ms to 50.02 ms, `p=0.0004`) and 3.06x lower peak RSS (61,852 KiB to 20,180 KiB, `-67.4%`, `p=0.0004`).
  - ENV `fmt --stdout` (1.8 MB, 30,000 keys): 1.06x faster (26.38 ms to 25.02 ms, `p=0.0036`).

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
