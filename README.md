# convto

`convto` provides a right-click context menu (**Convert to...** and **Shrink**) under most Linux file managers, as well as a quick and versatile command line (~1.4 MB zero-dependency safe Rust binary, `#![forbid(unsafe_code)]`, MSRV Rust 1.80). It handles most common media files, PDFs, compressed archives, office documents and many formats of structured data. Resulting files are atomically created next to, but never clobber, the input file. All common structured data (`json`, `jsonl`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`) can also be queried, compared, patched, scrubbed, re-formatted and checked against a schema internally in pure Rust.

![demo](assets/demo.png)

## Commands

| Command | Purpose |
| --- | --- |
| `convto <target> <files...>` | Convert images, GIFs, audio, video, PDFs, structured data, archives, or documents (`-r`, `-j`, `--resize`, `--fps`, `--strip-metadata`, `--dry-run`, `--manifest`). |
| `convto shrink <files...>` | Size-optimize media and PDFs by target size, percentage, quality, or profile (`discord`, `discord-nitro`, `email`, `web`, `thumbnail`), or open the GTK4/Libadwaita `--gui` dialog. |
| `convto info` / `probe` | Pure-Rust header inspector for images/EXIF, audio/MP4, PDF, archives (ZIP/TAR/GZIP/Zstd/XZ/Bzip2), Wasm, Parquet, SQLite 3, ELF/Mach-O/PE binaries, fonts, and structured data. |
| `convto query <expr> <file>` | Filter (`--where`), group/aggregate (`--group-by`, `--sum`, `--avg`, `--stddev`, `--median`, `--min`, `--max`, `--count-distinct`), deduplicate (`--distinct`, `--distinct-by`), project (`--select`), sort, and slice across all 9 structured formats or stdin. |
| `convto diff <a> <b>` | Semantic structural diff across any pair of structured data files (including cross-format), with optional RFC 6902 `--patch` or RFC 7396 `--merge-patch` output. |
| `convto merge <base> <over>...` | Deep-merge multiple structured data files left-to-right across formats (`--array-strategy replace\|append\|unique`). |
| `convto patch <doc> <patch>` | Transactionally apply RFC 6902 JSON Patch or RFC 7396 JSON Merge Patch (`--merge-patch`) across all 9 structured formats (`--check`, `--in-place`). |
| `convto redact <file>` | Redact secret keys, value prefixes (`--default-secrets`), or JSON pointers with `--fail-if-found` CI exit codes. |
| `convto flatten` / `unflatten` | Convert between nested structured data and flat delimited key-value pairs (`.env`, CSV, INI). |
| `convto fmt <files...>` | Canonically format structured files in place or gate CI with `--check` / `--diff`. |
| `convto stats <files\|->` | Summarize record counts, nesting depth, inferred column types, and numeric `min`/`max`/`mean`/`median` (`text\|json\|md\|csv`, `-o`/`--out`). |
| `convto schema` / `validate` | Infer or enforce Draft 2020-12 JSON Schemas across all 9 structured data formats or stdin. |
| `convto install` / `uninstall` | Manage right-click menus for KDE Dolphin, GNOME Nautilus, Cinnamon Nemo, and XFCE Thunar. |
| `convto completions` / `man` | Generate shell completions (`bash`, `zsh`, `fish`, `powershell`) or the `convto(1)` manpage. |

## Supported formats

| Family | Inputs | Targets | Backend |
| --- | --- | --- | --- |
| Images | `png`, `jpg`, `webp`, `avif`, `heic`, `jxl`, `bmp`, `tiff`, `ico`, `svg`, `tga`, `psd`, `qoi`, `ppm` | `png`, `jpg`, `webp`, `avif`, `jxl`, `gif`, `ico`, `tiff`, `bmp`, `pdf` | `magick` / `convert`, `rsvg-convert`, `jpegoptim` |
| GIF | `gif` | `mp4`, `webm`, `webp`, `png`, `jpg`, `avif` | `ffmpeg`, `magick` |
| Audio | `mp3`, `wav`, `flac`, `ogg`, `opus`, `m4a`, `aac`, `wma`, `aiff`, `mka` | `mp3`, `wav`, `flac`, `ogg`, `opus`, `m4a` | `ffmpeg` |
| Video | `mp4`, `mkv`, `webm`, `mov`, `avi`, `flv`, `wmv`, `mpg`, `3gp` | `mp4`, `mkv`, `webm`, `mov`, `gif`, `mp3`, `wav`, `opus` | `ffmpeg` |
| PDF | `pdf` | `png`, `jpg`, `webp`, `txt` | `pdftoppm` (or `magick` / `convert`), `pdftotext` |
| Data | `json`, `jsonl`, `ndjson`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv` | `json`, `jsonl`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv` | Built-in |
| Archives | `zip`, `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `7z`, `rar` | `zip`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `tar`, `7z` | `tar`, `bsdtar`, `zip`, `unzip`, `7z`, `unrar`, `zstd` |
| Documents | `md`, `html`, `docx`, `odt`, `epub`, `rtf`, `txt` | `pdf`, `html`, `md`, `docx`, `odt`, `txt` | `pandoc`, `libreoffice` |

## Install

Build from source (Rust 1.80+) and install desktop right-click menus:

```bash
cargo build --release --locked
install -Dm755 target/release/convto ~/.local/bin/convto
convto install
```

Prebuilt release archives (each bundling `convto` and `convto.1`) are published for Linux (`x86_64` GNU/musl, `aarch64`), macOS (`aarch64`, `x86_64`), and Windows (`x86_64`).

Supported file managers (auto-detected by `convto install`, or pass `--desktop dolphin|nautilus|nemo|thunar|all`):

- KDE Dolphin (Plasma 6 and 5): `~/.local/share/kio/servicemenus/convto-*.desktop` (auto-runs `kbuildsycoca6`).
- GNOME Files (Nautilus): `~/.local/share/nautilus-python/extensions/convto_nautilus.py` (requires `python-nautilus` / `nautilus-python`; covers all 8 format groups including documents and normalizes extension aliases; restart Nautilus with `nautilus -q`).
- Cinnamon Nemo: `~/.local/share/nemo/actions/convto-*.nemo_action`.
- XFCE Thunar: managed `<!-- convto-managed -->` entries in `~/.config/Thunar/uca.xml`.

Remove all generated menus at any time without affecting your other custom actions:

```bash
convto uninstall
```

Enable shell completions or read the manual page:

```bash
# Bash
eval "$(convto completions bash)"

# Zsh
eval "$(convto completions zsh)"

# Fish
convto completions fish | source

# PowerShell
convto completions powershell | Out-String | Invoke-Expression

# View manual page
convto man | man -l -
```

## CLI usage

```bash
# Convert images, media, PDFs, structured data, or archives
convto png photo.webp
convto webp *.png -q 85 --resize 1600 --strip-metadata
convto mp4 reaction.gif --fps 24
convto mp3 podcast.wav --audio-bitrate 192k --strip-metadata
convto png slides.pdf
convto yaml config.json
convto --sort-keys --indent 4 json events.jsonl
convto --compact --sort-keys json config.yaml
convto jsonl metrics.csv
convto json settings.ini
convto json .env
convto yaml catalog.xml
convto tar.zst backup.zip

# Recursively convert a directory tree with exclusions, summary, and JSON manifest
convto -r --ext png,jpg --exclude 'build/**' --exclude '*.tmp.png' -j 4 \
  --out-dir photos/converted --summary --manifest report.json webp photos/

# Shrink by target size, percentage, quality, or named profile
convto shrink clip.mp4 --profile=discord
convto shrink photo.png --profile=web --max-dim=1280 --to=webp
convto shrink report.pdf --target-size=2MB
convto shrink photo.jpg --percent=45
convto shrink photo.jpg --lossless
convto shrink --gui photo.png clip.mp4

# Inspect files (dimensions, EXIF, audio/MP4/PDF/data/ZIP/TAR/GZIP/Zstd/XZ/Bzip2/Wasm/Parquet/SQLite/ELF/Mach-O/PE/font headers)
convto info photo.jpg voice.wav clip.mp4 deck.pdf events.jsonl archive.tar app.wasm data.zst data.xz data.bz2 table.parquet app.sqlite3 ./convto
convto probe -r --exclude 'build/**' --json photos/

# Semantic structural diff across structured data formats (exit 0 equal, 1 diff, 2 error)
convto diff config.yaml config.json
convto diff --format json --max-changes 25 a.toml b.json
convto diff --patch --test-ops old.yaml new.toml -o changes.patch.json
convto patch old.yaml changes.patch.json --to toml
convto diff --merge-patch old.yaml new.toml -o overlay.merge.json
convto patch --merge-patch old.yaml overlay.merge.json --to toml

# Query, filter, group/aggregate, project, sort, slice, and count values across structured data formats or stdin (-)
convto query -r package.version Cargo.toml
convto query 'items[*].name' data.json
convto query '$' logs.jsonl --where status==200 --where latency_ms>=50 --sort-by latency_ms --desc --limit 10
convto query metrics.jsonl --where ok==true --group-by arch --avg wall_ms --median wall_ms --min wall_ms --max wall_ms --sort-by avg
convto query events.jsonl --sort-by ts --desc --distinct-by user.id --limit 10
convto query 'items[*].tag' catalog.yaml --distinct --count
convto query metrics.csv --group-by region --sum revenue --format csv --sort-by sum --desc
cat events.jsonl | convto query - --from jsonl --group-by status --sort-by count --desc
convto query '$' users.csv --where user.role!=guest --select id,user.name,status
convto query '$' events.jsonl --where path^=/api --where host~*=PROD --where file$=.json --count
convto query -r 'catalog.book[0].@id' catalog.xml
convto query -r DATABASE_URL .env

# Deep-merge structured data overlays across formats (to stdout or atomic -o/--out file)
convto merge base.yaml prod.toml local.env -o merged.json
convto merge --array-strategy unique --sort-keys --to yaml base.json extra.json

# Apply RFC 6902 JSON Patch or RFC 7396 JSON Merge Patch across structured formats atomically (exit 0 ok, 1 test failed, 2 error)
convto patch config.yaml changes.json -o config.patched.yaml
convto patch --merge-patch config.yaml overlay.json -o config.patched.yaml
convto patch --in-place Cargo.toml bump.yaml
convto patch --check settings.json guard.patch.json
cat config.yaml | convto patch --from yaml --to json - changes.json

# Redact secrets and sensitive fields across structured formats or stdin (-)
convto redact .env
convto redact --default-secrets --keep-prefix 4 config.yaml -o config.safe.yaml
convto redact --keys email --paths db.password,/auth/token users.json
convto redact --default-secrets --report --json --fail-if-found secrets.toml

# Flatten nested documents into delimited key-value pairs and reconstruct with unflatten
convto flatten --delimiter _ --format env config.yaml
convto flatten --format csv --sort-keys config.json -o flat.csv
convto flatten --preserve-empty config.json | convto unflatten -
convto unflatten --no-arrays flat_ids.json -o nested.yaml

# Canonically format structured data files in place or gate CI with --check / --diff
convto fmt --sort-keys config.json settings.yaml catalog.xml
convto fmt --check -r --exclude 'build/**' ./configs
convto fmt --diff --indent 4 config.json

# Summarize schema, types, null/unique counts, and numeric stats (text, json, md, csv, or stdin '-')
convto stats metrics.csv events.jsonl
convto stats --format csv metrics.csv -o stats.csv
cat payload.json | convto stats --format md -

# Infer a Draft 2020-12 JSON Schema from any structured data file or stdin (-)
convto schema --title Users --strict users.jsonl -o users.schema.json
convto schema --format yaml --no-formats metrics.csv
cat payload.json | convto schema --title Event -

# Validate syntax and enforce Draft 2020-12 JSON Schemas across files or stdin (-) (exit 0 valid, 1 invalid, 2 error)
convto validate config.json settings.yaml .env catalog.xml
convto validate --schema users.schema.json users.yaml
convto validate -r --schema config.schema.yaml --json ./configs
cat payload.yaml | convto validate --schema event.schema.json --from yaml -
convto validate --from xml --fail-fast --quiet payload.txt

# Pass -- before filenames starting with -, or inspect per-command help
convto jpg -- -leading-dash.png
convto shrink --help

# Inspect targets and installed backends
convto targets photo.webp
convto doctor
```

Useful convert flags: `--out-dir <dir>`, `-r`/`--recursive`, `--ext <exts>`, `--exclude <glob>`, `--overwrite`, `--force` (re-encode same format), `--delete-source`, `--quality <1-100>`, `--resize <px>` (`--max-dim`), `--fps <rate>`, `--audio-bitrate <rate>`, `--strip-metadata` (`--strip`), `--keep-metadata`, `--compact`, `--sort-keys`, `--indent <1-8>`, `-j`/`--jobs <1-128>`, `--dry-run` (side-effect free; does not create `--out-dir`), `--summary`, `--manifest <file>`, `--notify`, `--json`.

Useful shrink flags: `--target-size <size>`, `--percent <1-99>`, `--quality <1-100>`, `--lossless`, `--profile discord|discord-nitro|email|web|thumbnail`, `--to <fmt>`, `--hevc`, `--max-dim <px>`, `--preset fast|medium|slow|<profile>`, `--no-two-pass`, `--keep-metadata`, `--in-place`, `-r`/`--recursive`, `--ext <exts>`, `--exclude <glob>`, `--summary`, `--manifest <file>`, `--gui`, `--json`.

Value-taking long options accept both `--flag value` and `--flag=value`, while boolean flags reject `=value`. `--json` works across convert, shrink, `fmt`, `stats`, `validate`, `info`, `targets`, `formats`, and `doctor` (with `--format json` on `diff` and `query`) for scripting, and batch `--json` output includes `"source"` on both successes and per-file error records.

## Limitations

- Media, PDF, archive, and document conversions shell out to system tools (`magick`, `ffmpeg`, `pdftoppm`, `tar`/`7z`, `pandoc`/`libreoffice`). Run `convto doctor` to see what is installed on your machine.
- In KDE Dolphin, KIO service menus filter by MIME family rather than hiding the current file's own format inside the submenu (so `PNG (.png)` still appears when right-clicking a `.png`, and `convto` skips it unless `--force` is passed). Nautilus's Python extension hides the active format (including aliases such as `.jpeg` and `.yml`) dynamically.
- The built-in YAML parser covers standard block/flow mappings, sequences, and literal/folded block scalars; it does not implement anchors/aliases (`&a`/`*a`), multi-document streams, or custom tags.
- Pure-Rust PDF page counting scans uncompressed `/Type /Page` markers with a `/Type /Pages` `/Count` fallback for compressed object streams; encrypted PDFs or files larger than 16 MB report version only.
- The CLI works on Linux, macOS, and Windows; desktop right-click menu installation targets Linux file managers (Dolphin, Nautilus, Nemo, Thunar).

## License

MIT. See [LICENSE](LICENSE).
