use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{emit_data_with_options, parse_data, DataFormatOptions};
use crate::format::{detect_format, Family, Format};
use crate::merge::write_file_atomic;
use crate::shrink::format_bytes;

/// Execution mode for `convto fmt`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FmtMode {
    /// Rewrite changed files atomically in place (skipping already-canonical files).
    #[default]
    InPlace,
    /// Check without modifying files; exit non-zero if any file would change.
    Check,
    /// Print unified diffs without modifying files; exit non-zero if any file would change.
    Diff,
    /// Format a single file and print the canonical text to stdout without modifying disk.
    Stdout,
}

impl FmtMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InPlace => "in_place",
            Self::Check => "check",
            Self::Diff => "diff",
            Self::Stdout => "stdout",
        }
    }
}

/// Per-file outcome of `convto fmt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtStatus {
    Unchanged,
    Changed,
    Error,
}

impl FmtStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Changed => "changed",
            Self::Error => "error",
        }
    }
}

/// Formatting result for a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmtRecord {
    pub path: PathBuf,
    pub format: Option<Format>,
    pub status: FmtStatus,
    pub bytes_before: u64,
    pub bytes_after: Option<u64>,
    pub diff: Option<String>,
    pub formatted_text: Option<String>,
    pub error: Option<String>,
}

/// Aggregate result across all processed files for `convto fmt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmtReport {
    pub mode: FmtMode,
    pub ok: bool,
    pub total: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub errors: usize,
    pub files: Vec<FmtRecord>,
}

/// Options controlling `format_paths`.
#[derive(Debug, Clone, Default)]
pub struct FmtOptions {
    pub mode: FmtMode,
    pub from_format: Option<Format>,
    pub data_format: DataFormatOptions,
}

/// Build a unified line diff (`--- a` / `+++ b` / `@@ ... @@`) between `before` and `after`.
pub fn unified_line_diff(path: &Path, before: &str, after: &str) -> String {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();

    let mut out = String::new();
    let label = path.display();
    let _ = writeln!(out, "--- {label}");
    let _ = writeln!(out, "+++ {label} (formatted)");

    if a == b {
        // Content differed only by trailing newline or CRLF -> LF line endings.
        let _ = writeln!(
            out,
            "@@ -1,{} +1,{} @@ (line endings or trailing newline normalized)",
            a.len(),
            b.len()
        );
        return out;
    }

    // Trim shared prefix and suffix to shrink the diff core.
    let mut prefix = 0usize;
    let min_len = a.len().min(b.len());
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (a.len() - prefix)
        && suffix < (b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];

    // Edit script entries: (' ', line), ('-', line), ('+', line).
    let mut ops: Vec<(char, &str)> = Vec::with_capacity(a.len() + b.len());
    for &line in &a[..prefix] {
        ops.push((' ', line));
    }

    // Use exact LCS DP when bounded, falling back to a single replace block on huge inputs.
    if a_mid.len().saturating_mul(b_mid.len()) <= 250_000 {
        let m = a_mid.len();
        let n = b_mid.len();
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if a_mid[i] == b_mid[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if a_mid[i] == b_mid[j] {
                ops.push((' ', a_mid[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(('-', a_mid[i]));
                i += 1;
            } else {
                ops.push(('+', b_mid[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(('-', a_mid[i]));
            i += 1;
        }
        while j < n {
            ops.push(('+', b_mid[j]));
            j += 1;
        }
    } else {
        for &line in a_mid {
            ops.push(('-', line));
        }
        for &line in b_mid {
            ops.push(('+', line));
        }
    }

    for &line in &a[a.len() - suffix..] {
        ops.push((' ', line));
    }

    // Group changed indices into unified hunks with 3 lines of context.
    const CONTEXT: usize = 3;
    let changed_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, (tag, _))| (*tag != ' ').then_some(idx))
        .collect();

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in changed_indices {
        let start = idx.saturating_sub(CONTEXT);
        let end = (idx + CONTEXT + 1).min(ops.len());
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }

    // Track 1-based line numbers across ops.
    let mut old_line_at = Vec::with_capacity(ops.len() + 1);
    let mut new_line_at = Vec::with_capacity(ops.len() + 1);
    let (mut old_ln, mut new_ln) = (1usize, 1usize);
    for &(tag, _) in &ops {
        old_line_at.push(old_ln);
        new_line_at.push(new_ln);
        match tag {
            ' ' => {
                old_ln += 1;
                new_ln += 1;
            }
            '-' => old_ln += 1,
            '+' => new_ln += 1,
            _ => {}
        }
    }
    old_line_at.push(old_ln);
    new_line_at.push(new_ln);

    for (start, end) in ranges {
        let old_start = old_line_at[start];
        let new_start = new_line_at[start];
        let old_count = old_line_at[end] - old_start;
        let new_count = new_line_at[end] - new_start;
        let _ = writeln!(
            out,
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        );
        for &(tag, line) in &ops[start..end] {
            let _ = writeln!(out, "{tag}{line}");
        }
    }

    out
}

/// Format or check a single structured data file according to `opts`.
pub fn format_file(path: &Path, opts: &FmtOptions) -> FmtRecord {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: opts.from_format,
                status: FmtStatus::Error,
                bytes_before: 0,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(format!("File not found: {}", path.display())),
            };
        }
        Err(e) => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: opts.from_format,
                status: FmtStatus::Error,
                bytes_before: 0,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(format!("Failed to stat {}: {e}", path.display())),
            };
        }
    };

    if meta.is_dir() {
        return FmtRecord {
            path: path.to_path_buf(),
            format: opts.from_format,
            status: FmtStatus::Error,
            bytes_before: 0,
            bytes_after: None,
            diff: None,
            formatted_text: None,
            error: Some(format!(
                "Cannot format directory: {} (pass -r/--recursive to scan directories)",
                path.display()
            )),
        };
    }

    let bytes_before = meta.len();
    let fmt = match opts.from_format {
        Some(f) if f.family() == Family::Data => f,
        Some(f) => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: Some(f),
                status: FmtStatus::Error,
                bytes_before,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(format!(
                    "Unsupported format '{f}' ({}): fmt supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                    f.family()
                )),
            };
        }
        None => match detect_format(path) {
            Some(f) if f.family() == Family::Data => f,
            Some(f) => {
                return FmtRecord {
                    path: path.to_path_buf(),
                    format: Some(f),
                    status: FmtStatus::Error,
                    bytes_before,
                    bytes_after: None,
                    diff: None,
                    formatted_text: None,
                    error: Some(format!(
                        "Unsupported format '{f}' ({}): fmt supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                        f.family()
                    )),
                };
            }
            None => {
                return FmtRecord {
                    path: path.to_path_buf(),
                    format: None,
                    status: FmtStatus::Error,
                    bytes_before,
                    bytes_after: None,
                    diff: None,
                    formatted_text: None,
                    error: Some(
                        "Unrecognized structured data format (use --from <fmt>)".to_string(),
                    ),
                };
            }
        },
    };

    let original = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: Some(fmt),
                status: FmtStatus::Error,
                bytes_before,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(format!("Failed to read UTF-8 text: {e}")),
            };
        }
    };

    let parsed = match parse_data(&original, fmt) {
        Ok(v) => v,
        Err(err) => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: Some(fmt),
                status: FmtStatus::Error,
                bytes_before,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(err),
            };
        }
    };

    let formatted = match emit_data_with_options(&parsed, fmt, &opts.data_format) {
        Ok(s) => s,
        Err(err) => {
            return FmtRecord {
                path: path.to_path_buf(),
                format: Some(fmt),
                status: FmtStatus::Error,
                bytes_before,
                bytes_after: None,
                diff: None,
                formatted_text: None,
                error: Some(err),
            };
        }
    };

    let bytes_after = formatted.len() as u64;
    let changed = formatted.as_bytes() != original.as_bytes();

    match opts.mode {
        FmtMode::InPlace => {
            if changed {
                if let Err(err) = write_file_atomic(path, &formatted) {
                    return FmtRecord {
                        path: path.to_path_buf(),
                        format: Some(fmt),
                        status: FmtStatus::Error,
                        bytes_before,
                        bytes_after: None,
                        diff: None,
                        formatted_text: None,
                        error: Some(err),
                    };
                }
                FmtRecord {
                    path: path.to_path_buf(),
                    format: Some(fmt),
                    status: FmtStatus::Changed,
                    bytes_before,
                    bytes_after: Some(bytes_after),
                    diff: None,
                    formatted_text: None,
                    error: None,
                }
            } else {
                FmtRecord {
                    path: path.to_path_buf(),
                    format: Some(fmt),
                    status: FmtStatus::Unchanged,
                    bytes_before,
                    bytes_after: Some(bytes_after),
                    diff: None,
                    formatted_text: None,
                    error: None,
                }
            }
        }
        FmtMode::Check => FmtRecord {
            path: path.to_path_buf(),
            format: Some(fmt),
            status: if changed {
                FmtStatus::Changed
            } else {
                FmtStatus::Unchanged
            },
            bytes_before,
            bytes_after: Some(bytes_after),
            diff: None,
            formatted_text: None,
            error: None,
        },
        FmtMode::Diff => {
            let diff = if changed {
                Some(unified_line_diff(path, &original, &formatted))
            } else {
                None
            };
            FmtRecord {
                path: path.to_path_buf(),
                format: Some(fmt),
                status: if changed {
                    FmtStatus::Changed
                } else {
                    FmtStatus::Unchanged
                },
                bytes_before,
                bytes_after: Some(bytes_after),
                diff,
                formatted_text: None,
                error: None,
            }
        }
        FmtMode::Stdout => FmtRecord {
            path: path.to_path_buf(),
            format: Some(fmt),
            status: if changed {
                FmtStatus::Changed
            } else {
                FmtStatus::Unchanged
            },
            bytes_before,
            bytes_after: Some(bytes_after),
            diff: None,
            formatted_text: Some(formatted),
            error: None,
        },
    }
}

/// Format or check a sequence of files according to `opts`.
pub fn format_paths(paths: &[PathBuf], opts: &FmtOptions) -> FmtReport {
    let mut files = Vec::with_capacity(paths.len());
    let mut changed = 0usize;
    let mut unchanged = 0usize;
    let mut errors = 0usize;

    for path in paths {
        let rec = format_file(path, opts);
        match rec.status {
            FmtStatus::Changed => changed += 1,
            FmtStatus::Unchanged => unchanged += 1,
            FmtStatus::Error => errors += 1,
        }
        files.push(rec);
    }

    let ok = match opts.mode {
        FmtMode::Check | FmtMode::Diff => errors == 0 && changed == 0,
        FmtMode::InPlace | FmtMode::Stdout => errors == 0,
    };

    FmtReport {
        mode: opts.mode,
        ok,
        total: files.len(),
        changed,
        unchanged,
        errors,
        files,
    }
}

/// Render a `FmtReport` as a deterministic single-document JSON report.
pub fn format_fmt_json(report: &FmtReport) -> String {
    let mut out = String::with_capacity(160 + report.files.len() * 140);
    let _ = write!(
        out,
        "{{\"ok\":{},\"mode\":{},\"total\":{},\"changed\":{},\"unchanged\":{},\"errors\":{},\"files\":[",
        report.ok,
        crate::batch::json_quote(report.mode.as_str()),
        report.total,
        report.changed,
        report.unchanged,
        report.errors
    );
    for (idx, rec) in report.files.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"path\":");
        write_json_quoted(&rec.path.display().to_string(), &mut out);
        out.push_str(",\"format\":");
        match rec.format {
            Some(f) => write_json_quoted(f.ext(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\"status\":");
        write_json_quoted(rec.status.as_str(), &mut out);
        let _ = write!(
            out,
            ",\"bytes_before\":{},\"bytes_after\":",
            rec.bytes_before
        );
        match rec.bytes_after {
            Some(n) => {
                let _ = write!(out, "{n}");
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"error\":");
        match rec.error.as_deref() {
            Some(err) => write_json_quoted(err, &mut out),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

/// Render a `FmtReport` for human-readable terminal output.
pub fn format_fmt_text(report: &FmtReport) -> String {
    if report.files.is_empty() {
        return "No matching structured data files found.\n".to_string();
    }
    let mut out = String::new();
    for rec in &report.files {
        let fmt_label = rec.format.map(Format::ext).unwrap_or("unknown");
        match rec.status {
            FmtStatus::Changed => match report.mode {
                FmtMode::Check => {
                    let _ = writeln!(
                        out,
                        "DIFF [{fmt_label}] {} (would reformat)",
                        rec.path.display()
                    );
                }
                FmtMode::Diff => {
                    if let Some(ref d) = rec.diff {
                        out.push_str(d);
                    }
                }
                FmtMode::InPlace => {
                    let after = rec.bytes_after.unwrap_or(rec.bytes_before);
                    let _ = writeln!(
                        out,
                        "FMT  [{fmt_label}] {} ({} -> {})",
                        rec.path.display(),
                        format_bytes(rec.bytes_before),
                        format_bytes(after)
                    );
                }
                FmtMode::Stdout => {}
            },
            FmtStatus::Unchanged => {
                if matches!(report.mode, FmtMode::InPlace) {
                    let _ = writeln!(out, "OK   [{fmt_label}] {} (unchanged)", rec.path.display());
                }
            }
            FmtStatus::Error => {
                let msg = rec.error.as_deref().unwrap_or("format error");
                let _ = writeln!(out, "ERR  [{fmt_label}] {}: {msg}", rec.path.display());
            }
        }
    }
    if report.mode != FmtMode::Stdout {
        let noun = if report.total == 1 { "file" } else { "files" };
        let action_label = match report.mode {
            FmtMode::Check | FmtMode::Diff => "would change",
            FmtMode::InPlace | FmtMode::Stdout => "formatted",
        };
        let _ = writeln!(
            out,
            "Checked {} {noun}: {} {action_label}, {} unchanged, {} errors",
            report.total, report.changed, report.unchanged, report.errors
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "convto-fmt-test-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, name: &str, content: &str) -> PathBuf {
            let p = self.path.join(name);
            fs::write(&p, content).unwrap();
            p
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn check_diff_in_place_and_idempotency_across_formats() {
        let dir = TempDir::new("basic");
        let messy_json = dir.write("messy.json", "{\"z\":1,\"a\":2}");
        let messy_xml = dir.write("messy.xml", "<app><b/><a/></app>");

        let sort_opts = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: Some(2),
        };

        // 1. --check reports would-change without touching disk.
        let check1 = format_paths(
            &[messy_json.clone(), messy_xml.clone()],
            &FmtOptions {
                mode: FmtMode::Check,
                from_format: None,
                data_format: sort_opts,
            },
        );
        assert!(!check1.ok);
        assert_eq!(check1.changed, 2);
        assert_eq!(
            fs::read_to_string(&messy_json).unwrap(),
            "{\"z\":1,\"a\":2}"
        );

        // 2. --diff produces unified diff headers without touching disk.
        let diff_rep = format_paths(
            std::slice::from_ref(&messy_json),
            &FmtOptions {
                mode: FmtMode::Diff,
                from_format: None,
                data_format: sort_opts,
            },
        );
        assert!(!diff_rep.ok);
        let diff_txt = diff_rep.files[0].diff.as_deref().unwrap();
        assert!(diff_txt.contains("--- "));
        assert!(diff_txt.contains("+++ "));
        assert!(diff_txt.contains("@@ "));
        assert!(diff_txt.contains("+\"a\": 2") || diff_txt.contains("+  \"a\": 2"));

        // 3. In-place atomic write formats both cleanly.
        let write_rep = format_paths(
            &[messy_json.clone(), messy_xml.clone()],
            &FmtOptions {
                mode: FmtMode::InPlace,
                from_format: None,
                data_format: sort_opts,
            },
        );
        assert!(write_rep.ok);
        assert_eq!(write_rep.changed, 2);
        assert_eq!(
            fs::read_to_string(&messy_json).unwrap(),
            "{\n  \"a\": 2,\n  \"z\": 1\n}\n"
        );
        assert_eq!(
            fs::read_to_string(&messy_xml).unwrap(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<app>\n  <a/>\n  <b/>\n</app>\n"
        );

        // 4. Second check and second in-place pass are completely idempotent (unchanged).
        let check2 = format_paths(
            &[messy_json.clone(), messy_xml.clone()],
            &FmtOptions {
                mode: FmtMode::Check,
                from_format: None,
                data_format: sort_opts,
            },
        );
        assert!(check2.ok);
        assert_eq!(check2.changed, 0);
        assert_eq!(check2.unchanged, 2);

        let json_report = format_fmt_json(&check2);
        assert!(parse_json(&json_report).is_ok());
        assert!(json_report.contains("\"ok\":true"));
        assert!(json_report.contains("\"unchanged\":2"));
    }
}
