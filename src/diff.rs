use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{emit_json_with_options, parse_data, DataFormatOptions, Value};
use crate::format::{detect_format, Family, Format};
use crate::patch::{JsonPointer, PatchOp, MAX_PATCH_DEPTH};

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
    Patch,
    MergePatch,
}

impl DiffOutputFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "human" => Some(Self::Text),
            "json" => Some(Self::Json),
            "patch" | "json-patch" | "rfc6902" => Some(Self::Patch),
            "merge-patch" | "json-merge-patch" | "rfc7396" => Some(Self::MergePatch),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
            Self::Patch => "patch",
            Self::MergePatch => "merge-patch",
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

/// Result of generating an RFC 6902 JSON Patch between two structured data files.
#[derive(Debug, Clone, PartialEq)]
pub struct FilePatchDiff {
    pub left_path: PathBuf,
    pub left_format: Format,
    pub right_path: PathBuf,
    pub right_format: Format,
    pub equal: bool,
    pub ops: Vec<PatchOp>,
}

/// Encode a single RFC 6901 JSON Pointer reference token (`~` -> `~0`, `/` -> `~1`).
pub fn escape_json_pointer_token(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    for ch in token.chars() {
        match ch {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            other => out.push(other),
        }
    }
    out
}

/// Encode a slice of decoded reference tokens into an RFC 6901 JSON Pointer string.
pub fn encode_json_pointer(tokens: &[String]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for tok in tokens {
        out.push('/');
        for ch in tok.chars() {
            match ch {
                '~' => out.push_str("~0"),
                '/' => out.push_str("~1"),
                other => out.push(other),
            }
        }
    }
    out
}

fn make_pointer(tokens: &[String]) -> JsonPointer {
    JsonPointer {
        raw: encode_json_pointer(tokens),
        tokens: tokens.to_vec(),
    }
}

fn collect_patch_ops(
    tokens: &mut Vec<String>,
    left: &Value,
    right: &Value,
    include_test_ops: bool,
    ops: &mut Vec<PatchOp>,
) -> Result<(), String> {
    if tokens.len() > MAX_PATCH_DEPTH {
        return Err(format!(
            "diff nesting depth exceeds maximum RFC 6902 pointer depth ({MAX_PATCH_DEPTH})"
        ));
    }

    match (left, right) {
        (Value::Null, Value::Null) => Ok(()),
        (Value::Bool(a), Value::Bool(b)) if a == b => Ok(()),
        (Value::Str(a), Value::Str(b)) if a == b => Ok(()),
        (Value::Int(a), Value::Int(b)) if a == b => Ok(()),
        (Value::Float(a), Value::Float(b)) if (a.is_nan() && b.is_nan()) || a == b => Ok(()),
        (Value::Int(a), Value::Float(b)) if int_eq_float(*a, *b) => Ok(()),
        (Value::Float(a), Value::Int(b)) if int_eq_float(*b, *a) => Ok(()),
        (Value::Array(la), Value::Array(ra)) => {
            let common = la.len().min(ra.len());
            for idx in 0..common {
                tokens.push(idx.to_string());
                collect_patch_ops(tokens, &la[idx], &ra[idx], include_test_ops, ops)?;
                tokens.pop();
            }
            if la.len() > ra.len() {
                // Remove trailing elements from highest index down so earlier indices stay valid.
                for idx in (common..la.len()).rev() {
                    tokens.push(idx.to_string());
                    if tokens.len() > MAX_PATCH_DEPTH {
                        tokens.pop();
                        return Err(format!(
                            "diff nesting depth exceeds maximum RFC 6902 pointer depth ({MAX_PATCH_DEPTH})"
                        ));
                    }
                    let ptr = make_pointer(tokens);
                    if include_test_ops {
                        ops.push(PatchOp::Test {
                            path: ptr.clone(),
                            value: la[idx].clone(),
                        });
                    }
                    ops.push(PatchOp::Remove { path: ptr });
                    tokens.pop();
                }
            } else if ra.len() > la.len() {
                // Append trailing elements sequentially with the RFC 6902 `/-` suffix.
                for rv in &ra[common..] {
                    tokens.push("-".to_string());
                    if tokens.len() > MAX_PATCH_DEPTH {
                        tokens.pop();
                        return Err(format!(
                            "diff nesting depth exceeds maximum RFC 6902 pointer depth ({MAX_PATCH_DEPTH})"
                        ));
                    }
                    ops.push(PatchOp::Add {
                        path: make_pointer(tokens),
                        value: rv.clone(),
                    });
                    tokens.pop();
                }
            }
            Ok(())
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
                tokens.push(key.to_string());
                match (lmap.get(key), rmap.get(key)) {
                    (Some(&lv), Some(&rv)) => {
                        collect_patch_ops(tokens, lv, rv, include_test_ops, ops)?;
                    }
                    (Some(&lv), None) => {
                        if tokens.len() > MAX_PATCH_DEPTH {
                            tokens.pop();
                            return Err(format!(
                                "diff nesting depth exceeds maximum RFC 6902 pointer depth ({MAX_PATCH_DEPTH})"
                            ));
                        }
                        let ptr = make_pointer(tokens);
                        if include_test_ops {
                            ops.push(PatchOp::Test {
                                path: ptr.clone(),
                                value: lv.clone(),
                            });
                        }
                        ops.push(PatchOp::Remove { path: ptr });
                    }
                    (None, Some(&rv)) => {
                        if tokens.len() > MAX_PATCH_DEPTH {
                            tokens.pop();
                            return Err(format!(
                                "diff nesting depth exceeds maximum RFC 6902 pointer depth ({MAX_PATCH_DEPTH})"
                            ));
                        }
                        ops.push(PatchOp::Add {
                            path: make_pointer(tokens),
                            value: rv.clone(),
                        });
                    }
                    (None, None) => {}
                }
                tokens.pop();
            }
            Ok(())
        }
        _ => {
            let ptr = make_pointer(tokens);
            if include_test_ops {
                ops.push(PatchOp::Test {
                    path: ptr.clone(),
                    value: left.clone(),
                });
            }
            ops.push(PatchOp::Replace {
                path: ptr,
                value: right.clone(),
            });
            Ok(())
        }
    }
}

/// Generate a deterministic RFC 6902 JSON Patch transforming `left` into `right`.
///
/// When `include_test_ops` is `true`, emits a guarding `test` op with the expected
/// pre-image value immediately before every `replace` or `remove` op.
pub fn diff_to_patch(
    left: &Value,
    right: &Value,
    include_test_ops: bool,
) -> Result<Vec<PatchOp>, String> {
    let mut tokens = Vec::new();
    let mut ops = Vec::new();
    collect_patch_ops(&mut tokens, left, right, include_test_ops, &mut ops)?;
    Ok(ops)
}

/// Generate an RFC 6902 JSON Patch transforming `left` file into `right` file across any
/// supported structured data formats (json, jsonl, yaml, toml, ini, env, xml, csv, tsv).
pub fn diff_files_to_patch(
    left: &Path,
    right: &Path,
    include_test_ops: bool,
) -> Result<FilePatchDiff, String> {
    let (left_format, left_val) = load_structured_file(left)?;
    let (right_format, right_val) = load_structured_file(right)?;
    let ops = diff_to_patch(&left_val, &right_val, include_test_ops)?;
    let equal = ops.is_empty();
    Ok(FilePatchDiff {
        left_path: left.to_path_buf(),
        left_format,
        right_path: right.to_path_buf(),
        right_format,
        equal,
        ops,
    })
}

/// Convert a slice of `PatchOp` operations into a canonical RFC 6902 JSON `Value::Array`.
pub fn patch_ops_to_value(ops: &[PatchOp]) -> Value {
    let items = ops
        .iter()
        .map(|op| match op {
            PatchOp::Add { path, value } => Value::Object(vec![
                ("op".to_string(), Value::Str("add".to_string())),
                ("path".to_string(), Value::Str(path.raw.clone())),
                ("value".to_string(), value.clone()),
            ]),
            PatchOp::Remove { path } => Value::Object(vec![
                ("op".to_string(), Value::Str("remove".to_string())),
                ("path".to_string(), Value::Str(path.raw.clone())),
            ]),
            PatchOp::Replace { path, value } => Value::Object(vec![
                ("op".to_string(), Value::Str("replace".to_string())),
                ("path".to_string(), Value::Str(path.raw.clone())),
                ("value".to_string(), value.clone()),
            ]),
            PatchOp::Move { from, path } => Value::Object(vec![
                ("op".to_string(), Value::Str("move".to_string())),
                ("from".to_string(), Value::Str(from.raw.clone())),
                ("path".to_string(), Value::Str(path.raw.clone())),
            ]),
            PatchOp::Copy { from, path } => Value::Object(vec![
                ("op".to_string(), Value::Str("copy".to_string())),
                ("from".to_string(), Value::Str(from.raw.clone())),
                ("path".to_string(), Value::Str(path.raw.clone())),
            ]),
            PatchOp::Test { path, value } => Value::Object(vec![
                ("op".to_string(), Value::Str("test".to_string())),
                ("path".to_string(), Value::Str(path.raw.clone())),
                ("value".to_string(), value.clone()),
            ]),
        })
        .collect();
    Value::Array(items)
}

/// Render RFC 6902 JSON Patch operations as deterministic JSON text.
pub fn format_patch_json(ops: &[PatchOp], opts: &DataFormatOptions) -> String {
    let val = patch_ops_to_value(ops);
    emit_json_with_options(&val, opts)
}

/// Result of generating an RFC 7396 JSON Merge Patch between two structured data files.
#[derive(Debug, Clone, PartialEq)]
pub struct FileMergePatchDiff {
    pub left_path: PathBuf,
    pub left_format: Format,
    pub right_path: PathBuf,
    pub right_format: Format,
    pub equal: bool,
    pub patch: Value,
}

fn check_merge_patch_value_depth(val: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_PATCH_DEPTH {
        return Err(format!(
            "diff nesting depth exceeds maximum RFC 7396 depth ({MAX_PATCH_DEPTH})"
        ));
    }
    match val {
        Value::Array(items) => {
            for item in items {
                check_merge_patch_value_depth(item, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(entries) => {
            for (_, v) in entries {
                check_merge_patch_value_depth(v, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_inserted_merge_patch_value(
    path: &str,
    val: &Value,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_PATCH_DEPTH {
        return Err(format!(
            "diff nesting depth exceeds maximum RFC 7396 depth ({MAX_PATCH_DEPTH})"
        ));
    }
    match val {
        Value::Object(entries) => {
            // Apply last-wins semantics for duplicate keys, then inspect recursively.
            // Arrays are intentionally NOT inspected for nested null object members because
            // RFC 7396 replaces arrays wholesale without stripping nulls inside elements.
            let mut map: HashMap<&str, &Value> = HashMap::with_capacity(entries.len());
            let mut keys: BTreeSet<&str> = BTreeSet::new();
            for (k, v) in entries {
                map.insert(k.as_str(), v);
                keys.insert(k.as_str());
            }
            for key in keys {
                if let Some(&child) = map.get(key) {
                    let child_path = format_child_key(path, key);
                    if matches!(child, Value::Null) {
                        return Err(format!(
                            "cannot represent literal null object member at '{child_path}' in RFC 7396 merge patch (null deletes keys); use --patch (RFC 6902) instead"
                        ));
                    }
                    validate_inserted_merge_patch_value(&child_path, child, depth + 1)?;
                }
            }
            Ok(())
        }
        Value::Array(_) => check_merge_patch_value_depth(val, depth),
        _ => Ok(()),
    }
}

fn values_equal_merge(left: &Value, right: &Value, depth: usize) -> Result<bool, String> {
    if depth > MAX_PATCH_DEPTH {
        return Err(format!(
            "diff nesting depth exceeds maximum RFC 7396 depth ({MAX_PATCH_DEPTH})"
        ));
    }
    match (left, right) {
        (Value::Null, Value::Null) => Ok(true),
        (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
        (Value::Str(a), Value::Str(b)) => Ok(a == b),
        (Value::Int(a), Value::Int(b)) => Ok(a == b),
        (Value::Float(a), Value::Float(b)) => Ok((a.is_nan() && b.is_nan()) || a == b),
        (Value::Int(a), Value::Float(b)) => Ok(int_eq_float(*a, *b)),
        (Value::Float(a), Value::Int(b)) => Ok(int_eq_float(*b, *a)),
        (Value::Array(la), Value::Array(ra)) => {
            if la.len() != ra.len() {
                return Ok(false);
            }
            for (lv, rv) in la.iter().zip(ra.iter()) {
                if !values_equal_merge(lv, rv, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Object(lo), Value::Object(ro)) => {
            let mut lmap: HashMap<&str, &Value> = HashMap::with_capacity(lo.len());
            for (k, v) in lo {
                lmap.insert(k.as_str(), v);
            }
            let mut rmap: HashMap<&str, &Value> = HashMap::with_capacity(ro.len());
            for (k, v) in ro {
                rmap.insert(k.as_str(), v);
            }
            if lmap.len() != rmap.len() {
                return Ok(false);
            }
            for (k, lv) in lmap {
                let Some(rv) = rmap.get(k) else {
                    return Ok(false);
                };
                if !values_equal_merge(lv, rv, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn diff_merge_patch_inner(
    path: &str,
    left: &Value,
    right: &Value,
    depth: usize,
) -> Result<(Value, bool), String> {
    if depth > MAX_PATCH_DEPTH {
        return Err(format!(
            "diff nesting depth exceeds maximum RFC 7396 depth ({MAX_PATCH_DEPTH})"
        ));
    }
    match (left, right) {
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
            let mut entries: Vec<(String, Value)> = Vec::new();
            for key in keys {
                let child_path = format_child_key(path, key);
                match (lmap.get(key), rmap.get(key)) {
                    (Some(&lv), Some(&rv)) => {
                        let (child_patch, child_equal) =
                            diff_merge_patch_inner(&child_path, lv, rv, depth + 1)?;
                        if !child_equal {
                            if matches!(child_patch, Value::Null) {
                                return Err(format!(
                                    "cannot represent literal null object member at '{child_path}' in RFC 7396 merge patch (null deletes keys); use --patch (RFC 6902) instead"
                                ));
                            }
                            entries.push((key.to_string(), child_patch));
                        }
                    }
                    (Some(_), None) => {
                        if depth + 1 > MAX_PATCH_DEPTH {
                            return Err(format!(
                                "diff nesting depth exceeds maximum RFC 7396 depth ({MAX_PATCH_DEPTH})"
                            ));
                        }
                        entries.push((key.to_string(), Value::Null));
                    }
                    (None, Some(&rv)) => {
                        if matches!(rv, Value::Null) {
                            return Err(format!(
                                "cannot represent literal null object member at '{child_path}' in RFC 7396 merge patch (null deletes keys); use --patch (RFC 6902) instead"
                            ));
                        }
                        validate_inserted_merge_patch_value(&child_path, rv, depth + 1)?;
                        entries.push((key.to_string(), rv.clone()));
                    }
                    (None, None) => {}
                }
            }
            let equal = entries.is_empty();
            Ok((Value::Object(entries), equal))
        }
        _ => {
            validate_inserted_merge_patch_value(path, right, depth)?;
            let equal = values_equal_merge(left, right, depth)?;
            // For non-object roots, RFC 7396 replaces the whole target, so returning `right`
            // keeps even an equal non-object patch (e.g. `[1, 2]`) round-trip safe.
            Ok((right.clone(), equal))
        }
    }
}

/// Generate a deterministic RFC 7396 JSON Merge Patch transforming `left` into `right`.
///
/// Rejects added or modified object members whose value is `null` (including inside
/// newly inserted objects), because RFC 7396 uses `null` to delete object members.
/// Unchanged `null` members, a root `null`, and `null` elements inside arrays are
/// preserved accurately.
pub fn diff_to_merge_patch(left: &Value, right: &Value) -> Result<Value, String> {
    diff_merge_patch_inner("$", left, right, 0).map(|(patch, _)| patch)
}

/// Generate an RFC 7396 JSON Merge Patch transforming `left` file into `right` file across
/// any supported structured data formats (json, jsonl, yaml, toml, ini, env, xml, csv, tsv).
pub fn diff_files_to_merge_patch(left: &Path, right: &Path) -> Result<FileMergePatchDiff, String> {
    let (left_format, left_val) = load_structured_file(left)?;
    let (right_format, right_val) = load_structured_file(right)?;
    let (patch, equal) = diff_merge_patch_inner("$", &left_val, &right_val, 0)?;
    Ok(FileMergePatchDiff {
        left_path: left.to_path_buf(),
        left_format,
        right_path: right.to_path_buf(),
        right_format,
        equal,
        patch,
    })
}

/// Render an RFC 7396 JSON Merge Patch document as deterministic JSON text.
pub fn format_merge_patch_json(patch: &Value, opts: &DataFormatOptions) -> String {
    emit_json_with_options(patch, opts)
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
        assert_eq!(
            DiffOutputFormat::parse("patch"),
            Some(DiffOutputFormat::Patch)
        );
        assert_eq!(
            DiffOutputFormat::parse("rfc6902"),
            Some(DiffOutputFormat::Patch)
        );
        assert_eq!(
            DiffOutputFormat::parse("json-patch"),
            Some(DiffOutputFormat::Patch)
        );
        assert_eq!(DiffOutputFormat::parse("xml"), None);
    }

    #[test]
    fn diff_to_patch_handles_pointers_arrays_root_replace_and_test_ops() {
        use crate::patch::{apply_patch, parse_patch_ops, PatchError};

        let left = parse_json(
            r#"{
              "a/b": 1,
              "c~d": "old",
              "drop": [10, 20],
              "arr": [1, 2, 3, 4],
              "grow": ["x"],
              "nested": {"keep": true, "flip": 1}
            }"#,
        )
        .unwrap();
        let right = parse_json(
            r#"{
              "a/b": 2,
              "c~d": "new",
              "add/tilde~key": {"k": "v"},
              "arr": [1, 99],
              "grow": ["x", "y", "z"],
              "nested": {"keep": true, "flip": "one"}
            }"#,
        )
        .unwrap();

        for include_test_ops in [false, true] {
            let ops = diff_to_patch(&left, &right, include_test_ops).unwrap();
            assert!(!ops.is_empty());
            let json = format_patch_json(&ops, &DataFormatOptions::default());
            let reparsed = parse_patch_ops(&parse_json(&json).unwrap()).unwrap();
            assert_eq!(reparsed, ops);
            let patched = apply_patch(&left, &reparsed).unwrap();
            assert!(
                diff_values(&patched, &right, None).equal,
                "patched mismatch (test_ops={include_test_ops}): {patched:?} vs {right:?}"
            );
            if include_test_ops {
                assert!(ops.iter().any(|op| matches!(op, PatchOp::Test { .. })));
                // Mutating a guarded field on left must cause PatchError::TestFailed.
                let drifted = parse_json(
                    r#"{
                      "a/b": 999,
                      "c~d": "old",
                      "drop": [10, 20],
                      "arr": [1, 2, 3, 4],
                      "grow": ["x"],
                      "nested": {"keep": true, "flip": 1}
                    }"#,
                )
                .unwrap();
                assert!(matches!(
                    apply_patch(&drifted, &reparsed),
                    Err(PatchError::TestFailed { .. })
                ));
            }
        }

        // Equal trees emit an empty patch array.
        let eq_ops = diff_to_patch(&left, &left, true).unwrap();
        assert!(eq_ops.is_empty());
        assert_eq!(
            format_patch_json(&eq_ops, &DataFormatOptions::default()),
            "[]\n"
        );

        // Root type replacement uses empty JSON Pointer "".
        let root_ops =
            diff_to_patch(&Value::Int(7), &Value::Array(vec![Value::Bool(true)]), true).unwrap();
        assert_eq!(root_ops.len(), 2);
        let root_patched = apply_patch(&Value::Int(7), &root_ops).unwrap();
        assert!(diff_values(&root_patched, &Value::Array(vec![Value::Bool(true)]), None).equal);
    }

    #[test]
    fn diff_to_patch_randomized_round_trip_500_trees() {
        use crate::patch::{apply_patch, parse_patch_ops};

        struct Rng(u64);
        impl Rng {
            fn next(&mut self) -> u64 {
                let mut x = self.0;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.0 = x;
                x
            }
            fn gen_val(&mut self, depth: usize) -> Value {
                let max_kind = if depth >= 3 { 5 } else { 7 };
                match self.next() % max_kind {
                    0 => Value::Null,
                    1 => Value::Bool(self.next() % 2 == 0),
                    2 => Value::Int((self.next() % 20) as i64 - 10),
                    3 => Value::Float(((self.next() % 20) as f64) * 0.5),
                    4 => {
                        const SAMPLES: [&str; 6] = ["", "a", "x/y", "m~n", "0", "~1/~0"];
                        Value::Str(SAMPLES[(self.next() as usize) % SAMPLES.len()].to_string())
                    }
                    5 => {
                        let len = (self.next() % 4) as usize;
                        Value::Array((0..len).map(|_| self.gen_val(depth + 1)).collect())
                    }
                    _ => {
                        const KEYS: [&str; 7] = ["a", "b", "c/d", "e~f", "", "0", "tilde~0/slash"];
                        let len = (self.next() % 4) as usize;
                        let mut entries = Vec::with_capacity(len);
                        let mut seen = BTreeSet::new();
                        for _ in 0..len {
                            let k = KEYS[(self.next() as usize) % KEYS.len()];
                            if seen.insert(k) {
                                entries.push((k.to_string(), self.gen_val(depth + 1)));
                            }
                        }
                        Value::Object(entries)
                    }
                }
            }
        }

        let mut rng = Rng(0xC047_0D1F_F690_2ABC);
        for case in 0..500 {
            let left = rng.gen_val(0);
            let right = rng.gen_val(0);
            let test_ops = case % 2 == 1;
            let ops = diff_to_patch(&left, &right, test_ops).expect("generate patch");
            let rendered = format_patch_json(&ops, &DataFormatOptions::default());
            let parsed_val = parse_json(&rendered).expect("patch must be valid JSON");
            let reparsed = parse_patch_ops(&parsed_val).expect("patch must parse as RFC 6902");
            let patched = apply_patch(&left, &reparsed).expect("patch must apply cleanly");
            assert!(
                diff_values(&patched, &right, None).equal,
                "case {case} failed round-trip: left={left:?}, right={right:?}, ops={ops:?}, patched={patched:?}"
            );
        }
    }
}
