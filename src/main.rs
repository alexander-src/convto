#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::env;
use std::fmt::Write as _;
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use convto::batch::{
    format_manifest_json, json_quote, write_json_quoted, write_manifest_atomic, BatchSummary,
    ManifestEntry,
};
use convto::completions::{generate_completions, Shell};
use convto::convert::{
    convert_file_with_reservations, parse_audio_bitrate, parse_fps, parse_max_dim, ConvertOptions,
    Outcome,
};
use convto::data::{parse_indent, DataFormatOptions};
use convto::desktop::{
    dolphin_menu_dir, install_menus, uninstall_menus, DesktopTarget, MENU_GROUPS,
};
use convto::detect::{find_in_path, Backends};
use convto::diff::{
    diff_files, diff_files_to_merge_patch, diff_files_to_patch, format_diff_json, format_diff_text,
    format_merge_patch_json, format_patch_json, parse_max_changes, DiffOutputFormat,
};
use convto::flatten::{
    flatten_file, parse_flatten_output_format, unflatten_file, validate_flatten_output_format,
    FlattenOptions, UnflattenOptions,
};
use convto::fmt_cmd::{format_fmt_json, format_fmt_text, format_paths, FmtMode, FmtOptions};
use convto::format::{detect_format, format_from_path, Family, Format};
use convto::gui::{has_gtk4_gui, launch_shrink_gui};
use convto::info::{decode_gzip_flag_names, inspect_file, FileInfo};
use convto::manpage::generate_manpage;
use convto::merge::{merge_files, write_file_atomic, ArrayMergeStrategy, MergeOptions};
use convto::patch::{patch_file, PatchError, PatchMode, PatchOptions};
use convto::query::{
    format_query_value, parse_query_path, parse_select_fields, parse_where_clause,
    query_file_with_options_and_from, QueryError, QueryOptions, QueryOutputFormat,
};
use convto::redact::{
    format_redact_report_json, format_redact_report_text, parse_key_list, parse_redact_paths,
    redact_file, RedactOptions, RedactRules, DEFAULT_REPLACEMENT,
};
use convto::schema::{load_schema_file, schema_file, SchemaOptions, SchemaOutputFormat};
use convto::shrink::{
    format_bytes, parse_size_bytes, savings_percent, shrink_file_with_reservations,
    validate_shrink_pair, ShrinkGoal, ShrinkOptions, ShrinkOutcome, ShrinkProfile, VideoPreset,
};
use convto::stats::{
    format_stats_csv, format_stats_json_line, format_stats_markdown, format_stats_text, stats_file,
    FileStats, StatsOutputFormat,
};
use convto::validate::{
    format_validation_json, format_validation_text, parse_data_format, validate_paths_with_schema,
};
use convto::walk::{
    item_out_dir, parse_exclude_pattern, parse_ext_filter, walk_inputs_with_options, InputItem,
    WalkOptions,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_JOBS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpTopic {
    Global,
    Convert,
    Shrink,
    Diff,
    Query,
    Merge,
    Patch,
    Redact,
    Flatten,
    Unflatten,
    Fmt,
    Stats,
    Schema,
    Validate,
    Info,
    Install,
    Targets,
    Formats,
    Doctor,
    Completions,
    Man,
}

#[derive(Debug)]
enum CliAction {
    Help(HelpTopic),
    Version,
    Formats {
        json_output: bool,
    },
    Doctor {
        json_output: bool,
    },
    Targets {
        path: PathBuf,
        json_output: bool,
    },
    Diff {
        left: PathBuf,
        right: PathBuf,
        format: DiffOutputFormat,
        max_changes: Option<usize>,
        test_ops: bool,
        out_path: Option<PathBuf>,
        data_format: DataFormatOptions,
    },
    Query {
        expr: String,
        path: PathBuf,
        from_format: Option<Format>,
        format: QueryOutputFormat,
        data_format: DataFormatOptions,
        query_opts: QueryOptions,
    },
    Merge {
        files: Vec<PathBuf>,
        from_format: Option<Format>,
        target_format: Option<Format>,
        out_path: Option<PathBuf>,
        array_strategy: ArrayMergeStrategy,
        data_format: DataFormatOptions,
        json_output: bool,
    },
    Patch {
        doc_path: PathBuf,
        patch_path: PathBuf,
        from_format: Option<Format>,
        target_format: Option<Format>,
        data_format: DataFormatOptions,
        out_path: Option<PathBuf>,
        mode: PatchMode,
        merge_patch: bool,
        json_output: bool,
    },
    Redact {
        path: PathBuf,
        rules: RedactRules,
        from_format: Option<Format>,
        target_format: Option<Format>,
        data_format: DataFormatOptions,
        out_path: Option<PathBuf>,
        report: bool,
        fail_if_found: bool,
        json_output: bool,
    },
    Flatten {
        path: PathBuf,
        delimiter: String,
        preserve_empty: bool,
        from_format: Option<Format>,
        target_format: Option<Format>,
        data_format: DataFormatOptions,
        out_path: Option<PathBuf>,
        json_output: bool,
    },
    Unflatten {
        path: PathBuf,
        delimiter: String,
        no_arrays: bool,
        from_format: Option<Format>,
        target_format: Option<Format>,
        data_format: DataFormatOptions,
        out_path: Option<PathBuf>,
        json_output: bool,
    },
    Fmt {
        files: Vec<String>,
        mode: FmtMode,
        from_format: Option<Format>,
        data_format: DataFormatOptions,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        json_output: bool,
        quiet: bool,
    },
    Stats {
        files: Vec<String>,
        from_format: Option<Format>,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        output_format: StatsOutputFormat,
        out_path: Option<PathBuf>,
        json_output: bool,
    },
    Schema {
        path: PathBuf,
        from_format: Option<Format>,
        title: Option<String>,
        strict: bool,
        detect_formats: bool,
        output_format: SchemaOutputFormat,
        data_format: DataFormatOptions,
        out_path: Option<PathBuf>,
        json_output: bool,
    },
    Validate {
        files: Vec<String>,
        from_format: Option<Format>,
        schema: Option<PathBuf>,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        json_output: bool,
        fail_fast: bool,
        quiet: bool,
    },
    Info {
        files: Vec<String>,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        json_output: bool,
    },
    Completions {
        shell: Shell,
    },
    Man,
    Install {
        desktop: DesktopTarget,
        all_menus: bool,
        custom_bin: Option<PathBuf>,
    },
    Uninstall {
        desktop: DesktopTarget,
    },
    Shrink {
        files: Vec<String>,
        opts: ShrinkOptions,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        launch_gui: bool,
        jobs: Option<usize>,
        notify: bool,
        json_output: bool,
        summary: bool,
        manifest: Option<PathBuf>,
    },
    Convert {
        target: String,
        files: Vec<String>,
        opts: ConvertOptions,
        recursive: bool,
        ext_filter: Vec<String>,
        excludes: Vec<String>,
        jobs: Option<usize>,
        notify: bool,
        json_output: bool,
        summary: bool,
        manifest: Option<PathBuf>,
    },
}

fn print_usage() {
    print_help(HelpTopic::Global);
}

fn print_help(topic: HelpTopic) {
    match topic {
        HelpTopic::Global => println!(
            "convto {VERSION} - Linux right-click file converter, shrinker, and CLI\n\
\n\
USAGE:\n\
  convto [OPTIONS] <target> <file>...\n\
  convto [OPTIONS] to <target> <file>...\n\
  convto shrink [SHRINK OPTIONS] <file>...\n\
  convto diff [--format text|json|patch|--patch] [--test-ops] [--max-changes <N>] [-o <file>] <file_a> <file_b>\n\
  convto query [--where <expr>] [--group-by <field> [--sum|--avg|--stddev|--median|--min|--max|--count-distinct <field>]] [--distinct|--distinct-by <field>] [--select <fields>] [--sort-by <field>] [--desc] [--limit <N>] [--offset <N>] [--count] [-r|--raw] [--from <fmt>] [--format <fmt>] [<expr>] <file|->\n\
  convto merge [--array-strategy replace|append|unique] [--to <fmt>] [-o <file>] <base> <overlay>...\n\
  convto patch [--check|-i|-o <file>] [--from <fmt>] [--to|--format <fmt>] [--compact|--indent <1-8>] [--sort-keys] <doc|-> <patch>\n\
  convto redact [--default-secrets|--presets] [--keys <k1,k2>] [--key-contains <s1,s2>] [--paths <p1,p2>] [--replacement <str>] [--keep-prefix <N>] [--report] [--fail-if-found] [--from <fmt>] [-t|--to <fmt>] [-o <file>] <path|->\n\
  convto flatten [--delimiter <str>] [--preserve-empty] [--from <fmt>] [--to|--format <fmt>] [-o <file>] <path|->\n\
  convto unflatten [--delimiter <str>] [--no-arrays] [--from <fmt>] [--to|--format <fmt>] [-o <file>] <path|->\n\
  convto fmt [--check|--diff|--stdout|-i] [--compact|--indent <1-8>] [--sort-keys] [-r] <path>...\n\
  convto stats [-r] [--from <fmt>] [--format text|json|md|csv] [-o <file>] [--json] <path|->...\n\
  convto schema [--title <title>] [--strict] [--no-formats] [--format json|yaml|toml] [--compact] [-o <file>] [--from <fmt>] <path|->\n\
  convto validate [--schema <file>] [-r] [--from <fmt>] [--json] [--fail-fast] [--quiet] <path|->...\n\
  convto info [--json] <file>...\n\
  convto targets <file>\n\
  convto formats\n\
  convto doctor\n\
  convto completions <bash|zsh|fish|powershell>\n\
  convto man\n\
  convto install [--desktop auto|dolphin|nautilus|nemo|thunar|all] [--all-menus] [--bin <path>]\n\
  convto uninstall [--desktop auto|dolphin|nautilus|nemo|thunar|all]\n\
  convto help [convert|shrink|diff|query|merge|patch|redact|flatten|unflatten|fmt|stats|schema|validate|info|targets|formats|doctor|install|completions|man]\n\
\n\
CONVERT OPTIONS:\n\
  -n, --notify           Send a desktop notification via notify-send on completion\n\
  -f, --overwrite        Overwrite existing destination files instead of adding (1), (2)\n\
      --force            Re-encode even when input is already in the target format\n\
  -o, --out-dir <dir>    Write converted files into <dir> (auto-skipped if nested in input)\n\
  -r, --recursive        Recursively process directory inputs (skips directory symlinks)\n\
      --ext <exts>       Filter files by extension (comma-separated or repeatable, e.g. jpg,png)\n\
      --exclude <glob>   Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
  -q, --quality <1-100>  Quality preset for lossy image formats (jpg, webp, avif, jxl)\n\
      --resize <px>      Cap longest image/video dimension or GIF width (>= 32; alias --max-dim)\n\
      --fps <rate>       Set target frame rate for video/GIF conversions (0.1..=240)\n\
      --audio-bitrate <r> Set audio bitrate for media conversions (e.g. 128k, 192k, 320k, 1M)\n\
      --strip-metadata   Strip EXIF/GPS/media metadata (alias --strip)\n\
      --keep-metadata    Keep EXIF/GPS/media metadata\n\
      --compact          Emit minified single-line JSON (and compact YAML/TOML/INI/XML)\n\
      --sort-keys        Recursively sort object keys and derived CSV/TSV headers\n\
      --indent <1-8>     Indentation spaces for JSON/YAML/XML output (default: 2)\n\
  -j, --jobs <1-128>     Number of parallel worker threads\n\
      --delete-source    Delete source file after a successful conversion\n\
      --dry-run          Show planned operations without modifying files\n\
      --summary          Print aggregate batch summary (counts, bytes, net savings %)\n\
      --manifest <file>  Atomically write deterministic JSON manifest for the batch\n\
      --json             Print machine-readable JSON output (convert, shrink, info, targets, formats, doctor)\n\
\n\
SHRINK OPTIONS:\n\
  -s, --target-size <sz> Fit under size at highest quality (e.g. 10MB, 500KB, 2.5MiB)\n\
  -p, --percent <1-99>   Target percentage of original file size at highest quality\n\
  -q, --quality <1-100>  Direct perceptual quality level (default: 82)\n\
      --lossless         Lossless metadata strip + maximum lossless compression only\n\
      --profile <name>   Named target profile: discord, discord-nitro, email, web, thumbnail\n\
      --to <fmt>         Optionally change format while shrinking (e.g. webp, avif, mp4, opus)\n\
      --hevc             Use H.265/HEVC (libx265) for MP4/MKV video shrinking\n\
      --max-dim <px>     Cap longest image edge or video resolution (e.g. 1920, 1280)\n\
      --preset <name>    Video encoder speed (fast, medium, slow) or shrink profile name\n\
      --no-two-pass      Use single-pass video bitrate encoding instead of two-pass\n\
      --keep-metadata    Keep EXIF/GPS/media metadata (default strips metadata)\n\
      --in-place         Atomically replace the original file instead of saving *-shrunk\n\
      --gui              Open the interactive Shrink & Optimize dialog (GTK4 / kdialog / zenity)\n\
      --json             Print newline-delimited JSON status records\n\
\n\
Value flags accept both `--flag value` and `--flag=value`. Pass `--` before filenames starting with `-`.\n\
\n\
EXAMPLES:\n\
  convto png photo.webp\n\
  convto mp3 video.mp4\n\
  convto yaml config.json\n\
  convto shrink clip.mp4 --target-size=10MB\n\
  convto shrink photo.png --percent=40 --to=webp\n\
  convto shrink --gui photo.png clip.mp4\n\
  convto install"
        ),
        HelpTopic::Convert => println!(
            "USAGE:\n\
  convto [OPTIONS] <target> [--] <file>...\n\
  convto [OPTIONS] to <target> [--] <file>...\n\
\n\
OPTIONS:\n\
  -o, --out-dir <dir>    Write converted files into <dir> (auto-skipped if nested in input)\n\
  -r, --recursive        Recursively process directories (preserves subdirs under --out-dir)\n\
      --ext <exts>       Filter files by extension (comma-separated or repeatable)\n\
      --exclude <glob>   Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
  -q, --quality <1-100>  Lossy image quality (jpg, webp, avif, jxl)\n\
      --resize <px>      Cap longest image/video dimension or GIF width (>= 32; alias --max-dim)\n\
      --fps <rate>       Set target frame rate for video/GIF conversions (0.1..=240)\n\
      --audio-bitrate <r> Set audio bitrate for audio/video outputs (e.g. 128k, 192k, 320k, 1M)\n\
      --strip-metadata   Strip EXIF/GPS/media metadata (alias --strip)\n\
      --keep-metadata    Keep EXIF/GPS/media metadata\n\
      --compact          Emit minified single-line JSON (and compact YAML/TOML/INI/XML)\n\
      --sort-keys        Recursively sort object keys and derived CSV/TSV headers\n\
      --indent <1-8>     Indentation spaces for JSON/YAML/XML output (default: 2)\n\
  -j, --jobs <1-128>     Number of parallel worker threads\n\
  -f, --overwrite        Overwrite existing destination files\n\
      --force            Re-encode even when input is already in the target format\n\
      --delete-source    Delete source file after a successful conversion\n\
      --dry-run          Preview planned conversions without modifying files\n\
      --summary          Print aggregate batch summary (counts, bytes, net savings %)\n\
      --manifest <file>  Atomically write deterministic JSON batch manifest\n\
      --json             Print newline-delimited JSON status records\n\
  -n, --notify           Send desktop notification on completion"
        ),
        HelpTopic::Shrink => println!(
            "USAGE:\n\
  convto shrink [OPTIONS] [--] <file>...\n\
\n\
GOAL OPTIONS (choose at most one):\n\
  -s, --target-size <sz> Fit under size at highest quality (e.g. 10MB, 500KB, 2.5MiB)\n\
  -p, --percent <1-99>   Target percentage of original file size\n\
  -q, --quality <1-100>  Direct perceptual quality level (default: 82)\n\
      --lossless         Lossless metadata strip and recompression only\n\
      --profile <name>   Named target profile (also accepted by --preset):\n\
                           discord (10MB), discord-nitro (50MB), email (25MB),\n\
                           web (1MB, max 1920px), thumbnail (250KB, max 640px)\n\
\n\
OTHER OPTIONS:\n\
      --to <fmt>         Change output format while shrinking\n\
      --max-dim <px>     Cap longest image edge or video resolution (>= 32; overrides profile)\n\
      --preset <name>    Video encoder speed (fast, medium, slow) or shrink profile name\n\
      --hevc             Use H.265/HEVC (libx265) for MP4/MKV\n\
      --no-two-pass      Use single-pass video bitrate encoding\n\
      --keep-metadata    Keep metadata instead of stripping\n\
      --in-place         Atomically replace the original file\n\
  -o, --out-dir <dir>    Write shrunk files into <dir> (auto-skipped if nested in input)\n\
  -r, --recursive        Recursively process directories (preserves subdirs under --out-dir)\n\
      --ext <exts>       Filter files by extension (comma-separated or repeatable)\n\
      --exclude <glob>   Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
  -f, --overwrite        Overwrite existing destination files\n\
      --force            Keep output even if not smaller than input\n\
  -j, --jobs <1-128>     Number of parallel worker threads\n\
      --dry-run          Preview planned shrink without modifying files\n\
      --summary          Print aggregate batch summary (counts, bytes, net savings %)\n\
      --manifest <file>  Atomically write deterministic JSON batch manifest\n\
      --gui              Launch interactive Shrink & Optimize dialog\n\
      --json             Print newline-delimited JSON status records"
        ),
        HelpTopic::Diff => println!(
            "USAGE:\n\
  convto diff [--format text|json|patch|merge-patch|--patch|--merge-patch] [--test-ops] [--max-changes <N>] [--compact|--indent <1-8>] [--sort-keys] [-o <file>] [--] <file_a> <file_b>\n\
\n\
Semantically compare any two structured data files (json, jsonl/ndjson, yaml,\n\
toml, ini, env, xml, csv, tsv), including cross-format pairs. Ignores object key\n\
ordering and whitespace/formatting, reporting exact added, removed, changed, and\n\
type_changed paths (e.g. $.server.port, $.items[2].name), or emitting an RFC 6902\n\
JSON Patch (--patch) or RFC 7396 JSON Merge Patch (--merge-patch).\n\
\n\
OPTIONS:\n\
      --format <fmt>       Output format: text (default), json (alias --json), patch (aliases json-patch, rfc6902), or merge-patch (aliases json-merge-patch, rfc7396)\n\
      --patch              Shorthand for --format patch (emit RFC 6902 JSON Patch)\n\
      --merge-patch        Shorthand for --format merge-patch (emit RFC 7396 JSON Merge Patch; alias --rfc7396)\n\
      --test-ops           Emit guarding RFC 6902 'test' ops before each 'replace'/'remove' (requires --patch)\n\
      --max-changes <N>    Cap displayed changes while still reporting total count (>= 1; text/json only)\n\
      --compact            Emit minified single-line JSON in patch or merge-patch mode\n\
      --indent <1-8>       Indentation width for JSON patch output (default: 2)\n\
      --sort-keys          Sort nested object keys inside emitted patch values\n\
  -o, --out, --output <f>  Atomically write diff or patch output to <f>\n\
\n\
EXIT STATUS:\n\
  0  Files are semantically equal\n\
  1  Semantic differences were found\n\
  2  Usage, parse, unsupported format, unrepresentable null member in --merge-patch, or I/O error\n\
\n\
EXAMPLES:\n\
  convto diff config.yaml config.json\n\
  convto diff --format json --max-changes 20 a.toml b.json\n\
  convto diff --patch --test-ops old.yaml new.toml -o changes.patch.json\n\
  convto diff --merge-patch old.yaml new.toml -o overlay.merge.json"
        ),
        HelpTopic::Query => println!(
            "USAGE:\n\
  convto query [OPTIONS] [--] <expr> <file|->\n\
  convto query --group-by <field> [OPTIONS] [--] <file|->\n\
  convto query --distinct|--distinct-by <field> [OPTIONS] [--] <file|->\n\
\n\
Extract, filter, group/aggregate, sort, slice, project, or count values from\n\
any structured data file (json, jsonl/ndjson, yaml, toml, ini, env, xml, csv,\n\
tsv) or stdin (-) using dotted keys, quoted bracket keys, array indices\n\
(including negative indices from the end), and wildcard projections.\n\
\n\
OPTIONS:\n\
      --where <expr>       Filter array rows (repeatable, AND-combined; ops: ==, !=, <, <=, >, >=, ~=, ~*=, ^=, $=)\n\
      --group-by <field>   Group array rows by dotted field path (emits [{{key, count, ...}}]; defaults <expr> to $)\n\
      --sum <field>            Kahan-compensated numeric sum per group (requires --group-by)\n\
      --avg <field>            Kahan-compensated numeric mean per group (requires --group-by)\n\
      --stddev <field>         Sample numeric standard deviation per group (requires --group-by)\n\
      --median <field>         Exact numeric median per group (requires --group-by)\n\
      --min <field>            Exact numeric minimum per group (requires --group-by)\n\
      --max <field>            Exact numeric maximum per group (requires --group-by)\n\
      --count-distinct <field> Distinct non-null values per group (requires --group-by)\n\
      --distinct           Deduplicate array elements preserving first-seen order (alias --unique)\n\
      --distinct-by <f>    Deduplicate array rows by dotted field path keeping first seen\n\
      --select <f1,f2,...> Project selected top-level or dotted fields preserving field order (repeatable)\n\
      --sort-by <field>    Stable-sort array or grouped rows by dotted field path (nulls last)\n\
      --desc               Sort descending (requires --sort-by; nulls stay last)\n\
      --offset <N>         Skip the first N elements after filtering/grouping and sorting\n\
      --limit <N>          Keep at most N elements after filtering/grouping, sorting, and offset\n\
      --count              Emit integer count of matched elements (conflicts with --group-by)\n\
      --from <fmt>         Force input format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv; stdin defaults to json)\n\
  -r, --raw                Print unquoted scalar strings/numbers/booleans (one per line for scalar arrays)\n\
      --format <fmt>       Output format: json (default), yaml, toml, jsonl, csv, tsv, env, xml, or raw\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML/XML)\n\
      --sort-keys          Recursively sort object keys in extracted output\n\
      --indent <1-8>       Indentation spaces for JSON/YAML/XML output (default: 2)\n\
\n\
EXIT STATUS:\n\
  0  Path resolved cleanly\n\
  1  Path not found\n\
  2  Invalid query/filter/group syntax, conflicting flags, unsupported format, parse, or I/O error\n\
\n\
EXAMPLES:\n\
  convto query -r package.version Cargo.toml\n\
  convto query 'items[*].name' data.json\n\
  convto query '$' logs.jsonl --where status==200 --where latency_ms>=50 --sort-by latency_ms --desc --limit 10\n\
  convto query metrics.jsonl --where ok==true --group-by arch --avg wall_ms --median wall_ms --min wall_ms --max wall_ms --sort-by avg\n\
  convto query events.jsonl --sort-by ts --desc --distinct-by user.id --limit 10\n\
  convto query metrics.csv --group-by region --sum revenue --format csv --sort-by sum --desc\n\
  cat events.jsonl | convto query - --from jsonl --group-by status --sort-by count --desc\n\
  convto query '$' users.csv --where user.role!=guest --select id,user.name,status\n\
  convto query -r 'catalog.book[0].@id' books.xml"
        ),
        HelpTopic::Merge => println!(
            "USAGE:\n\
  convto merge [OPTIONS] [--] <base> <overlay>...\n\
\n\
Deep-merge two or more structured data files across any of the 9 supported data\n\
formats (json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, tsv). Nested objects\n\
merge recursively left-to-right (overlay keys win). Output format defaults to the\n\
explicit --to format, then the -o/--out file extension, then the first input format.\n\
\n\
OPTIONS:\n\
  -o, --out <path>           Atomically write merged output to <path> (default: stdout)\n\
      --to <fmt>             Output structured data format (json, yaml, toml, ini, env, xml, ...)\n\
      --from <fmt>           Force input parser format for all inputs\n\
      --array-strategy <s>   How to merge arrays: replace (default), append, or unique\n\
      --compact              Emit compact single-line JSON (or compact YAML/TOML/INI/XML)\n\
      --sort-keys            Recursively sort object keys in merged output\n\
      --indent <1-8>         Indentation spaces for JSON/YAML/XML output (default: 2)\n\
      --json                 Print JSON status record when writing to -o/--out\n\
\n\
EXIT STATUS:\n\
  0  Merged successfully\n\
  1  Parse, format, or I/O error\n\
  2  Invalid CLI options or fewer than two input files\n\
\n\
EXAMPLES:\n\
  convto merge base.yaml prod.toml local.env -o merged.json\n\
  convto merge --array-strategy unique --sort-keys --to yaml base.json extra.json"
        ),
        HelpTopic::Patch => println!(
            "USAGE:\n\
  convto patch [OPTIONS] [--] <doc|-> <patch>\n\
\n\
Apply an RFC 6902 JSON Patch (add, remove, replace, move, copy, test) with\n\
RFC 6901 JSON Pointers (~1 -> /, ~0 -> ~, '-' array append), or an RFC 7396 JSON\n\
Merge Patch (--merge-patch / --rfc7396, where null deletes object keys and arrays\n\
replace wholesale), atomically to any structured data file (json, jsonl/ndjson,\n\
yaml, toml, ini, env, xml, csv, tsv) or stdin (-). Patch files may be JSON, YAML,\n\
or TOML ([[ops]]/[[patch]]/[[items]] for RFC 6902; a plain table for RFC 7396).\n\
If any operation (including test) fails, no output file is modified.\n\
\n\
OPTIONS:\n\
      --merge-patch        Apply <patch> as an RFC 7396 JSON Merge Patch (alias --rfc7396)\n\
  -o, --out <file>         Atomically write patched output to <file> (default: stdout)\n\
  -i, --in-place           Atomically replace <doc> in place (conflicts with -o and --check)\n\
      --check              Dry-run: verify patch applies cleanly without writing output\n\
      --from <fmt>         Force document format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv; stdin defaults to json)\n\
      --to <fmt>           Output format (default: -o extension or input document format)\n\
      --format <fmt>       Alias for --to\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML/INI/XML)\n\
      --sort-keys          Recursively sort object keys in patched output\n\
      --indent <1-8>       Indentation spaces for JSON/YAML/XML output (default: 2)\n\
      --json               Emit JSON status when using -o/--in-place/--check (or JSON output to stdout)\n\
\n\
EXIT STATUS:\n\
  0  Patch applied cleanly (or passed --check)\n\
  1  A 'test' operation failed (no output modified)\n\
  2  Invalid CLI options, malformed patch/pointer, missing target, self-move cycle, or I/O error\n\
\n\
EXAMPLES:\n\
  convto patch config.yaml changes.json -o config.patched.yaml\n\
  convto patch --merge-patch config.yaml overlay.json -o config.patched.yaml\n\
  convto patch --in-place Cargo.toml bump.yaml\n\
  convto patch --check settings.json guard.patch.json\n\
  cat config.yaml | convto patch --from yaml --to json - changes.json"
        ),
        HelpTopic::Redact => println!(
            "USAGE:\n\
  convto redact [OPTIONS] [--] <path|->\n\
\n\
Redact secrets and sensitive fields across any structured data file (json,\n\
jsonl/ndjson, yaml, toml, ini, env, xml, csv, tsv) or stdin (-) with zero\n\
external tools. When none of --keys, --key-contains, or --paths are given,\n\
--default-secrets is enabled automatically.\n\
\n\
OPTIONS:\n\
      --default-secrets    Match built-in secret keys (password, token, api_key, secret, dsn, ...) and value prefixes (ghp_, github_pat_, sk-, AKIA, -----BEGIN )\n\
      --presets            Alias for --default-secrets\n\
      --keys <k1,k2,...>   Case-insensitive exact key names to redact (repeatable)\n\
      --key-contains <s..> Case-insensitive key substrings to redact (repeatable)\n\
      --paths <p1,p2,...>  Explicit dot or JSON-Pointer paths (e.g. db.password,/auth/token,users[*].ssn; repeatable)\n\
      --replacement <str>  Replacement text (default: [REDACTED])\n\
      --keep-prefix <N>    Keep the first N Unicode chars of non-empty strings before replacement\n\
      --report             Print only redacted paths and count (never leaks original secret values)\n\
      --fail-if-found      Exit 1 when one or more values are redacted (for CI leak scanning)\n\
      --from <fmt>         Force input format (stdin defaults to json)\n\
  -t, --to <fmt>           Output format (alias --format; default: -o extension or input format)\n\
  -o, --output <file>      Atomically write redacted output to <file> (alias --out; default: stdout)\n\
      --pretty             Pretty-print output (default; conflicts with --compact)\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML/INI/XML)\n\
      --sort-keys          Recursively sort object keys in redacted output\n\
      --indent <1-8>       Indentation spaces for JSON/YAML/XML output (default: 2)\n\
      --json               Emit JSON report with --report or JSON status with -o/--output\n\
\n\
EXIT STATUS:\n\
  0  Redacted cleanly (or zero secrets found under --fail-if-found)\n\
  1  One or more secrets were redacted and --fail-if-found was set\n\
  2  Invalid CLI options, depth limit exceeded, unsupported format, parse, or I/O error\n\
\n\
EXAMPLES:\n\
  convto redact .env\n\
  convto redact --default-secrets --keep-prefix 4 config.yaml -o config.safe.yaml\n\
  convto redact --keys email --paths db.password,/auth/token users.json\n\
  convto redact --default-secrets --report --json --fail-if-found secrets.toml\n\
  cat config.json | convto redact --default-secrets --compact -"
        ),
        HelpTopic::Flatten => println!(
            "USAGE:\n\
  convto flatten [OPTIONS] [--] <path|->\n\
\n\
Flatten a nested structured data file (json, jsonl/ndjson, yaml, toml, ini,\n\
env, xml, csv, tsv) or stdin (-) into a single flat key-value object using\n\
deterministic delimited paths (e.g. server.ports.0 = 8080, db.host = \"localhost\").\n\
\n\
OPTIONS:\n\
      --delimiter <str>    Key path delimiter (default: '.'; must not be empty)\n\
      --preserve-empty     Keep empty objects ({{}}) and empty arrays ([]) in flat output\n\
      --from <fmt>         Force input format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv; stdin defaults to json)\n\
      --to <fmt>           Output format: json (default), yaml, toml, env, csv, tsv, or ini\n\
      --format <fmt>       Alias for --to (csv/tsv emit key,value rows; env emits KEY=VAL)\n\
  -o, --out <file>         Atomically write flattened output to <file> (default: stdout)\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML/INI)\n\
      --sort-keys          Sort flattened keys alphabetically\n\
      --indent <1-8>       Indentation spaces for JSON/YAML output (default: 2)\n\
      --json               Print JSON summary when writing to -o/--out (or JSON output to stdout)\n\
\n\
EXIT STATUS:\n\
  0  Flattened cleanly\n\
  2  Invalid CLI options, empty delimiter, depth limit exceeded, unsupported format, parse, or I/O error\n\
\n\
EXAMPLES:\n\
  convto flatten config.yaml\n\
  convto flatten --delimiter _ --format env config.json\n\
  convto flatten --format csv --sort-keys settings.toml -o flat.csv\n\
  cat config.json | convto flatten --preserve-empty -"
        ),
        HelpTopic::Unflatten => println!(
            "USAGE:\n\
  convto unflatten [OPTIONS] [--] <path|->\n\
\n\
Reconstruct nested objects and arrays from flat delimited key-value pairs\n\
(including CSV/TSV key,value rows) read from a structured data file or stdin (-).\n\
\n\
OPTIONS:\n\
      --delimiter <str>    Key path delimiter (default: '.'; must not be empty)\n\
      --no-arrays          Treat numeric path segments as object keys rather than array indices\n\
      --from <fmt>         Force input format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv; stdin defaults to json)\n\
      --to <fmt>           Output format: json (default), jsonl, yaml, toml, ini, env, xml, csv, or tsv\n\
      --format <fmt>       Alias for --to\n\
  -o, --out <file>         Atomically write nested output to <file> (default: stdout)\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML/INI/XML)\n\
      --sort-keys          Recursively sort reconstructed object keys\n\
      --indent <1-8>       Indentation spaces for JSON/YAML/XML output (default: 2)\n\
      --json               Print JSON summary when writing to -o/--out (or JSON output to stdout)\n\
\n\
EXIT STATUS:\n\
  0  Unflattened cleanly\n\
  2  Invalid CLI options, empty delimiter, structural conflict, array index > 10000, parse, or I/O error\n\
\n\
EXAMPLES:\n\
  convto unflatten flat.json -o nested.yaml\n\
  convto unflatten --delimiter _ .env --to json\n\
  convto unflatten --no-arrays flat_ids.json\n\
  convto flatten config.json --format csv | convto unflatten - --from csv"
        ),
        HelpTopic::Fmt => println!(
            "USAGE:\n\
  convto fmt [OPTIONS] [--] <path>...\n\
\n\
Canonically format structured data files (json, jsonl/ndjson, yaml, toml, ini,\n\
env, xml, csv, tsv) with zero external tools. Writes changed files atomically\n\
in place by default (skipping already-canonical files to preserve mtime), or\n\
acts as a read-only CI gate with --check or --diff.\n\
\n\
OPTIONS:\n\
  -i, --in-place, --write  Format files atomically in place (default mode)\n\
      --check              Check formatting without modifying files (exit 1 if any would change)\n\
      --diff               Print unified line diff without modifying files (exit 1 if any would change)\n\
      --stdout             Print a single formatted file to stdout without writing disk\n\
      --from <fmt>         Force parser/emitter format for all inputs\n\
      --compact            Emit compact single-line JSON (or compact YAML/TOML/INI/XML)\n\
      --sort-keys          Recursively sort object keys and derived CSV/TSV headers\n\
      --indent <1-8>       Indentation spaces for JSON/YAML/XML output (default: 2)\n\
  -r, --recursive          Recursively format structured data files in directories\n\
      --ext <exts>         Filter walked files by extension (comma-separated or repeatable)\n\
      --exclude <glob>     Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
      --json               Print machine-readable JSON report\n\
  -q, --quiet              Suppress normal formatting output (exit code only)\n\
\n\
EXIT STATUS:\n\
  0  All files formatted cleanly (or already canonical in --check/--diff mode)\n\
  1  Files need formatting (--check/--diff) or parse/IO error occurred\n\
  2  Invalid CLI options or missing input paths\n\
\n\
EXAMPLES:\n\
  convto fmt --sort-keys config.json settings.yaml\n\
  convto fmt --check -r --exclude 'build/**' ./configs\n\
  convto fmt --diff --indent 4 catalog.xml"
        ),
        HelpTopic::Stats => println!(
            "USAGE:\n\
  convto stats [OPTIONS] [--] <path|->...\n\
\n\
Compute schema and numeric summaries across structured data files (json,\n\
jsonl/ndjson, yaml, toml, ini, env, xml, csv, tsv) or standard input (-):\n\
record/row or key counts, max nesting depth, per-column inferred types (null,\n\
bool, int, float, string, array, object, mixed), non-null/null/unique counts,\n\
and exact min/max/mean/median for numeric columns.\n\
\n\
OPTIONS:\n\
  -r, --recursive          Recursively inspect structured data files in directories\n\
      --from <fmt>         Force parser format for all inputs (stdin '-' defaults to json)\n\
      --format <fmt>       Output format: text (default), json, md, markdown, or csv\n\
  -o, --out <file>         Atomically write stats report to <file> (default: stdout)\n\
      --ext <exts>         Filter walked files by extension (comma-separated or repeatable)\n\
      --exclude <glob>     Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
      --json               Emit newline-delimited JSON records (or JSON status with -o)\n\
\n\
EXIT STATUS:\n\
  0  All inputs summarized cleanly\n\
  1  One or more inputs failed to parse or read\n\
  2  Invalid CLI options or missing input paths\n\
\n\
EXAMPLES:\n\
  convto stats metrics.csv events.jsonl\n\
  convto stats --format csv metrics.csv -o stats.csv\n\
  cat payload.json | convto stats --format md -"
        ),
        HelpTopic::Schema => println!(
            "USAGE:\n\
  convto schema [OPTIONS] [--] <path|->\n\
\n\
Infer a deterministic JSON Schema (Draft 2020-12) from any structured data file\n\
(json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, tsv) or standard input (-).\n\
Merges heterogeneous object records across arrays, JSONL, and CSV rows into\n\
unified properties, exact required lists, union type arrays (widening integer +\n\
number to number), and pure-Rust string format hints (date-time, date, uuid,\n\
uri, email, ipv4).\n\
\n\
OPTIONS:\n\
      --title <title>      Set top-level schema title\n\
      --strict             Add \"additionalProperties\": false to every object schema\n\
      --no-formats         Disable string format inference\n\
      --format <fmt>       Output format: json (default), yaml, or toml\n\
      --from <fmt>         Force input parser format (default for stdin '-': json)\n\
  -o, --out <file>         Atomically write inferred schema to <file> (default: stdout)\n\
      --compact            Emit minified single-line JSON (or compact YAML/TOML)\n\
      --sort-keys          Recursively sort object keys in output\n\
      --indent <1-8>       Indentation spaces for JSON/YAML output (default: 2)\n\
      --json               Print JSON status record when writing to -o/--out\n\
\n\
EXIT STATUS:\n\
  0  Schema inferred cleanly\n\
  1  Parse, format, or I/O error\n\
  2  Invalid CLI options or missing input path\n\
\n\
EXAMPLES:\n\
  convto schema --title Users --strict users.jsonl\n\
  convto schema --format yaml --no-formats metrics.csv\n\
  cat payload.json | convto schema --title Event -"
        ),
        HelpTopic::Validate => println!(
            "USAGE:\n\
  convto validate [--schema <file>] [-r|--recursive] [--from <fmt>] [--ext <exts>] [--exclude <glob>] [--json] [--fail-fast] [--quiet] [--] <path|->...\n\
\n\
Validate syntax, structure, and optional Draft 2020-12 JSON Schema conformance\n\
across structured data files (json, jsonl/ndjson, yaml, toml, ini, env, xml,\n\
csv, tsv) or stdin (-) with zero external tools. Formats are auto-detected by\n\
extension (including .env and .env.*) or forced with --from (stdin defaults to\n\
json). Schema files may be JSON, YAML, or TOML.\n\
\n\
OPTIONS:\n\
      --schema <file>      Validate against a Draft 2020-12 JSON Schema (json, yaml, or toml)\n\
  -r, --recursive          Recursively validate structured data files in directories\n\
      --from <fmt>         Force parser format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)\n\
      --ext <exts>         Filter walked files by extension (comma-separated or repeatable)\n\
      --exclude <glob>     Exclude files or dirs matching glob (*, ?, **; repeatable)\n\
      --json               Print machine-readable JSON report (includes schema and violations)\n\
      --fail-fast          Stop immediately on the first invalid file\n\
  -q, --quiet              Suppress normal validation output (use exit status only)\n\
\n\
EXIT STATUS:\n\
  0  All validated inputs are valid\n\
  1  One or more inputs failed syntax or schema validation\n\
  2  Invalid CLI usage, unsupported --from format, or invalid/missing --schema file\n\
\n\
EXAMPLES:\n\
  convto validate config.json settings.yaml .env catalog.xml\n\
  convto validate --schema users.schema.json users.yaml\n\
  convto validate -r --schema config.schema.yaml --json ./configs\n\
  cat payload.yaml | convto validate --schema event.schema.json --from yaml -"
        ),
        HelpTopic::Info => println!(
            "USAGE:\n\
  convto info [--json] [-r] [--ext <exts>] [--exclude <glob>] [--] <file>...\n\
  convto probe [--json] [-r] [--ext <exts>] [--exclude <glob>] [--] <file>...\n\
\n\
Inspect file size, extension vs magic-byte format (flagging misnamed files),\n\
image dimensions, JPEG EXIF orientation, pure-Rust audio/PDF/JSONL/INI/ENV/XML/\n\
ZIP/TAR/GZIP/Zstd/XZ/Bzip2/MP4/MOV/font/SQLite/Wasm/Parquet/ELF/Mach-O/PE\n\
headers, media duration/bitrate/audio, shrinkability, and valid conversion targets."
        ),
        HelpTopic::Install => println!(
            "USAGE:\n\
  convto install [--desktop auto|dolphin|nautilus|nemo|thunar|all] [--all-menus] [--bin <path>]\n\
  convto uninstall [--desktop auto|dolphin|nautilus|nemo|thunar|all]"
        ),
        HelpTopic::Targets => println!(
            "USAGE:\n\
  convto targets [--json] [--] <file>\n\
\n\
Detect the input file format (via magic bytes and extension) and list valid conversion targets."
        ),
        HelpTopic::Formats => println!(
            "USAGE:\n\
  convto formats [--json]\n\
\n\
List all supported format families and conversion targets."
        ),
        HelpTopic::Doctor => println!(
            "USAGE:\n\
  convto doctor [--json]\n\
\n\
Check available external backends, built-in data converters, GUI support, and desktop menus."
        ),
        HelpTopic::Completions => println!(
            "USAGE:\n\
  convto completions <bash|zsh|fish|powershell>\n\
\n\
Print a shell tab-completion script to stdout.\n\
\n\
EXAMPLES:\n\
  eval \"$(convto completions bash)\"\n\
  eval \"$(convto completions zsh)\"\n\
  convto completions fish | source\n\
  convto completions powershell | Out-String | Invoke-Expression"
        ),
        HelpTopic::Man => println!(
            "USAGE:\n\
  convto man\n\
\n\
Print a Unix man(1) roff manual page to stdout.\n\
\n\
EXAMPLE:\n\
  convto man | man -l -"
        ),
    }
}

fn parse_help_topic(raw: &str) -> Option<HelpTopic> {
    match raw.to_ascii_lowercase().as_str() {
        "convert" | "to" => Some(HelpTopic::Convert),
        "shrink" | "optimize" => Some(HelpTopic::Shrink),
        "diff" => Some(HelpTopic::Diff),
        "query" => Some(HelpTopic::Query),
        "merge" => Some(HelpTopic::Merge),
        "patch" => Some(HelpTopic::Patch),
        "redact" => Some(HelpTopic::Redact),
        "flatten" => Some(HelpTopic::Flatten),
        "unflatten" => Some(HelpTopic::Unflatten),
        "fmt" | "format" => Some(HelpTopic::Fmt),
        "stats" => Some(HelpTopic::Stats),
        "schema" => Some(HelpTopic::Schema),
        "validate" | "check" => Some(HelpTopic::Validate),
        "info" | "probe" => Some(HelpTopic::Info),
        "install" | "uninstall" => Some(HelpTopic::Install),
        "targets" => Some(HelpTopic::Targets),
        "formats" => Some(HelpTopic::Formats),
        "doctor" => Some(HelpTopic::Doctor),
        "completions" | "completion" => Some(HelpTopic::Completions),
        "man" | "manpage" => Some(HelpTopic::Man),
        _ => None,
    }
}

fn reject_bool_value(flag: &str, inline_val: Option<&str>) -> Result<(), String> {
    if inline_val.is_some() {
        Err(format!("option '{flag}' does not take a value"))
    } else {
        Ok(())
    }
}

fn take_opt_value<'a>(
    args: &'a [String],
    i: &mut usize,
    inline_val: Option<&'a str>,
    flag: &str,
    missing_msg: &str,
) -> Result<&'a str, String> {
    if let Some(v) = inline_val {
        if v.is_empty() {
            return Err(format!("{flag} requires a non-empty value"));
        }
        Ok(v)
    } else {
        *i += 1;
        args.get(*i)
            .map(String::as_str)
            .ok_or_else(|| missing_msg.to_string())
    }
}

fn set_shrink_goal(
    shrink_opts: &mut ShrinkOptions,
    goal_flag: &mut Option<&'static str>,
    flag: &'static str,
    goal: ShrinkGoal,
) -> Result<(), String> {
    if let Some(prev) = *goal_flag {
        if prev != flag {
            return Err(format!(
                "conflicting shrink goal options '{prev}' and '{flag}' (choose one of --target-size, --percent, --quality, --lossless, or --profile)"
            ));
        }
    }
    *goal_flag = Some(flag);
    shrink_opts.goal = goal;
    Ok(())
}

fn parse_args(args: &[String]) -> Result<CliAction, String> {
    let mut notify = false;
    let mut opts = ConvertOptions::default();
    let mut shrink_opts = ShrinkOptions::default();
    let mut shrink_goal_flag: Option<&'static str> = None;
    let mut shrink_profile: Option<ShrinkProfile> = None;
    let mut metadata_mode: Option<(bool, &'static str)> = None;
    let mut short_r = false;
    let mut recursive_long = false;
    let mut raw_output = false;
    let mut ext_filter: Vec<String> = Vec::new();
    let mut excludes: Vec<String> = Vec::new();
    let mut summary = false;
    let mut manifest: Option<PathBuf> = None;
    let mut launch_gui = false;
    let mut json_output = false;
    let mut format_arg: Option<String> = None;
    let mut from_format_arg: Option<String> = None;
    let mut merge_out: Option<PathBuf> = None;
    let mut used_out_dir = false;
    let mut array_strategy = ArrayMergeStrategy::Replace;
    let mut fmt_write = false;
    let mut fmt_check = false;
    let mut fmt_diff = false;
    let mut fmt_stdout = false;
    let mut fail_fast = false;
    let mut quiet = false;
    let mut max_changes: Option<usize> = None;
    let mut diff_patch = false;
    let mut merge_patch = false;
    let mut diff_test_ops = false;
    let mut query_where_raw: Vec<String> = Vec::new();
    let mut query_select_raw: Vec<String> = Vec::new();
    let mut query_sort_by_raw: Option<String> = None;
    let mut query_desc = false;
    let mut query_limit: Option<usize> = None;
    let mut query_offset: Option<usize> = None;
    let mut query_count = false;
    let mut query_group_by_raw: Option<String> = None;
    let mut query_sum_raw: Option<String> = None;
    let mut query_avg_raw: Option<String> = None;
    let mut query_stddev_raw: Option<String> = None;
    let mut query_median_raw: Option<String> = None;
    let mut query_min_raw: Option<String> = None;
    let mut query_max_raw: Option<String> = None;
    let mut query_count_distinct_raw: Option<String> = None;
    let mut query_distinct = false;
    let mut query_distinct_by_raw: Option<String> = None;
    let mut schema_title: Option<String> = None;
    let mut schema_strict = false;
    let mut schema_no_formats = false;
    let mut validate_schema: Option<PathBuf> = None;
    let mut flatten_delimiter: Option<String> = None;
    let mut flatten_preserve_empty = false;
    let mut unflatten_no_arrays = false;
    let mut pretty_flag = false;
    let mut redact_keys_raw: Vec<String> = Vec::new();
    let mut redact_key_contains_raw: Vec<String> = Vec::new();
    let mut redact_paths_raw: Vec<String> = Vec::new();
    let mut redact_default_secrets = false;
    let mut redact_replacement: Option<String> = None;
    let mut redact_keep_prefix: Option<usize> = None;
    let mut redact_report = false;
    let mut redact_fail_if_found = false;
    let mut jobs: Option<usize> = None;
    let mut desktop = DesktopTarget::Auto;
    let mut all_menus = false;
    let mut custom_bin: Option<PathBuf> = None;
    let mut help_requested = false;
    let mut version_requested = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline_val) = if a.starts_with("--") && a.len() > 2 {
            match a.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (a, None),
            }
        } else {
            (a, None)
        };

        match flag {
            "-h" | "--help" => {
                reject_bool_value(flag, inline_val)?;
                help_requested = true;
            }
            "-V" | "--version" => {
                reject_bool_value(flag, inline_val)?;
                version_requested = true;
            }
            "-n" | "--notify" => {
                reject_bool_value(flag, inline_val)?;
                notify = true;
            }
            "-f" | "--overwrite" => {
                reject_bool_value(flag, inline_val)?;
                opts.overwrite = true;
                shrink_opts.overwrite = true;
            }
            "--force" => {
                reject_bool_value(flag, inline_val)?;
                opts.force_same = true;
                shrink_opts.force = true;
            }
            "--delete-source" => {
                reject_bool_value(flag, inline_val)?;
                opts.delete_source = true;
            }
            "--dry-run" => {
                reject_bool_value(flag, inline_val)?;
                opts.dry_run = true;
                shrink_opts.dry_run = true;
            }
            "--all-menus" => {
                reject_bool_value(flag, inline_val)?;
                all_menus = true;
            }
            "--lossless" => {
                reject_bool_value(flag, inline_val)?;
                set_shrink_goal(
                    &mut shrink_opts,
                    &mut shrink_goal_flag,
                    "--lossless",
                    ShrinkGoal::Lossless,
                )?;
            }
            "--hevc" => {
                reject_bool_value(flag, inline_val)?;
                shrink_opts.video_hevc = true;
            }
            "--no-two-pass" => {
                reject_bool_value(flag, inline_val)?;
                shrink_opts.two_pass = false;
            }
            "--keep-metadata" => {
                reject_bool_value(flag, inline_val)?;
                if let Some((prev_strip, prev_flag)) = metadata_mode {
                    if prev_strip {
                        return Err(format!(
                            "conflicting options '{prev_flag}' and '--keep-metadata'"
                        ));
                    }
                }
                metadata_mode = Some((false, "--keep-metadata"));
                opts.strip_metadata = false;
                shrink_opts.strip_metadata = false;
            }
            "--strip" | "--strip-metadata" => {
                reject_bool_value(flag, inline_val)?;
                let canon = if flag == "--strip-metadata" {
                    "--strip-metadata"
                } else {
                    "--strip"
                };
                if let Some((prev_strip, prev_flag)) = metadata_mode {
                    if !prev_strip {
                        return Err(format!("conflicting options '{prev_flag}' and '{canon}'"));
                    }
                }
                metadata_mode = Some((true, canon));
                opts.strip_metadata = true;
                shrink_opts.strip_metadata = true;
            }
            "-i" | "--in-place" => {
                reject_bool_value(flag, inline_val)?;
                shrink_opts.in_place = true;
                fmt_write = true;
            }
            "--write" => {
                reject_bool_value(flag, inline_val)?;
                fmt_write = true;
            }
            "--check" => {
                reject_bool_value(flag, inline_val)?;
                fmt_check = true;
            }
            "--diff" => {
                reject_bool_value(flag, inline_val)?;
                fmt_diff = true;
            }
            "--stdout" => {
                reject_bool_value(flag, inline_val)?;
                fmt_stdout = true;
            }
            "--gui" => {
                reject_bool_value(flag, inline_val)?;
                launch_gui = true;
            }
            "--json" => {
                reject_bool_value(flag, inline_val)?;
                json_output = true;
            }
            "--summary" => {
                reject_bool_value(flag, inline_val)?;
                summary = true;
            }
            "--manifest" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--manifest",
                    "--manifest requires an output file path",
                )?;
                if v.trim().is_empty() {
                    return Err("--manifest requires a non-empty file path".to_string());
                }
                manifest = Some(PathBuf::from(v));
            }
            "-r" => {
                reject_bool_value(flag, inline_val)?;
                short_r = true;
            }
            "--recursive" => {
                reject_bool_value(flag, inline_val)?;
                recursive_long = true;
            }
            "--raw" => {
                reject_bool_value(flag, inline_val)?;
                raw_output = true;
            }
            "--ext" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--ext",
                    "--ext requires one or more comma-separated extensions (e.g. jpg,png)",
                )?;
                for ext in parse_ext_filter(v)? {
                    if !ext_filter.contains(&ext) {
                        ext_filter.push(ext);
                    }
                }
            }
            "--exclude" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--exclude",
                    "--exclude requires a glob pattern (e.g. '*.tmp', 'build/**')",
                )?;
                let pat = parse_exclude_pattern(v)?;
                if !excludes.contains(&pat) {
                    excludes.push(pat);
                }
            }
            "-o" | "--out-dir" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    flag,
                    if flag == "--out-dir" {
                        "--out-dir requires a directory path"
                    } else {
                        "-o requires an output path"
                    },
                )?;
                let p = PathBuf::from(v);
                opts.out_dir = Some(p.clone());
                shrink_opts.out_dir = Some(p.clone());
                if flag == "-o" {
                    merge_out = Some(p);
                } else {
                    used_out_dir = true;
                }
            }
            "--out" | "--output" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    flag,
                    "--out/--output requires an output file path",
                )?;
                merge_out = Some(PathBuf::from(v));
            }
            "--array-strategy" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--array-strategy",
                    "--array-strategy requires replace, append, or unique",
                )?;
                match ArrayMergeStrategy::parse(v) {
                    Some(s) => array_strategy = s,
                    None => {
                        return Err(format!(
                            "invalid --array-strategy '{v}' (expected replace, append, or unique)"
                        ));
                    }
                }
            }
            "-q" | "--quality" => {
                if flag == "-q"
                    && matches!(
                        positional.first().map(String::as_str),
                        Some("validate" | "fmt")
                    )
                {
                    reject_bool_value(flag, inline_val)?;
                    quiet = true;
                } else {
                    let v = take_opt_value(
                        args,
                        &mut i,
                        inline_val,
                        "--quality",
                        "--quality requires an integer 1..=100",
                    )?;
                    match v.parse::<u8>() {
                        Ok(q) if (1..=100).contains(&q) => {
                            opts.quality = Some(q);
                            set_shrink_goal(
                                &mut shrink_opts,
                                &mut shrink_goal_flag,
                                "--quality",
                                ShrinkGoal::Quality(q),
                            )?;
                        }
                        _ => {
                            return Err(format!("invalid quality '{v}' (expected 1..=100)"));
                        }
                    }
                }
            }
            "--from" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--from",
                    "--from requires a structured data format (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                )?;
                from_format_arg = Some(v.to_string());
            }
            "--fail-fast" => {
                reject_bool_value(flag, inline_val)?;
                fail_fast = true;
            }
            "--quiet" => {
                reject_bool_value(flag, inline_val)?;
                quiet = true;
            }
            "-s" | "--target-size" | "--size" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--target-size",
                    "--target-size requires a size (e.g. 10MB, 500KB)",
                )?;
                let bytes = parse_size_bytes(v)?;
                set_shrink_goal(
                    &mut shrink_opts,
                    &mut shrink_goal_flag,
                    "--target-size",
                    ShrinkGoal::TargetBytes(bytes),
                )?;
            }
            "-p" | "--percent" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--percent",
                    "--percent requires a number 1..=99",
                )?;
                let cleaned = v.trim().trim_end_matches('%');
                match cleaned.parse::<f64>() {
                    Ok(p) if p.is_finite() && (1.0..=99.0).contains(&p) => {
                        set_shrink_goal(
                            &mut shrink_opts,
                            &mut shrink_goal_flag,
                            "--percent",
                            ShrinkGoal::SizePercent(p),
                        )?;
                    }
                    _ => {
                        return Err(format!("invalid percentage '{v}' (expected 1..=99)"));
                    }
                }
            }
            "-t" | "--to" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    flag,
                    "--to requires a target format",
                )?;
                match Format::parse(v) {
                    Some(f) => shrink_opts.target_format = Some(f),
                    None => {
                        return Err(format!("unknown target format '{v}'"));
                    }
                }
            }
            "--max-dim" | "--resize" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    flag,
                    "--resize/--max-dim requires a positive pixel value (e.g. 1920)",
                )?;
                let px = parse_max_dim(v)?;
                opts.max_dim = Some(px);
                shrink_opts.max_dim = Some(px);
            }
            "--fps" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--fps",
                    "--fps requires a frame rate between 0.1 and 240 (e.g. 24, 30)",
                )?;
                opts.fps = Some(parse_fps(v)?);
            }
            "--audio-bitrate" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--audio-bitrate",
                    "--audio-bitrate requires a bitrate (e.g. 128k, 192k, 320k, 1M)",
                )?;
                opts.audio_bitrate = Some(parse_audio_bitrate(v)?);
            }
            "--pretty" => {
                reject_bool_value(flag, inline_val)?;
                if opts.data_format.compact {
                    return Err("conflicting options '--pretty' and '--compact'".to_string());
                }
                pretty_flag = true;
            }
            "--compact" => {
                reject_bool_value(flag, inline_val)?;
                if pretty_flag {
                    return Err("conflicting options '--pretty' and '--compact'".to_string());
                }
                if opts.data_format.indent.is_some() {
                    return Err("conflicting options '--compact' and '--indent'".to_string());
                }
                opts.data_format.compact = true;
            }
            "--sort-keys" => {
                reject_bool_value(flag, inline_val)?;
                opts.data_format.sort_keys = true;
            }
            "--indent" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--indent",
                    "--indent requires an integer 1..=8",
                )?;
                let width = parse_indent(v)?;
                if opts.data_format.compact {
                    return Err("conflicting options '--compact' and '--indent'".to_string());
                }
                opts.data_format.indent = Some(width);
            }
            "--format" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--format",
                    "--format requires an output format",
                )?;
                format_arg = Some(v.to_string());
            }
            "--max-changes" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--max-changes",
                    "--max-changes requires a positive integer",
                )?;
                max_changes = Some(parse_max_changes(v)?);
            }
            "--patch" => {
                reject_bool_value(flag, inline_val)?;
                diff_patch = true;
            }
            "--merge-patch" | "--rfc7396" => {
                reject_bool_value(flag, inline_val)?;
                merge_patch = true;
            }
            "--test-ops" => {
                reject_bool_value(flag, inline_val)?;
                diff_test_ops = true;
            }
            "--where" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--where",
                    "--where requires a predicate expression (e.g. status==200)",
                )?;
                query_where_raw.push(v.to_string());
            }
            "--select" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--select",
                    "--select requires one or more comma-separated field paths (e.g. id,user.name)",
                )?;
                query_select_raw.push(v.to_string());
            }
            "--sort-by" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--sort-by",
                    "--sort-by requires a field path (e.g. latency_ms)",
                )?;
                query_sort_by_raw = Some(v.to_string());
            }
            "--desc" => {
                reject_bool_value(flag, inline_val)?;
                query_desc = true;
            }
            "--limit" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--limit",
                    "--limit requires a non-negative integer",
                )?;
                let n = v.trim().parse::<usize>().map_err(|_| {
                    format!("invalid --limit '{v}' (expected non-negative integer)")
                })?;
                query_limit = Some(n);
            }
            "--offset" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--offset",
                    "--offset requires a non-negative integer",
                )?;
                let n = v.trim().parse::<usize>().map_err(|_| {
                    format!("invalid --offset '{v}' (expected non-negative integer)")
                })?;
                query_offset = Some(n);
            }
            "--count" => {
                reject_bool_value(flag, inline_val)?;
                query_count = true;
            }
            "--group-by" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--group-by",
                    "--group-by requires a field path (e.g. arch, user.role)",
                )?;
                query_group_by_raw = Some(v.to_string());
            }
            "--sum" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--sum",
                    "--sum requires a numeric field path (e.g. bytes, wall_ms)",
                )?;
                query_sum_raw = Some(v.to_string());
            }
            "--avg" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--avg",
                    "--avg requires a numeric field path (e.g. wall_ms, latency_ms)",
                )?;
                query_avg_raw = Some(v.to_string());
            }
            "--stddev" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--stddev",
                    "--stddev requires a numeric field path (e.g. wall_ms, latency_ms)",
                )?;
                query_stddev_raw = Some(v.to_string());
            }
            "--median" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--median",
                    "--median requires a numeric field path (e.g. wall_ms, latency_ms)",
                )?;
                query_median_raw = Some(v.to_string());
            }
            "--min" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--min",
                    "--min requires a numeric field path (e.g. wall_ms, score)",
                )?;
                query_min_raw = Some(v.to_string());
            }
            "--max" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--max",
                    "--max requires a numeric field path (e.g. wall_ms, score)",
                )?;
                query_max_raw = Some(v.to_string());
            }
            "--count-distinct" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--count-distinct",
                    "--count-distinct requires a field path (e.g. user.id, region)",
                )?;
                query_count_distinct_raw = Some(v.to_string());
            }
            "--distinct" | "--unique" => {
                reject_bool_value(flag, inline_val)?;
                query_distinct = true;
            }
            "--distinct-by" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--distinct-by",
                    "--distinct-by requires a field path (e.g. id, user.email)",
                )?;
                query_distinct_by_raw = Some(v.to_string());
            }
            "--title" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--title",
                    "--title requires a non-empty schema title",
                )?;
                if v.trim().is_empty() {
                    return Err("--title requires a non-empty schema title".to_string());
                }
                schema_title = Some(v.to_string());
            }
            "--strict" => {
                reject_bool_value(flag, inline_val)?;
                schema_strict = true;
            }
            "--no-formats" => {
                reject_bool_value(flag, inline_val)?;
                schema_no_formats = true;
            }
            "--schema" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--schema",
                    "--schema requires a JSON Schema file path (json, yaml, or toml)",
                )?;
                if v.trim().is_empty() {
                    return Err("--schema requires a non-empty schema file path".to_string());
                }
                validate_schema = Some(PathBuf::from(v));
            }
            "--delimiter" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--delimiter",
                    "--delimiter requires a non-empty delimiter string (e.g. '.', '_', '/')",
                )?;
                if v.is_empty() {
                    return Err("--delimiter must not be empty".to_string());
                }
                flatten_delimiter = Some(v.to_string());
            }
            "--preserve-empty" => {
                reject_bool_value(flag, inline_val)?;
                flatten_preserve_empty = true;
            }
            "--no-arrays" => {
                reject_bool_value(flag, inline_val)?;
                unflatten_no_arrays = true;
            }
            "--keys" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--keys",
                    "--keys requires one or more comma-separated key names",
                )?;
                redact_keys_raw.push(v.to_string());
            }
            "--key-contains" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--key-contains",
                    "--key-contains requires one or more comma-separated key substrings",
                )?;
                redact_key_contains_raw.push(v.to_string());
            }
            "--paths" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--paths",
                    "--paths requires one or more comma-separated dot or JSON-Pointer paths",
                )?;
                redact_paths_raw.push(v.to_string());
            }
            "--presets" | "--default-secrets" => {
                reject_bool_value(flag, inline_val)?;
                redact_default_secrets = true;
            }
            "--replacement" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--replacement",
                    "--replacement requires a replacement string (e.g. '[REDACTED]')",
                )?;
                redact_replacement = Some(v.to_string());
            }
            "--keep-prefix" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--keep-prefix",
                    "--keep-prefix requires a non-negative integer",
                )?;
                let n = v.trim().parse::<usize>().map_err(|_| {
                    format!("invalid --keep-prefix '{v}' (expected non-negative integer)")
                })?;
                redact_keep_prefix = Some(n);
            }
            "--report" => {
                reject_bool_value(flag, inline_val)?;
                redact_report = true;
            }
            "--fail-if-found" => {
                reject_bool_value(flag, inline_val)?;
                redact_fail_if_found = true;
            }
            "--profile" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--profile",
                    "--profile requires discord, discord-nitro, email, web, or thumbnail",
                )?;
                let Some(profile) = ShrinkProfile::parse(v) else {
                    return Err(format!(
                        "invalid --profile '{v}' (expected discord, discord-nitro, email, web, or thumbnail)"
                    ));
                };
                if let Some(prev) = shrink_profile {
                    if prev != profile {
                        return Err(format!(
                            "conflicting shrink profiles '{}' and '{}'",
                            prev.as_str(),
                            profile.as_str()
                        ));
                    }
                }
                set_shrink_goal(
                    &mut shrink_opts,
                    &mut shrink_goal_flag,
                    "--profile",
                    ShrinkGoal::TargetBytes(profile.target_bytes()),
                )?;
                shrink_profile = Some(profile);
            }
            "--preset" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--preset",
                    "--preset requires fast, medium, slow, or a shrink profile (discord, discord-nitro, email, web, thumbnail)",
                )?;
                if let Some(p) = VideoPreset::parse(v) {
                    shrink_opts.preset = p;
                } else if let Some(profile) = ShrinkProfile::parse(v) {
                    if let Some(prev) = shrink_profile {
                        if prev != profile {
                            return Err(format!(
                                "conflicting shrink profiles '{}' and '{}'",
                                prev.as_str(),
                                profile.as_str()
                            ));
                        }
                    }
                    set_shrink_goal(
                        &mut shrink_opts,
                        &mut shrink_goal_flag,
                        "--profile",
                        ShrinkGoal::TargetBytes(profile.target_bytes()),
                    )?;
                    shrink_profile = Some(profile);
                } else {
                    return Err(format!(
                        "invalid --preset '{v}' (expected fast, medium, slow, or a shrink profile: discord, discord-nitro, email, web, thumbnail)"
                    ));
                }
            }
            "-j" | "--jobs" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--jobs",
                    "--jobs requires a positive integer",
                )?;
                match v.parse::<usize>() {
                    Ok(j) if (1..=MAX_JOBS).contains(&j) => jobs = Some(j),
                    _ => {
                        return Err(format!("invalid jobs '{v}' (expected 1..={MAX_JOBS})"));
                    }
                }
            }
            "--desktop" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--desktop",
                    "--desktop requires auto|dolphin|nautilus|nemo|thunar|all",
                )?;
                match DesktopTarget::parse(v) {
                    Some(d) => desktop = d,
                    None => {
                        return Err(format!(
                            "unknown desktop '{v}' (expected auto|dolphin|nautilus|nemo|thunar|all)"
                        ));
                    }
                }
            }
            "--bin" => {
                let v = take_opt_value(
                    args,
                    &mut i,
                    inline_val,
                    "--bin",
                    "--bin requires a binary path",
                )?;
                custom_bin = Some(PathBuf::from(v));
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(format!("unknown option '{a}' (try --help)"));
            }
            _ => positional.push(args[i].clone()),
        }
        i += 1;
    }

    if help_requested {
        let topic = positional
            .first()
            .and_then(|t| parse_help_topic(t))
            .unwrap_or(HelpTopic::Global);
        return Ok(CliAction::Help(topic));
    }
    if version_requested {
        return Ok(CliAction::Version);
    }

    if positional.is_empty() {
        return Err("missing command or target format (try --help)".to_string());
    }

    let recursive = short_r || recursive_long;

    match positional[0].as_str() {
        "help" => match positional.get(1) {
            None => Ok(CliAction::Help(HelpTopic::Global)),
            Some(t) => parse_help_topic(t).map(CliAction::Help).ok_or_else(|| {
                format!(
                    "unknown help topic '{t}' (try: convert, shrink, diff, query, merge, patch, redact, flatten, unflatten, fmt, stats, schema, validate, info, targets, formats, doctor, install, completions, man)"
                )
            }),
        },
        "diff" => {
            if positional.len() < 3 {
                return Err(
                    "'convto diff' requires two file paths: convto diff <file_a> <file_b>"
                        .to_string(),
                );
            }
            if positional.len() > 3 {
                return Err(
                    "'convto diff' accepts exactly two file paths: convto diff <file_a> <file_b>"
                        .to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'--out-dir' is not supported on 'convto diff' (use -o/--out <file>)"
                        .to_string(),
                );
            }
            let diff_format = match format_arg.as_deref() {
                Some(raw) => Some(DiffOutputFormat::parse(raw).ok_or_else(|| {
                    format!(
                        "invalid --format '{raw}' (expected 'text', 'json', 'patch', or 'merge-patch')"
                    )
                })?),
                None => None,
            };
            if diff_patch && merge_patch {
                return Err("conflicting options '--patch' and '--merge-patch'".to_string());
            }
            if diff_patch {
                if let Some(other) = diff_format {
                    if other != DiffOutputFormat::Patch {
                        return Err(format!(
                            "conflicting options '--patch' and '--format {}'",
                            other.as_str()
                        ));
                    }
                }
                if json_output {
                    return Err("conflicting options '--patch' and '--json'".to_string());
                }
            }
            if merge_patch {
                if let Some(other) = diff_format {
                    if other != DiffOutputFormat::MergePatch {
                        return Err(format!(
                            "conflicting options '--merge-patch' and '--format {}'",
                            other.as_str()
                        ));
                    }
                }
                if json_output {
                    return Err("conflicting options '--merge-patch' and '--json'".to_string());
                }
            }
            if json_output {
                if let Some(other) = diff_format {
                    if other != DiffOutputFormat::Json {
                        return Err(format!(
                            "conflicting options '--json' and '--format {}'",
                            other.as_str()
                        ));
                    }
                }
            }
            let format = if diff_patch {
                DiffOutputFormat::Patch
            } else if merge_patch {
                DiffOutputFormat::MergePatch
            } else {
                diff_format.unwrap_or(if json_output {
                    DiffOutputFormat::Json
                } else {
                    DiffOutputFormat::Text
                })
            };
            if diff_test_ops && format != DiffOutputFormat::Patch {
                return Err(
                    "'--test-ops' requires '--format patch' (or '--patch') on 'convto diff'"
                        .to_string(),
                );
            }
            if max_changes.is_some()
                && matches!(format, DiffOutputFormat::Patch | DiffOutputFormat::MergePatch)
            {
                return Err(format!(
                    "'--max-changes' cannot be combined with '--format {}' (a truncated patch would be incomplete)",
                    format.as_str()
                ));
            }
            Ok(CliAction::Diff {
                left: PathBuf::from(&positional[1]),
                right: PathBuf::from(&positional[2]),
                format,
                max_changes,
                test_ops: diff_test_ops,
                out_path: merge_out,
                data_format: opts.data_format,
            })
        }
        "query" => {
            let group_by = match query_group_by_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --group-by field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let distinct_by = match query_distinct_by_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --distinct-by field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let (expr, path) = match positional.len() {
                2 if group_by.is_some() || query_distinct || distinct_by.is_some() => {
                    ("$".to_string(), PathBuf::from(&positional[1]))
                }
                3 => (positional[1].clone(), PathBuf::from(&positional[2])),
                n if n < 3 => {
                    return Err(
                        "'convto query' requires an expression and a file path: convto query <expr> <file|-> (or convto query <file|-> --group-by <field>)"
                            .to_string(),
                    );
                }
                _ => {
                    return Err(
                        "'convto query' accepts at most one expression and one file path: convto query <expr> <file|->"
                            .to_string(),
                    );
                }
            };
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let raw_flag = raw_output || short_r;
            let parsed_format = match format_arg.as_deref() {
                Some(raw) => Some(QueryOutputFormat::parse(raw).ok_or_else(|| {
                    format!(
                        "invalid --format '{raw}' (expected json, yaml, toml, jsonl, csv, tsv, env, xml, or raw)"
                    )
                })?),
                None => None,
            };
            if raw_flag {
                if let Some(f) = parsed_format {
                    if f != QueryOutputFormat::Raw {
                        return Err(format!(
                            "conflicting options '--raw' and '--format {}'",
                            f.as_str()
                        ));
                    }
                }
                if json_output {
                    return Err("conflicting options '--json' and '--raw'".to_string());
                }
            }
            if json_output {
                if let Some(f) = parsed_format {
                    if f != QueryOutputFormat::Json {
                        return Err(format!(
                            "conflicting options '--json' and '--format {}'",
                            f.as_str()
                        ));
                    }
                }
            }
            let mut where_clauses = Vec::with_capacity(query_where_raw.len());
            for raw in &query_where_raw {
                where_clauses.push(parse_where_clause(raw)?);
            }
            let mut select = Vec::new();
            for raw in &query_select_raw {
                for field in parse_select_fields(raw)? {
                    if !select.iter().any(|existing: &convto::query::SelectField| {
                        existing.key == field.key
                    }) {
                        select.push(field);
                    }
                }
            }
            let sort_by = match query_sort_by_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --sort-by field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let sum = match query_sum_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --sum field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let avg = match query_avg_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --avg field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let stddev = match query_stddev_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --stddev field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let median = match query_median_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --median field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let min = match query_min_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --min field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let max = match query_max_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --max field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let count_distinct = match query_count_distinct_raw.as_deref() {
                Some(raw) => Some(
                    parse_query_path(raw)
                        .map_err(|e| format!("invalid --count-distinct field '{raw}': {e}"))?,
                ),
                None => None,
            };
            let query_opts = QueryOptions {
                where_clauses,
                select,
                sort_by,
                desc: query_desc,
                limit: query_limit,
                offset: query_offset,
                count: query_count,
                group_by,
                sum,
                avg,
                stddev,
                median,
                min,
                max,
                count_distinct,
                distinct: query_distinct,
                distinct_by,
            };
            query_opts.validate()?;
            let format = parsed_format.unwrap_or(if raw_flag {
                QueryOutputFormat::Raw
            } else {
                QueryOutputFormat::Json
            });
            Ok(CliAction::Query {
                expr,
                path,
                from_format,
                format,
                data_format: opts.data_format,
                query_opts,
            })
        }
        "merge" => {
            if positional.len() < 3 {
                return Err(
                    "'convto merge' requires at least two files: convto merge <base> <overlay>..."
                        .to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto merge' writes a single merged file: use -o/--out <file> instead of --out-dir"
                        .to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let target_format = match shrink_opts.target_format {
                Some(fmt) if fmt.family() == Family::Data => Some(fmt),
                Some(fmt) => {
                    return Err(format!(
                        "invalid --to format '{fmt}' ({}): 'convto merge' supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                        fmt.family()
                    ));
                }
                None => None,
            };
            let files = positional[1..].iter().map(PathBuf::from).collect();
            Ok(CliAction::Merge {
                files,
                from_format,
                target_format,
                out_path: merge_out,
                array_strategy,
                data_format: opts.data_format,
                json_output,
            })
        }
        "patch" => {
            if positional.len() < 3 {
                return Err(
                    "'convto patch' requires a document and a patch file: convto patch <doc|-> <patch>"
                        .to_string(),
                );
            }
            if positional.len() > 3 {
                return Err(
                    "'convto patch' accepts a document path and a patch file: convto patch <doc|-> <patch>"
                        .to_string(),
                );
            }
            if positional[1] == "-" && positional[2] == "-" {
                return Err(
                    "cannot read both document and patch from stdin '-' simultaneously".to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto patch' writes a single file: use -o/--out <file> or --in-place instead of --out-dir"
                        .to_string(),
                );
            }
            if diff_patch && merge_patch {
                return Err("conflicting options '--patch' and '--merge-patch'".to_string());
            }
            if shrink_opts.in_place && fmt_check {
                return Err("conflicting options '--in-place' and '--check'".to_string());
            }
            if shrink_opts.in_place && merge_out.is_some() {
                return Err("conflicting options '--in-place' and '-o/--out'".to_string());
            }
            if fmt_check && merge_out.is_some() {
                return Err("conflicting options '--check' and '-o/--out'".to_string());
            }
            if shrink_opts.in_place && positional[1] == "-" {
                return Err("cannot use '--in-place' when reading document from stdin '-'".to_string());
            }
            let mode = if fmt_check {
                PatchMode::Check
            } else if shrink_opts.in_place {
                PatchMode::InPlace
            } else {
                PatchMode::Emit
            };
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let to_fmt = match shrink_opts.target_format {
                Some(fmt) if fmt.family() == Family::Data => Some(fmt),
                Some(fmt) => {
                    return Err(format!(
                        "invalid --to format '{fmt}' ({}): 'convto patch' supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                        fmt.family()
                    ));
                }
                None => None,
            };
            let fmt_flag = match format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            if let (Some(a), Some(b)) = (to_fmt, fmt_flag) {
                if a != b {
                    return Err(format!(
                        "conflicting options '--to {a}' and '--format {b}'"
                    ));
                }
            }
            let mut target_format = to_fmt.or(fmt_flag);
            if json_output && mode == PatchMode::Emit && merge_out.is_none() {
                if let Some(f) = target_format {
                    if f != Format::Json {
                        return Err(format!("conflicting options '--json' and format '{f}'"));
                    }
                } else {
                    target_format = Some(Format::Json);
                }
            }
            Ok(CliAction::Patch {
                doc_path: PathBuf::from(&positional[1]),
                patch_path: PathBuf::from(&positional[2]),
                from_format,
                target_format,
                data_format: opts.data_format,
                out_path: merge_out,
                mode,
                merge_patch,
                json_output,
            })
        }
        "redact" => {
            if positional.len() < 2 {
                return Err(
                    "'convto redact' requires an input file path or '-' for stdin: convto redact <path|->"
                        .to_string(),
                );
            }
            if positional.len() > 2 {
                return Err(
                    "'convto redact' accepts a single input file path or '-' for stdin".to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto redact' writes a single output file: use -o/--output <file> instead of --out-dir"
                        .to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let to_fmt = match shrink_opts.target_format {
                Some(fmt) if fmt.family() == Family::Data => Some(fmt),
                Some(fmt) => {
                    return Err(format!(
                        "invalid --to format '{fmt}' ({}): 'convto redact' supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                        fmt.family()
                    ));
                }
                None => None,
            };
            let fmt_flag = match format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            if let (Some(a), Some(b)) = (to_fmt, fmt_flag) {
                if a != b {
                    return Err(format!(
                        "conflicting options '--to {a}' and '--format {b}'"
                    ));
                }
            }
            let mut target_format = to_fmt.or(fmt_flag);
            if json_output && !redact_report && merge_out.is_none() {
                if let Some(f) = target_format {
                    if f != Format::Json {
                        return Err(format!("conflicting options '--json' and format '{f}'"));
                    }
                } else {
                    target_format = Some(Format::Json);
                }
            }
            let mut keys = Vec::new();
            for raw in &redact_keys_raw {
                for item in parse_key_list(raw, "--keys")? {
                    if !keys.contains(&item) {
                        keys.push(item);
                    }
                }
            }
            let mut key_contains = Vec::new();
            for raw in &redact_key_contains_raw {
                for item in parse_key_list(raw, "--key-contains")? {
                    if !key_contains.contains(&item) {
                        key_contains.push(item);
                    }
                }
            }
            let mut paths = Vec::new();
            for raw in &redact_paths_raw {
                paths.extend(parse_redact_paths(raw)?);
            }
            let rules = RedactRules {
                keys,
                key_contains,
                paths,
                default_secrets: redact_default_secrets,
                replacement: redact_replacement
                    .unwrap_or_else(|| DEFAULT_REPLACEMENT.to_string()),
                keep_prefix: redact_keep_prefix,
            };
            Ok(CliAction::Redact {
                path: PathBuf::from(&positional[1]),
                rules,
                from_format,
                target_format,
                data_format: opts.data_format,
                out_path: merge_out,
                report: redact_report,
                fail_if_found: redact_fail_if_found,
                json_output,
            })
        }
        "flatten" => {
            if positional.len() < 2 {
                return Err(
                    "'convto flatten' requires an input file path or '-' for stdin: convto flatten <path|->"
                        .to_string(),
                );
            }
            if positional.len() > 2 {
                return Err(
                    "'convto flatten' accepts a single input file path or '-' for stdin".to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto flatten' writes a single output file: use -o/--out <file> instead of --out-dir"
                        .to_string(),
                );
            }
            if unflatten_no_arrays {
                return Err("'--no-arrays' is only supported for 'convto unflatten'".to_string());
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let to_fmt = match shrink_opts.target_format {
                Some(fmt) => Some(validate_flatten_output_format(fmt)?),
                None => None,
            };
            let fmt_flag = match format_arg.as_deref() {
                Some(raw) => Some(parse_flatten_output_format(raw)?),
                None => None,
            };
            if let (Some(a), Some(b)) = (to_fmt, fmt_flag) {
                if a != b {
                    return Err(format!(
                        "conflicting options '--to {a}' and '--format {b}'"
                    ));
                }
            }
            let target_format = to_fmt.or(fmt_flag);
            if json_output && merge_out.is_none() {
                if let Some(f) = target_format {
                    if f != Format::Json {
                        return Err(format!("conflicting options '--json' and format '{f}'"));
                    }
                }
            }
            Ok(CliAction::Flatten {
                path: PathBuf::from(&positional[1]),
                delimiter: flatten_delimiter.unwrap_or_else(|| ".".to_string()),
                preserve_empty: flatten_preserve_empty,
                from_format,
                target_format,
                data_format: opts.data_format,
                out_path: merge_out,
                json_output,
            })
        }
        "unflatten" => {
            if positional.len() < 2 {
                return Err(
                    "'convto unflatten' requires an input file path or '-' for stdin: convto unflatten <path|->"
                        .to_string(),
                );
            }
            if positional.len() > 2 {
                return Err(
                    "'convto unflatten' accepts a single input file path or '-' for stdin"
                        .to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto unflatten' writes a single output file: use -o/--out <file> instead of --out-dir"
                        .to_string(),
                );
            }
            if flatten_preserve_empty {
                return Err(
                    "'--preserve-empty' is only supported for 'convto flatten'".to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let to_fmt = match shrink_opts.target_format {
                Some(fmt) if fmt.family() == Family::Data => Some(fmt),
                Some(fmt) => {
                    return Err(format!(
                        "invalid --to format '{fmt}' ({}): 'convto unflatten' supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                        fmt.family()
                    ));
                }
                None => None,
            };
            let fmt_flag = match format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            if let (Some(a), Some(b)) = (to_fmt, fmt_flag) {
                if a != b {
                    return Err(format!(
                        "conflicting options '--to {a}' and '--format {b}'"
                    ));
                }
            }
            let target_format = to_fmt.or(fmt_flag);
            if json_output && merge_out.is_none() {
                if let Some(f) = target_format {
                    if f != Format::Json {
                        return Err(format!("conflicting options '--json' and format '{f}'"));
                    }
                }
            }
            Ok(CliAction::Unflatten {
                path: PathBuf::from(&positional[1]),
                delimiter: flatten_delimiter.unwrap_or_else(|| ".".to_string()),
                no_arrays: unflatten_no_arrays,
                from_format,
                target_format,
                data_format: opts.data_format,
                out_path: merge_out,
                json_output,
            })
        }
        "fmt" => {
            let files = positional[1..].to_vec();
            if files.is_empty() {
                return Err("'convto fmt' requires at least one file or directory".to_string());
            }
            if fmt_stdout && (fmt_write || fmt_check || fmt_diff) {
                return Err(
                    "conflicting options: '--stdout' cannot be combined with '--in-place', '--write', '--check', or '--diff'"
                        .to_string(),
                );
            }
            if fmt_write && (fmt_check || fmt_diff) {
                return Err(
                    "conflicting options: '--in-place'/'--write' cannot be combined with '--check' or '--diff'"
                        .to_string(),
                );
            }
            if fmt_stdout && recursive {
                return Err("conflicting options '--stdout' and '--recursive'".to_string());
            }
            if fmt_stdout && files.len() > 1 {
                return Err("'convto fmt --stdout' accepts only a single file path".to_string());
            }
            let mode = if fmt_stdout {
                FmtMode::Stdout
            } else if fmt_diff {
                FmtMode::Diff
            } else if fmt_check {
                FmtMode::Check
            } else {
                FmtMode::InPlace
            };
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            Ok(CliAction::Fmt {
                files,
                mode,
                from_format,
                data_format: opts.data_format,
                recursive,
                ext_filter,
                excludes,
                json_output,
                quiet,
            })
        }
        "stats" => {
            let files = positional[1..].to_vec();
            if files.is_empty() {
                return Err(
                    "'convto stats' requires at least one file, directory, or '-' for stdin"
                        .to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto stats' writes a single report file: use -o/--out <file> instead of --out-dir"
                        .to_string(),
                );
            }
            let stdin_count = files.iter().filter(|f| f.as_str() == "-").count();
            if stdin_count > 1 {
                return Err("stdin '-' may only be specified once in 'convto stats'".to_string());
            }
            if stdin_count > 0 && (recursive || !ext_filter.is_empty() || !excludes.is_empty()) {
                return Err(
                    "cannot combine stdin '-' with directory walking options in 'convto stats'"
                        .to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let parsed_format = match format_arg.as_deref() {
                Some(raw) => Some(StatsOutputFormat::parse(raw)?),
                None => None,
            };
            if json_output && merge_out.is_none() {
                if let Some(f) = parsed_format {
                    if f != StatsOutputFormat::Json {
                        return Err(format!(
                            "conflicting options '--json' and '--format {}'",
                            f.as_str()
                        ));
                    }
                }
            }
            let output_format = match parsed_format {
                Some(f) => f,
                None if json_output && merge_out.is_none() => StatsOutputFormat::Json,
                None => StatsOutputFormat::Text,
            };
            Ok(CliAction::Stats {
                files,
                from_format,
                recursive,
                ext_filter,
                excludes,
                output_format,
                out_path: merge_out,
                json_output,
            })
        }
        "schema" => {
            if positional.len() < 2 {
                return Err(
                    "'convto schema' requires an input file path or '-' for stdin: convto schema <path|->"
                        .to_string(),
                );
            }
            if positional.len() > 2 {
                return Err(
                    "'convto schema' accepts a single input file path or '-' for stdin".to_string(),
                );
            }
            if used_out_dir {
                return Err(
                    "'convto schema' writes a single schema file: use -o/--out <file> instead of --out-dir"
                        .to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            let parsed_format = match format_arg.as_deref() {
                Some(raw) => Some(SchemaOutputFormat::parse(raw).ok_or_else(|| {
                    format!("invalid --format '{raw}' (expected json, yaml, or toml)")
                })?),
                None => None,
            };
            if json_output && merge_out.is_none() {
                if let Some(f) = parsed_format {
                    if f != SchemaOutputFormat::Json {
                        return Err(format!(
                            "conflicting options '--json' and '--format {}'",
                            f.as_str()
                        ));
                    }
                }
            }
            let output_format = parsed_format.unwrap_or(SchemaOutputFormat::Json);
            Ok(CliAction::Schema {
                path: PathBuf::from(&positional[1]),
                from_format,
                title: schema_title,
                strict: schema_strict,
                detect_formats: !schema_no_formats,
                output_format,
                data_format: opts.data_format,
                out_path: merge_out,
                json_output,
            })
        }
        "validate" => {
            let files = positional[1..].to_vec();
            if files.is_empty() {
                return Err(
                    "'convto validate' requires at least one file, directory, or '-' for stdin"
                        .to_string(),
                );
            }
            let stdin_count = files.iter().filter(|f| f.as_str() == "-").count();
            if stdin_count > 1 {
                return Err("stdin '-' may only be specified once in 'convto validate'".to_string());
            }
            if stdin_count > 0 && recursive {
                return Err(
                    "cannot combine '-r/--recursive' with stdin '-' in 'convto validate'"
                        .to_string(),
                );
            }
            let from_format = match from_format_arg.as_deref() {
                Some(raw) => Some(parse_data_format(raw)?),
                None => None,
            };
            Ok(CliAction::Validate {
                files,
                from_format,
                schema: validate_schema,
                recursive,
                ext_filter,
                excludes,
                json_output,
                fail_fast,
                quiet,
            })
        }
        "formats" => Ok(CliAction::Formats { json_output }),
        "doctor" => Ok(CliAction::Doctor { json_output }),
        "targets" => {
            let Some(path) = positional.get(1) else {
                return Err("'convto targets' requires a file path".to_string());
            };
            Ok(CliAction::Targets {
                path: PathBuf::from(path),
                json_output,
            })
        }
        "info" | "probe" => {
            let files = positional[1..].to_vec();
            if files.is_empty() {
                return Err("'convto info' requires at least one file".to_string());
            }
            Ok(CliAction::Info {
                files,
                recursive,
                ext_filter,
                excludes,
                json_output,
            })
        }
        "completions" => {
            let Some(raw) = positional.get(1) else {
                return Err(
                    "'convto completions' requires a shell (bash, zsh, fish, or powershell)"
                        .to_string(),
                );
            };
            if positional.len() > 2 {
                return Err(
                    "'convto completions' accepts only one shell argument (bash, zsh, fish, or powershell)"
                        .to_string(),
                );
            }
            let Some(shell) = Shell::parse(raw) else {
                return Err(format!(
                    "unknown shell '{raw}' (expected bash, zsh, fish, or powershell)"
                ));
            };
            Ok(CliAction::Completions { shell })
        }
        "man" => {
            if positional.len() > 1 {
                return Err("'convto man' takes no positional arguments".to_string());
            }
            Ok(CliAction::Man)
        }
        "install" => Ok(CliAction::Install {
            desktop,
            all_menus,
            custom_bin,
        }),
        "uninstall" => Ok(CliAction::Uninstall { desktop }),
        "shrink" | "optimize" => {
            let files = positional[1..].to_vec();
            if files.is_empty() {
                return Err("'convto shrink' requires at least one file".to_string());
            }
            if let Some(profile) = shrink_profile {
                if shrink_opts.max_dim.is_none() {
                    shrink_opts.max_dim = profile.default_max_dim();
                }
            }
            if shrink_goal_flag.is_none() {
                shrink_opts.goal = ShrinkGoal::Quality(82);
            }
            Ok(CliAction::Shrink {
                files,
                opts: shrink_opts,
                recursive,
                ext_filter,
                excludes,
                launch_gui,
                jobs,
                notify,
                json_output,
                summary,
                manifest,
            })
        }
        "to" | "convert" => {
            if positional.len() < 3 {
                return Err(
                    "'convto to <target> <file>...' requires a target format and at least one file"
                        .to_string(),
                );
            }
            Ok(CliAction::Convert {
                target: positional[1].clone(),
                files: positional[2..].to_vec(),
                opts,
                recursive,
                ext_filter,
                excludes,
                jobs,
                notify,
                json_output,
                summary,
                manifest,
            })
        }
        first => {
            if positional.len() < 2 {
                return Err(
                    "expected 'convto <target> <file>...' or a subcommand (try --help)".to_string(),
                );
            }
            Ok(CliAction::Convert {
                target: first.to_string(),
                files: positional[1..].to_vec(),
                opts,
                recursive,
                ext_filter,
                excludes,
                jobs,
                notify,
                json_output,
                summary,
                manifest,
            })
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }

    let action = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help(topic) => {
            print_help(topic);
            ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("convto {VERSION}");
            ExitCode::SUCCESS
        }
        CliAction::Formats { json_output } => {
            cmd_formats(json_output);
            ExitCode::SUCCESS
        }
        CliAction::Doctor { json_output } => {
            let backends = Backends::probe();
            cmd_doctor(&backends, json_output);
            ExitCode::SUCCESS
        }
        CliAction::Targets { path, json_output } => cmd_targets(&path, json_output),
        CliAction::Diff {
            left,
            right,
            format,
            max_changes,
            test_ops,
            out_path,
            data_format,
        } => cmd_diff(
            &left,
            &right,
            format,
            max_changes,
            test_ops,
            out_path.as_deref(),
            &data_format,
        ),
        CliAction::Query {
            expr,
            path,
            from_format,
            format,
            data_format,
            query_opts,
        } => cmd_query(&expr, &path, from_format, format, &data_format, &query_opts),
        CliAction::Merge {
            files,
            from_format,
            target_format,
            out_path,
            array_strategy,
            data_format,
            json_output,
        } => {
            let merge_opts = MergeOptions {
                from_format,
                target_format,
                out_path: out_path.as_deref(),
                array_strategy,
                data_format,
            };
            cmd_merge(&files, &merge_opts, json_output)
        }
        CliAction::Patch {
            doc_path,
            patch_path,
            from_format,
            target_format,
            data_format,
            out_path,
            mode,
            merge_patch,
            json_output,
        } => {
            let patch_opts = PatchOptions {
                from_format,
                target_format,
                data_format,
                out_path: out_path.as_deref(),
                mode,
                merge_patch,
            };
            cmd_patch(&doc_path, &patch_path, &patch_opts, json_output)
        }
        CliAction::Redact {
            path,
            rules,
            from_format,
            target_format,
            data_format,
            out_path,
            report,
            fail_if_found,
            json_output,
        } => {
            let redact_opts = RedactOptions {
                rules,
                from_format,
                target_format,
                data_format,
                out_path: out_path.as_deref(),
                report_only: report,
            };
            cmd_redact(&path, &redact_opts, report, fail_if_found, json_output)
        }
        CliAction::Flatten {
            path,
            delimiter,
            preserve_empty,
            from_format,
            target_format,
            data_format,
            out_path,
            json_output,
        } => {
            let flatten_opts = FlattenOptions {
                delimiter: &delimiter,
                preserve_empty,
                from_format,
                target_format,
                data_format,
                out_path: out_path.as_deref(),
            };
            cmd_flatten(&path, &flatten_opts, json_output)
        }
        CliAction::Unflatten {
            path,
            delimiter,
            no_arrays,
            from_format,
            target_format,
            data_format,
            out_path,
            json_output,
        } => {
            let unflatten_opts = UnflattenOptions {
                delimiter: &delimiter,
                no_arrays,
                from_format,
                target_format,
                data_format,
                out_path: out_path.as_deref(),
            };
            cmd_unflatten(&path, &unflatten_opts, json_output)
        }
        CliAction::Fmt {
            files,
            mode,
            from_format,
            data_format,
            recursive,
            ext_filter,
            excludes,
            json_output,
            quiet,
        } => {
            let cfg = FmtCliConfig {
                mode,
                from_format,
                data_format,
                recursive,
                ext_filter: &ext_filter,
                excludes: &excludes,
                json_output,
                quiet,
            };
            cmd_fmt(&files, &cfg)
        }
        CliAction::Stats {
            files,
            from_format,
            recursive,
            ext_filter,
            excludes,
            output_format,
            out_path,
            json_output,
        } => {
            let cfg = StatsCliConfig {
                from_format,
                recursive,
                ext_filter: &ext_filter,
                excludes: &excludes,
                output_format,
                out_path: out_path.as_deref(),
                json_output,
            };
            cmd_stats(&files, &cfg)
        }
        CliAction::Schema {
            path,
            from_format,
            title,
            strict,
            detect_formats,
            output_format,
            data_format,
            out_path,
            json_output,
        } => {
            let schema_opts = SchemaOptions {
                from_format,
                title: title.as_deref(),
                strict,
                detect_formats,
                output_format,
                data_format,
                out_path: out_path.as_deref(),
            };
            cmd_schema(&path, &schema_opts, json_output)
        }
        CliAction::Validate {
            files,
            from_format,
            schema,
            recursive,
            ext_filter,
            excludes,
            json_output,
            fail_fast,
            quiet,
        } => {
            let cfg = ValidateConfig {
                from_format,
                schema: schema.as_deref(),
                recursive,
                ext_filter: &ext_filter,
                excludes: &excludes,
                json_output,
                fail_fast,
                quiet,
            };
            cmd_validate(&files, &cfg)
        }
        CliAction::Info {
            files,
            recursive,
            ext_filter,
            excludes,
            json_output,
        } => {
            // `inspect_file` only ever invokes `ffprobe`, so avoid probing 29 unrelated tools.
            let backends = Backends {
                ffprobe: find_in_path("ffprobe"),
                ..Default::default()
            };
            cmd_info(
                &files,
                recursive,
                &ext_filter,
                &excludes,
                &backends,
                json_output,
            )
        }
        CliAction::Completions { shell } => {
            cmd_completions(shell);
            ExitCode::SUCCESS
        }
        CliAction::Man => {
            print!("{}", generate_manpage(VERSION));
            ExitCode::SUCCESS
        }
        CliAction::Install {
            desktop,
            all_menus,
            custom_bin,
        } => {
            let backends = Backends::probe();
            cmd_install(desktop, all_menus, custom_bin, &backends)
        }
        CliAction::Uninstall { desktop } => {
            let backends = Backends::probe();
            cmd_uninstall(desktop, &backends)
        }
        CliAction::Shrink {
            files,
            opts,
            recursive,
            ext_filter,
            excludes,
            launch_gui,
            jobs,
            notify,
            json_output,
            summary,
            manifest,
        } => {
            let backends = Backends::probe();
            if launch_gui {
                let items = match walk_inputs_with_options(
                    &files,
                    &WalkOptions {
                        recursive,
                        ext_filter: &ext_filter,
                        excludes: &excludes,
                        exclude_dir: opts.out_dir.as_deref(),
                        exclude_file: manifest.as_deref(),
                    },
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("error: {e}");
                        if notify {
                            send_notification(&backends, "convto error", &e, true);
                        }
                        return ExitCode::from(2);
                    }
                };
                let gui_files: Vec<String> = items
                    .into_iter()
                    .map(|item| item.path.display().to_string())
                    .collect();
                let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("convto"));
                match launch_shrink_gui(&exe, &gui_files, notify, &backends) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("error: {e}");
                        if notify {
                            send_notification(&backends, "convto error", &e, true);
                        }
                        ExitCode::from(1)
                    }
                }
            } else {
                let batch = BatchConfig {
                    recursive,
                    ext_filter: &ext_filter,
                    excludes: &excludes,
                    jobs,
                    notify,
                    json_output,
                    summary,
                    manifest: manifest.as_deref(),
                };
                cmd_shrink(&files, &backends, &opts, &batch)
            }
        }
        CliAction::Convert {
            target,
            files,
            opts,
            recursive,
            ext_filter,
            excludes,
            jobs,
            notify,
            json_output,
            summary,
            manifest,
        } => {
            // Built-in structured data conversions need zero external tools unless `--notify` is set.
            let backends =
                if !notify && Format::parse(&target).map(Format::family) == Some(Family::Data) {
                    Backends::default()
                } else {
                    Backends::probe()
                };
            let batch = BatchConfig {
                recursive,
                ext_filter: &ext_filter,
                excludes: &excludes,
                jobs,
                notify,
                json_output,
                summary,
                manifest: manifest.as_deref(),
            };
            cmd_convert(&target, &files, &backends, &opts, &batch)
        }
    }
}

fn cmd_formats(json_output: bool) {
    if json_output {
        let groups: Vec<String> = MENU_GROUPS
            .iter()
            .map(|group| {
                let targets: Vec<String> = group
                    .actions
                    .iter()
                    .map(|a| json_quote(a.target.ext()))
                    .collect();
                format!(
                    "{{\"family\":{},\"targets\":[{}]}}",
                    json_quote(group.slug),
                    targets.join(",")
                )
            })
            .collect();
        println!(
            "{{\"groups\":[{}],\"builtin\":[\"json\",\"jsonl\",\"yaml\",\"toml\",\"ini\",\"env\",\"xml\",\"csv\",\"tsv\"]}}",
            groups.join(",")
        );
        return;
    }
    println!("Supported format families and targets:\n");
    for group in MENU_GROUPS {
        let targets: Vec<&str> = group.actions.iter().map(|a| a.target.ext()).collect();
        println!("  {:10} -> {}", group.slug, targets.join(", "));
    }
    println!(
        "\nBuilt-in (zero external tools): json, jsonl (ndjson), yaml, toml, ini, env (dotenv), xml, csv, tsv"
    );
    println!(
        "Shrink / optimize: images, GIF, video (2-pass target size), audio, PDF (Ghostscript)"
    );
}

fn cmd_targets(path: &Path, json_output: bool) -> ExitCode {
    let Some(fmt) = detect_format(path) else {
        let msg = format!("unrecognized format for {}", path.display());
        if json_output {
            println!(
                "{{\"status\":\"error\",\"file\":{},\"error\":{}}}",
                json_quote(&path.display().to_string()),
                json_quote(&msg)
            );
        } else {
            eprintln!("error: {msg}");
        }
        return ExitCode::from(1);
    };
    let targets: Vec<&str> = fmt
        .valid_targets()
        .iter()
        .copied()
        .filter(|&t| t != fmt)
        .map(Format::ext)
        .collect();
    if json_output {
        let quoted: Vec<String> = targets.iter().map(|t| json_quote(t)).collect();
        println!(
            "{{\"file\":{},\"format\":{},\"family\":{},\"targets\":[{}]}}",
            json_quote(&path.display().to_string()),
            json_quote(fmt.ext()),
            json_quote(&fmt.family().to_string()),
            quoted.join(",")
        );
    } else {
        println!("file:    {}", path.display());
        println!("format:  {fmt} ({})", fmt.family());
        println!("targets: {}", targets.join(", "));
    }
    ExitCode::SUCCESS
}

fn cmd_diff(
    left: &Path,
    right: &Path,
    format: DiffOutputFormat,
    max_changes: Option<usize>,
    test_ops: bool,
    out_path: Option<&Path>,
    data_format: &DataFormatOptions,
) -> ExitCode {
    if format == DiffOutputFormat::Patch {
        return match diff_files_to_patch(left, right, test_ops) {
            Ok(result) => {
                let rendered = format_patch_json(&result.ops, data_format);
                if let Some(dest) = out_path {
                    if let Err(e) = write_file_atomic(dest, &rendered) {
                        eprintln!("error: {e}");
                        return ExitCode::from(2);
                    }
                } else {
                    print!("{rendered}");
                }
                if result.equal {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        };
    }

    if format == DiffOutputFormat::MergePatch {
        return match diff_files_to_merge_patch(left, right) {
            Ok(result) => {
                let rendered = format_merge_patch_json(&result.patch, data_format);
                if let Some(dest) = out_path {
                    if let Err(e) = write_file_atomic(dest, &rendered) {
                        eprintln!("error: {e}");
                        return ExitCode::from(2);
                    }
                } else {
                    print!("{rendered}");
                }
                if result.equal {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        };
    }

    match diff_files(left, right, max_changes) {
        Ok(result) => {
            let rendered = match format {
                DiffOutputFormat::Text => format_diff_text(&result),
                DiffOutputFormat::Json => format_diff_json(&result),
                DiffOutputFormat::Patch | DiffOutputFormat::MergePatch => unreachable!(),
            };
            if let Some(dest) = out_path {
                if let Err(e) = write_file_atomic(dest, &rendered) {
                    if format == DiffOutputFormat::Json {
                        println!("{{\"error\":{}}}", json_quote(&e));
                    } else {
                        eprintln!("error: {e}");
                    }
                    return ExitCode::from(2);
                }
            } else {
                print!("{rendered}");
            }
            if result.report.equal {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            if format == DiffOutputFormat::Json {
                println!("{{\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(2)
        }
    }
}

fn cmd_query(
    expr: &str,
    path: &Path,
    from_format: Option<Format>,
    format: QueryOutputFormat,
    data_format: &DataFormatOptions,
    query_opts: &QueryOptions,
) -> ExitCode {
    match query_file_with_options_and_from(expr, path, from_format, query_opts) {
        Ok(val) => match format_query_value(&val, format, data_format) {
            Ok(rendered) => {
                print!("{rendered}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        },
        Err(QueryError::NotFound(msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(1)
        }
        Err(QueryError::Invalid(msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
    }
}

fn cmd_merge(files: &[PathBuf], opts: &MergeOptions<'_>, json_output: bool) -> ExitCode {
    match merge_files(files, opts) {
        Ok(res) => {
            if let Some(ref dest) = res.output_path {
                if json_output {
                    println!(
                        "{{\"status\":\"ok\",\"output\":{},\"format\":{},\"inputs\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        json_quote(res.format.ext()),
                        res.input_count,
                        res.output_bytes
                    );
                } else {
                    println!(
                        "Merged {} files -> {} ({}, {})",
                        res.input_count,
                        dest.display(),
                        res.format,
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(1)
        }
    }
}

struct FmtCliConfig<'a> {
    mode: FmtMode,
    from_format: Option<Format>,
    data_format: DataFormatOptions,
    recursive: bool,
    ext_filter: &'a [String],
    excludes: &'a [String],
    json_output: bool,
    quiet: bool,
}

fn resolve_data_paths(
    files: &[String],
    recursive: bool,
    ext_filter: &[String],
    excludes: &[String],
    from_format: Option<Format>,
) -> Result<Vec<PathBuf>, String> {
    if recursive || !ext_filter.is_empty() || !excludes.is_empty() {
        let items = walk_inputs_with_options(
            files,
            &WalkOptions {
                recursive,
                ext_filter,
                excludes,
                exclude_dir: None,
                exclude_file: None,
            },
        )?;
        Ok(items
            .into_iter()
            .filter(|it| {
                !it.from_dir
                    || from_format.is_some()
                    || !ext_filter.is_empty()
                    || format_from_path(&it.path).map(Format::family) == Some(Family::Data)
            })
            .map(|it| it.path)
            .collect())
    } else {
        Ok(files.iter().map(PathBuf::from).collect())
    }
}

fn cmd_fmt(files: &[String], cfg: &FmtCliConfig<'_>) -> ExitCode {
    let resolved_paths = match resolve_data_paths(
        files,
        cfg.recursive,
        cfg.ext_filter,
        cfg.excludes,
        cfg.from_format,
    ) {
        Ok(v) => v,
        Err(msg) => {
            if !cfg.quiet {
                if cfg.json_output {
                    println!("{{\"ok\":false,\"error\":{}}}", json_quote(&msg));
                } else {
                    eprintln!("error: {msg}");
                }
            }
            return ExitCode::from(2);
        }
    };

    let report = format_paths(
        &resolved_paths,
        &FmtOptions {
            mode: cfg.mode,
            from_format: cfg.from_format,
            data_format: cfg.data_format,
        },
    );

    if cfg.mode == FmtMode::Stdout {
        if let Some(rec) = report.files.first() {
            if let Some(ref text) = rec.formatted_text {
                print!("{text}");
                return ExitCode::SUCCESS;
            }
            if !cfg.quiet {
                let err = rec.error.as_deref().unwrap_or("formatting failed");
                eprintln!("error: {err}");
            }
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if !cfg.quiet {
        if cfg.json_output {
            print!("{}", format_fmt_json(&report));
        } else {
            print!("{}", format_fmt_text(&report));
        }
    }

    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

struct StatsCliConfig<'a> {
    from_format: Option<Format>,
    recursive: bool,
    ext_filter: &'a [String],
    excludes: &'a [String],
    output_format: StatsOutputFormat,
    out_path: Option<&'a Path>,
    json_output: bool,
}

fn cmd_stats(files: &[String], cfg: &StatsCliConfig<'_>) -> ExitCode {
    let resolved_paths = match resolve_data_paths(
        files,
        cfg.recursive,
        cfg.ext_filter,
        cfg.excludes,
        cfg.from_format,
    ) {
        Ok(v) => v,
        Err(msg) => {
            if cfg.json_output || cfg.output_format == StatsOutputFormat::Json {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
            } else {
                eprintln!("error: {msg}");
            }
            return ExitCode::from(2);
        }
    };

    if resolved_paths.is_empty() {
        if cfg.out_path.is_none()
            && !cfg.json_output
            && cfg.output_format == StatsOutputFormat::Text
        {
            println!("No matching structured data files found.");
        }
        return ExitCode::SUCCESS;
    }

    let mut had_error = false;
    let mut stats_ok: Vec<FileStats> = Vec::with_capacity(resolved_paths.len());
    let mut json_lines: Vec<String> = Vec::new();
    let mut error_msgs: Vec<String> = Vec::new();

    for path in &resolved_paths {
        match stats_file(path, cfg.from_format) {
            Ok(st) => {
                if cfg.output_format == StatsOutputFormat::Json {
                    json_lines.push(format_stats_json_line(&st));
                }
                stats_ok.push(st);
            }
            Err(err) => {
                had_error = true;
                if cfg.output_format == StatsOutputFormat::Json {
                    json_lines.push(format!(
                        "{{\"status\":\"error\",\"path\":{},\"error\":{}}}",
                        json_quote(&path.display().to_string()),
                        json_quote(&err)
                    ));
                } else {
                    error_msgs.push(err);
                }
            }
        }
    }

    let rendered = match cfg.output_format {
        StatsOutputFormat::Text => {
            let mut body = String::new();
            for (idx, st) in stats_ok.iter().enumerate() {
                if idx > 0 {
                    body.push('\n');
                }
                body.push_str(&format_stats_text(st));
            }
            body
        }
        StatsOutputFormat::Json => {
            let mut body = json_lines.join("\n");
            if !body.is_empty() {
                body.push('\n');
            }
            body
        }
        StatsOutputFormat::Markdown => format_stats_markdown(&stats_ok),
        StatsOutputFormat::Csv => format_stats_csv(&stats_ok),
    };

    for err in &error_msgs {
        eprintln!("error: {err}");
    }

    if let Some(dest) = cfg.out_path {
        if let Err(err) = write_manifest_atomic(dest, &rendered) {
            if cfg.json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&err));
            } else {
                eprintln!("error: {err}");
            }
            return ExitCode::from(1);
        }
        if cfg.json_output {
            println!(
                "{{\"status\":\"{}\",\"output\":{},\"format\":{},\"files\":{},\"bytes\":{}}}",
                if had_error { "partial" } else { "ok" },
                json_quote(&dest.display().to_string()),
                json_quote(cfg.output_format.as_str()),
                stats_ok.len(),
                rendered.len()
            );
        } else {
            println!(
                "Wrote {} stats ({} file(s), {} bytes) to {}",
                cfg.output_format.as_str(),
                stats_ok.len(),
                rendered.len(),
                dest.display()
            );
        }
    } else {
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let _ = out.write_all(rendered.as_bytes());
        let _ = out.flush();
    }

    if had_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_patch(
    doc_path: &Path,
    patch_path: &Path,
    opts: &PatchOptions<'_>,
    json_output: bool,
) -> ExitCode {
    match patch_file(doc_path, patch_path, opts) {
        Ok(res) => {
            if opts.mode == PatchMode::Check {
                if json_output {
                    let kind_field = if opts.merge_patch {
                        ",\"merge_patch\":true"
                    } else {
                        ""
                    };
                    println!(
                        "{{\"status\":\"ok\",\"check\":true{kind_field},\"ops_applied\":{},\"input_format\":{},\"patch_format\":{}}}",
                        res.ops_applied,
                        json_quote(res.input_format.ext()),
                        json_quote(res.patch_format.ext())
                    );
                } else if opts.merge_patch {
                    let noun = if res.ops_applied == 1 {
                        "edit"
                    } else {
                        "edits"
                    };
                    println!(
                        "OK: merge patch ({} {noun}) applies cleanly to {}",
                        res.ops_applied,
                        doc_path.display()
                    );
                } else {
                    println!(
                        "OK: {} patch ops apply cleanly to {}",
                        res.ops_applied,
                        doc_path.display()
                    );
                }
            } else if let Some(ref dest) = res.output_path {
                if json_output {
                    let kind_field = if opts.merge_patch {
                        ",\"merge_patch\":true"
                    } else {
                        ""
                    };
                    println!(
                        "{{\"status\":\"ok\",\"output\":{}{kind_field},\"ops_applied\":{},\"input_format\":{},\"patch_format\":{},\"format\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        res.ops_applied,
                        json_quote(res.input_format.ext()),
                        json_quote(res.patch_format.ext()),
                        json_quote(res.output_format.ext()),
                        res.output_bytes
                    );
                } else if opts.merge_patch {
                    let noun = if res.ops_applied == 1 {
                        "edit"
                    } else {
                        "edits"
                    };
                    println!(
                        "Patched {} -> {} (merge patch, {} {noun}, {}, {})",
                        doc_path.display(),
                        dest.display(),
                        res.ops_applied,
                        res.output_format,
                        format_bytes(res.output_bytes as u64)
                    );
                } else {
                    println!(
                        "Patched {} -> {} ({} ops, {}, {})",
                        doc_path.display(),
                        dest.display(),
                        res.ops_applied,
                        res.output_format,
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            ExitCode::SUCCESS
        }
        Err(PatchError::TestFailed {
            op_index,
            path,
            expected,
            actual,
        }) => {
            if json_output {
                println!(
                    "{{\"status\":\"test_failed\",\"op_index\":{op_index},\"path\":{},\"expected\":{},\"actual\":{}}}",
                    json_quote(&path),
                    json_quote(&expected),
                    json_quote(&actual)
                );
            } else {
                eprintln!(
                    "error: patch test failed at op #{op_index} (path '{path}'): expected {expected}, got {actual}"
                );
            }
            ExitCode::from(1)
        }
        Err(PatchError::Invalid(msg)) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
            } else {
                eprintln!("error: {msg}");
            }
            ExitCode::from(2)
        }
    }
}

fn cmd_redact(
    path: &Path,
    opts: &RedactOptions<'_>,
    report: bool,
    fail_if_found: bool,
    json_output: bool,
) -> ExitCode {
    match redact_file(path, opts) {
        Ok(res) => {
            if report {
                if json_output {
                    print!("{}", format_redact_report_json(&res.hits));
                } else {
                    print!("{}", format_redact_report_text(&res.hits));
                }
            } else if let Some(ref dest) = res.output_path {
                if json_output {
                    println!(
                        "{{\"status\":\"ok\",\"output\":{},\"input_format\":{},\"format\":{},\"redacted_count\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        json_quote(res.input_format.ext()),
                        json_quote(res.output_format.ext()),
                        res.hits.len(),
                        res.output_bytes
                    );
                } else {
                    println!(
                        "Redacted {} -> {} ({} redacted, {}, {})",
                        path.display(),
                        dest.display(),
                        res.hits.len(),
                        res.output_format,
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            if fail_if_found && !res.hits.is_empty() {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(2)
        }
    }
}

fn cmd_flatten(path: &Path, opts: &FlattenOptions<'_>, json_output: bool) -> ExitCode {
    match flatten_file(path, opts) {
        Ok(res) => {
            if let Some(ref dest) = res.output_path {
                if json_output {
                    println!(
                        "{{\"status\":\"ok\",\"output\":{},\"input_format\":{},\"format\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        json_quote(res.input_format.ext()),
                        json_quote(res.output_format.ext()),
                        res.output_bytes
                    );
                } else {
                    println!(
                        "Flattened {} -> {} ({}, {})",
                        path.display(),
                        dest.display(),
                        res.output_format,
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(2)
        }
    }
}

fn cmd_unflatten(path: &Path, opts: &UnflattenOptions<'_>, json_output: bool) -> ExitCode {
    match unflatten_file(path, opts) {
        Ok(res) => {
            if let Some(ref dest) = res.output_path {
                if json_output {
                    println!(
                        "{{\"status\":\"ok\",\"output\":{},\"input_format\":{},\"format\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        json_quote(res.input_format.ext()),
                        json_quote(res.output_format.ext()),
                        res.output_bytes
                    );
                } else {
                    println!(
                        "Unflattened {} -> {} ({}, {})",
                        path.display(),
                        dest.display(),
                        res.output_format,
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(2)
        }
    }
}

fn cmd_schema(path: &Path, opts: &SchemaOptions<'_>, json_output: bool) -> ExitCode {
    match schema_file(path, opts) {
        Ok(res) => {
            if let Some(ref dest) = res.output_path {
                if json_output {
                    println!(
                        "{{\"status\":\"ok\",\"output\":{},\"input_format\":{},\"format\":{},\"output_bytes\":{}}}",
                        json_quote(&dest.display().to_string()),
                        json_quote(res.input_format.ext()),
                        json_quote(res.output_format.as_str()),
                        res.output_bytes
                    );
                } else {
                    println!(
                        "Wrote {} schema -> {} ({})",
                        res.output_format.as_str(),
                        dest.display(),
                        format_bytes(res.output_bytes as u64)
                    );
                }
            } else {
                print!("{}", res.rendered);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::from(1)
        }
    }
}

struct ValidateConfig<'a> {
    from_format: Option<Format>,
    schema: Option<&'a Path>,
    recursive: bool,
    ext_filter: &'a [String],
    excludes: &'a [String],
    json_output: bool,
    fail_fast: bool,
    quiet: bool,
}

fn cmd_validate(files: &[String], cfg: &ValidateConfig<'_>) -> ExitCode {
    let loaded_schema = match cfg.schema {
        Some(schema_path) => match load_schema_file(schema_path) {
            Ok(schema_val) => Some((schema_path, schema_val)),
            Err(msg) => {
                if !cfg.quiet {
                    if cfg.json_output {
                        println!(
                            "{{\"valid\":false,\"schema\":{},\"error\":{}}}",
                            json_quote(&schema_path.display().to_string()),
                            json_quote(&msg)
                        );
                    } else {
                        eprintln!("error: {msg}");
                    }
                }
                return ExitCode::from(2);
            }
        },
        None => None,
    };

    let resolved_paths: Vec<PathBuf> =
        if cfg.recursive || !cfg.ext_filter.is_empty() || !cfg.excludes.is_empty() {
            let mut out = Vec::new();
            let mut walk_targets = Vec::new();
            for f in files {
                if f == "-" {
                    out.push(PathBuf::from("-"));
                } else {
                    walk_targets.push(f.clone());
                }
            }
            if !walk_targets.is_empty() {
                match walk_inputs_with_options(
                    &walk_targets,
                    &WalkOptions {
                        recursive: cfg.recursive,
                        ext_filter: cfg.ext_filter,
                        excludes: cfg.excludes,
                        exclude_dir: None,
                        exclude_file: cfg.schema,
                    },
                ) {
                    Ok(items) => out.extend(
                        items
                            .into_iter()
                            .filter(|it| {
                                !it.from_dir
                                    || cfg.from_format.is_some()
                                    || !cfg.ext_filter.is_empty()
                                    || format_from_path(&it.path).map(Format::family)
                                        == Some(Family::Data)
                            })
                            .map(|it| it.path),
                    ),
                    Err(msg) => {
                        if !cfg.quiet {
                            if cfg.json_output {
                                println!("{{\"valid\":false,\"error\":{}}}", json_quote(&msg));
                            } else {
                                eprintln!("error: {msg}");
                            }
                        }
                        return ExitCode::from(2);
                    }
                }
            }
            out
        } else {
            files.iter().map(PathBuf::from).collect()
        };

    let report = validate_paths_with_schema(
        &resolved_paths,
        cfg.from_format,
        cfg.fail_fast,
        loaded_schema.as_ref().map(|(p, v)| (*p, v)),
    );
    if !cfg.quiet {
        if cfg.json_output {
            print!("{}", format_validation_json(&report));
        } else {
            print!("{}", format_validation_text(&report));
        }
    }
    if report.valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn write_info_json(info: &FileInfo, out: &mut String) {
    let push_opt_str = |v: Option<&str>, out: &mut String| match v {
        Some(s) => write_json_quoted(s, out),
        None => out.push_str("null"),
    };
    let push_opt_u16 = |v: Option<u16>, out: &mut String| match v {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    };
    let push_opt_u32 = |v: Option<u32>, out: &mut String| match v {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    };
    let push_opt_u64 = |v: Option<u64>, out: &mut String| match v {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    };

    out.push_str("{\"status\":\"ok\",\"file\":");
    write_json_quoted(&info.path.display().to_string(), out);
    let _ = write!(
        out,
        ",\"size_bytes\":{},\"extension_format\":",
        info.size_bytes
    );
    push_opt_str(info.extension_format.map(Format::ext), out);
    out.push_str(",\"sniffed_format\":");
    push_opt_str(info.sniffed_format.map(Format::ext), out);
    out.push_str(",\"detected_format\":");
    push_opt_str(info.detected_format.map(Format::ext), out);
    out.push_str(",\"family\":");
    match info.family {
        Some(fam) => {
            out.push('"');
            let _ = write!(out, "{fam}");
            out.push('"');
        }
        None => out.push_str("null"),
    }
    let _ = write!(out, ",\"misnamed\":{},\"width\":", info.misnamed);
    push_opt_u32(info.width, out);
    out.push_str(",\"height\":");
    push_opt_u32(info.height, out);
    let _ = write!(out, ",\"has_exif\":{},\"exif_orientation\":", info.has_exif);
    push_opt_u16(info.exif_orientation, out);
    out.push_str(",\"sample_rate\":");
    push_opt_u32(info.sample_rate, out);
    out.push_str(",\"channels\":");
    push_opt_u16(info.channels, out);
    out.push_str(",\"bits_per_sample\":");
    push_opt_u16(info.bits_per_sample, out);
    out.push_str(",\"duration_secs\":");
    match info.duration_secs {
        Some(f) if f.is_finite() => {
            let _ = write!(out, "{f:.3}");
        }
        _ => out.push_str("null"),
    }
    out.push_str(",\"timescale\":");
    push_opt_u32(info.timescale, out);
    out.push_str(",\"bit_rate\":");
    push_opt_u64(info.bit_rate, out);
    out.push_str(",\"has_audio\":");
    match info.has_audio {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    out.push_str(",\"pdf_version\":");
    push_opt_str(info.pdf_version.as_deref(), out);
    out.push_str(",\"pdf_pages\":");
    push_opt_u32(info.pdf_pages, out);
    out.push_str(",\"jsonl_records\":");
    push_opt_u64(info.jsonl_records, out);
    out.push_str(",\"jsonl_invalid_lines\":");
    push_opt_u64(info.jsonl_invalid_lines, out);
    out.push_str(",\"jsonl_types\":");
    match info.jsonl_types {
        Some(ref types) => {
            out.push('[');
            for (idx, ty) in types.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(ty, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"jsonl_keys\":");
    match info.jsonl_keys {
        Some(ref keys) => {
            out.push('[');
            for (idx, key) in keys.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(key, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"ini_sections\":");
    match info.ini_sections {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"ini_keys\":");
    match info.ini_keys {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"ini_section_names\":");
    match info.ini_section_names {
        Some(ref names) => {
            out.push('[');
            for (idx, name) in names.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(name, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"env_keys_count\":");
    match info.env_keys_count {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"env_exports\":");
    match info.env_exports {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"env_keys\":");
    match info.env_keys {
        Some(ref keys) => {
            out.push('[');
            for (idx, key) in keys.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(key, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"xml_root\":");
    push_opt_str(info.xml_root.as_deref(), out);
    out.push_str(",\"xml_elements\":");
    match info.xml_elements {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"xml_max_depth\":");
    match info.xml_max_depth {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"xml_declaration\":");
    match info.xml_declaration {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    out.push_str(",\"zip_entries\":");
    push_opt_u64(info.zip_entries, out);
    out.push_str(",\"zip_compressed_bytes\":");
    push_opt_u64(info.zip_compressed_bytes, out);
    out.push_str(",\"zip_uncompressed_bytes\":");
    push_opt_u64(info.zip_uncompressed_bytes, out);
    out.push_str(",\"zip_compression_ratio\":");
    match info.zip_compression_ratio {
        Some(r) if r.is_finite() => {
            let _ = write!(out, "{r:.4}");
        }
        _ => out.push_str("null"),
    }
    out.push_str(",\"gzip_flags\":");
    match info.gzip_flags {
        Some(f) => {
            let _ = write!(out, "{f}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"gzip_flag_names\":");
    match info.gzip_flags {
        Some(f) => {
            out.push('[');
            for (idx, name) in decode_gzip_flag_names(f).iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(name, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"gzip_filename\":");
    push_opt_str(info.gzip_filename.as_deref(), out);
    out.push_str(",\"gzip_mtime\":");
    push_opt_u32(info.gzip_mtime, out);
    out.push_str(",\"gzip_uncompressed_size_mod32\":");
    push_opt_u32(info.gzip_uncompressed_size_mod32, out);
    out.push_str(",\"font_format\":");
    push_opt_str(info.font_format.as_deref(), out);
    out.push_str(",\"font_tables\":");
    push_opt_u16(info.font_tables, out);
    out.push_str(",\"tar_entries\":");
    push_opt_u64(info.tar_entries, out);
    out.push_str(",\"tar_files\":");
    push_opt_u64(info.tar_files, out);
    out.push_str(",\"tar_dirs\":");
    push_opt_u64(info.tar_dirs, out);
    out.push_str(",\"tar_symlinks\":");
    push_opt_u64(info.tar_symlinks, out);
    out.push_str(",\"tar_payload_bytes\":");
    push_opt_u64(info.tar_payload_bytes, out);
    out.push_str(",\"sqlite_page_size\":");
    push_opt_u32(info.sqlite_page_size, out);
    out.push_str(",\"sqlite_write_version\":");
    match info.sqlite_write_version {
        Some(v) => {
            let _ = write!(out, "{v}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"sqlite_read_version\":");
    match info.sqlite_read_version {
        Some(v) => {
            let _ = write!(out, "{v}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"sqlite_journal_mode\":");
    push_opt_str(info.sqlite_journal_mode.as_deref(), out);
    out.push_str(",\"sqlite_page_count\":");
    push_opt_u32(info.sqlite_page_count, out);
    out.push_str(",\"sqlite_encoding\":");
    push_opt_str(info.sqlite_encoding.as_deref(), out);
    out.push_str(",\"sqlite_schema_cookie\":");
    push_opt_u32(info.sqlite_schema_cookie, out);
    out.push_str(",\"sqlite_user_version\":");
    push_opt_u32(info.sqlite_user_version, out);
    out.push_str(",\"sqlite_application_id\":");
    push_opt_u32(info.sqlite_application_id, out);
    out.push_str(",\"exec_format\":");
    push_opt_str(info.exec_format.as_deref(), out);
    out.push_str(",\"exec_arch\":");
    push_opt_str(info.exec_arch.as_deref(), out);
    out.push_str(",\"exec_endianness\":");
    push_opt_str(info.exec_endianness.as_deref(), out);
    out.push_str(",\"wasm_version\":");
    push_opt_u32(info.wasm_version, out);
    out.push_str(",\"wasm_sections\":");
    match info.wasm_sections {
        Some(ref secs) => {
            out.push('{');
            for (idx, (name, count)) in secs.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(name, out);
                let _ = write!(out, ":{count}");
            }
            out.push('}');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"wasm_custom_sections\":");
    match info.wasm_custom_sections {
        Some(ref names) => {
            out.push('[');
            for (idx, name) in names.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_quoted(name, out);
            }
            out.push(']');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"zstd_content_size\":");
    push_opt_u64(info.zstd_content_size, out);
    out.push_str(",\"zstd_window_size\":");
    push_opt_u64(info.zstd_window_size, out);
    out.push_str(",\"zstd_single_segment\":");
    match info.zstd_single_segment {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    out.push_str(",\"zstd_checksum\":");
    match info.zstd_checksum {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    out.push_str(",\"zstd_dict_id\":");
    push_opt_u32(info.zstd_dict_id, out);
    out.push_str(",\"xz_check\":");
    push_opt_str(info.xz_check.as_deref(), out);
    out.push_str(",\"xz_footer_valid\":");
    match info.xz_footer_valid {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    out.push_str(",\"xz_padding_bytes\":");
    push_opt_u64(info.xz_padding_bytes, out);
    out.push_str(",\"bzip2_level\":");
    match info.bzip2_level {
        Some(v) => {
            let _ = write!(out, "{v}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"bzip2_block_size_kb\":");
    push_opt_u32(info.bzip2_block_size_kb, out);
    out.push_str(",\"parquet_footer_bytes\":");
    push_opt_u32(info.parquet_footer_bytes, out);
    let _ = write!(out, ",\"shrinkable\":{},\"targets\":[", info.shrinkable);
    for (idx, t) in info.valid_targets.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_json_quoted(t.ext(), out);
    }
    out.push_str("]}");
}

fn cmd_info(
    files: &[String],
    recursive: bool,
    ext_filter: &[String],
    excludes: &[String],
    backends: &Backends,
    json_output: bool,
) -> ExitCode {
    let resolved_paths: Vec<PathBuf> =
        if recursive || !ext_filter.is_empty() || !excludes.is_empty() {
            match walk_inputs_with_options(
                files,
                &WalkOptions {
                    recursive,
                    ext_filter,
                    excludes,
                    exclude_dir: None,
                    exclude_file: None,
                },
            ) {
                Ok(items) => items.into_iter().map(|it| it.path).collect(),
                Err(msg) => {
                    if json_output {
                        println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
                    } else {
                        eprintln!("error: {msg}");
                    }
                    return ExitCode::from(2);
                }
            }
        } else {
            files.iter().map(PathBuf::from).collect()
        };

    if resolved_paths.is_empty() {
        if !json_output {
            println!("No matching files found.");
        }
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut json_buf = String::with_capacity(512);
    let mut had_error = false;
    for (idx, path) in resolved_paths.iter().enumerate() {
        match inspect_file(path, backends) {
            Ok(info) => {
                if json_output {
                    json_buf.clear();
                    write_info_json(&info, &mut json_buf);
                    json_buf.push('\n');
                    let _ = out.write_all(json_buf.as_bytes());
                } else {
                    if idx > 0 {
                        let _ = writeln!(out);
                    }
                    let _ = writeln!(out, "file:       {}", info.path.display());
                    let _ = writeln!(
                        out,
                        "size:       {} ({} B)",
                        format_bytes(info.size_bytes),
                        info.size_bytes
                    );
                    match (info.detected_format, info.family) {
                        (Some(fmt), Some(fam)) => {
                            if info.misnamed {
                                let ext_name =
                                    info.extension_format.map(Format::ext).unwrap_or("unknown");
                                let _ = writeln!(
                                    out,
                                    "format:     {fmt} ({fam}) [WARNING: misnamed .{ext_name} extension]"
                                );
                            } else {
                                let _ = writeln!(out, "format:     {fmt} ({fam})");
                            }
                        }
                        _ => {
                            let _ = writeln!(out, "format:     unknown");
                        }
                    }
                    if let Some(ext) = info.extension_format {
                        let _ = writeln!(out, "extension:  {}", ext.ext());
                    }
                    if let Some(sniff) = info.sniffed_format {
                        let _ = writeln!(out, "magic:      {}", sniff.ext());
                    }
                    if let (Some(w), Some(h)) = (info.width, info.height) {
                        let _ = writeln!(out, "dimensions: {w}x{h}");
                    }
                    if info.has_exif {
                        match info.exif_orientation {
                            Some(o) => {
                                let _ = writeln!(out, "exif:       present (orientation {o})");
                            }
                            None => {
                                let _ = writeln!(out, "exif:       present");
                            }
                        }
                    }
                    if let Some(sr) = info.sample_rate {
                        let mut parts = vec![format!("{sr} Hz")];
                        if let Some(ch) = info.channels {
                            let label = match ch {
                                1 => "mono".to_string(),
                                2 => "stereo".to_string(),
                                n => format!("{n} ch"),
                            };
                            parts.push(label);
                        }
                        if let Some(bps) = info.bits_per_sample {
                            parts.push(format!("{bps}-bit"));
                        }
                        let _ = writeln!(out, "audio spec: {}", parts.join(", "));
                    }
                    if let Some(dur) = info.duration_secs {
                        let _ = writeln!(out, "duration:   {dur:.2}s");
                    }
                    if let Some(ts) = info.timescale {
                        let _ = writeln!(out, "timescale:  {ts}");
                    }
                    if let Some(br) = info.bit_rate {
                        let _ = writeln!(out, "bitrate:    {} kbps", br / 1000);
                    }
                    if let Some(audio) = info.has_audio {
                        let _ = writeln!(out, "audio:      {}", if audio { "yes" } else { "no" });
                    }
                    if let Some(ref ver) = info.pdf_version {
                        match info.pdf_pages {
                            Some(1) => {
                                let _ = writeln!(out, "pdf:        v{ver} (1 page)");
                            }
                            Some(pages) => {
                                let _ = writeln!(out, "pdf:        v{ver} ({pages} pages)");
                            }
                            None => {
                                let _ = writeln!(out, "pdf:        v{ver}");
                            }
                        }
                    }
                    if info.jsonl_records.is_some() || info.jsonl_types.is_some() {
                        let mut details: Vec<String> = Vec::new();
                        if let Some(ref types) = info.jsonl_types {
                            if !types.is_empty() {
                                details.push(types.join(", "));
                            }
                        }
                        if let Some(bad) = info.jsonl_invalid_lines {
                            if bad > 0 {
                                let noun = if bad == 1 {
                                    "invalid line"
                                } else {
                                    "invalid lines"
                                };
                                details.push(format!("{bad} {noun}"));
                            }
                        }
                        let count_str = match info.jsonl_records {
                            Some(n) => n.to_string(),
                            None => "unknown".to_string(),
                        };
                        if details.is_empty() {
                            let _ = writeln!(out, "records:    {count_str}");
                        } else {
                            let _ =
                                writeln!(out, "records:    {count_str} ({})", details.join("; "));
                        }
                    }
                    if let Some(ref keys) = info.jsonl_keys {
                        if !keys.is_empty() {
                            let _ = writeln!(out, "keys:       {}", keys.join(", "));
                        }
                    }
                    if let (Some(secs), Some(keys)) = (info.ini_sections, info.ini_keys) {
                        let s_noun = if secs == 1 { "section" } else { "sections" };
                        let k_noun = if keys == 1 { "key" } else { "keys" };
                        let _ = writeln!(out, "ini:        {secs} {s_noun}, {keys} {k_noun}");
                    }
                    if let Some(ref names) = info.ini_section_names {
                        if !names.is_empty() {
                            let _ = writeln!(out, "sections:   {}", names.join(", "));
                        }
                    }
                    if let Some(count) = info.env_keys_count {
                        let k_noun = if count == 1 { "key" } else { "keys" };
                        match info.env_exports {
                            Some(exp) if exp > 0 => {
                                let e_noun = if exp == 1 { "export" } else { "exports" };
                                let _ =
                                    writeln!(out, "env:        {count} {k_noun} ({exp} {e_noun})");
                            }
                            _ => {
                                let _ = writeln!(out, "env:        {count} {k_noun}");
                            }
                        }
                    }
                    if let Some(ref keys) = info.env_keys {
                        if !keys.is_empty() {
                            let _ = writeln!(out, "env keys:   {}", keys.join(", "));
                        }
                    }
                    if let Some(ref root) = info.xml_root {
                        let elems = info.xml_elements.unwrap_or(1);
                        let depth = info.xml_max_depth.unwrap_or(1);
                        let e_noun = if elems == 1 { "element" } else { "elements" };
                        let decl = if info.xml_declaration == Some(true) {
                            ", <?xml?>"
                        } else {
                            ""
                        };
                        let _ = writeln!(
                            out,
                            "xml:        <{root}> ({elems} {e_noun}, depth {depth}{decl})"
                        );
                    }
                    if let Some(entries) = info.zip_entries {
                        let noun = if entries == 1 { "entry" } else { "entries" };
                        let comp = info.zip_compressed_bytes.unwrap_or(0);
                        let uncomp = info.zip_uncompressed_bytes.unwrap_or(0);
                        match info.zip_compression_ratio {
                            Some(ratio) => {
                                let _ = writeln!(
                                    out,
                                    "zip:        {entries} {noun} ({} compressed / {} uncompressed, ratio {ratio:.3})",
                                    format_bytes(comp),
                                    format_bytes(uncomp)
                                );
                            }
                            None => {
                                let _ = writeln!(
                                    out,
                                    "zip:        {entries} {noun} ({} compressed / {} uncompressed)",
                                    format_bytes(comp),
                                    format_bytes(uncomp)
                                );
                            }
                        }
                    }
                    if let Some(flags) = info.gzip_flags {
                        let mut parts: Vec<String> = Vec::new();
                        if let Some(ref name) = info.gzip_filename {
                            parts.push(format!("name={name}"));
                        }
                        if let Some(mtime) = info.gzip_mtime {
                            parts.push(format!("mtime={mtime}"));
                        }
                        if let Some(isize) = info.gzip_uncompressed_size_mod32 {
                            parts.push(format!(
                                "isize={} ({isize} B mod 2^32)",
                                format_bytes(isize as u64)
                            ));
                        }
                        let names = decode_gzip_flag_names(flags);
                        if !names.is_empty() {
                            parts.push(format!("flags={}", names.join(",")));
                        } else {
                            parts.push(format!("flags=0x{flags:02x}"));
                        }
                        let _ = writeln!(out, "gzip:       {}", parts.join(", "));
                    }
                    if let (Some(ref fmt), Some(tables)) = (&info.font_format, info.font_tables) {
                        let noun = if tables == 1 { "table" } else { "tables" };
                        let _ = writeln!(out, "font:       {fmt} ({tables} {noun})");
                    }
                    if let Some(entries) = info.tar_entries {
                        let e_noun = if entries == 1 { "entry" } else { "entries" };
                        let files = info.tar_files.unwrap_or(0);
                        let dirs = info.tar_dirs.unwrap_or(0);
                        let links = info.tar_symlinks.unwrap_or(0);
                        let payload = info.tar_payload_bytes.unwrap_or(0);
                        let f_noun = if files == 1 { "file" } else { "files" };
                        let d_noun = if dirs == 1 { "dir" } else { "dirs" };
                        let l_noun = if links == 1 { "symlink" } else { "symlinks" };
                        let _ = writeln!(
                            out,
                            "tar:        {entries} {e_noun} ({files} {f_noun}, {dirs} {d_noun}, {links} {l_noun}, {} payload)",
                            format_bytes(payload)
                        );
                    }
                    if let Some(page_size) = info.sqlite_page_size {
                        let journal = info.sqlite_journal_mode.as_deref().unwrap_or("unknown");
                        let wv = info.sqlite_write_version.unwrap_or(0);
                        let rv = info.sqlite_read_version.unwrap_or(0);
                        let pages = info.sqlite_page_count.unwrap_or(0);
                        let enc = info.sqlite_encoding.as_deref().unwrap_or("unknown");
                        let cookie = info.sqlite_schema_cookie.unwrap_or(0);
                        let user_ver = info.sqlite_user_version.unwrap_or(0);
                        let app_id = info.sqlite_application_id.unwrap_or(0);
                        let _ = writeln!(
                            out,
                            "sqlite:     page_size={page_size}, journal={journal} (v{wv}/v{rv}), pages={pages}, encoding={enc}, schema={cookie}, user_version={user_ver}, app_id=0x{app_id:08x}"
                        );
                    }
                    if let (Some(ref fmt), Some(ref arch), Some(ref endian)) =
                        (&info.exec_format, &info.exec_arch, &info.exec_endianness)
                    {
                        let _ = writeln!(out, "binary:     {fmt} ({arch}, {endian}-endian)");
                    }
                    if let Some(ver) = info.wasm_version {
                        let total_secs: u32 = info
                            .wasm_sections
                            .as_ref()
                            .map(|s| s.iter().map(|(_, c)| *c).sum())
                            .unwrap_or(0);
                        let noun = if total_secs == 1 {
                            "section"
                        } else {
                            "sections"
                        };
                        if let Some(ref secs) = info.wasm_sections {
                            if secs.is_empty() {
                                let _ = writeln!(out, "wasm:       v{ver} (0 sections)");
                            } else {
                                let labels: Vec<String> = secs
                                    .iter()
                                    .map(|(name, count)| {
                                        if *count > 1 {
                                            format!("{name} x{count}")
                                        } else {
                                            name.clone()
                                        }
                                    })
                                    .collect();
                                let _ = writeln!(
                                    out,
                                    "wasm:       v{ver} ({total_secs} {noun}: {})",
                                    labels.join(", ")
                                );
                            }
                        } else {
                            let _ = writeln!(out, "wasm:       v{ver}");
                        }
                        if let Some(ref custom) = info.wasm_custom_sections {
                            if !custom.is_empty() {
                                let _ = writeln!(out, "wasm custom: {}", custom.join(", "));
                            }
                        }
                    }
                    if let Some(single_seg) = info.zstd_single_segment {
                        let mut parts: Vec<String> = Vec::new();
                        if let Some(sz) = info.zstd_content_size {
                            parts.push(format!("content_size={} ({sz} B)", format_bytes(sz)));
                        }
                        if let Some(win) = info.zstd_window_size {
                            parts.push(format!("window={}", format_bytes(win)));
                        }
                        parts.push(format!(
                            "single_segment={}",
                            if single_seg { "yes" } else { "no" }
                        ));
                        parts.push(format!(
                            "checksum={}",
                            if info.zstd_checksum == Some(true) {
                                "yes"
                            } else {
                                "no"
                            }
                        ));
                        if let Some(dict) = info.zstd_dict_id {
                            parts.push(format!("dict_id=0x{dict:08x}"));
                        }
                        let _ = writeln!(out, "zstd:       {}", parts.join(", "));
                    }
                    if let Some(ref check) = info.xz_check {
                        match (info.xz_footer_valid, info.xz_padding_bytes) {
                            (Some(true), Some(pad)) => {
                                let _ = writeln!(
                                    out,
                                    "xz:         check={check}, footer=valid (padding {pad} B)"
                                );
                            }
                            (Some(true), None) => {
                                let _ = writeln!(out, "xz:         check={check}, footer=valid");
                            }
                            _ => {
                                let _ = writeln!(out, "xz:         check={check}, footer=invalid");
                            }
                        }
                    }
                    if let Some(kb) = info.bzip2_block_size_kb {
                        let level = info.bzip2_level.unwrap_or(0);
                        let _ = writeln!(out, "bzip2:      block_size={kb} KB (level {level})");
                    }
                    if let Some(footer) = info.parquet_footer_bytes {
                        let _ = writeln!(out, "parquet:    PAR1 (footer {footer} B)");
                    }
                    let _ = writeln!(
                        out,
                        "shrinkable: {}",
                        if info.shrinkable { "yes" } else { "no" }
                    );
                    if !info.valid_targets.is_empty() {
                        let names: Vec<&str> = info.valid_targets.iter().map(|t| t.ext()).collect();
                        let _ = writeln!(out, "targets:    {}", names.join(", "));
                    }
                }
            }
            Err(e) => {
                had_error = true;
                if json_output {
                    json_buf.clear();
                    json_buf.push_str("{\"status\":\"error\",\"file\":");
                    write_json_quoted(&path.display().to_string(), &mut json_buf);
                    json_buf.push_str(",\"error\":");
                    write_json_quoted(&e, &mut json_buf);
                    json_buf.push_str("}\n");
                    let _ = out.write_all(json_buf.as_bytes());
                } else {
                    let _ = out.flush();
                    eprintln!("error: {e}");
                }
            }
        }
    }
    let _ = out.flush();
    if had_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_completions(shell: Shell) {
    print!("{}", generate_completions(shell));
}

fn cmd_doctor(backends: &Backends, json_output: bool) {
    let checks: &[(&str, Option<&Path>, &str)] = &[
        (
            "magick",
            backends.magick.as_deref(),
            "images convert & binary-search shrink",
        ),
        (
            "convert",
            backends.convert.as_deref(),
            "images fallback (ImageMagick 6)",
        ),
        (
            "rsvg-convert",
            backends.rsvg_convert.as_deref(),
            "SVG -> PNG vector rendering",
        ),
        (
            "ffmpeg",
            backends.ffmpeg.as_deref(),
            "audio, video, 2-pass target-size shrink, GIF",
        ),
        (
            "ffprobe",
            backends.ffprobe.as_deref(),
            "media duration & resolution probing for target-size shrink",
        ),
        (
            "pdftoppm",
            backends.pdftoppm.as_deref(),
            "PDF -> PNG/JPG/WebP",
        ),
        ("pdftotext", backends.pdftotext.as_deref(), "PDF -> TXT"),
        ("gs", backends.gs.as_deref(), "PDF shrinking (Ghostscript)"),
        (
            "pngquant",
            backends.pngquant.as_deref(),
            "optional perceptual PNG quantization",
        ),
        (
            "jpegoptim",
            backends.jpegoptim.as_deref(),
            "optional fast JPEG shrink & lossless metadata strip",
        ),
        (
            "tar",
            backends.tar.as_deref(),
            "tar / tar.gz / tar.zst / tar.xz / tar.bz2",
        ),
        (
            "bsdtar",
            backends.bsdtar.as_deref(),
            "zip / tar archive extraction & packing",
        ),
        ("7z", backends.seven_z.as_deref(), "7z / zip / rar archives"),
        ("zip", backends.zip.as_deref(), "zip archive creation"),
        (
            "unzip",
            backends.unzip.as_deref(),
            "zip archive extraction fallback",
        ),
        (
            "unrar",
            backends.unrar.as_deref(),
            "rar archive extraction fallback",
        ),
        ("zstd", backends.zstd.as_deref(), "tar.zst compression"),
        (
            "pandoc",
            backends.pandoc.as_deref(),
            "documents (md/html/docx/odt/epub/rtf/txt)",
        ),
        (
            "libreoffice",
            backends.libreoffice.as_deref(),
            "documents -> pdf/docx/odt",
        ),
        (
            "notify-send",
            backends.notify_send.as_deref(),
            "desktop notifications",
        ),
    ];
    let gui_status = if has_gtk4_gui(backends) {
        "GTK4 interactive dialog (python3 + gi)"
    } else if backends.kdialog.is_some() {
        "kdialog fallback"
    } else if backends.zenity.is_some() {
        "zenity fallback"
    } else {
        "missing (install python-gobject + gtk4, kdialog, or zenity)"
    };

    if json_output {
        let items: Vec<String> = checks
            .iter()
            .map(|(name, path, desc)| {
                let path_json = path
                    .map(|p| json_quote(&p.display().to_string()))
                    .unwrap_or_else(|| "null".to_string());
                format!(
                    "{{\"name\":{},\"available\":{},\"path\":{path_json},\"description\":{}}}",
                    json_quote(name),
                    path.is_some(),
                    json_quote(desc)
                )
            })
            .collect();
        println!(
            "{{\"version\":{},\"backends\":[{}],\"builtin\":[\"json\",\"jsonl\",\"yaml\",\"toml\",\"ini\",\"env\",\"xml\",\"csv\",\"tsv\"],\"gui\":{}}}",
            json_quote(VERSION),
            items.join(","),
            json_quote(gui_status)
        );
        return;
    }

    println!("convto {VERSION} environment check\n");
    println!("Backends:");
    for (name, path, desc) in checks {
        match path {
            Some(p) => println!("  [ok]      {:14} {} ({desc})", name, p.display()),
            None => println!("  [missing] {:14} ({desc})", name),
        }
    }
    println!(
        "  [builtin] {:14} json, jsonl (ndjson), yaml, toml, ini, env (dotenv), xml, csv, tsv",
        "data"
    );
    println!("  [gui]     {:14} {gui_status}", "shrink-ui");

    if let Some(home) = home_dir() {
        println!("\nDesktop integrations:");
        let dolphin_dir = dolphin_menu_dir(&home, backends);
        let dolphin_count = count_prefixed(&dolphin_dir, "convto-", ".desktop");
        println!(
            "  dolphin:  {} ({dolphin_count} menu file(s))",
            dolphin_dir.display()
        );
        let nautilus_file = home.join(".local/share/nautilus-python/extensions/convto_nautilus.py");
        println!(
            "  nautilus: {} ({})",
            nautilus_file.display(),
            if nautilus_file.exists() {
                "installed"
            } else {
                "not installed"
            }
        );
        let nemo_dir = home.join(".local/share/nemo/actions");
        let nemo_count = count_prefixed(&nemo_dir, "convto-", ".nemo_action");
        println!(
            "  nemo:     {} ({nemo_count} action file(s))",
            nemo_dir.display()
        );
        let thunar_uca = home.join(".config/Thunar/uca.xml");
        let thunar_has = std::fs::read_to_string(&thunar_uca)
            .map(|s| s.contains("convto-managed:begin"))
            .unwrap_or(false);
        println!(
            "  thunar:   {} ({})",
            thunar_uca.display(),
            if thunar_has {
                "installed"
            } else {
                "not installed"
            }
        );
    }
}

fn cmd_install(
    desktop: DesktopTarget,
    all_menus: bool,
    custom_bin: Option<PathBuf>,
    backends: &Backends,
) -> ExitCode {
    let Some(home) = home_dir() else {
        eprintln!("error: HOME environment variable is not set");
        return ExitCode::from(2);
    };
    let bin_path = match custom_bin {
        Some(p) => p,
        None => match env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error: failed to locate current executable: {e}");
                return ExitCode::from(2);
            }
        },
    };
    match install_menus(&home, &bin_path, desktop, backends, all_menus) {
        Ok(report) => {
            println!(
                "Installed {} integration file(s) for [{}] using binary {}",
                report.installed_files.len(),
                report.desktops.join(", "),
                bin_path.display()
            );
            for path in &report.installed_files {
                println!("  {}", path.display());
            }
            if !report.skipped_groups.is_empty() {
                println!(
                    "Skipped menu group(s) with no installed backend: {} (pass --all-menus to force)",
                    report.skipped_groups.join(", ")
                );
            }
            if report.refreshed_kde_cache {
                println!(
                    "Refreshed KDE service cache (kbuildsycoca). Right-click menus are active now."
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn cmd_uninstall(desktop: DesktopTarget, backends: &Backends) -> ExitCode {
    let Some(home) = home_dir() else {
        eprintln!("error: HOME environment variable is not set");
        return ExitCode::from(2);
    };
    match uninstall_menus(&home, desktop, backends) {
        Ok(removed) => {
            if removed.is_empty() {
                println!("No convto desktop integrations found.");
            } else {
                println!("Removed {} integration file(s):", removed.len());
                for p in removed {
                    println!("  {}", p.display());
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

struct BatchConfig<'a> {
    recursive: bool,
    ext_filter: &'a [String],
    excludes: &'a [String],
    jobs: Option<usize>,
    notify: bool,
    json_output: bool,
    summary: bool,
    manifest: Option<&'a Path>,
}

fn finalize_batch_report(
    summary: &BatchSummary,
    entries: &[ManifestEntry],
    batch: &BatchConfig<'_>,
    printed_item_lines: bool,
) -> Result<(), String> {
    if batch.summary {
        if batch.json_output {
            println!("{}", summary.format_json_line());
        } else if printed_item_lines {
            println!("\n{}", summary.format_human());
        } else {
            println!("{}", summary.format_human());
        }
    }
    if let Some(manifest_path) = batch.manifest {
        let manifest_json = format_manifest_json(VERSION, summary, entries);
        write_manifest_atomic(manifest_path, &manifest_json)?;
    }
    Ok(())
}

fn cmd_shrink(
    files: &[String],
    backends: &Backends,
    opts: &ShrinkOptions,
    batch: &BatchConfig<'_>,
) -> ExitCode {
    let start = Instant::now();
    let raw_items = match walk_inputs_with_options(
        files,
        &WalkOptions {
            recursive: batch.recursive,
            ext_filter: batch.ext_filter,
            excludes: batch.excludes,
            exclude_dir: opts.out_dir.as_deref(),
            exclude_file: batch.manifest,
        },
    ) {
        Ok(items) => items,
        Err(msg) => {
            if batch.json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
            } else {
                eprintln!("error: {msg}");
            }
            if batch.notify {
                send_notification(backends, "convto error", &msg, true);
            }
            return ExitCode::from(2);
        }
    };
    let items: Vec<InputItem> = raw_items
        .into_iter()
        .filter(|item| {
            if !item.from_dir {
                return true;
            }
            match detect_format(&item.path) {
                Some(src_fmt) => {
                    let out_fmt = opts.target_format.unwrap_or(src_fmt);
                    validate_shrink_pair(src_fmt, out_fmt).is_ok()
                }
                None => false,
            }
        })
        .collect();
    if items.is_empty() {
        let summary = BatchSummary::new("shrink");
        if !batch.json_output && !batch.summary {
            println!("No matching files found.");
        }
        if let Err(e) = finalize_batch_report(&summary, &[], batch, false) {
            if batch.json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    let worker_count = batch
        .jobs
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        })
        .clamp(1, items.len().max(1));

    let reserved = Arc::new(Mutex::new(HashSet::<PathBuf>::new()));
    type ShrinkJobResult = (
        PathBuf,
        Option<Format>,
        Option<u64>,
        Result<ShrinkOutcome, String>,
    );
    let results: Vec<ShrinkJobResult> = if worker_count == 1 || items.len() == 1 {
        items
            .into_iter()
            .map(|item| {
                let src_fmt = detect_format(&item.path);
                let in_bytes = std::fs::metadata(&item.path).map(|m| m.len()).ok();
                let mut item_opts = opts.clone();
                item_opts.out_dir = item_out_dir(opts.out_dir.as_deref(), item.rel_dir.as_deref());
                let res =
                    shrink_file_with_reservations(&item.path, backends, &item_opts, &reserved);
                (item.path, src_fmt, in_bytes, res)
            })
            .collect()
    } else {
        let queue = Arc::new(Mutex::new((0usize, Vec::<(usize, ShrinkJobResult)>::new())));
        let items_arc = Arc::new(items);
        let backends_arc = Arc::new(backends.clone());
        let opts_arc = Arc::new(opts.clone());
        let mut handles = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let q = Arc::clone(&queue);
            let its = Arc::clone(&items_arc);
            let bs = Arc::clone(&backends_arc);
            let os = Arc::clone(&opts_arc);
            let res_map = Arc::clone(&reserved);
            handles.push(thread::spawn(move || loop {
                let next_idx = {
                    let mut guard = q.lock().unwrap();
                    if guard.0 >= its.len() {
                        break;
                    }
                    let idx = guard.0;
                    guard.0 += 1;
                    idx
                };
                let item = &its[next_idx];
                let src_fmt = detect_format(&item.path);
                let in_bytes = std::fs::metadata(&item.path).map(|m| m.len()).ok();
                let mut item_opts = (*os).clone();
                item_opts.out_dir = item_out_dir(os.out_dir.as_deref(), item.rel_dir.as_deref());
                let res = shrink_file_with_reservations(&item.path, &bs, &item_opts, &res_map);
                q.lock()
                    .unwrap()
                    .1
                    .push((next_idx, (item.path.clone(), src_fmt, in_bytes, res)));
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        let mut collected = std::mem::take(&mut queue.lock().unwrap().1);
        collected.sort_by_key(|(idx, _)| *idx);
        collected.into_iter().map(|(_, r)| r).collect()
    };

    let json_output = batch.json_output;
    let notify = batch.notify;

    let mut summary = BatchSummary::new("shrink");
    let mut manifest_entries = Vec::with_capacity(results.len());
    let mut errors = Vec::new();
    let mut last_single = None;

    for (src_path, src_fmt, in_bytes, res) in results {
        let target_fmt_name = opts.target_format.or(src_fmt).map(|f| f.ext().to_string());
        let src_fmt_name = src_fmt.map(|f| f.ext().to_string());

        match res {
            Ok(ShrinkOutcome::Shrunk {
                source,
                output,
                original_bytes,
                final_bytes,
                detail,
            }) => {
                summary.total += 1;
                summary.succeeded += 1;
                summary.input_bytes += original_bytes;
                summary.output_bytes += final_bytes;
                let saved = savings_percent(original_bytes, final_bytes);
                if json_output {
                    println!(
                        "{{\"status\":\"shrunk\",\"source\":{},\"output\":{},\"original_bytes\":{original_bytes},\"final_bytes\":{final_bytes},\"saved_percent\":{saved:.2},\"detail\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(&output.display().to_string()),
                        json_quote(&detail)
                    );
                } else {
                    println!(
                        "{} -> {} ({} -> {}, -{:.1}%, {detail})",
                        source.display(),
                        output.display(),
                        format_bytes(original_bytes),
                        format_bytes(final_bytes),
                        saved
                    );
                }
                let out_name = output
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("output");
                last_single = Some(format!(
                    "{out_name}: {} -> {} (-{saved:.1}%)",
                    format_bytes(original_bytes),
                    format_bytes(final_bytes)
                ));
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: Some(output.clone()),
                    destinations: vec![output],
                    source_format: src_fmt_name,
                    target_format: target_fmt_name,
                    input_bytes: Some(original_bytes),
                    output_bytes: Some(final_bytes),
                    status: "shrunk".to_string(),
                    backend: Some(detail),
                    error: None,
                });
            }
            Ok(ShrinkOutcome::AlreadyOptimal {
                source,
                original_bytes,
                reason,
            }) => {
                summary.total += 1;
                summary.skipped += 1;
                if json_output {
                    println!(
                        "{{\"status\":\"optimal\",\"source\":{},\"original_bytes\":{original_bytes},\"reason\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(&reason)
                    );
                } else {
                    println!("skipped {} ({reason})", source.display());
                }
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: None,
                    destinations: Vec::new(),
                    source_format: src_fmt_name,
                    target_format: target_fmt_name,
                    input_bytes: Some(original_bytes),
                    output_bytes: None,
                    status: "optimal".to_string(),
                    backend: None,
                    error: None,
                });
            }
            Ok(ShrinkOutcome::DryRun {
                source,
                destination,
                original_bytes,
                detail,
            }) => {
                summary.total += 1;
                summary.dry_run += 1;
                summary.input_bytes += original_bytes;
                if json_output {
                    println!(
                        "{{\"status\":\"dry_run\",\"source\":{},\"destination\":{},\"original_bytes\":{original_bytes},\"detail\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(&destination.display().to_string()),
                        json_quote(&detail)
                    );
                } else {
                    println!(
                        "[dry-run] {} ({}) -> {} ({detail})",
                        source.display(),
                        format_bytes(original_bytes),
                        destination.display()
                    );
                }
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: Some(destination.clone()),
                    destinations: vec![destination],
                    source_format: src_fmt_name,
                    target_format: target_fmt_name,
                    input_bytes: Some(original_bytes),
                    output_bytes: None,
                    status: "dry_run".to_string(),
                    backend: Some(detail),
                    error: None,
                });
            }
            Err(e) => {
                summary.total += 1;
                summary.failed += 1;
                if json_output {
                    println!("{}", format_shrink_error_json(&src_path, &e));
                } else {
                    eprintln!("error: {e}");
                }
                manifest_entries.push(ManifestEntry {
                    source: src_path,
                    destination: None,
                    destinations: Vec::new(),
                    source_format: src_fmt_name,
                    target_format: target_fmt_name,
                    input_bytes: in_bytes,
                    output_bytes: None,
                    status: "error".to_string(),
                    backend: None,
                    error: Some(e.clone()),
                });
                errors.push(e);
            }
        }
    }

    if let Err(e) = finalize_batch_report(
        &summary,
        &manifest_entries,
        batch,
        !manifest_entries.is_empty(),
    ) {
        if json_output {
            println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
        } else {
            eprintln!("error: {e}");
        }
        errors.push(e);
    }

    if notify && !opts.dry_run {
        let elapsed = start.elapsed().as_secs_f32();
        if errors.is_empty() {
            let body = if summary.succeeded == 1 && summary.skipped == 0 {
                last_single.unwrap_or_else(|| format!("Shrunk 1 file ({elapsed:.1}s)"))
            } else if summary.succeeded == 0 && summary.skipped > 0 {
                format!("{} file(s) already optimal", summary.skipped)
            } else {
                let saved = summary.saved_percent();
                format!(
                    "Shrunk {} file(s): {} -> {} (-{saved:.1}%, {elapsed:.1}s)",
                    summary.succeeded,
                    format_bytes(summary.input_bytes),
                    format_bytes(summary.output_bytes)
                )
            };
            send_notification(backends, "convto shrink", &body, false);
        } else {
            let body = format!("Shrink failed: {}", errors[0]);
            send_notification(backends, "convto error", &body, true);
        }
    }

    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_convert(
    target_str: &str,
    files: &[String],
    backends: &Backends,
    opts: &ConvertOptions,
    batch: &BatchConfig<'_>,
) -> ExitCode {
    let json_output = batch.json_output;
    let notify = batch.notify;
    let Some(target) = Format::parse(target_str) else {
        let msg = format!("Unknown target format '{target_str}' (run 'convto formats')");
        if json_output {
            println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
        } else {
            eprintln!("error: {msg}");
        }
        if notify {
            send_notification(backends, "convto error", &msg, true);
        }
        return ExitCode::from(2);
    };

    let start = Instant::now();
    let raw_items = match walk_inputs_with_options(
        files,
        &WalkOptions {
            recursive: batch.recursive,
            ext_filter: batch.ext_filter,
            excludes: batch.excludes,
            exclude_dir: opts.out_dir.as_deref(),
            exclude_file: batch.manifest,
        },
    ) {
        Ok(items) => items,
        Err(msg) => {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&msg));
            } else {
                eprintln!("error: {msg}");
            }
            if notify {
                send_notification(backends, "convto error", &msg, true);
            }
            return ExitCode::from(2);
        }
    };
    let items: Vec<InputItem> = raw_items
        .into_iter()
        .filter(|item| {
            if !item.from_dir {
                return true;
            }
            match detect_format(&item.path) {
                Some(src_fmt) => src_fmt == target || src_fmt.valid_targets().contains(&target),
                None => false,
            }
        })
        .collect();
    if items.is_empty() {
        let summary = BatchSummary::new("convert");
        if !json_output && !batch.summary {
            println!("No matching files found.");
        }
        if let Err(e) = finalize_batch_report(&summary, &[], batch, false) {
            if json_output {
                println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    let worker_count = batch
        .jobs
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        })
        .clamp(1, items.len().max(1));

    let reserved = Arc::new(Mutex::new(HashSet::<PathBuf>::new()));
    type ConvertJobResult = (PathBuf, Option<u64>, Result<Outcome, String>);
    let results: Vec<ConvertJobResult> = if worker_count == 1 || items.len() == 1 {
        items
            .into_iter()
            .map(|item| {
                let in_bytes = std::fs::metadata(&item.path).map(|m| m.len()).ok();
                let mut item_opts = opts.clone();
                item_opts.out_dir = item_out_dir(opts.out_dir.as_deref(), item.rel_dir.as_deref());
                let res = convert_file_with_reservations(
                    &item.path, target, backends, &item_opts, &reserved,
                );
                (item.path, in_bytes, res)
            })
            .collect()
    } else {
        let queue = Arc::new(Mutex::new((
            0usize,
            Vec::<(usize, ConvertJobResult)>::new(),
        )));
        let items_arc = Arc::new(items);
        let backends_arc = Arc::new(backends.clone());
        let opts_arc = Arc::new(opts.clone());
        let mut handles = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let q = Arc::clone(&queue);
            let its = Arc::clone(&items_arc);
            let bs = Arc::clone(&backends_arc);
            let os = Arc::clone(&opts_arc);
            let res_map = Arc::clone(&reserved);
            handles.push(thread::spawn(move || loop {
                let next_idx = {
                    let mut guard = q.lock().unwrap();
                    if guard.0 >= its.len() {
                        break;
                    }
                    let idx = guard.0;
                    guard.0 += 1;
                    idx
                };
                let item = &its[next_idx];
                let in_bytes = std::fs::metadata(&item.path).map(|m| m.len()).ok();
                let mut item_opts = (*os).clone();
                item_opts.out_dir = item_out_dir(os.out_dir.as_deref(), item.rel_dir.as_deref());
                let res =
                    convert_file_with_reservations(&item.path, target, &bs, &item_opts, &res_map);
                q.lock()
                    .unwrap()
                    .1
                    .push((next_idx, (item.path.clone(), in_bytes, res)));
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        let mut collected = std::mem::take(&mut queue.lock().unwrap().1);
        collected.sort_by_key(|(idx, _)| *idx);
        collected.into_iter().map(|(_, r)| r).collect()
    };

    let mut summary = BatchSummary::new("convert");
    let mut manifest_entries = Vec::with_capacity(results.len());
    let mut errors: Vec<String> = Vec::new();
    let mut last_single_summary: Option<String> = None;

    for (src_path, in_bytes, res) in results {
        match res {
            Ok(Outcome::Converted {
                source,
                source_format,
                outputs,
                backend,
            }) => {
                let out_bytes: u64 = outputs
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                    .sum();
                summary.total += 1;
                summary.succeeded += 1;
                if let Some(ib) = in_bytes {
                    summary.input_bytes += ib;
                    summary.output_bytes += out_bytes;
                }
                if json_output {
                    let outs: Vec<String> = outputs
                        .iter()
                        .map(|p| json_quote(&p.display().to_string()))
                        .collect();
                    println!(
                        "{{\"status\":\"converted\",\"source\":{},\"target\":{},\"outputs\":[{}],\"backend\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(target.ext()),
                        outs.join(","),
                        json_quote(&backend)
                    );
                }
                if outputs.len() == 1 {
                    let out_name = outputs[0]
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("output");
                    let src_name = source
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("input");
                    if !json_output {
                        println!(
                            "{} -> {} ({backend})",
                            source.display(),
                            outputs[0].display()
                        );
                    }
                    last_single_summary = Some(format!("{src_name} -> {out_name}"));
                } else {
                    if !json_output {
                        println!(
                            "{} -> {} files ({backend})",
                            source.display(),
                            outputs.len()
                        );
                    }
                    last_single_summary = Some(format!("{} files created", outputs.len()));
                }
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: outputs.first().cloned(),
                    destinations: outputs,
                    source_format: Some(source_format.ext().to_string()),
                    target_format: Some(target.ext().to_string()),
                    input_bytes: in_bytes,
                    output_bytes: Some(out_bytes),
                    status: "converted".to_string(),
                    backend: Some(backend),
                    error: None,
                });
            }
            Ok(Outcome::DryRun {
                source,
                source_format,
                destination,
                backend,
            }) => {
                summary.total += 1;
                summary.dry_run += 1;
                if let Some(ib) = in_bytes {
                    summary.input_bytes += ib;
                }
                if json_output {
                    println!(
                        "{{\"status\":\"dry_run\",\"source\":{},\"source_format\":{},\"target\":{},\"destination\":{},\"backend\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(source_format.ext()),
                        json_quote(target.ext()),
                        json_quote(&destination.display().to_string()),
                        json_quote(&backend)
                    );
                } else {
                    println!(
                        "[dry-run] {} ({source_format}) -> {} ({backend})",
                        source.display(),
                        destination.display()
                    );
                }
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: Some(destination.clone()),
                    destinations: vec![destination],
                    source_format: Some(source_format.ext().to_string()),
                    target_format: Some(target.ext().to_string()),
                    input_bytes: in_bytes,
                    output_bytes: None,
                    status: "dry_run".to_string(),
                    backend: Some(backend),
                    error: None,
                });
            }
            Ok(Outcome::Skipped { source, reason }) => {
                summary.total += 1;
                summary.skipped += 1;
                if json_output {
                    println!(
                        "{{\"status\":\"skipped\",\"source\":{},\"reason\":{}}}",
                        json_quote(&source.display().to_string()),
                        json_quote(&reason)
                    );
                } else {
                    println!("skipped {} ({reason})", source.display());
                }
                manifest_entries.push(ManifestEntry {
                    source,
                    destination: None,
                    destinations: Vec::new(),
                    source_format: Some(target.ext().to_string()),
                    target_format: Some(target.ext().to_string()),
                    input_bytes: in_bytes,
                    output_bytes: None,
                    status: "skipped".to_string(),
                    backend: None,
                    error: None,
                });
            }
            Err(e) => {
                summary.total += 1;
                summary.failed += 1;
                if json_output {
                    println!("{}", format_convert_error_json(&src_path, target, &e));
                } else {
                    eprintln!("error: {e}");
                }
                manifest_entries.push(ManifestEntry {
                    source: src_path,
                    destination: None,
                    destinations: Vec::new(),
                    source_format: None,
                    target_format: Some(target.ext().to_string()),
                    input_bytes: in_bytes,
                    output_bytes: None,
                    status: "error".to_string(),
                    backend: None,
                    error: Some(e.clone()),
                });
                errors.push(e);
            }
        }
    }

    if let Err(e) = finalize_batch_report(
        &summary,
        &manifest_entries,
        batch,
        !manifest_entries.is_empty(),
    ) {
        if json_output {
            println!("{{\"status\":\"error\",\"error\":{}}}", json_quote(&e));
        } else {
            eprintln!("error: {e}");
        }
        errors.push(e);
    }

    if notify && !opts.dry_run {
        let elapsed = start.elapsed().as_secs_f32();
        if errors.is_empty() {
            let body = if summary.succeeded == 1 && summary.skipped == 0 {
                if let Some(s) = last_single_summary {
                    format!("{s} ({elapsed:.1}s)")
                } else {
                    format!("Converted 1 file to {target} ({elapsed:.1}s)")
                }
            } else if summary.succeeded == 0 && summary.skipped > 0 {
                format!("Skipped {} file(s) (already {target})", summary.skipped)
            } else if summary.skipped > 0 {
                format!(
                    "Converted {} file(s) to {target}, skipped {} ({elapsed:.1}s)",
                    summary.succeeded, summary.skipped
                )
            } else {
                format!(
                    "Converted {} file(s) to {target} ({elapsed:.1}s)",
                    summary.succeeded
                )
            };
            send_notification(backends, "convto", &body, false);
        } else {
            let first_err = &errors[0];
            let body = if summary.succeeded > 0 {
                format!(
                    "Converted {}, {} failed: {first_err}",
                    summary.succeeded,
                    errors.len()
                )
            } else {
                first_err.clone()
            };
            send_notification(backends, "convto error", &body, true);
        }
    }

    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn format_convert_error_json(source: &Path, target: Format, err: &str) -> String {
    format!(
        "{{\"status\":\"error\",\"source\":{},\"target\":{},\"error\":{}}}",
        json_quote(&source.display().to_string()),
        json_quote(target.ext()),
        json_quote(err)
    )
}

fn format_shrink_error_json(source: &Path, err: &str) -> String {
    format!(
        "{{\"status\":\"error\",\"source\":{},\"error\":{}}}",
        json_quote(&source.display().to_string()),
        json_quote(err)
    )
}

fn send_notification(backends: &Backends, title: &str, body: &str, critical: bool) {
    let Some(notify) = backends.notify_send.as_deref() else {
        return;
    };
    let mut cmd = Command::new(notify);
    cmd.args(["-a", "convto"]);
    if critical {
        cmd.args(["-u", "critical", "-i", "dialog-error"]);
    } else {
        cmd.args(["-i", "document-export"]);
    }
    cmd.arg(title).arg(body);
    let _ = cmd.status();
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

fn count_prefixed(dir: &Path, prefix: &str, suffix: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|s| s.starts_with(prefix) && s.ends_with(suffix))
                })
                .count()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_equals_syntax_across_convert_and_shrink_flags() {
        let conv = parse_args(&svec(&[
            "--out-dir=/tmp/out=dir",
            "--quality=88",
            "--jobs=4",
            "--dry-run",
            "--json",
            "to",
            "webp",
            "photo.png",
        ]))
        .unwrap();
        let CliAction::Convert {
            target,
            files,
            opts,
            jobs,
            json_output,
            ..
        } = conv
        else {
            panic!("expected Convert action");
        };
        assert_eq!(target, "webp");
        assert_eq!(files, vec!["photo.png"]);
        assert_eq!(opts.out_dir, Some(PathBuf::from("/tmp/out=dir")));
        assert_eq!(opts.quality, Some(88));
        assert!(opts.dry_run);
        assert_eq!(jobs, Some(4));
        assert!(json_output);

        let shrink_sz = parse_args(&svec(&[
            "shrink",
            "--target-size=2.5MiB",
            "--to=webp",
            "--max-dim=1280",
            "--preset=fast",
            "--out-dir=/tmp/shrunk",
            "--jobs=2",
            "--hevc",
            "--no-two-pass",
            "--keep-metadata",
            "--in-place",
            "clip.mp4",
        ]))
        .unwrap();
        let CliAction::Shrink {
            files, opts, jobs, ..
        } = shrink_sz
        else {
            panic!("expected Shrink action");
        };
        assert_eq!(files, vec!["clip.mp4"]);
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(2_621_440));
        assert_eq!(opts.target_format, Some(Format::Webp));
        assert_eq!(opts.max_dim, Some(1280));
        assert_eq!(opts.preset, VideoPreset::Fast);
        assert_eq!(opts.out_dir, Some(PathBuf::from("/tmp/shrunk")));
        assert!(opts.video_hevc);
        assert!(!opts.two_pass);
        assert!(!opts.strip_metadata);
        assert!(opts.in_place);
        assert_eq!(jobs, Some(2));

        let shrink_alias = parse_args(&svec(&["shrink", "--size=500KB", "photo.jpg"])).unwrap();
        let CliAction::Shrink { opts, .. } = shrink_alias else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(500_000));

        let shrink_pct = parse_args(&svec(&["shrink", "--percent=45%", "photo.png"])).unwrap();
        let CliAction::Shrink { opts, .. } = shrink_pct else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::SizePercent(45.0));

        let inst = parse_args(&svec(&[
            "install",
            "--desktop=dolphin",
            "--bin=/usr/local/bin/convto",
            "--all-menus",
        ]))
        .unwrap();
        let CliAction::Install {
            desktop,
            all_menus,
            custom_bin,
        } = inst
        else {
            panic!("expected Install action");
        };
        assert_eq!(desktop, DesktopTarget::Dolphin);
        assert!(all_menus);
        assert_eq!(custom_bin, Some(PathBuf::from("/usr/local/bin/convto")));
    }

    #[test]
    fn rejects_unexpected_value_on_boolean_flags() {
        for bad in [
            vec!["--dry-run=foo", "yaml", "a.json"],
            vec!["--overwrite=bar", "yaml", "a.json"],
            vec!["--json=baz", "doctor"],
            vec!["--force=1", "yaml", "a.json"],
            vec!["--delete-source=true", "yaml", "a.json"],
            vec!["--notify=1", "yaml", "a.json"],
            vec!["--help=1"],
            vec!["--version=1"],
            vec!["shrink", "--in-place=1", "a.jpg"],
            vec!["shrink", "--lossless=1", "a.jpg"],
            vec!["shrink", "--hevc=true", "a.mp4"],
            vec!["shrink", "--no-two-pass=false", "a.mp4"],
            vec!["shrink", "--keep-metadata=1", "a.jpg"],
            vec!["shrink", "--strip=1", "a.jpg"],
            vec!["shrink", "--gui=1", "a.jpg"],
            vec!["install", "--all-menus=true"],
            vec!["--dry-run=", "yaml", "a.json"],
        ] {
            let err = parse_args(&svec(&bad)).unwrap_err();
            assert!(
                err.contains("does not take a value"),
                "expected boolean-value rejection for {bad:?}, got: {err}"
            );
        }
    }

    #[test]
    fn handles_double_dash_sentinel_across_commands() {
        let conv = parse_args(&svec(&[
            "--quality=80",
            "jpg",
            "--",
            "-dash.png",
            "--two.png",
        ]))
        .unwrap();
        let CliAction::Convert {
            target,
            files,
            opts,
            ..
        } = conv
        else {
            panic!("expected Convert action");
        };
        assert_eq!(target, "jpg");
        assert_eq!(files, vec!["-dash.png", "--two.png"]);
        assert_eq!(opts.quality, Some(80));

        let conv_to = parse_args(&svec(&["to", "jpg", "--", "-dash.png"])).unwrap();
        let CliAction::Convert { target, files, .. } = conv_to else {
            panic!("expected Convert action");
        };
        assert_eq!(target, "jpg");
        assert_eq!(files, vec!["-dash.png"]);

        let shrink = parse_args(&svec(&[
            "shrink",
            "--percent=50",
            "--",
            "-clip.mp4",
            "--other.mp4",
        ]))
        .unwrap();
        let CliAction::Shrink { files, opts, .. } = shrink else {
            panic!("expected Shrink action");
        };
        assert_eq!(files, vec!["-clip.mp4", "--other.mp4"]);
        assert_eq!(opts.goal, ShrinkGoal::SizePercent(50.0));

        let targets = parse_args(&svec(&["targets", "--json", "--", "-file.png"])).unwrap();
        let CliAction::Targets { path, json_output } = targets else {
            panic!("expected Targets action");
        };
        assert_eq!(path, PathBuf::from("-file.png"));
        assert!(json_output);
    }

    #[test]
    fn validates_mutually_exclusive_flags_bounds_and_invalid_values() {
        // Conflicting shrink goals and metadata flags.
        for conflicting in [
            vec!["shrink", "--target-size=1MB", "--percent=50", "a.jpg"],
            vec!["shrink", "--lossless", "--quality=80", "a.jpg"],
            vec!["shrink", "--lossless", "--target-size=1MB", "a.jpg"],
            vec!["shrink", "--percent=40", "--quality=75", "a.jpg"],
            vec!["shrink", "--keep-metadata", "--strip", "a.jpg"],
        ] {
            let err = parse_args(&svec(&conflicting)).unwrap_err();
            assert!(
                err.contains("conflicting"),
                "expected conflict error for {conflicting:?}, got: {err}"
            );
        }

        // Jobs bounds (0 and > MAX_JOBS rejected; 1 and MAX_JOBS accepted).
        assert!(parse_args(&svec(&["--jobs=0", "yaml", "a.json"])).is_err());
        assert!(parse_args(&svec(&["--jobs=129", "yaml", "a.json"])).is_err());
        assert!(parse_args(&svec(&["--jobs=abc", "yaml", "a.json"])).is_err());
        assert!(parse_args(&svec(&["--jobs=1", "yaml", "a.json"])).is_ok());
        assert!(parse_args(&svec(&["--jobs=128", "yaml", "a.json"])).is_ok());

        // Empty inline values and out-of-range numeric/enum values.
        for bad in [
            vec!["--out-dir=", "yaml", "a.json"],
            vec!["--quality=0", "jpg", "a.png"],
            vec!["--quality=101", "jpg", "a.png"],
            vec!["shrink", "--percent=0", "a.jpg"],
            vec!["shrink", "--percent=100", "a.jpg"],
            vec!["shrink", "--percent=NaN", "a.jpg"],
            vec!["shrink", "--max-dim=16", "a.jpg"],
            vec!["shrink", "--preset=ultra", "a.mp4"],
            vec!["shrink", "--to=notarealformat", "a.png"],
            vec!["shrink", "--target-size=0MB", "a.jpg"],
            vec!["install", "--desktop=plasma99"],
            vec!["--bogus=1", "yaml", "a.json"],
            vec!["shrink"],
            vec!["to", "yaml"],
            vec!["targets"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn supports_subcommand_help_and_formats_json_errors_with_source() {
        assert!(matches!(
            parse_args(&svec(&["--help"])).unwrap(),
            CliAction::Help(HelpTopic::Global)
        ));
        assert!(matches!(
            parse_args(&svec(&["shrink", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Shrink)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "shrink"])).unwrap(),
            CliAction::Help(HelpTopic::Shrink)
        ));
        assert!(matches!(
            parse_args(&svec(&["to", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Convert)
        ));
        assert!(matches!(
            parse_args(&svec(&["install", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Install)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "doctor"])).unwrap(),
            CliAction::Help(HelpTopic::Doctor)
        ));
        assert!(parse_args(&svec(&["help", "nope"])).is_err());

        let weird_path = Path::new("/tmp/a \"quoted\" \\file.json");
        let conv_err = format_convert_error_json(weird_path, Format::Yaml, "File not found");
        let parsed_conv = convto::data::parse_json(&conv_err).unwrap();
        assert_eq!(
            parsed_conv,
            convto::data::Value::Object(vec![
                (
                    "status".to_string(),
                    convto::data::Value::Str("error".to_string())
                ),
                (
                    "source".to_string(),
                    convto::data::Value::Str(weird_path.display().to_string())
                ),
                (
                    "target".to_string(),
                    convto::data::Value::Str("yaml".to_string())
                ),
                (
                    "error".to_string(),
                    convto::data::Value::Str("File not found".to_string())
                ),
            ])
        );

        let shrink_err = format_shrink_error_json(weird_path, "Unsupported format");
        let parsed_shrink = convto::data::parse_json(&shrink_err).unwrap();
        assert_eq!(
            parsed_shrink,
            convto::data::Value::Object(vec![
                (
                    "status".to_string(),
                    convto::data::Value::Str("error".to_string())
                ),
                (
                    "source".to_string(),
                    convto::data::Value::Str(weird_path.display().to_string())
                ),
                (
                    "error".to_string(),
                    convto::data::Value::Str("Unsupported format".to_string())
                ),
            ])
        );
    }

    #[test]
    fn parses_shrink_profiles_via_profile_and_preset_with_max_dim_override_and_conflicts() {
        let web = parse_args(&svec(&["shrink", "--profile", "web", "photo.jpg"])).unwrap();
        let CliAction::Shrink { opts, .. } = web else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(1_000_000));
        assert_eq!(opts.max_dim, Some(1920));

        // Explicit --max-dim overrides profile default regardless of flag order.
        for args in [
            vec!["shrink", "--profile=web", "--max-dim=1280", "photo.jpg"],
            vec!["shrink", "--max-dim=1280", "--profile=web", "photo.jpg"],
            vec!["shrink", "--preset=thumbnail", "--max-dim=320", "photo.jpg"],
            vec!["shrink", "--max-dim=320", "--preset=thumbnail", "photo.jpg"],
        ] {
            let act = parse_args(&svec(&args)).unwrap();
            let CliAction::Shrink { opts, .. } = act else {
                panic!("expected Shrink action");
            };
            let expected_dim = if args.iter().any(|a| a.contains("1280")) {
                1280
            } else {
                320
            };
            assert_eq!(opts.max_dim, Some(expected_dim), "args={args:?}");
        }

        // Video speed preset and profile name can be combined cleanly.
        let combo = parse_args(&svec(&[
            "shrink",
            "--preset=discord-nitro",
            "--preset=slow",
            "clip.mp4",
        ]))
        .unwrap();
        let CliAction::Shrink { opts, .. } = combo else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(50_000_000));
        assert_eq!(opts.max_dim, None);
        assert_eq!(opts.preset, VideoPreset::Slow);

        // Email and Discord profiles.
        let discord = parse_args(&svec(&["shrink", "--preset", "discord", "clip.mp4"])).unwrap();
        let CliAction::Shrink { opts, .. } = discord else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(10_000_000));
        assert_eq!(opts.max_dim, None);

        let email = parse_args(&svec(&["shrink", "--profile=email", "doc.pdf"])).unwrap();
        let CliAction::Shrink { opts, .. } = email else {
            panic!("expected Shrink action");
        };
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(25_000_000));
        assert_eq!(opts.max_dim, None);

        // Conflicting goal flags and conflicting profiles must fail cleanly.
        for bad in [
            vec![
                "shrink",
                "--profile",
                "web",
                "--target-size",
                "5MB",
                "a.jpg",
            ],
            vec!["shrink", "--target-size=5MB", "--preset=discord", "a.mp4"],
            vec!["shrink", "--profile=thumbnail", "--percent=50", "a.jpg"],
            vec!["shrink", "--profile=web", "--quality=80", "a.jpg"],
            vec!["shrink", "--profile=web", "--lossless", "a.jpg"],
            vec!["shrink", "--profile=web", "--profile=discord", "a.jpg"],
            vec!["shrink", "--profile=web", "--preset=email", "a.jpg"],
        ] {
            let err = parse_args(&svec(&bad)).unwrap_err();
            assert!(
                err.contains("conflicting"),
                "expected conflict error for {bad:?}, got: {err}"
            );
        }

        assert!(parse_args(&svec(&["shrink", "--profile=bogus", "a.jpg"])).is_err());
        assert!(parse_args(&svec(&["shrink", "--profile=", "a.jpg"])).is_err());
    }

    #[test]
    fn parses_recursive_and_ext_flags_and_rejects_bad_forms() {
        let conv = parse_args(&svec(&[
            "-r",
            "--ext",
            ".JSON, yaml",
            "--ext=.toml",
            "yaml",
            "indir",
        ]))
        .unwrap();
        let CliAction::Convert {
            target,
            files,
            recursive,
            ext_filter,
            ..
        } = conv
        else {
            panic!("expected Convert action");
        };
        assert_eq!(target, "yaml");
        assert_eq!(files, vec!["indir"]);
        assert!(recursive);
        assert_eq!(ext_filter, vec!["json", "yaml", "toml"]);

        let shrink =
            parse_args(&svec(&["shrink", "--recursive", "--ext=png,jpg", "photos"])).unwrap();
        let CliAction::Shrink {
            recursive,
            ext_filter,
            ..
        } = shrink
        else {
            panic!("expected Shrink action");
        };
        assert!(recursive);
        assert_eq!(ext_filter, vec!["png", "jpg"]);

        // Boolean --recursive rejects =value; empty --ext values rejected.
        assert!(parse_args(&svec(&["--recursive=true", "yaml", "dir"])).is_err());
        assert!(parse_args(&svec(&["--ext=", "yaml", "dir"])).is_err());
        assert!(parse_args(&svec(&["--ext=json,,yaml", "yaml", "dir"])).is_err());
    }

    #[test]
    fn parses_info_probe_and_completions_subcommands() {
        let info = parse_args(&svec(&["info", "--json", "--", "-dash.png", "a.jpg"])).unwrap();
        let CliAction::Info {
            files, json_output, ..
        } = info
        else {
            panic!("expected Info action");
        };
        assert_eq!(files, vec!["-dash.png", "a.jpg"]);
        assert!(json_output);

        let probe = parse_args(&svec(&["probe", "clip.mp4"])).unwrap();
        let CliAction::Info {
            files, json_output, ..
        } = probe
        else {
            panic!("expected Info action for probe alias");
        };
        assert_eq!(files, vec!["clip.mp4"]);
        assert!(!json_output);

        assert!(parse_args(&svec(&["info"])).is_err());
        assert!(parse_args(&svec(&["probe"])).is_err());

        for (raw, expected) in [
            ("bash", Shell::Bash),
            ("zsh", Shell::Zsh),
            ("fish", Shell::Fish),
            ("powershell", Shell::PowerShell),
            ("pwsh", Shell::PowerShell),
        ] {
            let act = parse_args(&svec(&["completions", raw])).unwrap();
            let CliAction::Completions { shell } = act else {
                panic!("expected Completions action");
            };
            assert_eq!(shell, expected);
        }
        assert!(parse_args(&svec(&["completions"])).is_err());
        assert!(parse_args(&svec(&["completions", "cmd"])).is_err());
        assert!(parse_args(&svec(&["completions", "bash", "extra"])).is_err());

        assert!(matches!(
            parse_args(&svec(&["info", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Info)
        ));
        assert!(matches!(
            parse_args(&svec(&["completions", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Completions)
        ));
    }

    #[test]
    fn parses_convert_transform_flags_and_validates_bounds() {
        let conv = parse_args(&svec(&[
            "--resize=800",
            "--fps=24",
            "--audio-bitrate=192K",
            "--strip-metadata",
            "mp4",
            "clip.mkv",
        ]))
        .unwrap();
        let CliAction::Convert { opts, .. } = conv else {
            panic!("expected Convert action");
        };
        assert_eq!(opts.max_dim, Some(800));
        assert_eq!(opts.fps, Some(24.0));
        assert_eq!(opts.audio_bitrate.as_deref(), Some("192k"));
        assert!(opts.strip_metadata);

        // --max-dim and --strip also propagate to ConvertOptions (not silently dropped).
        let conv2 = parse_args(&svec(&[
            "--max-dim",
            "1280",
            "--strip",
            "to",
            "webp",
            "photo.png",
        ]))
        .unwrap();
        let CliAction::Convert { opts, .. } = conv2 else {
            panic!("expected Convert action");
        };
        assert_eq!(opts.max_dim, Some(1280));
        assert!(opts.strip_metadata);

        // --keep-metadata clears strip_metadata and conflicts with --strip-metadata.
        let keep = parse_args(&svec(&["--keep-metadata", "jpg", "photo.png"])).unwrap();
        let CliAction::Convert { opts, .. } = keep else {
            panic!("expected Convert action");
        };
        assert!(!opts.strip_metadata);

        assert!(parse_args(&svec(&[
            "--strip-metadata",
            "--keep-metadata",
            "jpg",
            "a.png"
        ]))
        .is_err());

        // Boolean =value rejection and invalid transform values.
        for bad in [
            vec!["--strip-metadata=1", "jpg", "a.png"],
            vec!["--resize=16", "jpg", "a.png"],
            vec!["--resize=abc", "jpg", "a.png"],
            vec!["--fps=0", "mp4", "a.mkv"],
            vec!["--fps=300", "mp4", "a.mkv"],
            vec!["--fps=NaN", "mp4", "a.mkv"],
            vec!["--audio-bitrate=0k", "mp3", "a.wav"],
            vec!["--audio-bitrate=128kbps", "mp3", "a.wav"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected parse error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_exclude_summary_manifest_and_man_subcommand() {
        let conv = parse_args(&svec(&[
            "-r",
            "--exclude",
            "*.tmp",
            "--exclude=build/**",
            "--summary",
            "--manifest=report.json",
            "yaml",
            "assets",
        ]))
        .unwrap();
        let CliAction::Convert {
            excludes,
            summary,
            manifest,
            recursive,
            ..
        } = conv
        else {
            panic!("expected Convert action");
        };
        assert!(recursive);
        assert_eq!(excludes, vec!["*.tmp", "build/**"]);
        assert!(summary);
        assert_eq!(manifest, Some(PathBuf::from("report.json")));

        let info = parse_args(&svec(&[
            "info",
            "-r",
            "--ext=png",
            "--exclude=**/cache/**",
            "assets",
        ]))
        .unwrap();
        let CliAction::Info {
            recursive,
            ext_filter,
            excludes,
            ..
        } = info
        else {
            panic!("expected Info action");
        };
        assert!(recursive);
        assert_eq!(ext_filter, vec!["png"]);
        assert_eq!(excludes, vec!["**/cache/**"]);

        assert!(matches!(
            parse_args(&svec(&["man"])).unwrap(),
            CliAction::Man
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "man"])).unwrap(),
            CliAction::Help(HelpTopic::Man)
        ));
        assert!(matches!(
            parse_args(&svec(&["man", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Man)
        ));

        for bad in [
            vec!["man", "extra"],
            vec!["--summary=1", "yaml", "a.json"],
            vec!["--exclude=", "yaml", "a.json"],
            vec!["--exclude", "   ", "yaml", "a.json"],
            vec!["--manifest=", "yaml", "a.json"],
            vec!["--manifest", "   ", "yaml", "a.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected parse error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_structured_data_formatting_flags_and_rejects_conflicts() {
        let c1 = parse_args(&svec(&["--compact", "--sort-keys", "json", "events.jsonl"])).unwrap();
        let CliAction::Convert { opts, .. } = c1 else {
            panic!("expected Convert action");
        };
        assert!(opts.data_format.compact);
        assert!(opts.data_format.sort_keys);
        assert_eq!(opts.data_format.indent, None);

        let c2 = parse_args(&svec(&[
            "--indent=4",
            "--sort-keys",
            "to",
            "yaml",
            "data.json",
        ]))
        .unwrap();
        let CliAction::Convert { opts, .. } = c2 else {
            panic!("expected Convert action");
        };
        assert!(!opts.data_format.compact);
        assert!(opts.data_format.sort_keys);
        assert_eq!(opts.data_format.indent, Some(4));

        for conflict in [
            vec!["--compact", "--indent", "4", "json", "a.yaml"],
            vec!["--indent=2", "--compact", "json", "a.yaml"],
        ] {
            let err = parse_args(&svec(&conflict)).unwrap_err();
            assert!(
                err.contains("conflicting"),
                "expected conflict error for {conflict:?}, got: {err}"
            );
        }

        for bad in [
            vec!["--compact=1", "json", "a.yaml"],
            vec!["--sort-keys=true", "json", "a.yaml"],
            vec!["--indent=0", "json", "a.yaml"],
            vec!["--indent=9", "json", "a.yaml"],
            vec!["--indent=-2", "json", "a.yaml"],
            vec!["--indent=abc", "json", "a.yaml"],
            vec!["--indent=", "json", "a.yaml"],
            vec!["--indent"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_diff_subcommand_flags_and_rejects_invalid_invocations() {
        let d1 = parse_args(&svec(&["diff", "a.yaml", "b.json"])).unwrap();
        let CliAction::Diff {
            left,
            right,
            format,
            max_changes,
            test_ops,
            out_path,
            ..
        } = d1
        else {
            panic!("expected Diff action");
        };
        assert_eq!(left, PathBuf::from("a.yaml"));
        assert_eq!(right, PathBuf::from("b.json"));
        assert_eq!(format, DiffOutputFormat::Text);
        assert_eq!(max_changes, None);
        assert!(!test_ops);
        assert_eq!(out_path, None);

        let d2 = parse_args(&svec(&[
            "diff",
            "--format=json",
            "--max-changes",
            "15",
            "--",
            "-left.toml",
            "-right.json",
        ]))
        .unwrap();
        let CliAction::Diff {
            left,
            right,
            format,
            max_changes,
            ..
        } = d2
        else {
            panic!("expected Diff action");
        };
        assert_eq!(left, PathBuf::from("-left.toml"));
        assert_eq!(right, PathBuf::from("-right.json"));
        assert_eq!(format, DiffOutputFormat::Json);
        assert_eq!(max_changes, Some(15));

        let d3 = parse_args(&svec(&["diff", "--json", "a.csv", "b.tsv"])).unwrap();
        let CliAction::Diff { format, .. } = d3 else {
            panic!("expected Diff action");
        };
        assert_eq!(format, DiffOutputFormat::Json);

        let d4 = parse_args(&svec(&[
            "diff",
            "--patch",
            "--test-ops",
            "--compact",
            "--sort-keys",
            "-o",
            "delta.patch.json",
            "a.yaml",
            "b.toml",
        ]))
        .unwrap();
        let CliAction::Diff {
            format,
            test_ops,
            out_path,
            data_format,
            ..
        } = d4
        else {
            panic!("expected Diff action");
        };
        assert_eq!(format, DiffOutputFormat::Patch);
        assert!(test_ops);
        assert_eq!(out_path, Some(PathBuf::from("delta.patch.json")));
        assert!(data_format.compact);
        assert!(data_format.sort_keys);

        let d5 = parse_args(&svec(&["diff", "--format=rfc6902", "a.json", "b.json"])).unwrap();
        assert!(matches!(
            d5,
            CliAction::Diff {
                format: DiffOutputFormat::Patch,
                ..
            }
        ));

        for bad in [
            vec!["diff", "--test-ops", "a.json", "b.json"],
            vec!["diff", "--patch", "--json", "a.json", "b.json"],
            vec!["diff", "--patch", "--format", "text", "a.json", "b.json"],
            vec!["diff", "--patch", "--max-changes", "5", "a.json", "b.json"],
            vec!["diff", "--out-dir", "out", "a.json", "b.json"],
            vec!["diff", "--patch=true", "a.json", "b.json"],
            vec!["diff", "--test-ops=1", "a.json", "b.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }

        assert!(matches!(
            parse_args(&svec(&["diff", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Diff)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "diff"])).unwrap(),
            CliAction::Help(HelpTopic::Diff)
        ));

        for bad in [
            vec!["diff"],
            vec!["diff", "only_one.json"],
            vec!["diff", "a.json", "b.json", "c.json"],
            vec!["diff", "--format=xml", "a.json", "b.json"],
            vec!["diff", "--format=", "a.json", "b.json"],
            vec!["diff", "--max-changes=0", "a.json", "b.json"],
            vec!["diff", "--max-changes=abc", "a.json", "b.json"],
            vec!["diff", "--json", "--format=text", "a.json", "b.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_query_subcommand_flags_and_rejects_conflicts() {
        let q1 = parse_args(&svec(&["query", "package.version", "Cargo.toml"])).unwrap();
        let CliAction::Query {
            expr,
            path,
            from_format,
            format,
            data_format,
            query_opts,
        } = q1
        else {
            panic!("expected Query action");
        };
        assert_eq!(expr, "package.version");
        assert_eq!(path, PathBuf::from("Cargo.toml"));
        assert_eq!(from_format, None);
        assert_eq!(format, QueryOutputFormat::Json);
        assert_eq!(data_format, DataFormatOptions::default());
        assert!(query_opts.is_empty());

        // `-r` acts as `--raw` for `query` (while remaining `--recursive` for convert/shrink/info).
        let q2 = parse_args(&svec(&["query", "-r", "package.version", "Cargo.toml"])).unwrap();
        let CliAction::Query { format, .. } = q2 else {
            panic!("expected Query action");
        };
        assert_eq!(format, QueryOutputFormat::Raw);

        let q3 = parse_args(&svec(&[
            "query",
            "--format=yaml",
            "--sort-keys",
            "--indent=4",
            "server",
            "settings.ini",
        ]))
        .unwrap();
        let CliAction::Query {
            format,
            data_format,
            ..
        } = q3
        else {
            panic!("expected Query action");
        };
        assert_eq!(format, QueryOutputFormat::Yaml);
        assert!(data_format.sort_keys);
        assert_eq!(data_format.indent, Some(4));

        assert!(matches!(
            parse_args(&svec(&["query", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Query)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "query"])).unwrap(),
            CliAction::Help(HelpTopic::Query)
        ));

        let q4 = parse_args(&svec(&["query", "--format=xml", "a", "b.json"])).unwrap();
        assert!(matches!(
            q4,
            CliAction::Query {
                format: QueryOutputFormat::Xml,
                ..
            }
        ));
        let q5 = parse_args(&svec(&["query", "--format=env", "a", "b.json"])).unwrap();
        assert!(matches!(
            q5,
            CliAction::Query {
                format: QueryOutputFormat::Env,
                ..
            }
        ));
        let q_csv = parse_args(&svec(&["query", "--format=csv", "$", "b.json"])).unwrap();
        assert!(matches!(
            q_csv,
            CliAction::Query {
                format: QueryOutputFormat::Csv,
                ..
            }
        ));

        let q6 = parse_args(&svec(&[
            "query",
            "--where",
            "status==200",
            "--where=latency_ms>=50",
            "--select",
            "id,user.name",
            "--select=status",
            "--sort-by",
            "latency_ms",
            "--desc",
            "--offset=1",
            "--limit",
            "5",
            "--count",
            "$",
            "logs.jsonl",
        ]))
        .unwrap();
        let CliAction::Query { query_opts, .. } = q6 else {
            panic!("expected Query action");
        };
        assert_eq!(query_opts.where_clauses.len(), 2);
        assert_eq!(query_opts.select.len(), 3);
        assert!(query_opts.sort_by.is_some());
        assert!(query_opts.desc);
        assert_eq!(query_opts.offset, Some(1));
        assert_eq!(query_opts.limit, Some(5));
        assert!(query_opts.count);

        // --group-by with single positional path defaults <expr> to "$", and supports stdin + --from.
        let q_grp = parse_args(&svec(&[
            "query",
            "metrics.jsonl",
            "--where",
            "ok==true",
            "--group-by",
            "arch",
            "--sum",
            "bytes",
            "--avg=wall_ms",
            "--min",
            "wall_ms",
            "--max=wall_ms",
            "--sort-by",
            "avg",
            "--desc",
            "--limit",
            "3",
            "--format",
            "tsv",
        ]))
        .unwrap();
        let CliAction::Query {
            expr,
            path,
            format,
            query_opts,
            ..
        } = q_grp
        else {
            panic!("expected Query action");
        };
        assert_eq!(expr, "$");
        assert_eq!(path, PathBuf::from("metrics.jsonl"));
        assert_eq!(format, QueryOutputFormat::Tsv);
        assert!(query_opts.group_by.is_some());
        assert!(query_opts.sum.is_some());
        assert!(query_opts.avg.is_some());
        assert!(query_opts.min.is_some());
        assert!(query_opts.max.is_some());

        let q_stdin = parse_args(&svec(&[
            "query",
            "-",
            "--from=jsonl",
            "--group-by",
            "status",
        ]))
        .unwrap();
        assert!(matches!(
            q_stdin,
            CliAction::Query {
                ref expr,
                ref path,
                from_format: Some(Format::Jsonl),
                ..
            } if expr == "$" && path == &PathBuf::from("-")
        ));

        for bad in [
            vec!["query"],
            vec!["query", "only_expr"],
            vec!["query", "a", "b.json", "extra.json"],
            vec!["query", "--format=png", "a", "b.json"],
            vec!["query", "--format=text", "a", "b.json"],
            vec!["query", "--from=png", "$", "b.json"],
            vec!["query", "-r", "--format=json", "a", "b.json"],
            vec!["query", "--raw", "--format=yaml", "a", "b.json"],
            vec!["query", "--json", "--raw", "a", "b.json"],
            vec!["query", "--json", "--format=yaml", "a", "b.json"],
            vec!["query", "--raw=1", "a", "b.json"],
            vec!["query", "--compact", "--indent=2", "a", "b.json"],
            vec!["query", "--desc", "$", "a.json"],
            vec!["query", "--desc=1", "--sort-by", "id", "$", "a.json"],
            vec!["query", "--count=1", "$", "a.json"],
            vec!["query", "--limit=-1", "$", "a.json"],
            vec!["query", "--limit=abc", "$", "a.json"],
            vec!["query", "--offset=-2", "$", "a.json"],
            vec!["query", "--where=status=200", "$", "a.json"],
            vec!["query", "--select=", "$", "a.json"],
            vec!["query", "--sum", "ms", "$", "a.json"],
            vec!["query", "--avg", "ms", "$", "a.json"],
            vec!["query", "--min", "ms", "$", "a.json"],
            vec!["query", "--max", "ms", "$", "a.json"],
            vec!["query", "--group-by", "arch", "--count", "a.json"],
            vec!["query", "--group-by", "arch", "--select", "arch", "a.json"],
            vec!["query", "--group-by", "", "a.json"],
            vec!["query", "--group-by", "a..b", "a.json"],
            vec!["query", "--group-by", "arch"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_validate_subcommand_flags_and_rejects_invalid_invocations() {
        let v1 = parse_args(&svec(&[
            "validate",
            "-r",
            "--from=xml",
            "--schema=rules.schema.yaml",
            "--json",
            "--fail-fast",
            "--quiet",
            "--ext",
            "xml,env",
            "--exclude",
            "build/**",
            "./configs",
        ]))
        .unwrap();
        let CliAction::Validate {
            files,
            from_format,
            schema,
            recursive,
            ext_filter,
            excludes,
            json_output,
            fail_fast,
            quiet,
        } = v1
        else {
            panic!("expected Validate action");
        };
        assert_eq!(files, vec!["./configs"]);
        assert_eq!(from_format, Some(Format::Xml));
        assert_eq!(schema, Some(PathBuf::from("rules.schema.yaml")));
        assert!(recursive);
        assert_eq!(ext_filter, vec!["xml", "env"]);
        assert_eq!(excludes, vec!["build/**"]);
        assert!(json_output);
        assert!(fail_fast);
        assert!(quiet);

        let v2 = parse_args(&svec(&["validate", "-q", ".env"])).unwrap();
        assert!(matches!(
            v2,
            CliAction::Validate {
                quiet: true,
                from_format: None,
                schema: None,
                ..
            }
        ));

        let v_stdin = parse_args(&svec(&[
            "validate",
            "--schema",
            "event.schema.json",
            "--from",
            "yaml",
            "-",
        ]))
        .unwrap();
        assert!(matches!(
            v_stdin,
            CliAction::Validate {
                ref files,
                from_format: Some(Format::Yaml),
                schema: Some(_),
                ..
            } if files == &vec!["-".to_string()]
        ));

        assert!(matches!(
            parse_args(&svec(&["validate", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Validate)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "validate"])).unwrap(),
            CliAction::Help(HelpTopic::Validate)
        ));

        for bad in [
            vec!["validate"],
            vec!["validate", "--from", "png", "a.json"],
            vec!["validate", "--from=unknown", "a.json"],
            vec!["validate", "--from"],
            vec!["validate", "--schema"],
            vec!["validate", "--schema=", "a.json"],
            vec!["validate", "-r", "-"],
            vec!["validate", "-", "-"],
            vec!["validate", "--fail-fast=1", "a.json"],
            vec!["validate", "--quiet=true", "a.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_merge_subcommand_flags_and_rejects_invalid_invocations() {
        let m1 = parse_args(&svec(&[
            "merge",
            "base.yaml",
            "prod.toml",
            ".env",
            "-o",
            "merged.json",
            "--array-strategy=unique",
            "--sort-keys",
            "--indent",
            "4",
        ]))
        .unwrap();
        let CliAction::Merge {
            files,
            from_format,
            target_format,
            out_path,
            array_strategy,
            data_format,
            json_output,
        } = m1
        else {
            panic!("expected Merge action");
        };
        assert_eq!(
            files,
            vec![
                PathBuf::from("base.yaml"),
                PathBuf::from("prod.toml"),
                PathBuf::from(".env")
            ]
        );
        assert_eq!(from_format, None);
        assert_eq!(target_format, None);
        assert_eq!(out_path, Some(PathBuf::from("merged.json")));
        assert_eq!(array_strategy, ArrayMergeStrategy::Unique);
        assert!(data_format.sort_keys);
        assert_eq!(data_format.indent, Some(4));
        assert!(!json_output);

        let m2 = parse_args(&svec(&[
            "merge",
            "--from=json",
            "--to=yaml",
            "--array-strategy",
            "append",
            "--out=out.yaml",
            "--json",
            "--",
            "-base.txt",
            "-over.txt",
        ]))
        .unwrap();
        assert!(matches!(
            m2,
            CliAction::Merge {
                from_format: Some(Format::Json),
                target_format: Some(Format::Yaml),
                array_strategy: ArrayMergeStrategy::Append,
                json_output: true,
                ..
            }
        ));

        assert!(matches!(
            parse_args(&svec(&["merge", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Merge)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "merge"])).unwrap(),
            CliAction::Help(HelpTopic::Merge)
        ));

        for bad in [
            vec!["merge"],
            vec!["merge", "only_one.json"],
            vec!["merge", "--out-dir", "dir", "a.json", "b.json"],
            vec!["merge", "--to", "png", "a.json", "b.json"],
            vec!["merge", "--from", "png", "a.json", "b.json"],
            vec!["merge", "--array-strategy", "bogus", "a.json", "b.json"],
            vec!["merge", "--compact", "--indent=2", "a.json", "b.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_fmt_and_stats_subcommand_flags_and_rejects_conflicts() {
        let f1 = parse_args(&svec(&[
            "fmt",
            "--check",
            "-r",
            "--sort-keys",
            "--indent=4",
            "--exclude",
            "build/**",
            "--json",
            "-q",
            "./configs",
        ]))
        .unwrap();
        let CliAction::Fmt {
            files,
            mode,
            from_format,
            data_format,
            recursive,
            excludes,
            json_output,
            quiet,
            ..
        } = f1
        else {
            panic!("expected Fmt action");
        };
        assert_eq!(files, vec!["./configs"]);
        assert_eq!(mode, FmtMode::Check);
        assert_eq!(from_format, None);
        assert!(data_format.sort_keys);
        assert_eq!(data_format.indent, Some(4));
        assert!(recursive);
        assert_eq!(excludes, vec!["build/**"]);
        assert!(json_output);
        assert!(quiet);

        assert!(matches!(
            parse_args(&svec(&["fmt", "--diff", "a.json"])).unwrap(),
            CliAction::Fmt {
                mode: FmtMode::Diff,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&svec(&["fmt", "--stdout", "--compact", "a.json"])).unwrap(),
            CliAction::Fmt {
                mode: FmtMode::Stdout,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&svec(&["fmt", "-i", "a.json"])).unwrap(),
            CliAction::Fmt {
                mode: FmtMode::InPlace,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&svec(&["fmt", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Fmt)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "fmt"])).unwrap(),
            CliAction::Help(HelpTopic::Fmt)
        ));

        let s1 = parse_args(&svec(&[
            "stats",
            "-r",
            "--from=csv",
            "--json",
            "metrics.txt",
        ]))
        .unwrap();
        assert!(matches!(
            s1,
            CliAction::Stats {
                from_format: Some(Format::Csv),
                recursive: true,
                output_format: StatsOutputFormat::Json,
                out_path: None,
                json_output: true,
                ..
            }
        ));
        let s2 = parse_args(&svec(&["stats", "--format=md", "-o", "report.md", "-"])).unwrap();
        assert!(matches!(
            s2,
            CliAction::Stats {
                output_format: StatsOutputFormat::Markdown,
                out_path: Some(ref p),
                ..
            } if p == Path::new("report.md")
        ));
        assert!(matches!(
            parse_args(&svec(&["stats", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Stats)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "stats"])).unwrap(),
            CliAction::Help(HelpTopic::Stats)
        ));

        for bad in [
            vec!["fmt"],
            vec!["fmt", "--stdout", "a.json", "b.json"],
            vec!["fmt", "--stdout", "-r", "./dir"],
            vec!["fmt", "--stdout", "--check", "a.json"],
            vec!["fmt", "--stdout", "-i", "a.json"],
            vec!["fmt", "-i", "--check", "a.json"],
            vec!["fmt", "--write", "--diff", "a.json"],
            vec!["fmt", "--from", "png", "a.json"],
            vec!["fmt", "--compact", "--indent=2", "a.json"],
            vec!["fmt", "--check=1", "a.json"],
            vec!["stats"],
            vec!["stats", "--from", "png", "a.json"],
            vec!["stats", "--format=xml", "a.json"],
            vec!["stats", "--json", "--format=csv", "a.json"],
            vec!["stats", "--out-dir", "out", "a.json"],
            vec!["stats", "-", "-"],
            vec!["stats", "-r", "-"],
            vec!["schema"],
            vec!["schema", "a.json", "b.json"],
            vec!["schema", "--out-dir", "out", "a.json"],
            vec!["schema", "--format=xml", "a.json"],
            vec!["schema", "--json", "--format=yaml", "a.json"],
            vec!["schema", "--strict=1", "a.json"],
            vec!["schema", "--no-formats=true", "a.json"],
            vec!["schema", "--title=", "a.json"],
            vec!["schema", "--from", "png", "a.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }

        let sc = parse_args(&svec(&[
            "schema",
            "--title",
            "Events",
            "--strict",
            "--no-formats",
            "--format=yaml",
            "--from",
            "csv",
            "--compact",
            "-o",
            "events.schema.yaml",
            "-",
        ]))
        .unwrap();
        assert!(matches!(
            sc,
            CliAction::Schema {
                ref path,
                from_format: Some(Format::Csv),
                title: Some(ref t),
                strict: true,
                detect_formats: false,
                output_format: SchemaOutputFormat::Yaml,
                out_path: Some(_),
                ..
            } if path == Path::new("-") && t == "Events"
        ));
        assert!(matches!(
            parse_args(&svec(&["schema", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Schema)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "schema"])).unwrap(),
            CliAction::Help(HelpTopic::Schema)
        ));
    }

    #[test]
    fn parses_flatten_and_unflatten_subcommand_flags_and_rejects_conflicts() {
        let fl = parse_args(&svec(&[
            "flatten",
            "--delimiter=_",
            "--preserve-empty",
            "--from",
            "yaml",
            "--format=env",
            "--sort-keys",
            "-o",
            "out.env",
            "-",
        ]))
        .unwrap();
        assert!(matches!(
            fl,
            CliAction::Flatten {
                ref path,
                ref delimiter,
                preserve_empty: true,
                from_format: Some(Format::Yaml),
                target_format: Some(Format::Env),
                out_path: Some(_),
                ..
            } if path == Path::new("-") && delimiter == "_"
        ));

        let uf = parse_args(&svec(&[
            "unflatten",
            "--delimiter",
            "/",
            "--no-arrays",
            "--from=csv",
            "--to",
            "yaml",
            "--compact",
            "flat.csv",
        ]))
        .unwrap();
        assert!(matches!(
            uf,
            CliAction::Unflatten {
                ref path,
                ref delimiter,
                no_arrays: true,
                from_format: Some(Format::Csv),
                target_format: Some(Format::Yaml),
                ..
            } if path == Path::new("flat.csv") && delimiter == "/"
        ));

        assert!(matches!(
            parse_args(&svec(&["flatten", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Flatten)
        ));
        assert!(matches!(
            parse_args(&svec(&["unflatten", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Unflatten)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "flatten"])).unwrap(),
            CliAction::Help(HelpTopic::Flatten)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "unflatten"])).unwrap(),
            CliAction::Help(HelpTopic::Unflatten)
        ));

        for bad in [
            vec!["flatten"],
            vec!["flatten", "a.json", "b.json"],
            vec!["flatten", "--delimiter", "", "a.json"],
            vec!["flatten", "--delimiter=", "a.json"],
            vec!["flatten", "--no-arrays", "a.json"],
            vec!["flatten", "--preserve-empty=1", "a.json"],
            vec!["flatten", "--out-dir", "out", "a.json"],
            vec!["flatten", "--format=xml", "a.json"],
            vec!["flatten", "--to", "png", "a.json"],
            vec!["flatten", "--to", "yaml", "--format", "toml", "a.json"],
            vec!["flatten", "--json", "--format=csv", "a.json"],
            vec!["unflatten"],
            vec!["unflatten", "a.json", "b.json"],
            vec!["unflatten", "--delimiter", "", "a.json"],
            vec!["unflatten", "--preserve-empty", "a.json"],
            vec!["unflatten", "--no-arrays=true", "a.json"],
            vec!["unflatten", "--out-dir", "out", "a.json"],
            vec!["unflatten", "--to", "png", "a.json"],
            vec!["unflatten", "--to", "yaml", "--format", "json", "a.json"],
            vec!["unflatten", "--json", "--format=yaml", "a.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_patch_subcommand_flags_and_rejects_conflicts() {
        let p1 = parse_args(&svec(&[
            "patch",
            "--from=yaml",
            "--to",
            "json",
            "--compact",
            "--sort-keys",
            "-o",
            "out.json",
            "-",
            "changes.json",
        ]))
        .unwrap();
        assert!(matches!(
            p1,
            CliAction::Patch {
                ref doc_path,
                ref patch_path,
                from_format: Some(Format::Yaml),
                target_format: Some(Format::Json),
                out_path: Some(_),
                mode: PatchMode::Emit,
                ..
            } if doc_path == Path::new("-") && patch_path == Path::new("changes.json")
        ));

        let p2 = parse_args(&svec(&["patch", "--in-place", "Cargo.toml", "bump.yaml"])).unwrap();
        assert!(matches!(
            p2,
            CliAction::Patch {
                mode: PatchMode::InPlace,
                ..
            }
        ));

        let p3 = parse_args(&svec(&["patch", "--check", "--json", "doc.json", "p.json"])).unwrap();
        assert!(matches!(
            p3,
            CliAction::Patch {
                mode: PatchMode::Check,
                json_output: true,
                ..
            }
        ));

        assert!(matches!(
            parse_args(&svec(&["patch", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Patch)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "patch"])).unwrap(),
            CliAction::Help(HelpTopic::Patch)
        ));

        for bad in [
            vec!["patch"],
            vec!["patch", "only_doc.json"],
            vec!["patch", "a.json", "b.json", "extra.json"],
            vec!["patch", "-", "-"],
            vec!["patch", "--in-place", "-", "p.json"],
            vec!["patch", "--in-place", "--check", "a.json", "p.json"],
            vec!["patch", "--in-place", "-o", "out.json", "a.json", "p.json"],
            vec!["patch", "--check", "-o", "out.json", "a.json", "p.json"],
            vec!["patch", "--out-dir", "out", "a.json", "p.json"],
            vec!["patch", "--to", "png", "a.json", "p.json"],
            vec![
                "patch", "--to", "yaml", "--format", "toml", "a.json", "p.json",
            ],
            vec!["patch", "--json", "--format=yaml", "a.json", "p.json"],
            vec!["patch", "--from", "png", "a.json", "p.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn parses_redact_subcommand_flags_and_rejects_conflicts() {
        let r1 = parse_args(&svec(&[
            "redact",
            "--default-secrets",
            "--keys=email,phone",
            "--key-contains",
            "pass",
            "--paths",
            "db.password,/auth/token",
            "--replacement=***",
            "--keep-prefix",
            "4",
            "--report",
            "--fail-if-found",
            "--from=yaml",
            "-t",
            "json",
            "--pretty",
            "--sort-keys",
            "--output",
            "safe.json",
            "--json",
            "-",
        ]))
        .unwrap();
        let CliAction::Redact {
            path,
            rules,
            from_format,
            target_format,
            out_path,
            report,
            fail_if_found,
            json_output,
            ..
        } = r1
        else {
            panic!("expected Redact action");
        };
        assert_eq!(path, PathBuf::from("-"));
        assert!(rules.default_secrets);
        assert_eq!(rules.keys, vec!["email", "phone"]);
        assert_eq!(rules.key_contains, vec!["pass"]);
        assert_eq!(rules.paths.len(), 2);
        assert_eq!(rules.replacement, "***");
        assert_eq!(rules.keep_prefix, Some(4));
        assert_eq!(from_format, Some(Format::Yaml));
        assert_eq!(target_format, Some(Format::Json));
        assert_eq!(out_path, Some(PathBuf::from("safe.json")));
        assert!(report);
        assert!(fail_if_found);
        assert!(json_output);

        // --presets alias works identically to --default-secrets.
        let r2 = parse_args(&svec(&["redact", "--presets", ".env"])).unwrap();
        assert!(matches!(
            r2,
            CliAction::Redact {
                ref rules,
                ..
            } if rules.default_secrets
        ));

        assert!(matches!(
            parse_args(&svec(&["redact", "--help"])).unwrap(),
            CliAction::Help(HelpTopic::Redact)
        ));
        assert!(matches!(
            parse_args(&svec(&["help", "redact"])).unwrap(),
            CliAction::Help(HelpTopic::Redact)
        ));

        for bad in [
            vec!["redact"],
            vec!["redact", "a.json", "b.json"],
            vec!["redact", "--pretty", "--compact", "a.json"],
            vec!["redact", "--keep-prefix=-1", "a.json"],
            vec!["redact", "--keep-prefix=abc", "a.json"],
            vec!["redact", "--keys=", "a.json"],
            vec!["redact", "--key-contains=", "a.json"],
            vec!["redact", "--paths=", "a.json"],
            vec!["redact", "--paths", "$", "a.json"],
            vec!["redact", "--report=1", "a.json"],
            vec!["redact", "--fail-if-found=true", "a.json"],
            vec!["redact", "--presets=1", "a.json"],
            vec!["redact", "--default-secrets=1", "a.json"],
            vec!["redact", "--out-dir", "out", "a.json"],
            vec!["redact", "-t", "png", "a.json"],
            vec!["redact", "--to", "yaml", "--format", "toml", "a.json"],
            vec!["redact", "--json", "--format=yaml", "a.json"],
        ] {
            assert!(
                parse_args(&svec(&bad)).is_err(),
                "expected error for {bad:?}"
            );
        }
    }
}
