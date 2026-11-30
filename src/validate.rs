use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::parse_data;
use crate::format::{detect_format, Family, Format};
use crate::shrink::format_bytes;

/// Validation outcome for a single structured data file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationRecord {
    pub path: PathBuf,
    pub format: Option<Format>,
    pub valid: bool,
    pub error: Option<String>,
    pub bytes: u64,
}

/// Aggregate result across one or more validated files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub valid: bool,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub files: Vec<ValidationRecord>,
}

/// Parse a `--from <fmt>` override, requiring a supported `Family::Data` format.
pub fn parse_data_format(raw: &str) -> Result<Format, String> {
    let Some(fmt) = Format::parse(raw) else {
        return Err(format!(
            "unknown format '{raw}' (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)"
        ));
    };
    if fmt.family() != Family::Data {
        return Err(format!(
            "format '{fmt}' ({}) is not a structured data format (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            fmt.family()
        ));
    }
    Ok(fmt)
}

/// Validate a single file's syntax and structure using `forced_format` or auto-detection.
pub fn validate_file(path: &Path, forced_format: Option<Format>) -> ValidationRecord {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return ValidationRecord {
                path: path.to_path_buf(),
                format: forced_format,
                valid: false,
                error: Some(format!("File not found: {}", path.display())),
                bytes: 0,
            };
        }
        Err(e) => {
            return ValidationRecord {
                path: path.to_path_buf(),
                format: forced_format,
                valid: false,
                error: Some(format!("Failed to stat {}: {e}", path.display())),
                bytes: 0,
            };
        }
    };

    if meta.is_dir() {
        return ValidationRecord {
            path: path.to_path_buf(),
            format: forced_format,
            valid: false,
            error: Some(format!(
                "Cannot validate directory: {} (pass -r/--recursive to scan directories)",
                path.display()
            )),
            bytes: 0,
        };
    }

    let bytes = meta.len();
    let fmt = match forced_format {
        Some(f) => {
            if f.family() != Family::Data {
                return ValidationRecord {
                    path: path.to_path_buf(),
                    format: Some(f),
                    valid: false,
                    error: Some(format!(
                        "Unsupported format '{f}' ({}): validate supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                        f.family()
                    )),
                    bytes,
                };
            }
            f
        }
        None => match detect_format(path) {
            Some(f) if f.family() == Family::Data => f,
            Some(f) => {
                return ValidationRecord {
                    path: path.to_path_buf(),
                    format: Some(f),
                    valid: false,
                    error: Some(format!(
                        "Unsupported format '{f}' ({}): validate supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                        f.family()
                    )),
                    bytes,
                };
            }
            None => {
                return ValidationRecord {
                    path: path.to_path_buf(),
                    format: None,
                    valid: false,
                    error: Some(
                        "Unrecognized structured data format (use --from <fmt>)".to_string(),
                    ),
                    bytes,
                };
            }
        },
    };

    let text = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return ValidationRecord {
                path: path.to_path_buf(),
                format: Some(fmt),
                valid: false,
                error: Some(format!("Failed to read UTF-8 text: {e}")),
                bytes,
            };
        }
    };

    match parse_data(&text, fmt) {
        Ok(_) => ValidationRecord {
            path: path.to_path_buf(),
            format: Some(fmt),
            valid: true,
            error: None,
            bytes,
        },
        Err(err) => ValidationRecord {
            path: path.to_path_buf(),
            format: Some(fmt),
            valid: false,
            error: Some(err),
            bytes,
        },
    }
}

/// Validate a sequence of files, stopping immediately on the first failure when `fail_fast` is true.
pub fn validate_paths(
    paths: &[PathBuf],
    forced_format: Option<Format>,
    fail_fast: bool,
) -> ValidationReport {
    let mut files = Vec::with_capacity(paths.len());
    let mut passed = 0usize;
    let mut failed = 0usize;

    for path in paths {
        let rec = validate_file(path, forced_format);
        let ok = rec.valid;
        files.push(rec);
        if ok {
            passed += 1;
        } else {
            failed += 1;
            if fail_fast {
                break;
            }
        }
    }

    ValidationReport {
        valid: failed == 0,
        total: files.len(),
        passed,
        failed,
        files,
    }
}

/// Format a `ValidationReport` as a deterministic single-document JSON report containing
/// `path`, `format`, `valid`, `error`, and `bytes` for every validated file.
pub fn format_validation_json(report: &ValidationReport) -> String {
    let mut out = String::with_capacity(128 + report.files.len() * 128);
    let _ = write!(
        out,
        "{{\"valid\":{},\"total\":{},\"passed\":{},\"failed\":{},\"files\":[",
        report.valid, report.total, report.passed, report.failed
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
        let _ = write!(out, ",\"valid\":{},\"error\":", rec.valid);
        match rec.error.as_deref() {
            Some(err) => write_json_quoted(err, &mut out),
            None => out.push_str("null"),
        }
        let _ = write!(out, ",\"bytes\":{}}}", rec.bytes);
    }
    out.push_str("]}\n");
    out
}

/// Format a `ValidationReport` for human-readable terminal output.
pub fn format_validation_text(report: &ValidationReport) -> String {
    if report.files.is_empty() {
        return "No matching structured data files found.\n".to_string();
    }
    let mut out = String::new();
    for rec in &report.files {
        let fmt_label = rec.format.map(Format::ext).unwrap_or("unknown");
        let size = format_bytes(rec.bytes);
        if rec.valid {
            let _ = writeln!(out, "OK   [{fmt_label}] {} ({size})", rec.path.display());
        } else {
            let msg = rec.error.as_deref().unwrap_or("validation failed");
            let _ = writeln!(
                out,
                "FAIL [{fmt_label}] {} ({size}): {msg}",
                rec.path.display()
            );
        }
    }
    let noun = if report.total == 1 { "file" } else { "files" };
    let _ = writeln!(
        out,
        "Validated {} {noun}: {} valid, {} invalid",
        report.total, report.passed, report.failed
    );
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
                "convto-validate-test-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, name: &str, content: &[u8]) -> PathBuf {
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
    fn validates_all_supported_formats_and_detects_syntax_errors() {
        let dir = TempDir::new("all-formats");
        let good_files = vec![
            dir.write("ok.json", br#"{"a":1}"#),
            dir.write("ok.jsonl", b"{\"id\":1}\n{\"id\":2}\n"),
            dir.write("ok.yaml", b"name: convto\nport: 8080\n"),
            dir.write("ok.toml", b"name = \"convto\"\nport = 8080\n"),
            dir.write("ok.ini", b"[server]\nhost = localhost\n"),
            dir.write(".env", b"APP_ENV=prod\nexport PORT=8080\n"),
            dir.write(
                "ok.xml",
                b"<?xml version=\"1.0\"?><app id=\"1\"><ok>yes</ok></app>",
            ),
            dir.write("ok.csv", b"name,age\nalice,30\n"),
            dir.write("ok.tsv", b"name\tage\nalice\t30\n"),
        ];

        let report = validate_paths(&good_files, None, false);
        assert!(report.valid);
        assert_eq!(report.total, 9);
        assert_eq!(report.passed, 9);
        assert_eq!(report.failed, 0);

        let json_out = format_validation_json(&report);
        let parsed = parse_json(&json_out).expect("valid validation JSON report");
        assert!(json_out.contains("\"valid\":true"));
        assert!(json_out.contains("\"format\":\"env\""));
        assert!(json_out.contains("\"format\":\"xml\""));
        let _ = parsed;

        let bad_xml = dir.write("bad.xml", b"<root><a></root>");
        let bad_env = dir.write("bad.env", b"=missing_key\n");
        let bad_json = dir.write("bad.json", b"{broken");
        let missing = dir.path.join("does_not_exist.json");

        let mixed = validate_paths(
            &[
                good_files[0].clone(),
                bad_xml.clone(),
                bad_env.clone(),
                bad_json.clone(),
                missing,
            ],
            None,
            false,
        );
        assert!(!mixed.valid);
        assert_eq!(mixed.total, 5);
        assert_eq!(mixed.passed, 1);
        assert_eq!(mixed.failed, 4);
        assert!(mixed.files[1]
            .error
            .as_deref()
            .unwrap()
            .contains("mismatched"));
        assert!(mixed.files[2]
            .error
            .as_deref()
            .unwrap()
            .contains("empty key"));
        assert!(mixed.files[4]
            .error
            .as_deref()
            .unwrap()
            .contains("File not found"));

        // Fail-fast stops right after the first failure.
        let fast = validate_paths(
            &[good_files[0].clone(), bad_xml, bad_env, bad_json],
            None,
            true,
        );
        assert!(!fast.valid);
        assert_eq!(fast.total, 2);
        assert_eq!(fast.passed, 1);
        assert_eq!(fast.failed, 1);
    }

    #[test]
    fn from_override_and_parse_data_format_work_cleanly() {
        let dir = TempDir::new("from-override");
        let blob = dir.write("payload.txt", b"<config><debug>true</debug></config>");
        let rec_auto = validate_file(&blob, None);
        assert!(!rec_auto.valid);

        let rec_xml = validate_file(&blob, Some(Format::Xml));
        assert!(rec_xml.valid);
        assert_eq!(rec_xml.format, Some(Format::Xml));
        assert_eq!(rec_xml.bytes, 36);

        assert_eq!(parse_data_format("env").unwrap(), Format::Env);
        assert_eq!(parse_data_format("dotenv").unwrap(), Format::Env);
        assert_eq!(parse_data_format("xml").unwrap(), Format::Xml);
        assert!(parse_data_format("png").is_err());
        assert!(parse_data_format("nope").is_err());
    }
}
