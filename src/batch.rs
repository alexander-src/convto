use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::shrink::{format_bytes, savings_percent};

static MANIFEST_SEQ: AtomicU64 = AtomicU64::new(0);

/// Write a string as an escaped JSON string literal directly into `out` (RFC 8259).
pub fn write_json_quoted(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    let bytes = s.as_bytes();
    let mut last = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' {
            if i > last {
                out.push_str(&s[last..i]);
            }
            match b {
                b'"' => out.push_str("\\\""),
                b'\\' => out.push_str("\\\\"),
                b'\n' => out.push_str("\\n"),
                b'\r' => out.push_str("\\r"),
                b'\t' => out.push_str("\\t"),
                _ => {
                    let buf = [
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        HEX[(b >> 4) as usize],
                        HEX[(b & 0x0f) as usize],
                    ];
                    out.push_str(std::str::from_utf8(&buf).unwrap());
                }
            }
            last = i + 1;
        }
    }
    if last < s.len() {
        out.push_str(&s[last..]);
    }
    out.push('"');
}

/// Escape a string as a JSON string literal (RFC 8259).
pub fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    write_json_quoted(s, &mut out);
    out
}

/// Single file record inside a batch manifest (`--manifest <FILE>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub destinations: Vec<PathBuf>,
    pub source_format: Option<String>,
    pub target_format: Option<String>,
    pub input_bytes: Option<u64>,
    pub output_bytes: Option<u64>,
    pub status: String,
    pub backend: Option<String>,
    pub error: Option<String>,
}

/// Aggregate batch metrics for `--summary` and `--manifest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSummary {
    pub operation: &'static str,
    pub total: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub dry_run: usize,
    pub failed: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
}

impl BatchSummary {
    pub fn new(operation: &'static str) -> Self {
        Self {
            operation,
            total: 0,
            succeeded: 0,
            skipped: 0,
            dry_run: 0,
            failed: 0,
            input_bytes: 0,
            output_bytes: 0,
        }
    }

    /// Net percentage saved (`> 0` when output is smaller than input, `< 0` when larger).
    pub fn saved_percent(&self) -> f64 {
        savings_percent(self.input_bytes, self.output_bytes)
    }

    /// Human-readable multi-line batch summary block for `--summary`.
    pub fn format_human(&self) -> String {
        let ok_label = if self.operation == "shrink" {
            "shrunk"
        } else {
            "converted"
        };
        let mut counts = Vec::new();
        if self.dry_run > 0 {
            counts.push(format!("{} dry-run", self.dry_run));
        }
        if self.succeeded > 0 || self.dry_run == 0 {
            counts.push(format!("{} {ok_label}", self.succeeded));
        }
        if self.skipped > 0 {
            counts.push(format!("{} skipped", self.skipped));
        }
        if self.failed > 0 {
            counts.push(format!("{} failed", self.failed));
        }
        let file_word = if self.total == 1 { "file" } else { "files" };
        let mut out = format!(
            "Summary ({}):\n  total: {} {file_word} ({})",
            self.operation,
            self.total,
            counts.join(", ")
        );
        if self.succeeded > 0 && self.input_bytes > 0 {
            let saved = self.saved_percent();
            let delta = if saved >= 0.0 {
                format!("-{saved:.1}%")
            } else {
                format!("+{:.1}%", -saved)
            };
            out.push_str(&format!(
                "\n  size:  {} -> {} ({delta})",
                format_bytes(self.input_bytes),
                format_bytes(self.output_bytes)
            ));
        } else if self.dry_run > 0 && self.input_bytes > 0 {
            out.push_str(&format!("\n  input: {}", format_bytes(self.input_bytes)));
        }
        out
    }

    /// Single-line NDJSON summary record emitted when both `--json` and `--summary` are active.
    pub fn format_json_line(&self) -> String {
        let saved = self.saved_percent();
        format!(
            "{{\"status\":\"summary\",\"operation\":{},\"total\":{},\"succeeded\":{},\"skipped\":{},\"dry_run\":{},\"failed\":{},\"input_bytes\":{},\"output_bytes\":{},\"saved_percent\":{saved:.2}}}",
            json_quote(self.operation),
            self.total,
            self.succeeded,
            self.skipped,
            self.dry_run,
            self.failed,
            self.input_bytes,
            self.output_bytes
        )
    }
}

fn opt_str_json(v: Option<&str>) -> String {
    match v {
        Some(s) => json_quote(s),
        None => "null".to_string(),
    }
}

fn opt_path_json(v: Option<&Path>) -> String {
    match v {
        Some(p) => json_quote(&p.display().to_string()),
        None => "null".to_string(),
    }
}

fn opt_u64_json(v: Option<u64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "null".to_string(),
    }
}

/// Format a deterministic, pretty-printed JSON manifest document for `--manifest <FILE>`.
pub fn format_manifest_json(
    convto_version: &str,
    summary: &BatchSummary,
    entries: &[ManifestEntry],
) -> String {
    let saved = summary.saved_percent();
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("  \"version\": 1,\n");
    out.push_str(&format!(
        "  \"convto_version\": {},\n",
        json_quote(convto_version)
    ));
    out.push_str(&format!(
        "  \"operation\": {},\n",
        json_quote(summary.operation)
    ));
    out.push_str("  \"summary\": {\n");
    out.push_str(&format!("    \"total\": {},\n", summary.total));
    out.push_str(&format!("    \"succeeded\": {},\n", summary.succeeded));
    out.push_str(&format!("    \"skipped\": {},\n", summary.skipped));
    out.push_str(&format!("    \"dry_run\": {},\n", summary.dry_run));
    out.push_str(&format!("    \"failed\": {},\n", summary.failed));
    out.push_str(&format!("    \"input_bytes\": {},\n", summary.input_bytes));
    out.push_str(&format!(
        "    \"output_bytes\": {},\n",
        summary.output_bytes
    ));
    out.push_str(&format!("    \"saved_percent\": {saved:.2}\n"));
    out.push_str("  },\n");
    if entries.is_empty() {
        out.push_str("  \"entries\": []\n");
    } else {
        out.push_str("  \"entries\": [\n");
        for (idx, e) in entries.iter().enumerate() {
            let dests: Vec<String> = e
                .destinations
                .iter()
                .map(|p| json_quote(&p.display().to_string()))
                .collect();
            out.push_str("    {\n");
            out.push_str(&format!(
                "      \"source\": {},\n",
                json_quote(&e.source.display().to_string())
            ));
            out.push_str(&format!(
                "      \"destination\": {},\n",
                opt_path_json(e.destination.as_deref())
            ));
            out.push_str(&format!(
                "      \"destinations\": [{}],\n",
                dests.join(", ")
            ));
            out.push_str(&format!(
                "      \"source_format\": {},\n",
                opt_str_json(e.source_format.as_deref())
            ));
            out.push_str(&format!(
                "      \"target_format\": {},\n",
                opt_str_json(e.target_format.as_deref())
            ));
            out.push_str(&format!(
                "      \"input_bytes\": {},\n",
                opt_u64_json(e.input_bytes)
            ));
            out.push_str(&format!(
                "      \"output_bytes\": {},\n",
                opt_u64_json(e.output_bytes)
            ));
            out.push_str(&format!("      \"status\": {},\n", json_quote(&e.status)));
            out.push_str(&format!(
                "      \"backend\": {},\n",
                opt_str_json(e.backend.as_deref())
            ));
            out.push_str(&format!(
                "      \"error\": {}\n",
                opt_str_json(e.error.as_deref())
            ));
            if idx + 1 < entries.len() {
                out.push_str("    },\n");
            } else {
                out.push_str("    }\n");
            }
        }
        out.push_str("  ]\n");
    }
    out.push_str("}\n");
    out
}

struct ManifestTempGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for ManifestTempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Atomically write a manifest file by writing a sibling temp file and renaming it into place.
pub fn write_manifest_atomic(dest: &Path, content: &str) -> Result<(), String> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create manifest directory {}: {e}",
            parent.display()
        )
    })?;

    let seq = MANIFEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".convto-manifest-{}-{seq}.tmp", std::process::id()));
    let mut guard = ManifestTempGuard {
        path: tmp_path.clone(),
        armed: true,
    };

    let mut file = File::create(&tmp_path).map_err(|e| {
        format!(
            "Failed to create temporary manifest {}: {e}",
            tmp_path.display()
        )
    })?;
    file.write_all(content.as_bytes()).map_err(|e| {
        format!(
            "Failed to write temporary manifest {}: {e}",
            tmp_path.display()
        )
    })?;
    file.sync_all().map_err(|e| {
        format!(
            "Failed to flush temporary manifest {}: {e}",
            tmp_path.display()
        )
    })?;
    drop(file);

    fs::rename(&tmp_path, dest).map_err(|e| {
        format!(
            "Failed to commit manifest {} -> {}: {e}",
            tmp_path.display(),
            dest.display()
        )
    })?;
    guard.armed = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{parse_json, Value};

    #[test]
    fn formats_summary_human_and_json_for_savings_and_growth() {
        let mut s = BatchSummary::new("convert");
        s.total = 4;
        s.succeeded = 2;
        s.skipped = 1;
        s.failed = 1;
        s.input_bytes = 1_000_000;
        s.output_bytes = 600_000;

        let human = s.format_human();
        assert!(human.contains("Summary (convert):"), "{human}");
        assert!(
            human.contains("4 files (2 converted, 1 skipped, 1 failed)"),
            "{human}"
        );
        assert!(human.contains("-40.0%"), "{human}");

        // Growth displays `+` rather than `--`.
        s.output_bytes = 1_250_000;
        let grown = s.format_human();
        assert!(grown.contains("+25.0%"), "{grown}");
        assert!(!grown.contains("--"), "{grown}");

        let json_line = s.format_json_line();
        let parsed = parse_json(&json_line).unwrap();
        let Value::Object(fields) = parsed else {
            panic!("expected JSON object");
        };
        assert!(fields
            .iter()
            .any(|(k, v)| k == "status" && *v == Value::Str("summary".into())));
        assert!(fields
            .iter()
            .any(|(k, v)| k == "total" && *v == Value::Int(4)));
    }

    #[test]
    fn formats_and_atomically_writes_valid_json_manifest() {
        let mut summary = BatchSummary::new("convert");
        summary.total = 2;
        summary.succeeded = 1;
        summary.failed = 1;
        summary.input_bytes = 200;
        summary.output_bytes = 150;

        let entries = vec![
            ManifestEntry {
                source: PathBuf::from("a.json"),
                destination: Some(PathBuf::from("out").join("a.yaml")),
                destinations: vec![PathBuf::from("out").join("a.yaml")],
                source_format: Some("json".to_string()),
                target_format: Some("yaml".to_string()),
                input_bytes: Some(200),
                output_bytes: Some(150),
                status: "converted".to_string(),
                backend: Some("builtin".to_string()),
                error: None,
            },
            ManifestEntry {
                source: PathBuf::from("missing.json"),
                destination: None,
                destinations: Vec::new(),
                source_format: None,
                target_format: Some("yaml".to_string()),
                input_bytes: None,
                output_bytes: None,
                status: "error".to_string(),
                backend: None,
                error: Some("File not found".to_string()),
            },
        ];

        let json = format_manifest_json("0.3.0", &summary, &entries);
        let parsed = parse_json(&json).expect("manifest must be valid JSON");
        let Value::Object(top) = parsed else {
            panic!("expected top-level JSON object");
        };
        assert!(top
            .iter()
            .any(|(k, v)| k == "version" && *v == Value::Int(1)));
        assert!(top
            .iter()
            .any(|(k, v)| k == "operation" && *v == Value::Str("convert".into())));

        let dir = std::env::temp_dir().join(format!("convto-manifest-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let manifest_path = dir.join("nested").join("manifest.json");

        // Write twice to prove atomic replace works cleanly even when target already exists.
        write_manifest_atomic(&manifest_path, &json).unwrap();
        write_manifest_atomic(&manifest_path, &json).unwrap();

        let on_disk = fs::read_to_string(&manifest_path).unwrap();
        assert_eq!(on_disk, json);

        // No leftover temp files in the manifest directory.
        let leftover: Vec<_> = fs::read_dir(manifest_path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover.is_empty(), "leftover tmp files: {leftover:?}");

        let _ = fs::remove_dir_all(&dir);
    }
}
