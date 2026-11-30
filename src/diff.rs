use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{emit_json_with_options, parse_data, DataFormatOptions, Value};
use crate::format::{detect_format, Family, Format};

/// Classification of a single semantic difference between two structured data values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Added,
    Removed,
    Changed,
    TypeChanged,
}

impl DiffKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Changed => "changed",
            Self::TypeChanged => "type_changed",
        }
    }
}

/// Output format for `convto diff`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffOutputFormat {
    Text,
    Json,
}

impl DiffOutputFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "human" => Some(Self::Text),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
        }
    }
}

/// A single recorded structural difference at a canonical JSON-like path (e.g. `$.server.port`).
#[derive(Debug, Clone, PartialEq)]
pub struct DiffChange {
    pub path: String,
    pub kind: DiffKind,
    pub left_type: Option<&'static str>,
    pub right_type: Option<&'static str>,
    pub left: Option<Value>,
    pub right: Option<Value>,
}

/// Result of comparing two `Value` trees semantically.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffReport {
    pub equal: bool,
    pub total_changes: usize,
    pub truncated: bool,
    pub changes: Vec<DiffChange>,
}

/// Result of semantically comparing two structured data files on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    pub left_path: PathBuf,
    pub left_format: Format,
    pub right_path: PathBuf,
    pub right_format: Format,
    pub report: DiffReport,
}

/// Validate a `--max-changes` limit (`>= 1`).
pub fn parse_max_changes(raw: &str) -> Result<usize, String> {
    match raw.trim().parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(format!(
            "invalid --max-changes '{raw}' (expected integer >= 1)"
        )),
    }
}

fn value_type_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) | Value::Float(_) => "number",
        Value::Str(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn int_eq_float(i: i64, f: f64) -> bool {
    if !f.is_finite() || f.fract() != 0.0 {
        return false;
    }
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if f < (i64::MIN as f64) || f >= TWO_POW_63 {
        return false;
    }
    let fi = f as i64;
    fi == i && (i as f64) == f
}

fn format_child_key(parent: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && !key.as_bytes()[0].is_ascii_digit()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if simple {
        format!("{parent}.{key}")
    } else {
        let mut out = String::with_capacity(parent.len() + key.len() + 4);
        out.push_str(parent);
        out.push('[');
        write_json_quoted(key, &mut out);
        out.push(']');
        out
    }
}

struct DiffCollector {
    max_changes: Option<usize>,
    total_changes: usize,
    changes: Vec<DiffChange>,
}

impl DiffCollector {
    fn new(max_changes: Option<usize>) -> Self {
        Self {
            max_changes,
            total_changes: 0,
            changes: Vec::new(),
        }
    }

    fn record(
        &mut self,
        path: String,
        kind: DiffKind,
        left: Option<&Value>,
        right: Option<&Value>,
    ) {
        self.total_changes += 1;
        if self
            .max_changes
            .map_or(true, |limit| self.changes.len() < limit)
        {
            self.changes.push(DiffChange {
                path,
                kind,
                left_type: left.map(value_type_name),
                right_type: right.map(value_type_name),
                left: left.cloned(),
                right: right.cloned(),
            });
        }
    }

    fn diff_node(&mut self, path: &str, left: &Value, right: &Value) {
        match (left, right) {
            (Value::Null, Value::Null) => {}
            (Value::Bool(a), Value::Bool(b)) => {
                if a != b {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Str(a), Value::Str(b)) => {
                if a != b {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Int(a), Value::Int(b)) => {
                if a != b {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Float(a), Value::Float(b)) => {
                let same = if a.is_nan() && b.is_nan() {
                    true
                } else {
                    a == b
                };
                if !same {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Int(a), Value::Float(b)) => {
                if !int_eq_float(*a, *b) {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Float(a), Value::Int(b)) => {
                if !int_eq_float(*b, *a) {
                    self.record(path.to_string(), DiffKind::Changed, Some(left), Some(right));
                }
            }
            (Value::Array(la), Value::Array(ra)) => {
                let common = la.len().min(ra.len());
                for idx in 0..common {
                    let child_path = format!("{path}[{idx}]");
                    self.diff_node(&child_path, &la[idx], &ra[idx]);
                }
                for (offset, lv) in la[common..].iter().enumerate() {
                    let idx = common + offset;
                    self.record(format!("{path}[{idx}]"), DiffKind::Removed, Some(lv), None);
                }
                for (offset, rv) in ra[common..].iter().enumerate() {
                    let idx = common + offset;
                    self.record(format!("{path}[{idx}]"), DiffKind::Added, None, Some(rv));
                }
            }
            (Value::Object(lo), Value::Object(ro)) => {
                let mut lmap: HashMap<&str, &Value> = HashMap::with_capacity(lo.len());
                let mut keys: BTreeSet<&str> = BTreeSet::new();
                for (k, v) in lo {
                    lmap.insert(k.as_str(), v);
                    keys.insert(k.as_str());
                }
                let mut rmap: HashMap<&str, &Value> = HashMap::with_capacity(ro.len());
                for (k, v) in ro {
                    rmap.insert(k.as_str(), v);
                    keys.insert(k.as_str());
                }
                for key in keys {
                    let child_path = format_child_key(path, key);
                    match (lmap.get(key), rmap.get(key)) {
                        (Some(&lv), Some(&rv)) => self.diff_node(&child_path, lv, rv),
                        (Some(&lv), None) => {
                            self.record(child_path, DiffKind::Removed, Some(lv), None);
                        }
                        (None, Some(&rv)) => {
                            self.record(child_path, DiffKind::Added, None, Some(rv));
                        }
                        (None, None) => {}
                    }
                }
            }
            _ => {
                self.record(
                    path.to_string(),
                    DiffKind::TypeChanged,
                    Some(left),
                    Some(right),
                );
            }
        }
    }

    fn finish(self) -> DiffReport {
        let truncated = self.total_changes > self.changes.len();
        DiffReport {
            equal: self.total_changes == 0,
            total_changes: self.total_changes,
            truncated,
            changes: self.changes,
        }
    }
}

/// Compare two `Value` trees semantically, ignoring object key order and formatting.
pub fn diff_values(left: &Value, right: &Value, max_changes: Option<usize>) -> DiffReport {
    let mut collector = DiffCollector::new(max_changes);
    collector.diff_node("$", left, right);
    collector.finish()
}

fn load_structured_file(path: &Path) -> Result<(Format, Value), String> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot diff directory: {}", path.display()));
    }
    let fmt = detect_format(path).ok_or_else(|| {
        format!(
            "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            path.display()
        )
    })?;
    if fmt.family() != Family::Data {
        return Err(format!(
            "{} is {} ({}), not a structured data file (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            path.display(),
            fmt,
            fmt.family()
        ));
    }
    let text =
        fs::read_to_string(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let val = parse_data(&text, fmt)
        .map_err(|e| format!("Failed to parse {} as {fmt}: {e}", path.display()))?;
    Ok((fmt, val))
}

/// Semantically diff two structured data files (including cross-format pairs such as YAML vs JSON).
pub fn diff_files(
    left: &Path,
    right: &Path,
    max_changes: Option<usize>,
) -> Result<FileDiff, String> {
    let (left_format, left_val) = load_structured_file(left)?;
    let (right_format, right_val) = load_structured_file(right)?;
    let report = diff_values(&left_val, &right_val, max_changes);
    Ok(FileDiff {
        left_path: left.to_path_buf(),
        left_format,
        right_path: right.to_path_buf(),
        right_format,
        report,
    })
}

fn compact_sorted_json(val: &Value) -> String {
    let opts = DataFormatOptions {
        compact: true,
        sort_keys: true,
        indent: None,
    };
    let s = emit_json_with_options(val, &opts);
    s.trim_end_matches('\n').to_string()
}

/// Render a `FileDiff` as concise human-readable text.
pub fn format_diff_text(diff: &FileDiff) -> String {
    if diff.report.equal {
        return format!(
            "No differences ({} [{}] == {} [{}])\n",
            diff.left_path.display(),
            diff.left_format,
            diff.right_path.display(),
            diff.right_format
        );
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "--- {} ({})",
        diff.left_path.display(),
        diff.left_format
    );
    let _ = writeln!(
        out,
        "+++ {} ({})",
        diff.right_path.display(),
        diff.right_format
    );

    for change in &diff.report.changes {
        match change.kind {
            DiffKind::Added => {
                let rv = change
                    .right
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let _ = writeln!(out, "+ {}: {}", change.path, rv);
            }
            DiffKind::Removed => {
                let lv = change
                    .left
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let _ = writeln!(out, "- {}: {}", change.path, lv);
            }
            DiffKind::Changed => {
                let lv = change
                    .left
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let rv = change
                    .right
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let _ = writeln!(out, "~ {}: {} -> {}", change.path, lv, rv);
            }
            DiffKind::TypeChanged => {
                let lt = change.left_type.unwrap_or("unknown");
                let rt = change.right_type.unwrap_or("unknown");
                let lv = change
                    .left
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let rv = change
                    .right
                    .as_ref()
                    .map(compact_sorted_json)
                    .unwrap_or_else(|| "null".to_string());
                let _ = writeln!(out, "! {}: ({lt}) {lv} -> ({rt}) {rv}", change.path);
            }
        }
    }

    if diff.report.truncated {
        let _ = writeln!(
            out,
            "... showing {} of {} changes (use --max-changes to adjust)",
            diff.report.changes.len(),
            diff.report.total_changes
        );
    } else {
        let noun = if diff.report.total_changes == 1 {
            "change"
        } else {
            "changes"
        };
        let _ = writeln!(out, "{} {noun} found.", diff.report.total_changes);
    }
    out
}

/// Render a `FileDiff` as deterministic machine-readable JSON.
pub fn format_diff_json(diff: &FileDiff) -> String {
    let mut out = String::with_capacity(256 + diff.report.changes.len() * 96);
    let _ = write!(out, "{{\"equal\":{},\"left\":", diff.report.equal);
    write_json_quoted(&diff.left_path.display().to_string(), &mut out);
    out.push_str(",\"left_format\":");
    write_json_quoted(diff.left_format.ext(), &mut out);
    out.push_str(",\"right\":");
    write_json_quoted(&diff.right_path.display().to_string(), &mut out);
    out.push_str(",\"right_format\":");
    write_json_quoted(diff.right_format.ext(), &mut out);
    let _ = write!(
        out,
        ",\"total_changes\":{},\"truncated\":{},\"changes\":[",
        diff.report.total_changes, diff.report.truncated
    );
    for (idx, change) in diff.report.changes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"path\":");
        write_json_quoted(&change.path, &mut out);
        out.push_str(",\"kind\":");
        write_json_quoted(change.kind.as_str(), &mut out);
        out.push_str(",\"left_type\":");
        match change.left_type {
            Some(t) => write_json_quoted(t, &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\"right_type\":");
        match change.right_type {
            Some(t) => write_json_quoted(t, &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\"left\":");
        match change.left {
            Some(ref v) => out.push_str(&compact_sorted_json(v)),
            None => out.push_str("null"),
        }
        out.push_str(",\"right\":");
        match change.right {
            Some(ref v) => out.push_str(&compact_sorted_json(v)),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIFF_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = DIFF_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("convto-diff-test-{label}-{pid}-{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp diff test dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn semantic_diff_ignores_key_order_and_numeric_int_float_equivalence() {
        let a = parse_json(
            r#"{
              "z": 1,
              "server": { "port": 8080, "host": "127.0.0.1" },
              "items": [{"b": 2, "a": 1.0}]
            }"#,
        )
        .unwrap();
        let b = parse_json(
            r#"{
              "items": [{"a": 1, "b": 2.0}],
              "server": { "host": "127.0.0.1", "port": 8080 },
              "z": 1.0
            }"#,
        )
        .unwrap();
        let report = diff_values(&a, &b, None);
        assert!(report.equal);
        assert_eq!(report.total_changes, 0);
        assert!(!report.truncated);
        assert!(report.changes.is_empty());

        // Precision boundary: 2^53 + 1 must NOT compare equal to (2^53) as f64.
        let big_int = Value::Int((1i64 << 53) + 1);
        let rounded_f64 = Value::Float((1i64 << 53) as f64);
        let big_diff = diff_values(&big_int, &rounded_f64, None);
        assert!(!big_diff.equal);
        assert_eq!(big_diff.changes[0].kind, DiffKind::Changed);
    }

    #[test]
    fn reports_added_removed_changed_type_changed_and_special_key_paths() {
        let a = parse_json(
            r#"{
              "server": {"host": "localhost", "port": 8080, "tls": false},
              "items": [{"name": "a"}, {"name": "b"}, {"name": "c"}],
              "weird.key": 1,
              "removed_only": "bye"
            }"#,
        )
        .unwrap();
        let b = parse_json(
            r#"{
              "server": {"host": "localhost", "port": "8080", "tls": true},
              "items": [{"name": "a"}, {"name": "B"}],
              "weird.key": 2,
              "added_only": [1, 2]
            }"#,
        )
        .unwrap();

        let report = diff_values(&a, &b, None);
        assert!(!report.equal);
        assert_eq!(report.total_changes, 7);
        assert!(!report.truncated);

        let by_path: HashMap<&str, &DiffChange> = report
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c))
            .collect();
        assert_eq!(by_path["$.added_only"].kind, DiffKind::Added);
        assert_eq!(by_path["$.removed_only"].kind, DiffKind::Removed);
        assert_eq!(by_path["$.items[1].name"].kind, DiffKind::Changed);
        assert_eq!(by_path["$.items[2]"].kind, DiffKind::Removed);
        assert_eq!(by_path["$.server.port"].kind, DiffKind::TypeChanged);
        assert_eq!(by_path["$.server.port"].left_type, Some("number"));
        assert_eq!(by_path["$.server.port"].right_type, Some("string"));
        assert_eq!(by_path["$.server.tls"].kind, DiffKind::Changed);
        assert_eq!(by_path["$[\"weird.key\"]"].kind, DiffKind::Changed);

        // --max-changes caps returned entries while keeping exact total_changes and truncated=true.
        let capped = diff_values(&a, &b, Some(2));
        assert!(!capped.equal);
        assert_eq!(capped.total_changes, 7);
        assert!(capped.truncated);
        assert_eq!(capped.changes.len(), 2);
    }

    #[test]
    fn cross_format_file_diff_and_formatters_work_across_all_data_formats() {
        let dir = TempDir::new("cross_format");
        let yaml_path = dir.path.join("config.yaml");
        let json_path = dir.path.join("config.json");
        let toml_path = dir.path.join("config.toml");

        fs::write(
            &yaml_path,
            "server:\n  port: 8080\n  host: 127.0.0.1\nname: convto\n",
        )
        .unwrap();
        fs::write(
            &json_path,
            r#"{"name": "convto", "server": {"host": "127.0.0.1", "port": 8080}}"#,
        )
        .unwrap();
        fs::write(
            &toml_path,
            "name = \"convto\"\n\n[server]\nhost = \"0.0.0.0\"\nport = 9090\n",
        )
        .unwrap();

        let eq = diff_files(&yaml_path, &json_path, None).unwrap();
        assert!(eq.report.equal);
        let eq_text = format_diff_text(&eq);
        assert!(eq_text.starts_with("No differences ("), "{eq_text}");
        let eq_json = format_diff_json(&eq);
        let parsed_eq = parse_json(&eq_json).unwrap();
        assert!(matches!(parsed_eq, Value::Object(_)));

        let neq = diff_files(&toml_path, &json_path, Some(1)).unwrap();
        assert!(!neq.report.equal);
        assert_eq!(neq.report.total_changes, 2);
        assert!(neq.report.truncated);
        let neq_text = format_diff_text(&neq);
        assert!(neq_text.contains("$.server.host"), "{neq_text}");
        assert!(neq_text.contains("showing 1 of 2 changes"), "{neq_text}");
        let neq_json = format_diff_json(&neq);
        let Value::Object(top) = parse_json(&neq_json).unwrap() else {
            panic!("expected JSON diff object");
        };
        assert!(top
            .iter()
            .any(|(k, v)| k == "equal" && *v == Value::Bool(false)));
        assert!(top
            .iter()
            .any(|(k, v)| k == "total_changes" && *v == Value::Int(2)));
        assert!(top
            .iter()
            .any(|(k, v)| k == "truncated" && *v == Value::Bool(true)));

        // Non-data files return clear errors.
        let png_path = dir.path.join("img.png");
        fs::write(&png_path, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(diff_files(&png_path, &json_path, None).is_err());

        // Validation of --max-changes and --format.
        assert_eq!(parse_max_changes("1"), Ok(1));
        assert_eq!(parse_max_changes("50"), Ok(50));
        assert!(parse_max_changes("0").is_err());
        assert!(parse_max_changes("-5").is_err());
        assert!(parse_max_changes("abc").is_err());
        assert_eq!(
            DiffOutputFormat::parse("text"),
            Some(DiffOutputFormat::Text)
        );
        assert_eq!(
            DiffOutputFormat::parse("JSON"),
            Some(DiffOutputFormat::Json)
        );
        assert_eq!(DiffOutputFormat::parse("xml"), None);
    }
}
