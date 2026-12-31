/// Generate a Unix `man(1)` roff manual page for `convto`.
pub fn generate_manpage(version: &str) -> String {
    format!(
        r#".TH CONVTO 1 "" "convto {version}" "User Commands"
.SH NAME
convto \- file format converter, size\-budget shrinker, and binary file inspector
.SH SYNOPSIS
.B convto
[\fIOPTIONS\fR] \fITARGET\fR [\fB\-\-\fR] \fIFILE\fR...
.br
.B convto
[\fIOPTIONS\fR] \fBto\fR \fITARGET\fR [\fB\-\-\fR] \fIFILE\fR...
.br
.B convto shrink
[\fISHRINK OPTIONS\fR] [\fB\-\-\fR] \fIFILE\fR...
.br
.B convto diff
[\fB\-\-format\fR \fBtext\fR|\fBjson\fR|\fBpatch\fR|\fBmerge\-patch\fR] [\fB\-\-patch\fR|\fB\-\-merge\-patch\fR] [\fB\-\-test\-ops\fR] [\fB\-\-max\-changes\fR \fIN\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-o\fR|\fB\-\-out\fR \fIPATH\fR] [\fB\-\-\fR] \fIFILE_A\fR \fIFILE_B\fR
.br
.B convto query
[\fB\-\-where\fR \fIPRED\fR]... [\fB\-\-group\-by\fR \fIFIELD\fR [\fB\-\-sum\fR \fIF\fR] [\fB\-\-avg\fR \fIF\fR] [\fB\-\-stddev\fR \fIF\fR] [\fB\-\-median\fR \fIF\fR] [\fB\-\-min\fR \fIF\fR] [\fB\-\-max\fR \fIF\fR] [\fB\-\-count\-distinct\fR \fIF\fR]] [\fB\-\-distinct\fR|\fB\-\-distinct\-by\fR \fIFIELD\fR] [\fB\-\-select\fR \fIFIELDS\fR] [\fB\-\-sort\-by\fR \fIFIELD\fR] [\fB\-\-desc\fR] [\fB\-\-offset\fR \fIN\fR] [\fB\-\-limit\fR \fIN\fR] [\fB\-\-count\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-r\fR|\fB\-\-raw\fR] [\fB\-\-format\fR \fBjson\fR|\fByaml\fR|\fBtoml\fR|\fBjsonl\fR|\fBcsv\fR|\fBtsv\fR|\fBenv\fR|\fBxml\fR|\fBraw\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-\-\fR] [\fIEXPR\fR] \fIFILE\fR|\fB\-\fR
.br
.B convto merge
[\fB\-\-array\-strategy\fR \fBreplace\fR|\fBappend\fR|\fBunique\fR] [\fB\-\-to\fR \fIFMT\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-o\fR|\fB\-\-out\fR \fIPATH\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-\-\fR] \fIBASE\fR \fIOVERLAY\fR...
.br
.B convto patch
[\fB\-\-merge\-patch\fR] [\fB\-\-check\fR|\fB\-i\fR|\fB\-\-in\-place\fR|\fB\-o\fR|\fB\-\-out\fR \fIPATH\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-to\fR|\fB\-\-format\fR \fIFMT\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-\-json\fR] [\fB\-\-\fR] \fIDOC\fR|\fB\-\fR \fIPATCH\fR
.br
.B convto redact
[\fB\-\-default\-secrets\fR|\fB\-\-presets\fR] [\fB\-\-keys\fR \fILIST\fR] [\fB\-\-key\-contains\fR \fILIST\fR] [\fB\-\-paths\fR \fILIST\fR] [\fB\-\-replacement\fR \fISTR\fR] [\fB\-\-keep\-prefix\fR \fIN\fR] [\fB\-\-report\fR] [\fB\-\-fail\-if\-found\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-t\fR|\fB\-\-to\fR \fIFMT\fR] [\fB\-o\fR|\fB\-\-output\fR \fIPATH\fR] [\fB\-\-pretty\fR|\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-json\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR
.br
.B convto flatten
[\fB\-\-delimiter\fR \fISTR\fR] [\fB\-\-preserve\-empty\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-to\fR|\fB\-\-format\fR \fIFMT\fR] [\fB\-o\fR|\fB\-\-out\fR \fIPATH\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR
.br
.B convto unflatten
[\fB\-\-delimiter\fR \fISTR\fR] [\fB\-\-no\-arrays\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-to\fR|\fB\-\-format\fR \fIFMT\fR] [\fB\-o\fR|\fB\-\-out\fR \fIPATH\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR
.br
.B convto fmt
[\fB\-i\fR|\fB\-\-in\-place\fR|\fB\-\-write\fR|\fB\-\-check\fR|\fB\-\-diff\fR|\fB\-\-stdout\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-compact\fR] [\fB\-\-sort\-keys\fR] [\fB\-\-indent\fR \fIN\fR] [\fB\-r\fR] [\fB\-\-ext\fR \fIEXTS\fR] [\fB\-\-exclude\fR \fIGLOB\fR] [\fB\-\-json\fR] [\fB\-q\fR|\fB\-\-quiet\fR] [\fB\-\-\fR] \fIPATH\fR...
.br
.B convto stats
[\fB\-r\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-format\fR \fBtext\fR|\fBjson\fR|\fBmd\fR|\fBcsv\fR] [\fB\-o\fR|\fB\-\-out\fR \fIFILE\fR] [\fB\-\-ext\fR \fIEXTS\fR] [\fB\-\-exclude\fR \fIGLOB\fR] [\fB\-\-json\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR...
.br
.B convto schema
[\fB\-\-title\fR \fITITLE\fR] [\fB\-\-strict\fR] [\fB\-\-no\-formats\fR] [\fB\-\-format\fR \fBjson\fR|\fByaml\fR|\fBtoml\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-compact\fR] [\fB\-o\fR|\fB\-\-out\fR \fIFILE\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR
.br
.B convto validate
[\fB\-\-schema\fR \fIFILE\fR] [\fB\-r\fR] [\fB\-\-from\fR \fIFMT\fR] [\fB\-\-ext\fR \fIEXTS\fR] [\fB\-\-exclude\fR \fIGLOB\fR] [\fB\-\-json\fR] [\fB\-\-fail\-fast\fR] [\fB\-\-quiet\fR] [\fB\-\-\fR] \fIPATH\fR|\fB\-\fR...
.br
.B convto info
[\fB\-\-json\fR] [\fB\-r\fR] [\fB\-\-ext\fR \fIEXTS\fR] [\fB\-\-exclude\fR \fIGLOB\fR] [\fB\-\-\fR] \fIFILE\fR...
.br
.B convto targets
[\fB\-\-json\fR] \fIFILE\fR
.br
.B convto formats
[\fB\-\-json\fR]
.br
.B convto doctor
[\fB\-\-json\fR]
.br
.B convto completions
\fBbash\fR|\fBzsh\fR|\fBfish\fR|\fBpowershell\fR
.br
.B convto man
.br
.B convto install
[\fB\-\-desktop\fR \fITARGET\fR] [\fB\-\-all\-menus\fR] [\fB\-\-bin\fR \fIPATH\fR]
.br
.B convto uninstall
[\fB\-\-desktop\fR \fITARGET\fR]
.SH DESCRIPTION
.B convto
converts, optimizes, and inspects images, audio, video, GIFs, PDFs, documents,
archives, and structured data files (JSON, JSONL/NDJSON, YAML, TOML, INI, ENV,
XML, CSV, TSV) from the command line or Linux file manager context menus (Dolphin,
Nautilus, Nemo, Thunar).
Structured data conversions and header inspection run natively in Rust with zero
external crate dependencies; media, image, PDF, document, and archive conversions
delegate to installed system backends such as ImageMagick, FFmpeg, Ghostscript,
Pandoc, LibreOffice, and standard archive tools.
.SH SUBCOMMANDS
.TP
.BR to ", " convert " \fITARGET\fR \fIFILE\fR..."
Convert one or more files (or directories when \fB\-r\fR is set) to \fITARGET\fR.
The \fBto\fR keyword may be omitted when \fITARGET\fR is a format name.
.TP
.BR shrink ", " optimize " \fIFILE\fR..."
Shrink images, GIFs, audio, video, or PDFs under a byte budget (\fB\-s\fR),
percentage of original size (\fB\-p\fR), named profile (\fB\-\-profile\fR),
perceptual quality level (\fB\-q\fR), or lossless metadata strip (\fB\-\-lossless\fR).
.TP
.B diff \fIFILE_A\fR \fIFILE_B\fR
Semantically compare two structured data files (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR,
\fByaml\fR, \fBtoml\fR, \fBini\fR, \fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR),
including cross\-format pairs. Ignores key ordering and formatting, reporting
\fBadded\fR, \fBremoved\fR, \fBchanged\fR, and \fBtype_changed\fR paths such as
\fB$.server.port\fR or \fB$.items[2].name\fR.
.TP
.B query [\fIEXPR\fR] \fIFILE\fR|\fB\-\fR
Extract, filter, group and aggregate, sort, slice, project, or count values
from any structured data file (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR, \fByaml\fR,
\fBtoml\fR, \fBini\fR, \fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR) or
standard input (\fB\-\fR). Supports dotted keys (\fBpackage.version\fR,
\fB$.server.port\fR), XML attributes (\fBcatalog.book[0].@id\fR), quoted bracket
keys (\fB$["weird.key"]\fR), array indices including negative indices
(\fBitems[0].name\fR, \fBitems[\-1]\fR), wildcard projections
(\fBitems[*].name\fR), and composable pipeline stages (\fB\-\-where\fR,
\fB\-\-group\-by\fR with \fB\-\-sum\fR/\fB\-\-avg\fR/\fB\-\-median\fR/\fB\-\-min\fR/\fB\-\-max\fR,
\fB\-\-distinct\fR/\fB\-\-distinct\-by\fR,
\fB\-\-sort\-by\fR, \fB\-\-desc\fR, \fB\-\-offset\fR, \fB\-\-limit\fR,
\fB\-\-select\fR, and \fB\-\-count\fR). When \fB\-\-group\-by\fR is set,
\fIEXPR\fR may be omitted and defaults to \fB$\fR.
.TP
.B merge \fIBASE\fR \fIOVERLAY\fR...
Deep\-merge two or more structured data files across any of the 9 built\-in data
formats (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR, \fByaml\fR, \fBtoml\fR, \fBini\fR,
\fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR). Nested objects merge recursively
left\-to\-right with overlay keys winning, while arrays follow
\fB\-\-array\-strategy\fR (\fBreplace\fR, \fBappend\fR, or \fBunique\fR).
Writes atomically to \fB\-o\fR/\fB\-\-out\fR or prints to standard output.
.TP
.B patch \fIDOC\fR|\fB\-\fR \fIPATCH\fR
Transactionally apply an RFC 6902 JSON Patch (\fBadd\fR, \fBremove\fR,
\fBreplace\fR, \fBmove\fR, \fBcopy\fR, \fBtest\fR) with RFC 6901 JSON Pointers
(\fB~1\fR to \fB/\fR, \fB~0\fR to \fB~\fR, \fB\-\fR array append), or an
RFC 7396 JSON Merge Patch (\fB\-\-merge\-patch\fR / \fB\-\-rfc7396\fR, where
\fBnull\fR deletes object keys and arrays replace wholesale), to any of
the 9 structured data formats or standard input (\fB\-\fR). Accepts JSON, YAML,
or TOML (\fB[[ops]]\fR/\fB[[patch]]\fR/\fB[[items]]\fR for RFC 6902; a plain
table for RFC 7396) patch files. Writes to
stdout, atomically to \fB\-o\fR/\fB\-\-out\fR, atomically replaces \fIDOC\fR
with \fB\-i\fR/\fB\-\-in\-place\fR, or verifies without writing via
\fB\-\-check\fR. Exits \fB1\fR on \fBtest\fR failure (leaving output untouched)
and \fB2\fR on malformed patches, invalid pointers, or missing targets.
.TP
.B redact \fIPATH\fR|\fB\-\fR
Redact secrets and sensitive fields across any of the 9 structured data formats
(\fBjson\fR, \fBjsonl\fR/\fBndjson\fR, \fByaml\fR, \fBtoml\fR, \fBini\fR,
\fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR) or standard input (\fB\-\fR).
Matches exact keys (\fB\-\-keys\fR), key substrings (\fB\-\-key\-contains\fR),
explicit dot or JSON\-Pointer paths (\fB\-\-paths\fR), or built\-in secret key
and value\-prefix presets (\fB\-\-default\-secrets\fR / \fB\-\-presets\fR,
enabled automatically when no explicit selector is passed). Supports
\fB\-\-replacement\fR, UTF\-8 safe \fB\-\-keep\-prefix\fR, zero\-leak
\fB\-\-report\fR, and CI leak scanning via \fB\-\-fail\-if\-found\fR (exit 1
when secrets are found).
.TP
.B flatten \fIPATH\fR|\fB\-\fR
Flatten a nested structured data file (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR,
\fByaml\fR, \fBtoml\fR, \fBini\fR, \fBenv\fR, \fBxml\fR, \fBcsv\fR, or
\fBtsv\fR) or standard input (\fB\-\fR) into a single flat key\-value object
using deterministic delimited paths (for example \fBserver.ports.0\fR and
\fBdb.host\fR). Emits \fBjson\fR (default), \fByaml\fR, \fBtoml\fR, \fBenv\fR,
\fBini\fR, or \fBkey,value\fR rows for \fBcsv\fR/\fBtsv\fR to stdout or
atomically to \fB\-o\fR/\fB\-\-out\fR.
.TP
.B unflatten \fIPATH\fR|\fB\-\fR
Reconstruct nested objects and arrays from flat delimited key\-value pairs (or
\fBkey,value\fR CSV/TSV rows) read from a file or standard input (\fB\-\fR).
Enforces structural conflict checks and a maximum array index guard
(\fB10000\fR; pass \fB\-\-no\-arrays\fR to treat numeric segments as object
keys).
.TP
.B fmt \fIPATH\fR...
Canonically format structured data files (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR,
\fByaml\fR, \fBtoml\fR, \fBini\fR, \fBenv\fR, \fBxml\fR, \fBcsv\fR, or
\fBtsv\fR). Writes changed files atomically in place by default (skipping
unchanged files to preserve mtime), checks formatting as a read\-only CI gate
with \fB\-\-check\fR, previews unified line diffs with \fB\-\-diff\fR, or
streams a single formatted file to standard output with \fB\-\-stdout\fR.
.TP
.B stats \fIPATH\fR|\fB\-\fR...
Compute schema and numeric summaries across structured data files or standard
input (\fB\-\fR): record or top\-level key counts, maximum nesting depth,
per\-column inferred types (\fBnull\fR, \fBbool\fR, \fBint\fR, \fBfloat\fR,
\fBstring\fR, \fBarray\fR, \fBobject\fR, or \fBmixed\fR),
non\-null/null/unique counts, and exact \fBmin\fR, \fBmax\fR, \fBmean\fR,
and \fBmedian\fR for numeric columns in \fBtext\fR, \fBjson\fR,
\fBmd\fR/\fBmarkdown\fR, or RFC 4180 \fBcsv\fR format (with optional
\fB\-o\fR/\fB\-\-out\fR atomic file export).
.TP
.B schema \fIPATH\fR|\fB\-\fR
Infer a deterministic JSON Schema (Draft 2020\-12) from any structured data
file (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR, \fByaml\fR, \fBtoml\fR, \fBini\fR,
\fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR) or standard input (\fB\-\fR).
Merges heterogeneous object records across arrays, JSONL, and CSV rows into
unified \fBproperties\fR, exact \fBrequired\fR arrays, union \fBtype\fR arrays
(widening \fBinteger\fR + \fBnumber\fR to \fBnumber\fR), and pure\-Rust string
\fBformat\fR hints (\fBdate\-time\fR, \fBdate\fR, \fBuuid\fR, \fBuri\fR,
\fBemail\fR, and \fBipv4\fR).
.TP
.B validate \fIPATH\fR|\fB\-\fR...
Validate syntax, structure, and optional Draft 2020\-12 JSON Schema conformance
across structured data files (\fBjson\fR, \fBjsonl\fR/\fBndjson\fR, \fByaml\fR,
\fBtoml\fR, \fBini\fR, \fBenv\fR/\fBdotenv\fR, \fBxml\fR, \fBcsv\fR, or
\fBtsv\fR) or standard input (\fB\-\fR) without external tools. Auto\-detects
formats by extension (including \fB.env\fR and \fB.env.*\fR) or forces one with
\fB\-\-from\fR (stdin defaults to \fBjson\fR). When \fB\-\-schema\fR is given
(JSON, YAML, or TOML schema), reports exact violation paths such as
\fB$.users[2].email\fR.
.TP
.BR info ", " probe " \fIFILE\fR..."
Inspect file size, extension vs magic\-byte format (flagging misnamed files),
image dimensions, JPEG EXIF orientation, audio header specs, PDF version and page
count, JSONL/NDJSON record counts and first\-record keys, INI section and key
counts, ENV variable and export counts, XML root element, element count, and max
depth, ZIP entry counts and compression ratios, TAR entry/file/directory/symlink
counts and payload bytes, GZIP flags/filename/mtime/ISIZE, Zstandard frame
headers (content size, window size, single\-segment flag, checksum, dict ID),
XZ check type and stream footer/padding sanity, Bzip2 block size (100 KB to
900 KB), WebAssembly version, LEB128 section counts, and custom section names,
Apache Parquet leading/trailing \fBPAR1\fR magic and footer metadata length,
MP4/MOV/M4A duration, timescale, and dimensions, SQLite 3 header metadata (page
size, journal mode, page count, encoding, schema cookie, user version,
application ID), native executable container, architecture, and endianness
(ELF32/ELF64, Mach\-O, Universal Fat, PE32/PE32+), font container format and
table counts (TrueType, OpenType, WOFF, WOFF2), shrinkability, and valid
conversion targets without requiring \fBffprobe\fR.
.TP
.B targets \fIFILE\fR
List valid conversion targets for \fIFILE\fR.
.TP
.B formats
List supported format families, target extensions, and built\-in converters.
.TP
.B doctor
Probe installed external backends, GUI support, and file manager menu status.
.TP
.B completions \fIbash|zsh|fish|powershell\fR
Print a self\-contained tab\-completion script for the selected shell.
.TP
.B man
Print this \fBman(1)\fR roff manual page to standard output.
.TP
.B install
Install right\-click context menus for Dolphin, Nautilus, Nemo, or Thunar.
.TP
.B uninstall
Remove convto\-managed right\-click context menus.
.TP
.B help [\fITOPIC\fR]
Show general or topic\-specific usage help.
.SH OPTIONS
Value options accept both \fB\-\-flag value\fR and \fB\-\-flag=value\fR.
Pass \fB\-\-\fR before filenames starting with \fB\-\fR.
.SS Convert and Batch Options
.TP
.BR \-o ", " \-\-out\-dir " \fIDIR\fR"
Write converted or shrunk files into \fIDIR\fR. When \fB\-r\fR is set, relative
subdirectory layout is preserved and nested output directories inside an input
tree are skipped automatically to prevent re\-ingestion.
.TP
.BR \-r ", " \-\-recursive
Recursively walk directory arguments (skips directory symlinks to prevent cycles).
.TP
.B \-\-ext \fIEXTS\fR
Include only files matching the given comma\-separated extensions (repeatable;
supports compound extensions such as \fBtar.gz\fR).
.TP
.B \-\-exclude \fIGLOB\fR
Exclude matching files or directories during traversal (repeatable). Supports
\fB*\fR, \fB?\fR, and \fB**\fR against basenames and \fB/\fR\-normalized relative
paths, pruning excluded directory subtrees before descending.
.TP
.BR \-q ", " \-\-quality " \fI1\-100\fR"
Lossy image quality for conversions (jpg, webp, avif, jxl) or direct perceptual
quality level for \fBshrink\fR (default 82).
.TP
.BR \-\-resize ", " \-\-max\-dim " \fIPX\fR"
Cap longest image or video dimension (or GIF width) to \fIPX\fR pixels (>= 32).
.TP
.B \-\-fps \fIRATE\fR
Set target frame rate for video or GIF conversions (0.1 to 240).
.TP
.B \-\-audio\-bitrate \fIRATE\fR
Set audio bitrate for media conversions (for example \fB128k\fR, \fB192k\fR,
\fB320k\fR, or \fB1M\fR).
.TP
.BR \-\-strip\-metadata ", " \-\-strip
Strip EXIF, GPS, and container metadata during conversion or shrinking.
.TP
.B \-\-keep\-metadata
Preserve EXIF, GPS, and container metadata. Conflicts with \fB\-\-strip\-metadata\fR.
.TP
.B \-\-compact
Emit minified single\-line JSON (and compact YAML, TOML, INI, or XML output).
Conflicts with \fB\-\-indent\fR. Passing structured\-data formatting flags
reformats matching inputs without requiring \fB\-\-force\fR.
.TP
.B \-\-sort\-keys
Deterministically sort object keys recursively for JSON, JSONL/NDJSON, YAML,
TOML, INI, ENV, and XML output, and sort derived CSV/TSV column headers.
.TP
.B \-\-indent \fI1\-8\fR
Set indentation width in spaces for JSON, YAML, and XML output (default 2).
Conflicts with \fB\-\-compact\fR.
.TP
.BR \-j ", " \-\-jobs " \fI1\-128\fR"
Number of parallel worker threads for batch processing.
.TP
.BR \-f ", " \-\-overwrite
Overwrite existing destination files instead of appending \fB(1)\fR, \fB(2)\fR.
.TP
.B \-\-force
Re\-encode even when input already matches target format, or keep shrunk output
even if it is not smaller.
.TP
.B \-\-delete\-source
Delete source files after successful conversion.
.TP
.B \-\-dry\-run
Show planned operations without modifying files or creating output directories.
.TP
.B \-\-summary
Print an aggregate batch summary (file counts, total input and output bytes, and
net percentage saved). When combined with \fB\-\-json\fR, appends a final NDJSON
summary object.
.TP
.B \-\-manifest \fIFILE\fR
Atomically write a deterministic JSON manifest mapping each source path to its
destination path, formats, byte sizes, status, and any error message.
.TP
.B \-\-json
Print machine\-readable JSON output (NDJSON for batch commands and \fBinfo\fR).
.TP
.BR \-n ", " \-\-notify
Send a desktop notification via \fBnotify\-send\fR when the batch completes.
.SS Shrink Options
.TP
.BR \-s ", " \-\-target\-size ", " \-\-size " \fISIZE\fR"
Fit output under \fISIZE\fR at the highest achievable quality (e.g. \fB10MB\fR,
\fB500KB\fR, \fB2.5MiB\fR).
.TP
.BR \-p ", " \-\-percent " \fI1\-99\fR"
Target a percentage of the original file size.
.TP
.B \-\-lossless
Strip metadata and apply lossless recompression only.
.TP
.B \-\-profile \fINAME\fR
Apply a named size/dimension preset (see \fBSHRINK PROFILES\fR).
.TP
.B \-\-preset \fINAME\fR
Select video encoder speed (\fBfast\fR, \fBmedium\fR, \fBslow\fR) or a shrink
profile name.
.TP
.B \-\-to \fIFORMAT\fR
Change output format while shrinking (for example \fBwebp\fR, \fBavif\fR,
\fBmp4\fR, or \fBopus\fR).
.TP
.B \-\-hevc
Use H.265/HEVC (\fBlibx265\fR) for MP4 and MKV video shrinking.
.TP
.B \-\-no\-two\-pass
Use single\-pass bitrate encoding instead of two\-pass video shrinking.
.TP
.B \-\-in\-place
Atomically replace the original file instead of writing a \fB\-shrunk\fR sibling.
.TP
.B \-\-gui
Open the interactive Shrink & Optimize dialog (GTK4, kdialog, or zenity).
.SS Diff, Query, Merge, Format, Stats, Schema, and Validate Options
.TP
.B \-\-format \fIFMT\fR
Select output format: \fBtext\fR (default), \fBjson\fR, \fBpatch\fR
(RFC 6902 JSON Patch, aliases \fBjson\-patch\fR, \fBrfc6902\fR), or
\fBmerge\-patch\fR (RFC 7396 JSON Merge Patch, aliases \fBjson\-merge\-patch\fR,
\fBrfc7396\fR) for \fBconvto diff\fR,
\fBjson\fR (default), \fByaml\fR, \fBtoml\fR, \fBjsonl\fR, \fBcsv\fR,
\fBtsv\fR, \fBenv\fR, \fBxml\fR, or \fBraw\fR for \fBconvto query\fR, or
\fBjson\fR (default), \fByaml\fR, or \fBtoml\fR for \fBconvto schema\fR.
.TP
.B \-\-patch
Shorthand for \fB\-\-format patch\fR on \fBconvto diff\fR, emitting an RFC 6902
JSON Patch array that transforms \fIFILE_A\fR into \fIFILE_B\fR.
.TP
.BR \-\-merge\-patch ", " \-\-rfc7396
On \fBconvto diff\fR, shorthand for \fB\-\-format merge\-patch\fR, emitting an
RFC 7396 JSON Merge Patch (rejecting added or modified \fBnull\fR object
members since \fBnull\fR deletes keys). On \fBconvto patch\fR, apply
\fIPATCH\fR as an RFC 7396 JSON Merge Patch instead of RFC 6902.
.TP
.B \-\-test\-ops
In \fBconvto diff \-\-patch\fR, emit a guarding RFC 6902 \fBtest\fR operation
with the expected pre\-image value immediately before every \fBreplace\fR or
\fBremove\fR operation.
.TP
.BR \-r ", " \-\-raw
For \fBconvto query\fR, print unquoted scalar strings, numbers, and booleans
directly (one value per line when projecting an array of scalars).
.TP
.B \-\-where \fIPRED\fR
In \fBconvto query\fR, filter array elements matching \fIPRED\fR (repeatable,
AND\-combined). Supports \fB==\fR, \fB!=\fR, \fB<\fR, \fB<=\fR, \fB>\fR,
\fB>=\fR, \fB~=\fR (substring or array\-contains match), \fB~*=\fR
(case\-insensitive contains), \fB^=\fR (prefix), and \fB$=\fR (suffix) on dotted field
paths against string, numeric, boolean, or \fBnull\fR literals.
.TP
.B \-\-group\-by \fIFIELD\fR
In \fBconvto query\fR, group matching array rows by dotted path \fIFIELD\fR in
deterministic first\-seen order (collecting missing and \fBnull\fR keys into a
\fBnull\fR bucket) and emit an array of objects with \fBkey\fR, \fBcount\fR, and
any requested \fBsum\fR, \fBavg\fR, \fBstddev\fR, \fBmedian\fR, \fBmin\fR, \fBmax\fR, or
\fBcount_distinct\fR fields. Conflicts
with \fB\-\-count\fR, \fB\-\-select\fR, \fB\-\-distinct\fR, and \fB\-\-distinct\-by\fR.
.TP
.B \-\-sum \fIFIELD\fR
In \fBconvto query\fR, compute a Kahan\-compensated numeric sum of \fIFIELD\fR
within each group (requires \fB\-\-group\-by\fR).
.TP
.B \-\-avg \fIFIELD\fR
In \fBconvto query\fR, compute a Kahan\-compensated numeric mean of \fIFIELD\fR
within each group (requires \fB\-\-group\-by\fR).
.TP
.B \-\-stddev \fIFIELD\fR
In \fBconvto query\fR, compute the sample numeric standard deviation (\fIn \- 1\fR)
of \fIFIELD\fR within each group, or \fBnull\fR when fewer than two numeric values
are present (requires \fB\-\-group\-by\fR).
.TP
.B \-\-median \fIFIELD\fR
In \fBconvto query\fR, compute the exact numeric median of \fIFIELD\fR within
each group (requires \fB\-\-group\-by\fR).
.TP
.B \-\-min \fIFIELD\fR
In \fBconvto query\fR, compute the exact numeric minimum of \fIFIELD\fR within
each group (requires \fB\-\-group\-by\fR).
.TP
.B \-\-max \fIFIELD\fR
In \fBconvto query\fR, compute the exact numeric maximum of \fIFIELD\fR within
each group (requires \fB\-\-group\-by\fR).
.TP
.B \-\-count\-distinct \fIFIELD\fR
In \fBconvto query\fR, count distinct non\-null values of \fIFIELD\fR within
each group (requires \fB\-\-group\-by\fR).
.TP
.BR \-\-distinct ", " \-\-unique
In \fBconvto query\fR, deduplicate array elements preserving first\-seen order
(after \fB\-\-where\fR and \fB\-\-sort\-by\fR, before \fB\-\-offset\fR,
\fB\-\-limit\fR, \fB\-\-select\fR, and \fB\-\-count\fR). Conflicts with
\fB\-\-group\-by\fR and \fB\-\-distinct\-by\fR.
.TP
.B \-\-distinct\-by \fIFIELD\fR
In \fBconvto query\fR, deduplicate array rows by dotted path \fIFIELD\fR,
keeping the first row seen per distinct key. Conflicts with \fB\-\-group\-by\fR
and \fB\-\-distinct\fR.
.TP
.B \-\-select \fIF1,F2,...\fR
In \fBconvto query\fR, project selected top\-level or dotted fields from each
object in an array (or from a single object), preserving field order
(repeatable).
.TP
.B \-\-sort\-by \fIFIELD\fR
In \fBconvto query\fR, stably sort array elements by a dotted field path
(nulls and missing fields last, numeric order for numbers, lexicographic order
for strings).
.TP
.B \-\-desc
In \fBconvto query\fR, sort descending with \fB\-\-sort\-by\fR (nulls remain
last).
.TP
.B \-\-offset \fIN\fR
In \fBconvto query\fR, skip the first \fIN\fR array elements after filtering
and sorting.
.TP
.B \-\-limit \fIN\fR
In \fBconvto query\fR, keep at most \fIN\fR array elements after filtering,
sorting, and \fB\-\-offset\fR.
.TP
.B \-\-count
In \fBconvto query\fR, emit the integer count of matched elements.
.TP
.B \-\-title \fITITLE\fR
In \fBconvto schema\fR, set the top\-level JSON Schema \fBtitle\fR property.
.TP
.B \-\-strict
In \fBconvto schema\fR, add \fB"additionalProperties": false\fR to every object
schema.
.TP
.B \-\-no\-formats
In \fBconvto schema\fR, disable automatic string \fBformat\fR hint inference.
.TP
.B \-\-max\-changes \fIN\fR
Cap the number of displayed differences (\fIN\fR >= 1) in \fBconvto diff\fR
while still reporting \fBtotal_changes\fR and \fBtruncated\fR.
.TP
.BR \-o ", " \-\-out " \fIPATH\fR"
Atomically write \fBconvto merge\fR output to \fIPATH\fR instead of standard
output (also used to infer the output format when \fB\-\-to\fR is omitted).
.TP
.B \-\-array\-strategy \fIreplace|append|unique\fR
Control how \fBconvto merge\fR combines arrays at matching paths: \fBreplace\fR
(default), \fBappend\fR, or \fBunique\fR (semantic deduplication in first\-seen
order).
.TP
.B \-\-delimiter \fISTR\fR
Key path delimiter for \fBconvto flatten\fR and \fBconvto unflatten\fR (default
\fB.\fR; must not be empty).
.TP
.B \-\-preserve\-empty
In \fBconvto flatten\fR, preserve empty objects (\fB{{}}\fR) and empty arrays
(\fB[]\fR) in the flat key\-value map instead of omitting them.
.TP
.B \-\-no\-arrays
In \fBconvto unflatten\fR, treat numeric path segments as object keys rather
than array indices.
.TP
.BR \-\-default\-secrets ", " \-\-presets
In \fBconvto redact\fR, enable built\-in secret key detectors (\fBpassword\fR,
\fBpasswd\fR, \fBsecret\fR, \fBtoken\fR, \fBapi_key\fR, \fBapikey\fR,
\fBaccess_key\fR, \fBprivate_key\fR, \fBclient_secret\fR, \fBauthorization\fR,
\fBcookie\fR, \fBsession_id\fR, \fBdsn\fR, \fBconnection_string\fR,
\fBbearer\fR) and value\-prefix detectors (\fBghp_\fR, \fBgithub_pat_\fR,
\fBsk\-\fR, \fBAKIA\fR, \fB\-\-\-\-\-BEGIN \fR).
.TP
.B \-\-keys \fIK1,K2,...\fR
In \fBconvto redact\fR, redact values under matching case\-insensitive exact
key names (repeatable).
.TP
.B \-\-key\-contains \fIS1,S2,...\fR
In \fBconvto redact\fR, redact values whose key names contain any of the given
case\-insensitive substrings (repeatable).
.TP
.B \-\-paths \fIP1,P2,...\fR
In \fBconvto redact\fR, redact explicit dot or JSON\-Pointer paths such as
\fBdb.password\fR, \fBusers[*].ssn\fR, or \fB/auth/token\fR (repeatable).
.TP
.B \-\-replacement \fISTR\fR
In \fBconvto redact\fR, set the replacement string (default \fB[REDACTED]\fR).
.TP
.B \-\-keep\-prefix \fIN\fR
In \fBconvto redact\fR, keep the first \fIN\fR Unicode characters of non\-empty
strings before appending the replacement string.
.TP
.B \-\-report
In \fBconvto redact\fR, print only redacted paths and count (as text or
\fB\-\-json\fR) without printing original secret values.
.TP
.B \-\-fail\-if\-found
In \fBconvto redact\fR, exit with status \fB1\fR if one or more values were
redacted (useful for CI leak checks).
.TP
.B \-\-pretty
Explicitly enable pretty\-printed structured data output (conflicts with
\fB\-\-compact\fR).
.TP
.B \-\-from \fIFMT\fR
Force the structured data parser format in \fBconvto query\fR,
\fBconvto validate\fR, \fBconvto merge\fR, \fBconvto fmt\fR, \fBconvto stats\fR,
or \fBconvto schema\fR (\fBjson\fR, \fBjsonl\fR, \fByaml\fR, \fBtoml\fR,
\fBini\fR, \fBenv\fR, \fBxml\fR, \fBcsv\fR, or \fBtsv\fR).
.TP
.B \-\-schema \fIFILE\fR
In \fBconvto validate\fR, enforce a Draft 2020\-12 JSON Schema loaded from a
JSON, YAML, or TOML file. Supports \fBtype\fR, \fBrequired\fR,
\fBproperties\fR, \fBadditionalProperties\fR, \fBitems\fR, \fBenum\fR,
\fBconst\fR, numeric bounds (\fBminimum\fR, \fBmaximum\fR,
\fBexclusiveMinimum\fR, \fBexclusiveMaximum\fR, \fBmultipleOf\fR), string
bounds and formats (\fBminLength\fR, \fBmaxLength\fR, \fBformat\fR), array and
object bounds (\fBminItems\fR, \fBmaxItems\fR, \fBuniqueItems\fR,
\fBminProperties\fR, \fBmaxProperties\fR), and combinators (\fBallOf\fR,
\fBanyOf\fR, \fBoneOf\fR, \fBnot\fR). Automatically skipped when walking
directories with \fB\-r\fR.
.TP
.B \-\-check
In \fBconvto fmt\fR, verify files are already canonically formatted without
modifying disk (exits 1 if any file would change).
.TP
.B \-\-diff
In \fBconvto fmt\fR, print unified line diffs for unformatted files without
modifying disk (exits 1 if any file would change).
.TP
.B \-\-stdout
In \fBconvto fmt\fR, print a single formatted file to standard output without
modifying disk.
.TP
.BR \-i ", " \-\-in\-place ", " \-\-write
In \fBconvto fmt\fR, format changed files atomically in place (default mode).
.TP
.B \-\-fail\-fast
Stop \fBconvto validate\fR immediately after the first invalid file.
.TP
.BR \-q ", " \-\-quiet
Suppress normal output in \fBconvto validate\fR or \fBconvto fmt\fR and signal
status via exit code only.
.SS Desktop Integration Options
.TP
.B \-\-desktop \fIauto|dolphin|nautilus|nemo|thunar|all\fR
Choose which file manager integration(s) to install or uninstall.
.TP
.B \-\-all\-menus
Install menus even when optional external backends are not yet present.
.TP
.B \-\-bin \fIPATH\fR
Embed an explicit \fBconvto\fR executable path in generated desktop menus.
.SH SHRINK PROFILES
.TP
.B discord
10 MB ceiling (10,000,000 bytes).
.TP
.B discord\-nitro
50 MB ceiling (50,000,000 bytes).
.TP
.B email
25 MB ceiling (25,000,000 bytes).
.TP
.B web
1 MB ceiling with default max dimension of 1920 px.
.TP
.B thumbnail
250 KB ceiling with default max dimension of 640 px.
.SH EXIT STATUS
.TP
.B 0
Command completed with zero file failures, \fBconvto diff\fR found files
semantically equal, \fBconvto query\fR resolved the requested path, or
\fBconvto validate\fR found all files valid.
.TP
.B 1
One or more files failed during conversion, shrinking, inspection, validation,
or desktop integration, writing the requested manifest failed, \fBconvto diff\fR
found semantic differences, or \fBconvto query\fR did not find the requested
path.
.TP
.B 2
Invalid CLI options, unknown subcommand or target format, missing required
arguments, invalid query expression, missing or malformed \fB\-\-schema\fR
file, or parse, format, or I/O error in \fBconvto diff\fR or \fBconvto query\fR.
.SH EXAMPLES
.TP
Convert a directory recursively while skipping build caches and writing a manifest:
.EX
convto to \-r \-\-ext json \-\-exclude 'build/**' \-\-exclude '*.tmp.json' \-\-out\-dir ./out \-\-summary \-\-manifest report.json yaml ./configs
.EE
.TP
Resize and strip metadata while converting images:
.EX
convto \-\-resize 1600 \-\-strip\-metadata webp photo.png
.EE
.TP
Shrink a clip to fit under the Discord 10 MB limit:
.EX
convto shrink \-\-profile discord clip.mp4
.EE
.TP
Convert JSONL records to sorted, 4\-space indented JSON or CSV:
.EX
convto \-\-sort\-keys \-\-indent 4 json events.jsonl
convto \-\-sort\-keys csv events.ndjson
.EE
.TP
Semantically diff a YAML config against a JSON config:
.EX
convto diff config.yaml config.json
convto diff \-\-format json \-\-max\-changes 20 a.toml b.json
.EE
.TP
Extract, filter, project, sort, and count values from TOML, JSON, JSONL, CSV, YAML, INI, ENV, or XML files:
.EX
convto query \-r package.version Cargo.toml
convto query 'items[*].name' data.json
convto query '$' logs.jsonl \-\-where status==200 \-\-where latency_ms>=50 \-\-sort\-by latency_ms \-\-desc \-\-limit 10
convto query metrics.jsonl \-\-where ok==true \-\-group\-by arch \-\-avg wall_ms \-\-median wall_ms \-\-min wall_ms \-\-max wall_ms \-\-sort\-by avg
convto query events.jsonl \-\-sort\-by ts \-\-desc \-\-distinct\-by user.id \-\-limit 10
convto query metrics.csv \-\-group\-by region \-\-sum revenue \-\-format csv \-\-sort\-by sum \-\-desc
convto query '$' users.csv \-\-where user.role!=guest \-\-select id,user.name,status
convto query '$' events.jsonl \-\-where path~=/api \-\-count
convto query \-r 'catalog.book[0].@id' books.xml
convto query \-r DATABASE_URL .env
.EE
.TP
Deep\-merge YAML, TOML, and ENV overlays into a single sorted JSON file:
.EX
convto merge \-\-array\-strategy unique \-\-sort\-keys base.yaml prod.toml local.env \-o merged.json
.EE
.TP
Apply an RFC 6902 JSON Patch or RFC 7396 JSON Merge Patch across YAML, TOML, or JSON files atomically:
.EX
convto patch config.yaml changes.json \-o config.patched.yaml
convto patch \-\-merge\-patch config.yaml overlay.json \-o config.patched.yaml
convto patch \-\-in\-place Cargo.toml bump.yaml
convto patch \-\-check settings.json guard.patch.json
cat config.yaml | convto patch \-\-from yaml \-\-to json \- changes.json
.EE
.TP
Redact secrets across ENV, YAML, JSON, TOML, or CSV files and gate CI with \-\-fail\-if\-found:
.EX
convto redact .env
convto redact \-\-default\-secrets \-\-keep\-prefix 4 config.yaml \-o config.safe.yaml
convto redact \-\-keys email \-\-paths db.password,/auth/token users.json
convto redact \-\-default\-secrets \-\-report \-\-json \-\-fail\-if\-found secrets.toml
.EE
.TP
Flatten nested configs to JSON, ENV, or CSV key,value rows and reconstruct with unflatten:
.EX
convto flatten \-\-delimiter _ \-\-format env config.yaml
convto flatten \-\-format csv \-\-sort\-keys config.json \-o flat.csv
convto flatten \-\-preserve\-empty config.json | convto unflatten \-
convto unflatten \-\-no\-arrays flat_ids.json \-o nested.yaml
.EE
.TP
Check canonical formatting in CI, summarize tabular stats, or infer a Draft 2020\-12 JSON Schema:
.EX
convto fmt \-\-check \-r \-\-sort\-keys ./configs
convto stats \-\-json metrics.csv events.jsonl
cat metrics.csv | convto stats \-\-from csv \-\-format md \-o stats.md
convto schema \-\-title Users \-\-strict users.jsonl \-o users.schema.json
.EE
.TP
Validate structured data files recursively or enforce a Draft 2020\-12 JSON Schema:
.EX
convto validate \-r \-\-json ./configs
convto validate \-\-schema users.schema.json users.yaml
convto validate \-r \-\-schema config.schema.yaml \-\-json ./configs
cat payload.yaml | convto validate \-\-schema event.schema.json \-\-from yaml \-
convto validate \-\-from xml \-\-fail\-fast \-\-quiet payload.txt
.EE
.TP
Inspect files without external tools:
.EX
convto info \-\-json photo.jpg voice.wav deck.pdf events.jsonl bundle.zip font.woff2
.EE
.TP
View this manual page directly:
.EX
convto man | man \-l \-
.EE
.SH SEE ALSO
.BR ffmpeg (1),
.BR magick (1),
.BR pandoc (1),
.BR gs (1)
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_manpage_roff_structure_and_sections() {
        let page = generate_manpage("0.3.0");
        assert!(page.starts_with(".TH CONVTO 1 \"\" \"convto 0.3.0\" \"User Commands\"\n"));
        for required_section in [
            ".SH NAME",
            ".SH SYNOPSIS",
            ".SH DESCRIPTION",
            ".SH SUBCOMMANDS",
            ".SH OPTIONS",
            ".SH SHRINK PROFILES",
            ".SH EXIT STATUS",
            ".SH EXAMPLES",
            ".SH SEE ALSO",
        ] {
            assert!(
                page.contains(required_section),
                "manpage missing section '{required_section}'"
            );
        }
        for required_token in [
            "\\-\\-exclude",
            "\\-\\-summary",
            "\\-\\-manifest",
            "\\-\\-resize",
            "\\-\\-fps",
            "\\-\\-audio\\-bitrate",
            "\\-\\-strip\\-metadata",
            "\\-\\-compact",
            "\\-\\-sort\\-keys",
            "\\-\\-indent",
            "\\-\\-format",
            "\\-\\-max\\-changes",
            "\\-\\-raw",
            "\\-\\-where",
            "\\-\\-group\\-by",
            "\\-\\-sum",
            "\\-\\-avg",
            "\\-\\-median",
            "\\-\\-min",
            "\\-\\-max",
            "\\-\\-distinct",
            "\\-\\-distinct\\-by",
            "\\-\\-select",
            "\\-\\-sort\\-by",
            "\\-\\-desc",
            "\\-\\-limit",
            "\\-\\-offset",
            "\\-\\-count",
            "\\-\\-title",
            "\\-\\-strict",
            "\\-\\-no\\-formats",
            "\\-\\-from",
            "\\-\\-schema",
            "\\-\\-array\\-strategy",
            "\\-\\-delimiter",
            "\\-\\-preserve\\-empty",
            "\\-\\-no\\-arrays",
            "\\-\\-default\\-secrets",
            "\\-\\-keys",
            "\\-\\-key\\-contains",
            "\\-\\-paths",
            "\\-\\-replacement",
            "\\-\\-keep\\-prefix",
            "\\-\\-report",
            "\\-\\-fail\\-if\\-found",
            "\\-\\-out",
            "\\-\\-check",
            "\\-\\-diff",
            "\\-\\-stdout",
            "\\-\\-write",
            "\\-\\-fail\\-fast",
            "\\-\\-quiet",
            "convto diff",
            "convto query",
            "convto merge",
            "convto patch",
            "convto redact",
            "convto flatten",
            "convto unflatten",
            "convto fmt",
            "convto stats",
            "convto schema",
            "convto validate",
            "SQLite",
            "ELF64",
            "WebAssembly",
            "Zstandard",
            "Parquet",
            "Bzip2",
            "JSONL/NDJSON",
            "INI",
            "ENV",
            "XML",
            "WOFF2",
            "powershell",
            "discord\\-nitro",
            "convto man",
            "completions",
        ] {
            assert!(
                page.contains(required_token),
                "manpage missing token '{required_token}'"
            );
        }
        // Zero em dashes or en dashes.
        assert!(!page.contains('\u{2014}'));
        assert!(!page.contains('\u{2013}'));
        assert!(!page.contains("\\(em"));
    }
}
