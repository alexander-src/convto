/// Target shell for generating tab-completion scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    PowerShell,
}

impl Shell {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            "powershell" | "pwsh" => Some(Self::PowerShell),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::PowerShell => "powershell",
        }
    }
}

const SUBCOMMANDS: &str = "convert to shrink optimize diff query merge patch redact flatten unflatten fmt stats schema validate info probe targets formats doctor install uninstall completions man help";
const HELP_TOPICS: &str =
    "convert shrink diff query merge patch redact flatten unflatten fmt stats schema validate info targets formats doctor install completions man";
const DESKTOPS: &str = "auto dolphin nautilus nemo thunar all";
const SHELLS: &str = "bash zsh fish powershell";
const PROFILES: &str = "discord discord-nitro email web thumbnail";
const PRESETS: &str = "fast medium slow discord discord-nitro email web thumbnail";
const INDENTS: &str = "1 2 3 4 6 8";
const OUTPUT_FORMATS: &str =
    "text json md markdown patch merge-patch yaml toml jsonl csv tsv ini env xml raw";
const DATA_FORMATS: &str = "json jsonl ndjson yaml yml toml ini env dotenv xml csv tsv";
const ARRAY_STRATEGIES: &str = "replace append unique";
const ALL_FORMATS: &str = "png jpg webp avif heic jxl gif bmp tiff ico svg tga psd qoi ppm mp3 wav flac ogg opus m4a aac wma aiff mka mp4 mkv webm mov avi flv wmv mpg 3gp pdf txt md html docx odt epub rtf json jsonl ndjson yaml toml ini env dotenv xml csv tsv zip tar tar.gz tar.zst tar.xz tar.bz2 7z rar";
const GLOBAL_FLAGS: &str = "-h --help -V --version -n --notify -f --overwrite --force -o --out --output --out-dir -r --recursive --raw --ext --exclude --from --schema --array-strategy --delimiter --preserve-empty --no-arrays --keys --key-contains --paths --presets --default-secrets --replacement --keep-prefix --report --fail-if-found --pretty --check --diff --stdout --write --fail-fast --quiet -q --quality --resize --max-dim --fps --audio-bitrate --strip-metadata --strip --keep-metadata --compact --sort-keys --indent --format --patch --merge-patch --rfc7396 --test-ops --max-changes --where --group-by --sum --avg --stddev --median --min --max --count-distinct --distinct --unique --distinct-by --select --sort-by --desc --limit --offset --count --title --strict --no-formats -j --jobs --delete-source --dry-run --summary --manifest --json -s --target-size --size -p --percent --lossless --profile -t --to --hevc --preset --no-two-pass -i --in-place --gui --desktop --all-menus --bin";

/// Generate a self-contained tab-completion script for `bash`, `zsh`, `fish`, or `powershell`.
pub fn generate_completions(shell: Shell) -> String {
    match shell {
        Shell::Bash => generate_bash(),
        Shell::Zsh => generate_zsh(),
        Shell::Fish => generate_fish(),
        Shell::PowerShell => generate_powershell(),
    }
}

fn generate_bash() -> String {
    format!(
        r#"# Bash completion for convto
# Load with: eval "$(convto completions bash)"

_convto_completions() {{
    local cur prev words cword
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev=""
    if [[ ${{COMP_CWORD}} -gt 0 ]]; then
        prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    fi

    local subcommands="{SUBCOMMANDS}"
    local formats="{ALL_FORMATS}"
    local desktops="{DESKTOPS}"
    local shells="{SHELLS}"
    local profiles="{PROFILES}"
    local presets="{PRESETS}"
    local help_topics="{HELP_TOPICS}"
    local all_flags="{GLOBAL_FLAGS}"

    case "${{prev}}" in
        -o|--out-dir)
            COMPREPLY=( $(compgen -d -- "${{cur}}") )
            return 0
            ;;
        --bin|--manifest|--out|--output|--schema)
            COMPREPLY=( $(compgen -f -- "${{cur}}") )
            return 0
            ;;
        -t|--to)
            COMPREPLY=( $(compgen -W "${{formats}}" -- "${{cur}}") )
            return 0
            ;;
        --profile)
            COMPREPLY=( $(compgen -W "${{profiles}}" -- "${{cur}}") )
            return 0
            ;;
        --preset)
            COMPREPLY=( $(compgen -W "${{presets}}" -- "${{cur}}") )
            return 0
            ;;
        --desktop)
            COMPREPLY=( $(compgen -W "${{desktops}}" -- "${{cur}}") )
            return 0
            ;;
        --ext)
            COMPREPLY=( $(compgen -W "${{formats}}" -- "${{cur}}") )
            return 0
            ;;
        --indent)
            COMPREPLY=( $(compgen -W "{INDENTS}" -- "${{cur}}") )
            return 0
            ;;
        --format)
            COMPREPLY=( $(compgen -W "{OUTPUT_FORMATS}" -- "${{cur}}") )
            return 0
            ;;
        --from)
            COMPREPLY=( $(compgen -W "{DATA_FORMATS}" -- "${{cur}}") )
            return 0
            ;;
        --array-strategy)
            COMPREPLY=( $(compgen -W "{ARRAY_STRATEGIES}" -- "${{cur}}") )
            return 0
            ;;
        -q|--quality|-j|--jobs|-s|--target-size|--size|-p|--percent|--max-dim|--resize|--fps|--audio-bitrate|--exclude|--max-changes|--where|--group-by|--sum|--avg|--stddev|--median|--min|--max|--count-distinct|--distinct-by|--select|--sort-by|--limit|--offset|--title|--delimiter|--keys|--key-contains|--paths|--replacement|--keep-prefix)
            return 0
            ;;
    esac

    # Identify first positional command word (ignoring leading flags).
    local cmd=""
    local i=1
    while [[ $i -lt ${{COMP_CWORD}} ]]; do
        local w="${{COMP_WORDS[$i]}}"
        case "${{w}}" in
            -o|--out|--output|--out-dir|-q|--quality|-j|--jobs|-s|--target-size|--size|-p|--percent|--profile|-t|--to|--max-dim|--resize|--fps|--audio-bitrate|--indent|--format|--from|--schema|--array-strategy|--delimiter|--keys|--key-contains|--paths|--replacement|--keep-prefix|--max-changes|--where|--group-by|--sum|--avg|--stddev|--median|--min|--max|--count-distinct|--distinct-by|--select|--sort-by|--limit|--offset|--title|--preset|--desktop|--bin|--ext|--exclude|--manifest)
                ((i+=2))
                continue
                ;;
            -*)
                ((i+=1))
                continue
                ;;
            *)
                cmd="${{w}}"
                break
                ;;
        esac
    done

    if [[ "${{cur}}" == -* ]]; then
        COMPREPLY=( $(compgen -W "${{all_flags}}" -- "${{cur}}") )
        return 0
    fi

    if [[ -z "${{cmd}}" ]]; then
        COMPREPLY=( $(compgen -W "${{subcommands}} ${{formats}}" -- "${{cur}}") )
        return 0
    fi

    case "${{cmd}}" in
        to|convert)
            if [[ "${{prev}}" == "to" || "${{prev}}" == "convert" ]]; then
                COMPREPLY=( $(compgen -W "${{formats}}" -- "${{cur}}") )
            else
                COMPREPLY=( $(compgen -f -- "${{cur}}") )
            fi
            ;;
        completions)
            COMPREPLY=( $(compgen -W "${{shells}}" -- "${{cur}}") )
            ;;
        help)
            COMPREPLY=( $(compgen -W "${{help_topics}}" -- "${{cur}}") )
            ;;
        formats|doctor|install|uninstall|man)
            COMPREPLY=( $(compgen -W "${{all_flags}}" -- "${{cur}}") )
            ;;
        *)
            COMPREPLY=( $(compgen -f -- "${{cur}}") )
            ;;
    esac
}}

complete -o default -F _convto_completions convto
"#
    )
}

fn generate_zsh() -> String {
    format!(
        r#"#compdef convto
# Zsh completion for convto
# Save to a directory in $fpath as _convto, or load with: eval "$(convto completions zsh)"

_convto() {{
    local -a subcommands formats desktops shells profiles presets help_topics
    subcommands=(
        'convert:Convert files to a target format'
        'to:Convert files to a target format'
        'shrink:Shrink and optimize media or PDF files'
        'optimize:Alias for shrink'
        'diff:Semantically diff two structured data files'
        'query:Extract values by path from structured data files'
        'merge:Deep-merge two or more structured data files'
        'patch:Apply an RFC 6902 JSON Patch or RFC 7396 Merge Patch to structured data'
        'redact:Redact secrets and sensitive fields across structured data'
        'flatten:Flatten nested structured data into delimited key-value pairs'
        'unflatten:Reconstruct nested objects and arrays from flat delimited pairs'
        'fmt:Canonically format or check structured data files'
        'stats:Compute schema and numeric summaries for structured data files'
        'schema:Infer a Draft 2020-12 JSON Schema from structured data'
        'validate:Validate syntax and structure of structured data files'
        'info:Inspect file format, dimensions, and targets'
        'probe:Alias for info'
        'targets:List valid conversion targets for a file'
        'formats:List supported format families and targets'
        'doctor:Check installed external backends and GUI support'
        'install:Install right-click file manager integrations'
        'uninstall:Remove right-click file manager integrations'
        'completions:Generate shell completion script'
        'man:Print Unix man(1) roff manual page'
        'help:Show help for a command'
    )
    formats=({ALL_FORMATS})
    desktops=({DESKTOPS})
    shells=({SHELLS})
    profiles=({PROFILES})
    presets=({PRESETS})
    help_topics=({HELP_TOPICS})

    _arguments -s -S \
        '(-h --help)'{{-h,--help}}'[Show help message]' \
        '(-V --version)'{{-V,--version}}'[Print version]' \
        '(-n --notify)'{{-n,--notify}}'[Send desktop notification on completion]' \
        '(-f --overwrite)'{{-f,--overwrite}}'[Overwrite existing destination files]' \
        '--force[Force re-encoding or keep output when not smaller]' \
        '(-o --out-dir)'{{-o,--out-dir}}'[Output directory]:directory:_files -/' \
        '(--out --output)'{{--out,--output}}'[Write output to file]:file:_files' \
        '(-r --recursive)'{{-r,--recursive}}'[Recursively process directory inputs]' \
        '*--ext[Filter files by extension (comma-separated or repeatable)]:extensions:->formats' \
        '*--exclude[Exclude files or directories matching glob]:glob:' \
        '(-q --quality)'{{-q,--quality}}'[Quality level 1-100]:quality:(60 75 80 82 85 90 95)' \
        '(-j --jobs)'{{-j,--jobs}}'[Parallel worker threads (1-128)]:jobs:(1 2 4 8)' \
        '--delete-source[Delete source file after conversion]' \
        '--dry-run[Preview planned operations without modifying files]' \
        '--summary[Print aggregate batch summary]' \
        '--manifest[Write deterministic JSON batch manifest]:manifest:_files' \
        '--json[Print machine-readable JSON output]' \
        '(-s --target-size --size)'{{-s,--target-size,--size}}'[Target byte ceiling (e.g. 10MB, 500KB)]:size:' \
        '(-p --percent)'{{-p,--percent}}'[Target percentage of original size (1-99)]:percent:(25 50 75)' \
        '--lossless[Lossless metadata strip and recompression only]' \
        '--profile[Named shrink profile]:profile:->profiles' \
        '(-t --to)'{{-t,--to}}'[Target output format]:format:->formats' \
        '--hevc[Use H.265/HEVC for MP4/MKV video shrinking]' \
        '(--resize --max-dim)'{{--resize,--max-dim}}'[Cap longest dimension in pixels (>= 32)]:pixels:(640 854 1280 1920 2160)' \
        '--fps[Set target frame rate for video/GIF (0.1-240)]:fps:(12 15 24 30 60)' \
        '--audio-bitrate[Set audio bitrate for media conversions]:bitrate:(96k 128k 192k 256k 320k 1M)' \
        '--preset[Video encoder speed or shrink profile]:preset:->presets' \
        '--no-two-pass[Use single-pass video bitrate encoding]' \
        '--keep-metadata[Keep media metadata]' \
        '(--strip --strip-metadata)'{{--strip,--strip-metadata}}'[Strip media metadata]' \
        '(--compact --indent)--compact[Emit compact single-line structured data]' \
        '--sort-keys[Recursively sort object keys and derived CSV/TSV headers]' \
        '(--compact --indent)--indent[Indentation spaces for JSON/YAML (1-8)]:spaces:(1 2 3 4 6 8)' \
        '--raw[Print unquoted scalar output for query]' \
        '--format[Output format for diff, query, schema, stats, flatten, or unflatten]:format:(text json md markdown yaml toml jsonl csv tsv ini env xml raw)' \
        '--from[Force structured data parser format for query, flatten, unflatten, validate, merge, fmt, stats, or schema]:format:({DATA_FORMATS})' \
        '--schema[Validate against a Draft 2020-12 JSON Schema file]:schema:_files' \
        '--array-strategy[How to merge arrays in merge]:strategy:({ARRAY_STRATEGIES})' \
        '--delimiter[Path delimiter for flatten and unflatten (default .)]:delimiter:' \
        '--preserve-empty[Keep empty objects and arrays in flatten]' \
        '--no-arrays[Treat numeric segments as object keys in unflatten]' \
        '*--keys[Case-insensitive exact key names to redact]:keys:' \
        '*--key-contains[Case-insensitive key substrings to redact]:substrings:' \
        '*--paths[Explicit dot or JSON-Pointer paths to redact]:paths:' \
        '--default-secrets[Enable built-in secret key and value-prefix detectors in redact]' \
        '--presets[Alias for --default-secrets in redact]' \
        '--replacement[Replacement text for redacted values]:text:' \
        '--keep-prefix[Keep first N chars of non-empty strings before replacement]:count:(2 4 6 8)' \
        '--report[Print only redacted paths and count without leaking secrets]' \
        '--fail-if-found[Exit 1 when one or more secrets are redacted]' \
        '(--compact)--pretty[Pretty-print structured data output]' \
        '--check[Check canonical formatting without modifying files]' \
        '--diff[Print unified diff without modifying files in fmt]' \
        '--stdout[Print single formatted file to stdout in fmt]' \
        '--write[Write canonical formatting atomically in place]' \
        '--fail-fast[Stop validating after the first invalid file]' \
        '--quiet[Suppress normal validation or formatting output]' \
        '--patch[Emit an RFC 6902 JSON Patch document in diff]' \
        '--merge-patch[Emit or apply an RFC 7396 JSON Merge Patch (alias --rfc7396)]' \
        '--rfc7396[Alias for --merge-patch]' \
        '--test-ops[Emit guarding RFC 6902 test ops before replace/remove in diff --patch]' \
        '--max-changes[Cap displayed diff changes while reporting total count]:count:(10 25 50 100)' \
        '*--where[Filter array elements in query (AND-combined; == != < <= > >= ~= ~*= ^= $=)]:expr:' \
        '--group-by[Group array elements by dotted field path in query]:field:' \
        '--sum[Kahan-compensated numeric sum per group in query (requires --group-by)]:field:' \
        '--avg[Kahan-compensated numeric mean per group in query (requires --group-by)]:field:' \
        '--stddev[Sample numeric standard deviation per group in query (requires --group-by)]:field:' \
        '--median[Exact numeric median per group in query (requires --group-by)]:field:' \
        '--min[Exact numeric minimum per group in query (requires --group-by)]:field:' \
        '--max[Exact numeric maximum per group in query (requires --group-by)]:field:' \
        '--count-distinct[Count distinct non-null values per group in query (requires --group-by)]:field:' \
        '--distinct[Deduplicate array elements preserving first-seen order in query (alias --unique)]' \
        '--unique[Alias for --distinct in query]' \
        '--distinct-by[Deduplicate array rows by dotted field path in query]:field:' \
        '*--select[Project selected top-level or dotted fields in query]:fields:' \
        '--sort-by[Stable-sort array elements by dotted field path in query]:field:' \
        '--desc[Sort descending in query (requires --sort-by)]' \
        '--limit[Keep at most N array elements in query]:count:(10 25 50 100)' \
        '--offset[Skip first N array elements in query]:count:(0 10 25 50)' \
        '--count[Emit integer count of matched elements in query]' \
        '--title[Set top-level JSON Schema title in schema]:title:' \
        '--strict[Add additionalProperties: false to object schemas in schema]' \
        '--no-formats[Disable string format hint inference in schema]' \
        '(-i --in-place)'{{-i,--in-place}}'[Replace original file atomically in-place]' \
        '--gui[Launch interactive Shrink & Optimize dialog]' \
        '--desktop[Desktop file manager target]:desktop:->desktops' \
        '--all-menus[Install menus even for missing backends]' \
        '--bin[Custom convto binary path for desktop menus]:binary:_files' \
        '1:command or format:->first' \
        '*::args:->rest'

    case "$state" in
        first)
            _describe -t subcommands 'convto command' subcommands
            _describe -t formats 'target format' formats
            ;;
        formats)
            _describe -t formats 'format' formats
            ;;
        profiles)
            _describe -t profiles 'shrink profile' profiles
            ;;
        presets)
            _describe -t presets 'encoder speed or profile' presets
            ;;
        desktops)
            _describe -t desktops 'desktop target' desktops
            ;;
        rest)
            case "$words[1]" in
                to|convert)
                    if (( CURRENT == 2 )); then
                        _describe -t formats 'target format' formats
                    else
                        _files
                    fi
                    ;;
                completions)
                    _describe -t shells 'shell' shells
                    ;;
                help)
                    _describe -t help_topics 'help topic' help_topics
                    ;;
                *)
                    _files
                    ;;
            esac
            ;;
    esac
}}

compdef _convto convto
"#
    )
}

fn generate_fish() -> String {
    format!(
        r#"# Fish completion for convto
# Load with: convto completions fish | source

set -l __convto_subcommands {SUBCOMMANDS}
set -l __convto_formats {ALL_FORMATS}
set -l __convto_desktops {DESKTOPS}
set -l __convto_shells {SHELLS}
set -l __convto_profiles {PROFILES}
set -l __convto_presets {PRESETS}
set -l __convto_help_topics {HELP_TOPICS}

# Subcommands and direct format targets when no subcommand has been chosen yet.
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "convert to" -d "Convert files to a target format"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "shrink optimize" -d "Shrink and optimize media or PDF files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "diff" -d "Semantically diff two structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "query" -d "Extract values by path from structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "merge" -d "Deep-merge two or more structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "patch" -d "Apply an RFC 6902 JSON Patch or RFC 7396 Merge Patch to structured data"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "redact" -d "Redact secrets and sensitive fields across structured data"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "flatten" -d "Flatten nested structured data into delimited key-value pairs"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "unflatten" -d "Reconstruct nested objects and arrays from flat delimited pairs"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "fmt" -d "Canonically format or check structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "stats" -d "Compute schema and numeric summaries for structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "schema" -d "Infer a Draft 2020-12 JSON Schema from structured data"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "validate" -d "Validate syntax and structure of structured data files"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "info probe" -d "Inspect file format, dimensions, and targets"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "targets" -d "List valid conversion targets for a file"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "formats" -d "List supported format families and targets"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "doctor" -d "Check installed backends and GUI support"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "install" -d "Install right-click file manager menus"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "uninstall" -d "Remove right-click file manager menus"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "completions" -d "Generate shell completion script"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "man" -d "Print Unix man(1) roff manual page"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "help" -d "Show help for a command"
complete -c convto -n "not __fish_seen_subcommand_from $__convto_subcommands $__convto_formats" -a "$__convto_formats" -d "Target format"

# Subcommand positional completions.
complete -c convto -n "__fish_seen_subcommand_from to convert" -a "$__convto_formats" -d "Target format"
complete -c convto -n "__fish_seen_subcommand_from completions" -f -a "$__convto_shells" -d "Shell"
complete -c convto -n "__fish_seen_subcommand_from help" -f -a "$__convto_help_topics" -d "Help topic"

# Common and convert flags.
complete -c convto -s h -l help -d "Show help message"
complete -c convto -s V -l version -d "Print version"
complete -c convto -s n -l notify -d "Send desktop notification on completion"
complete -c convto -s f -l overwrite -d "Overwrite existing destination files"
complete -c convto -l force -d "Force re-encoding or keep output when not smaller"
complete -c convto -s o -l out-dir -r -a "(__fish_complete_directories)" -d "Output directory"
complete -c convto -l out -r -F -d "Output file path for merge"
complete -c convto -s r -l recursive -d "Recursively process directory inputs"
complete -c convto -l ext -r -a "$__convto_formats" -d "Filter files by extension"
complete -c convto -l exclude -r -d "Exclude files or directories matching glob"
complete -c convto -s q -l quality -r -d "Quality level (1-100)"
complete -c convto -s j -l jobs -r -d "Parallel worker threads (1-128)"
complete -c convto -l delete-source -d "Delete source file after conversion"
complete -c convto -l dry-run -d "Preview planned operations without modifying files"
complete -c convto -l summary -d "Print aggregate batch summary"
complete -c convto -l manifest -r -F -d "Write deterministic JSON batch manifest"
complete -c convto -l json -d "Print machine-readable JSON output"

# Shrink flags.
complete -c convto -s s -l target-size -r -d "Target byte ceiling (e.g. 10MB, 500KB)"
complete -c convto -l size -r -d "Alias for --target-size"
complete -c convto -s p -l percent -r -d "Target percentage of original size (1-99)"
complete -c convto -l lossless -d "Lossless metadata strip and recompression only"
complete -c convto -l profile -r -f -a "$__convto_profiles" -d "Named shrink profile"
complete -c convto -l to -r -f -a "$__convto_formats" -d "Change output format while shrinking"
complete -c convto -l hevc -d "Use H.265/HEVC for MP4/MKV video shrinking"
complete -c convto -l max-dim -r -d "Cap longest image edge or video resolution"
complete -c convto -l resize -r -d "Cap longest image/video dimension or GIF width"
complete -c convto -l fps -r -a "12 15 24 30 60" -d "Set target frame rate for video/GIF"
complete -c convto -l audio-bitrate -r -a "96k 128k 192k 256k 320k 1M" -d "Set audio bitrate for media conversions"
complete -c convto -l preset -r -f -a "$__convto_presets" -d "Video encoder speed or shrink profile"
complete -c convto -l no-two-pass -d "Use single-pass video bitrate encoding"
complete -c convto -l keep-metadata -d "Keep EXIF/GPS/media metadata"
complete -c convto -l strip -d "Strip media metadata"
complete -c convto -l strip-metadata -d "Strip EXIF/GPS/media metadata"
complete -c convto -l compact -d "Emit compact single-line structured data"
complete -c convto -l sort-keys -d "Recursively sort object keys and derived CSV/TSV headers"
complete -c convto -l indent -r -f -a "{INDENTS}" -d "Indentation spaces for JSON/YAML (1-8)"
complete -c convto -l raw -d "Print unquoted scalar output for query"
complete -c convto -l format -r -f -a "{OUTPUT_FORMATS}" -d "Output format for diff or query"
complete -c convto -l from -r -f -a "{DATA_FORMATS}" -d "Force structured data parser format for validate or merge"
complete -c convto -l schema -r -F -d "Validate against a Draft 2020-12 JSON Schema file"
complete -c convto -l array-strategy -r -f -a "{ARRAY_STRATEGIES}" -d "How to merge arrays in merge"
complete -c convto -l delimiter -r -d "Path delimiter for flatten and unflatten (default .)"
complete -c convto -l preserve-empty -d "Keep empty objects and arrays in flatten"
complete -c convto -l no-arrays -d "Treat numeric segments as object keys in unflatten"
complete -c convto -l output -r -F -d "Output file path (alias for --out)"
complete -c convto -l keys -r -d "Case-insensitive exact key names to redact"
complete -c convto -l key-contains -r -d "Case-insensitive key substrings to redact"
complete -c convto -l paths -r -d "Explicit dot or JSON-Pointer paths to redact"
complete -c convto -l default-secrets -d "Enable built-in secret detectors in redact"
complete -c convto -l presets -d "Alias for --default-secrets in redact"
complete -c convto -l replacement -r -d "Replacement text for redacted values"
complete -c convto -l keep-prefix -r -d "Keep first N chars before replacement in redact"
complete -c convto -l report -d "Print only redacted paths and count in redact"
complete -c convto -l fail-if-found -d "Exit 1 when secrets are redacted"
complete -c convto -l pretty -d "Pretty-print structured data output"
complete -c convto -l check -d "Check canonical formatting without modifying files"
complete -c convto -l diff -d "Print unified diff without modifying files in fmt"
complete -c convto -l stdout -d "Print single formatted file to stdout in fmt"
complete -c convto -l write -d "Write canonical formatting atomically in place"
complete -c convto -l fail-fast -d "Stop validating after the first invalid file"
complete -c convto -l quiet -d "Suppress normal validation or formatting output"
complete -c convto -l patch -d "Emit an RFC 6902 JSON Patch document in diff"
complete -c convto -l merge-patch -d "Emit or apply an RFC 7396 JSON Merge Patch (alias --rfc7396)"
complete -c convto -l rfc7396 -d "Alias for --merge-patch"
complete -c convto -l test-ops -d "Emit guarding RFC 6902 test ops before replace/remove in diff --patch"
complete -c convto -l max-changes -r -d "Cap displayed diff changes while reporting total count"
complete -c convto -l where -r -d "Filter array elements in query (repeatable, AND-combined)"
complete -c convto -l group-by -r -d "Group array elements by dotted field path in query"
complete -c convto -l sum -r -d "Kahan-compensated numeric sum per group in query"
complete -c convto -l avg -r -d "Kahan-compensated numeric mean per group in query"
complete -c convto -l stddev -r -d "Sample numeric standard deviation per group in query"
complete -c convto -l median -r -d "Exact numeric median per group in query"
complete -c convto -l min -r -d "Exact numeric minimum per group in query"
complete -c convto -l max -r -d "Exact numeric maximum per group in query"
complete -c convto -l count-distinct -r -d "Count distinct non-null values per group in query"
complete -c convto -l distinct -d "Deduplicate array elements preserving first-seen order in query"
complete -c convto -l unique -d "Alias for --distinct in query"
complete -c convto -l distinct-by -r -d "Deduplicate array rows by dotted field path in query"
complete -c convto -l select -r -d "Project selected top-level or dotted fields in query"
complete -c convto -l sort-by -r -d "Stable-sort array elements by dotted field path in query"
complete -c convto -l desc -d "Sort descending in query (requires --sort-by)"
complete -c convto -l limit -r -d "Keep at most N array elements in query"
complete -c convto -l offset -r -d "Skip first N array elements in query"
complete -c convto -l count -d "Emit integer count of matched elements in query"
complete -c convto -l title -r -d "Set top-level JSON Schema title in schema"
complete -c convto -l strict -d "Add additionalProperties: false to object schemas in schema"
complete -c convto -l no-formats -d "Disable string format hint inference in schema"
complete -c convto -s i -l in-place -d "Replace original file in-place"
complete -c convto -l gui -d "Launch interactive Shrink & Optimize dialog"

# Install/uninstall flags.
complete -c convto -l desktop -r -f -a "$__convto_desktops" -d "Desktop file manager target"
complete -c convto -l all-menus -d "Install menus even for missing backends"
complete -c convto -l bin -r -F -d "Custom convto binary path for desktop menus"
"#
    )
}

fn generate_powershell() -> String {
    format!(
        r#"# PowerShell completion for convto
# Load with: convto completions powershell | Out-String | Invoke-Expression

Register-ArgumentCompleter -Native -CommandName convto -ScriptBlock {{
    param($wordToComplete, $commandAst, $cursorPosition)

    $subcommands = "{SUBCOMMANDS}".Split(' ')
    $formats = "{ALL_FORMATS}".Split(' ')
    $desktops = "{DESKTOPS}".Split(' ')
    $shells = "{SHELLS}".Split(' ')
    $profiles = "{PROFILES}".Split(' ')
    $presets = "{PRESETS}".Split(' ')
    $indents = "{INDENTS}".Split(' ')
    $outputFormats = "{OUTPUT_FORMATS}".Split(' ')
    $dataFormats = "{DATA_FORMATS}".Split(' ')
    $arrayStrategies = "{ARRAY_STRATEGIES}".Split(' ')
    $helpTopics = "{HELP_TOPICS}".Split(' ')
    $allFlags = "{GLOBAL_FLAGS}".Split(' ')
    $valueFlags = @(
        '-o', '--out', '--output', '--out-dir', '-q', '--quality', '-j', '--jobs',
        '-s', '--target-size', '--size', '-p', '--percent',
        '--profile', '-t', '--to', '--max-dim', '--resize', '--fps',
        '--audio-bitrate', '--indent', '--format', '--from', '--schema', '--array-strategy', '--delimiter',
        '--keys', '--key-contains', '--paths', '--replacement', '--keep-prefix', '--max-changes',
        '--where', '--group-by', '--sum', '--avg', '--stddev', '--median', '--min', '--max', '--count-distinct', '--distinct-by', '--select', '--sort-by', '--limit', '--offset', '--title',
        '--preset', '--desktop', '--bin', '--ext', '--exclude', '--manifest'
    )

    $elements = $commandAst.CommandElements
    $tokens = @()
    for ($i = 1; $i -lt $elements.Count; $i++) {{
        $tokens += $elements[$i].Extent.Text
    }}

    $prev = ''
    if ($wordToComplete -eq '') {{
        if ($tokens.Count -gt 0) {{
            $prev = $tokens[$tokens.Count - 1]
        }}
    }} elseif ($tokens.Count -gt 1) {{
        $prev = $tokens[$tokens.Count - 2]
    }}

    $candidates = $null
    switch ($prev) {{
        '--to' {{ $candidates = $formats }}
        '--ext' {{ $candidates = $formats }}
        '--profile' {{ $candidates = $profiles }}
        '--preset' {{ $candidates = $presets }}
        '--desktop' {{ $candidates = $desktops }}
        '--indent' {{ $candidates = $indents }}
        '--format' {{ $candidates = $outputFormats }}
        '--from' {{ $candidates = $dataFormats }}
        '--array-strategy' {{ $candidates = $arrayStrategies }}
    }}

    if ($null -eq $candidates) {{
        if ($wordToComplete.StartsWith('-')) {{
            $candidates = $allFlags
        }} else {{
            $cmd = ''
            $i = 0
            $limit = if ($wordToComplete -eq '') {{ $tokens.Count }} else {{ $tokens.Count - 1 }}
            while ($i -lt $limit) {{
                $w = $tokens[$i]
                if ($valueFlags -contains $w) {{
                    $i += 2
                    continue
                }}
                if ($w.StartsWith('-')) {{
                    $i += 1
                    continue
                }}
                $cmd = $w
                break
            }}

            if ($cmd -eq '') {{
                $candidates = $subcommands + $formats
            }} elseif (($cmd -eq 'to' -or $cmd -eq 'convert') -and ($prev -eq 'to' -or $prev -eq 'convert')) {{
                $candidates = $formats
            }} elseif ($cmd -eq 'completions') {{
                $candidates = $shells
            }} elseif ($cmd -eq 'help') {{
                $candidates = $helpTopics
            }}
        }}
    }}

    if ($null -ne $candidates) {{
        $candidates | Where-Object {{ $_ -like "$wordToComplete*" }} | ForEach-Object {{
            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
        }}
    }}
}}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shell_names_case_insensitively() {
        assert_eq!(Shell::parse("bash"), Some(Shell::Bash));
        assert_eq!(Shell::parse("BASH"), Some(Shell::Bash));
        assert_eq!(Shell::parse(" zsh "), Some(Shell::Zsh));
        assert_eq!(Shell::parse("Fish"), Some(Shell::Fish));
        assert_eq!(Shell::parse("powershell"), Some(Shell::PowerShell));
        assert_eq!(Shell::parse("PowerShell"), Some(Shell::PowerShell));
        assert_eq!(Shell::parse("pwsh"), Some(Shell::PowerShell));
        assert_eq!(Shell::parse("cmd"), None);
        assert_eq!(Shell::parse(""), None);
    }

    #[test]
    fn generates_completions_with_all_subcommands_flags_and_profiles() {
        let common_tokens = [
            "convert",
            "to",
            "shrink",
            "optimize",
            "diff",
            "query",
            "merge",
            "patch",
            "redact",
            "flatten",
            "unflatten",
            "fmt",
            "stats",
            "schema",
            "validate",
            "info",
            "probe",
            "targets",
            "formats",
            "doctor",
            "install",
            "uninstall",
            "completions",
            "man",
            "powershell",
            "discord",
            "discord-nitro",
            "email",
            "web",
            "thumbnail",
            "dolphin",
            "nautilus",
            "nemo",
            "thunar",
            "webp",
            "jsonl",
            "ndjson",
            "ini",
            "env",
            "dotenv",
            "xml",
            "tar.zst",
        ];
        let flag_names = [
            "recursive",
            "ext",
            "exclude",
            "from",
            "schema",
            "out",
            "array-strategy",
            "delimiter",
            "preserve-empty",
            "no-arrays",
            "keys",
            "key-contains",
            "paths",
            "default-secrets",
            "presets",
            "replacement",
            "keep-prefix",
            "report",
            "fail-if-found",
            "pretty",
            "output",
            "check",
            "diff",
            "stdout",
            "write",
            "fail-fast",
            "quiet",
            "summary",
            "manifest",
            "profile",
            "preset",
            "json",
            "dry-run",
            "jobs",
            "target-size",
            "max-dim",
            "resize",
            "fps",
            "audio-bitrate",
            "strip-metadata",
            "compact",
            "sort-keys",
            "indent",
            "raw",
            "format",
            "patch",
            "merge-patch",
            "rfc7396",
            "test-ops",
            "max-changes",
            "where",
            "group-by",
            "sum",
            "avg",
            "stddev",
            "median",
            "min",
            "max",
            "count-distinct",
            "distinct",
            "unique",
            "distinct-by",
            "select",
            "sort-by",
            "desc",
            "limit",
            "offset",
            "count",
            "title",
            "strict",
            "no-formats",
            "lossless",
            "in-place",
            "desktop",
        ];

        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            let script = generate_completions(shell);
            assert!(!script.is_empty(), "empty script for {}", shell.as_str());
            for token in common_tokens {
                assert!(
                    script.contains(token),
                    "{} completion missing token '{token}'",
                    shell.as_str()
                );
            }
            for flag in flag_names {
                let needle = match shell {
                    Shell::Bash | Shell::Zsh | Shell::PowerShell => format!("--{flag}"),
                    Shell::Fish => format!("-l {flag}"),
                };
                assert!(
                    script.contains(&needle),
                    "{} completion missing flag '{needle}'",
                    shell.as_str()
                );
            }
        }
        let ps = generate_completions(Shell::PowerShell);
        assert!(ps.contains("Register-ArgumentCompleter -Native -CommandName convto"));
        assert!(ps.contains("CompletionResult"));
    }

    #[cfg(unix)]
    #[test]
    fn bash_completion_script_passes_bash_syntax_check() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let Ok(mut child) = Command::new("bash")
            .arg("-n")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        else {
            return;
        };
        let script = generate_completions(Shell::Bash);
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.as_bytes()).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "bash -n failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
