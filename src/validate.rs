use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{parse_data, Value};
use crate::format::{detect_format, Family, Format};
use crate::schema::{validate_value_against_schema_with_coercion, SchemaViolation};
use crate::shrink::format_bytes;

/// Validation outcome for a single structured data file (or stdin `-`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationRecord {
    pub path: PathBuf,
    pub format: Option<Format>,
    pub valid: bool,
    pub error: Option<String>,
    pub bytes: u64,
    pub violations: Vec<SchemaViolation>,
}

/// Aggregate result across one or more validated files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub valid: bool,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub schema: Option<PathBuf>,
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

fn validate_parsed_text(
    path: PathBuf,
    fmt: Format,
    bytes: u64,
    text: &str,
    schema: Option<&Value>,
) -> ValidationRecord {
    match parse_data(text, fmt) {
        Ok(val) => match schema {
            Some(schema_val) => {
                let coerce_delimited = matches!(fmt, Format::Csv | Format::Tsv);
                match validate_value_against_schema_with_coercion(
                    &val,
                    schema_val,
                    coerce_delimited,
                ) {
                    Ok(violations) if violations.is_empty() => ValidationRecord {
                        path,
                        format: Some(fmt),
                        valid: true,
                        error: None,
                        bytes,
                        violations,
                    },
                    Ok(violations) => {
                        let count = violations.len();
                        let noun = if count == 1 {
                            "violation"
                        } else {
                            "violations"
                        };
                        ValidationRecord {
                            path,
                            format: Some(fmt),
                            valid: false,
                            error: Some(format!("{count} schema {noun}")),
                            bytes,
                            violations,
                        }
                    }
                    Err(err) => ValidationRecord {
                        path,
                        format: Some(fmt),
                        valid: false,
                        error: Some(err),
                        bytes,
                        violations: Vec::new(),
                    },
                }
            }
            None => ValidationRecord {
                path,
                format: Some(fmt),
                valid: true,
                error: None,
                bytes,
                violations: Vec::new(),
            },
        },
        Err(err) => ValidationRecord {
            path,
            format: Some(fmt),
            valid: false,
            error: Some(err),
            bytes,
            violations: Vec::new(),
        },
    }
}

/// Validate structured data read from `reader` (e.g. stdin `-`), defaulting to JSON when
/// `forced_format` is `None`, and optionally enforcing a Draft 2020-12 JSON Schema.
pub fn validate_reader_with_schema<R: Read>(
    mut reader: R,
    forced_format: Option<Format>,
    schema: Option<&Value>,
) -> ValidationRecord {
    let fmt = forced_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return ValidationRecord {
            path: PathBuf::from("-"),
            format: Some(fmt),
            valid: false,
            error: Some(format!(
                "Unsupported format '{fmt}' ({}): validate supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                fmt.family()
            )),
            bytes: 0,
            violations: Vec::new(),
        };
    }
    let mut text = String::new();
    if let Err(e) = reader.read_to_string(&mut text) {
        return ValidationRecord {
            path: PathBuf::from("-"),
            format: Some(fmt),
            valid: false,
            error: Some(format!("Failed to read UTF-8 text from stdin: {e}")),
            bytes: 0,
            violations: Vec::new(),
        };
    }
    let bytes = text.len() as u64;
    validate_parsed_text(PathBuf::from("-"), fmt, bytes, &text, schema)
}

/// Validate a single file's syntax and structure using `forced_format` or auto-detection.
pub fn validate_file(path: &Path, forced_format: Option<Format>) -> ValidationRecord {
    validate_file_with_schema(path, forced_format, None)
}

/// Validate a single file (or stdin when `path == "-"`) for syntax/structure and optionally
/// against a Draft 2020-12 JSON Schema.
pub fn validate_file_with_schema(
    path: &Path,
    forced_format: Option<Format>,
    schema: Option<&Value>,
) -> ValidationRecord {
    if path == Path::new("-") {
        return validate_reader_with_schema(std::io::stdin().lock(), forced_format, schema);
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return ValidationRecord {
                path: path.to_path_buf(),
                format: forced_format,
                valid: false,
                error: Some(format!("File not found: {}", path.display())),
                bytes: 0,
                violations: Vec::new(),
            };
        }
        Err(e) => {
            return ValidationRecord {
                path: path.to_path_buf(),
                format: forced_format,
                valid: false,
                error: Some(format!("Failed to stat {}: {e}", path.display())),
                bytes: 0,
                violations: Vec::new(),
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
            violations: Vec::new(),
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
                    violations: Vec::new(),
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
                    violations: Vec::new(),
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
                    violations: Vec::new(),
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
                violations: Vec::new(),
            };
        }
    };

    validate_parsed_text(path.to_path_buf(), fmt, bytes, &text, schema)
}

/// Validate a sequence of files, stopping immediately on the first failure when `fail_fast` is true.
pub fn validate_paths(
    paths: &[PathBuf],
    forced_format: Option<Format>,
    fail_fast: bool,
) -> ValidationReport {
    validate_paths_with_schema(paths, forced_format, fail_fast, None)
}

/// Validate a sequence of files (or stdin `-`) with an optional pre-loaded JSON Schema,
/// stopping immediately on the first failure when `fail_fast` is true.
pub fn validate_paths_with_schema(
    paths: &[PathBuf],
    forced_format: Option<Format>,
    fail_fast: bool,
    schema: Option<(&Path, &Value)>,
) -> ValidationReport {
    let mut files = Vec::with_capacity(paths.len());
    let mut passed = 0usize;
    let mut failed = 0usize;
    let schema_val = schema.map(|(_, v)| v);

    for path in paths {
        let rec = validate_file_with_schema(path, forced_format, schema_val);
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
        schema: schema.map(|(p, _)| p.to_path_buf()),
        files,
    }
}

/// Format a `ValidationReport` as a deterministic single-document JSON report containing
/// `path`, `format`, `valid`, `error`, `bytes`, and (when validating against a schema)
/// `schema` plus per-file `violations: [{path, keyword, message}]`.
pub fn format_validation_json(report: &ValidationReport) -> String {
    let mut out = String::with_capacity(128 + report.files.len() * 160);
    let _ = write!(
        out,
        "{{\"valid\":{},\"total\":{},\"passed\":{},\"failed\":{}",
        report.valid, report.total, report.passed, report.failed
    );
    if let Some(ref schema_path) = report.schema {
        out.push_str(",\"schema\":");
        write_json_quoted(&schema_path.display().to_string(), &mut out);
    }
    out.push_str(",\"files\":[");
    let include_violations = report.schema.is_some();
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
        let _ = write!(out, ",\"bytes\":{}", rec.bytes);
        if include_violations || !rec.violations.is_empty() {
            out.push_str(",\"violations\":[");
            for (v_idx, violation) in rec.violations.iter().enumerate() {
                if v_idx > 0 {
                    out.push(',');
                }
                out.push_str("{\"path\":");
                write_json_quoted(&violation.path, &mut out);
                out.push_str(",\"keyword\":");
                write_json_quoted(&violation.keyword, &mut out);
                out.push_str(",\"message\":");
                write_json_quoted(&violation.message, &mut out);
                out.push('}');
            }
            out.push(']');
        }
        out.push('}');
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
            for violation in &rec.violations {
                let _ = writeln!(
                    out,
                    "  - {} [{}]: {}",
                    violation.path, violation.keyword, violation.message
                );
            }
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

    #[test]
    fn validates_files_and_reader_against_schemas_and_formats_reports() {
        let dir = TempDir::new("schema-enforce");
        let schema_path = dir.write(
            "users.schema.json",
            br#"{
              "type": "object",
              "required": ["users"],
              "properties": {
                "users": {
                  "type": "array",
                  "items": {
                    "type": "object",
                    "required": ["id", "email"],
                    "properties": {
                      "id": {"type": "integer", "minimum": 1},
                      "email": {"type": "string", "format": "email"}
                    },
                    "additionalProperties": false
                  }
                }
              }
            }"#,
        );
        let schema_val = crate::schema::load_schema_file(&schema_path).unwrap();

        let good_yaml = dir.write(
            "good.yaml",
            b"users:\n  - id: 1\n    email: alice@example.com\n",
        );
        let bad_json = dir.write(
            "bad.json",
            br#"{"users":[{"id":1,"email":"a@example.com"},{"id":0,"email":"bad","extra":true}]}"#,
        );

        let report = validate_paths_with_schema(
            &[good_yaml, bad_json],
            None,
            false,
            Some((&schema_path, &schema_val)),
        );
        assert!(!report.valid);
        assert_eq!(report.passed, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.files[0].violations.len(), 0);
        assert_eq!(report.files[1].violations.len(), 3);
        assert_eq!(report.files[1].violations[0].path, "$.users[1].id");
        assert_eq!(report.files[1].violations[0].keyword, "minimum");
        assert_eq!(report.files[1].violations[1].path, "$.users[1].email");
        assert_eq!(report.files[1].violations[1].keyword, "format");
        assert_eq!(report.files[1].violations[2].path, "$.users[1].extra");
        assert_eq!(
            report.files[1].violations[2].keyword,
            "additionalProperties"
        );

        let text = format_validation_text(&report);
        assert!(text.contains("3 schema violations"));
        assert!(text.contains("$.users[1].email [format]:"));
        assert!(text.contains("$.users[1].extra [additionalProperties]:"));

        let json_out = format_validation_json(&report);
        assert!(parse_json(&json_out).is_ok());
        assert!(json_out.contains("\"schema\":"));
        assert!(json_out.contains("\"violations\":["));
        assert!(json_out.contains("\"path\":\"$.users[1].email\""));
        assert!(json_out.contains("\"keyword\":\"format\""));

        // Reader / stdin helper works cleanly with optional schema and --from override.
        let ok_reader = validate_reader_with_schema(
            "users:\n  - id: 2\n    email: bob@example.org\n".as_bytes(),
            Some(Format::Yaml),
            Some(&schema_val),
        );
        assert!(ok_reader.valid);
        assert_eq!(ok_reader.path, PathBuf::from("-"));

        let bad_reader = validate_reader_with_schema(
            br#"{"users":[{"id":2}]}"#.as_slice(),
            None,
            Some(&schema_val),
        );
        assert!(!bad_reader.valid);
        assert_eq!(bad_reader.violations[0].path, "$.users[0].email");
        assert_eq!(bad_reader.violations[0].keyword, "required");
    }
}
