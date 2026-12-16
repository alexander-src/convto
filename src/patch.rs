use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::data::{
    emit_data_with_options, emit_json_with_options, parse_data, DataFormatOptions, Value,
};
use crate::format::{detect_format, format_from_path, Family, Format};
use crate::merge::write_file_atomic;

/// Maximum JSON Pointer depth and post-patch nesting depth allowed.
pub const MAX_PATCH_DEPTH: usize = 128;

/// A parsed RFC 6901 JSON Pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPointer {
    pub raw: String,
    pub tokens: Vec<String>,
}

/// A single parsed RFC 6902 JSON Patch operation.
#[derive(Debug, Clone, PartialEq)]
pub enum PatchOp {
    Add {
        path: JsonPointer,
        value: Value,
    },
    Remove {
        path: JsonPointer,
    },
    Replace {
        path: JsonPointer,
        value: Value,
    },
    Move {
        from: JsonPointer,
        path: JsonPointer,
    },
    Copy {
        from: JsonPointer,
        path: JsonPointer,
    },
    Test {
        path: JsonPointer,
        value: Value,
    },
}

/// Error returned when parsing or applying an RFC 6902 JSON Patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    /// A `test` operation failed because the target value did not match (CLI exit code 1).
    TestFailed {
        op_index: usize,
        path: String,
        expected: String,
        actual: String,
    },
    /// Invalid patch document, pointer syntax, missing target, self-move cycle, format, or I/O error (CLI exit code 2).
    Invalid(String),
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TestFailed {
                op_index,
                path,
                expected,
                actual,
            } => write!(
                f,
                "patch test failed at op #{op_index} (path '{path}'): expected {expected}, got {actual}"
            ),
            Self::Invalid(msg) => f.write_str(msg),
        }
    }
}

/// Execution mode for `patch_file`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PatchMode {
    /// Write patched output to stdout (or to `out_path` when set).
    #[default]
    Emit,
    /// Atomically replace the input document file in place.
    InPlace,
    /// Dry-run: verify patch applies cleanly without writing output.
    Check,
}

/// Options controlling `patch_file`.
#[derive(Debug, Clone, Default)]
pub struct PatchOptions<'a> {
    pub from_format: Option<Format>,
    pub target_format: Option<Format>,
    pub data_format: DataFormatOptions,
    pub out_path: Option<&'a Path>,
    pub mode: PatchMode,
    /// When `true`, interpret the patch file as an RFC 7396 JSON Merge Patch instead of RFC 6902.
    pub merge_patch: bool,
}

/// Result produced by `patch_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchOutput {
    pub input_format: Format,
    pub patch_format: Format,
    pub output_format: Format,
    pub ops_applied: usize,
    pub rendered: String,
    pub output_path: Option<PathBuf>,
    pub output_bytes: usize,
}

/// Parse an RFC 6901 JSON Pointer string into decoded reference tokens.
///
/// - `""` refers to the root document (`tokens = []`).
/// - Non-empty pointers must start with `'/'`.
/// - Decodes `~1` -> `/` and `~0` -> `~` in a single pass, rejecting invalid `~` escapes.
pub fn parse_json_pointer(raw: &str) -> Result<JsonPointer, String> {
    if raw.is_empty() {
        return Ok(JsonPointer {
            raw: String::new(),
            tokens: Vec::new(),
        });
    }
    let Some(rest) = raw.strip_prefix('/') else {
        return Err(format!(
            "invalid JSON Pointer '{raw}': non-empty pointer must start with '/'"
        ));
    };

    let mut tokens = Vec::new();
    for segment in rest.split('/') {
        if tokens.len() >= MAX_PATCH_DEPTH {
            return Err(format!(
                "JSON Pointer '{raw}' exceeds maximum depth of {MAX_PATCH_DEPTH}"
            ));
        }
        if !segment.contains('~') {
            tokens.push(segment.to_string());
            continue;
        }
        let mut decoded = String::with_capacity(segment.len());
        let mut chars = segment.chars();
        while let Some(ch) = chars.next() {
            if ch == '~' {
                match chars.next() {
                    Some('0') => decoded.push('~'),
                    Some('1') => decoded.push('/'),
                    Some(other) => {
                        return Err(format!(
                            "invalid escape '~{other}' in JSON Pointer '{raw}' (expected ~0 or ~1)"
                        ));
                    }
                    None => {
                        return Err(format!(
                            "trailing '~' in JSON Pointer '{raw}' (expected ~0 or ~1)"
                        ));
                    }
                }
            } else {
                decoded.push(ch);
            }
        }
        tokens.push(decoded);
    }

    Ok(JsonPointer {
        raw: raw.to_string(),
        tokens,
    })
}

fn parse_strict_array_index(token: &str, pointer: &str) -> Result<usize, String> {
    if token == "0" {
        return Ok(0);
    }
    let bytes = token.as_bytes();
    if bytes.is_empty() || !matches!(bytes[0], b'1'..=b'9') || !bytes.iter().all(u8::is_ascii_digit)
    {
        return Err(format!(
            "invalid array index '{token}' in JSON Pointer '{pointer}' (leading zeros and non-digits are disallowed by RFC 6901)"
        ));
    }
    token
        .parse::<usize>()
        .map_err(|_| format!("array index '{token}' out of range in JSON Pointer '{pointer}'"))
}

fn value_kind_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "number",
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

fn effective_object_entries(entries: &[(String, Value)]) -> Vec<(&str, &Value)> {
    if entries.len() <= 1 {
        return entries.iter().map(|(k, v)| (k.as_str(), v)).collect();
    }
    let mut out: Vec<(&str, &Value)> = Vec::with_capacity(entries.len());
    let mut positions: HashMap<&str, usize> = HashMap::with_capacity(entries.len());
    for (k, v) in entries {
        if let Some(&idx) = positions.get(k.as_str()) {
            out[idx].1 = v;
        } else {
            positions.insert(k.as_str(), out.len());
            out.push((k.as_str(), v));
        }
    }
    out
}

fn values_equal(a: &Value, b: &Value, depth: usize) -> bool {
    if depth > MAX_PATCH_DEPTH {
        return false;
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => int_eq_float(*i, *f),
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| values_equal(x, y, depth + 1))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            let ex = effective_object_entries(xs);
            let ey = effective_object_entries(ys);
            if ex.len() != ey.len() {
                return false;
            }
            let my: HashMap<&str, &Value> = ey.into_iter().collect();
            ex.into_iter()
                .all(|(k, vx)| my.get(k).is_some_and(|vy| values_equal(vx, vy, depth + 1)))
        }
        _ => false,
    }
}

fn check_value_depth(val: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_PATCH_DEPTH {
        return Err(format!(
            "patched document exceeds maximum nesting depth of {MAX_PATCH_DEPTH}"
        ));
    }
    match val {
        Value::Array(items) => {
            for item in items {
                check_value_depth(item, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(entries) => {
            for (_, v) in entries {
                check_value_depth(v, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn compact_preview(val: &Value) -> String {
    let mut s = emit_json_with_options(
        val,
        &DataFormatOptions {
            compact: true,
            sort_keys: false,
            indent: None,
        },
    );
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    if s.chars().count() > 80 {
        let mut short: String = s.chars().take(77).collect();
        short.push_str("...");
        short
    } else {
        s
    }
}

fn get_field<'a>(entries: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    entries
        .iter()
        .rev()
        .find_map(|(k, v)| if k == name { Some(v) } else { None })
}

/// Parse an RFC 6902 patch array `Value` into validated `PatchOp` entries.
pub fn parse_patch_ops(val: &Value) -> Result<Vec<PatchOp>, PatchError> {
    let Value::Array(items) = val else {
        return Err(PatchError::Invalid(format!(
            "RFC 6902 patch document must be an array of operations (got {})",
            value_kind_name(val)
        )));
    };

    let mut ops = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Value::Object(entries) = item else {
            return Err(PatchError::Invalid(format!(
                "patch operation #{idx} must be an object (got {})",
                value_kind_name(item)
            )));
        };

        let op_name = match get_field(entries, "op") {
            Some(Value::Str(s)) => s.as_str(),
            Some(other) => {
                return Err(PatchError::Invalid(format!(
                    "patch op #{idx} member 'op' must be a string (got {})",
                    value_kind_name(other)
                )));
            }
            None => {
                return Err(PatchError::Invalid(format!(
                    "patch op #{idx} is missing required member 'op'"
                )));
            }
        };

        let path_str = match get_field(entries, "path") {
            Some(Value::Str(s)) => s.as_str(),
            Some(other) => {
                return Err(PatchError::Invalid(format!(
                    "patch op #{idx} ({op_name}) member 'path' must be a string (got {})",
                    value_kind_name(other)
                )));
            }
            None => {
                return Err(PatchError::Invalid(format!(
                    "patch op #{idx} ({op_name}) is missing required member 'path'"
                )));
            }
        };
        let path = parse_json_pointer(path_str)
            .map_err(|e| PatchError::Invalid(format!("patch op #{idx} ({op_name}): {e}")))?;

        let parsed = match op_name {
            "add" => {
                let value = get_field(entries, "value").cloned().ok_or_else(|| {
                    PatchError::Invalid(format!(
                        "patch op #{idx} (add) is missing required member 'value'"
                    ))
                })?;
                PatchOp::Add { path, value }
            }
            "remove" => PatchOp::Remove { path },
            "replace" => {
                let value = get_field(entries, "value").cloned().ok_or_else(|| {
                    PatchError::Invalid(format!(
                        "patch op #{idx} (replace) is missing required member 'value'"
                    ))
                })?;
                PatchOp::Replace { path, value }
            }
            "move" => {
                let from_str = match get_field(entries, "from") {
                    Some(Value::Str(s)) => s.as_str(),
                    Some(other) => {
                        return Err(PatchError::Invalid(format!(
                            "patch op #{idx} (move) member 'from' must be a string (got {})",
                            value_kind_name(other)
                        )));
                    }
                    None => {
                        return Err(PatchError::Invalid(format!(
                            "patch op #{idx} (move) is missing required member 'from'"
                        )));
                    }
                };
                let from = parse_json_pointer(from_str)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (move): {e}")))?;
                // RFC 6902 §4.4: `from` must not be a proper prefix of `path`.
                if path.tokens.len() > from.tokens.len()
                    && path.tokens[..from.tokens.len()] == from.tokens[..]
                {
                    return Err(PatchError::Invalid(format!(
                        "patch op #{idx} (move): 'from' pointer '{}' cannot be a proper prefix of 'path' '{}'",
                        from.raw, path.raw
                    )));
                }
                PatchOp::Move { from, path }
            }
            "copy" => {
                let from_str = match get_field(entries, "from") {
                    Some(Value::Str(s)) => s.as_str(),
                    Some(other) => {
                        return Err(PatchError::Invalid(format!(
                            "patch op #{idx} (copy) member 'from' must be a string (got {})",
                            value_kind_name(other)
                        )));
                    }
                    None => {
                        return Err(PatchError::Invalid(format!(
                            "patch op #{idx} (copy) is missing required member 'from'"
                        )));
                    }
                };
                let from = parse_json_pointer(from_str)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (copy): {e}")))?;
                PatchOp::Copy { from, path }
            }
            "test" => {
                let value = get_field(entries, "value").cloned().ok_or_else(|| {
                    PatchError::Invalid(format!(
                        "patch op #{idx} (test) is missing required member 'value'"
                    ))
                })?;
                PatchOp::Test { path, value }
            }
            other => {
                return Err(PatchError::Invalid(format!(
                    "patch op #{idx} has unsupported operation '{other}' (expected add, remove, replace, move, copy, or test)"
                )));
            }
        };
        ops.push(parsed);
    }

    Ok(ops)
}

fn unwrap_toml_patch_array(val: Value) -> Result<Value, PatchError> {
    if matches!(val, Value::Array(_)) {
        return Ok(val);
    }
    if let Value::Object(entries) = &val {
        if entries.len() == 1
            && matches!(entries[0].0.as_str(), "ops" | "patch" | "items")
            && matches!(entries[0].1, Value::Array(_))
        {
            if let Value::Object(mut owned) = val {
                return Ok(owned.remove(0).1);
            }
        }
    }
    Err(PatchError::Invalid(
        "TOML patch document must define a single array of tables named [[ops]], [[patch]], or [[items]]"
            .to_string(),
    ))
}

fn resolve_ref<'a>(root: &'a Value, pointer: &JsonPointer) -> Result<&'a Value, String> {
    let mut cur = root;
    for token in &pointer.tokens {
        match cur {
            Value::Object(entries) => {
                cur = entries
                    .iter()
                    .rev()
                    .find_map(|(k, v)| if k == token { Some(v) } else { None })
                    .ok_or_else(|| {
                        format!(
                            "target path '{}' not found (missing key '{token}')",
                            pointer.raw
                        )
                    })?;
            }
            Value::Array(items) => {
                let idx = parse_strict_array_index(token, &pointer.raw)?;
                cur = items.get(idx).ok_or_else(|| {
                    format!(
                        "target path '{}' not found (index {idx} out of bounds for array of length {})",
                        pointer.raw,
                        items.len()
                    )
                })?;
            }
            other => {
                return Err(format!(
                    "target path '{}' cannot traverse {} at token '{token}'",
                    pointer.raw,
                    value_kind_name(other)
                ));
            }
        }
    }
    Ok(cur)
}

fn resolve_parent_mut<'a>(
    root: &'a mut Value,
    parent_tokens: &[String],
    full_pointer: &str,
) -> Result<&'a mut Value, String> {
    let mut cur = root;
    for token in parent_tokens {
        match cur {
            Value::Object(entries) => {
                let pos = entries
                    .iter()
                    .rposition(|(k, _)| k == token)
                    .ok_or_else(|| {
                        format!(
                            "parent path for '{full_pointer}' does not exist (missing key '{token}')"
                        )
                    })?;
                cur = &mut entries[pos].1;
            }
            Value::Array(items) => {
                let idx = parse_strict_array_index(token, full_pointer)?;
                let len = items.len();
                cur = items.get_mut(idx).ok_or_else(|| {
                    format!(
                        "parent path for '{full_pointer}' does not exist (index {idx} out of bounds for array of length {len})"
                    )
                })?;
            }
            other => {
                return Err(format!(
                    "parent path for '{full_pointer}' cannot traverse {} at token '{token}'",
                    value_kind_name(other)
                ));
            }
        }
    }
    Ok(cur)
}

fn apply_add(root: &mut Value, pointer: &JsonPointer, value: Value) -> Result<(), String> {
    let Some((last, parent_tokens)) = pointer.tokens.split_last() else {
        *root = value;
        return Ok(());
    };
    let parent = resolve_parent_mut(root, parent_tokens, &pointer.raw)?;
    match parent {
        Value::Object(entries) => {
            if let Some(pos) = entries.iter().rposition(|(k, _)| k == last) {
                entries[pos].1 = value;
            } else {
                entries.push((last.clone(), value));
            }
            Ok(())
        }
        Value::Array(items) => {
            if last == "-" {
                items.push(value);
                return Ok(());
            }
            let idx = parse_strict_array_index(last, &pointer.raw)?;
            if idx > items.len() {
                return Err(format!(
                    "cannot add at '{}': index {idx} exceeds array length {}",
                    pointer.raw,
                    items.len()
                ));
            }
            items.insert(idx, value);
            Ok(())
        }
        other => Err(format!(
            "cannot add at '{}': parent is {} (expected object or array)",
            pointer.raw,
            value_kind_name(other)
        )),
    }
}

fn apply_remove(root: &mut Value, pointer: &JsonPointer) -> Result<Value, String> {
    let Some((last, parent_tokens)) = pointer.tokens.split_last() else {
        return Err("cannot remove the root document ('')".to_string());
    };
    let parent = resolve_parent_mut(root, parent_tokens, &pointer.raw)?;
    match parent {
        Value::Object(entries) => {
            let pos = entries
                .iter()
                .rposition(|(k, _)| k == last)
                .ok_or_else(|| {
                    format!(
                        "cannot remove '{}': key '{last}' does not exist",
                        pointer.raw
                    )
                })?;
            let (_, removed) = entries.remove(pos);
            // Remove any earlier shadowed duplicate keys with the same name.
            entries.retain(|(k, _)| k != last);
            Ok(removed)
        }
        Value::Array(items) => {
            let idx = parse_strict_array_index(last, &pointer.raw)?;
            if idx >= items.len() {
                return Err(format!(
                    "cannot remove '{}': index {idx} out of bounds for array of length {}",
                    pointer.raw,
                    items.len()
                ));
            }
            Ok(items.remove(idx))
        }
        other => Err(format!(
            "cannot remove '{}': parent is {} (expected object or array)",
            pointer.raw,
            value_kind_name(other)
        )),
    }
}

fn apply_replace(root: &mut Value, pointer: &JsonPointer, value: Value) -> Result<(), String> {
    let Some((last, parent_tokens)) = pointer.tokens.split_last() else {
        *root = value;
        return Ok(());
    };
    let parent = resolve_parent_mut(root, parent_tokens, &pointer.raw)?;
    match parent {
        Value::Object(entries) => {
            let pos = entries
                .iter()
                .rposition(|(k, _)| k == last)
                .ok_or_else(|| {
                    format!(
                        "cannot replace '{}': key '{last}' does not exist",
                        pointer.raw
                    )
                })?;
            entries[pos].1 = value;
            Ok(())
        }
        Value::Array(items) => {
            let idx = parse_strict_array_index(last, &pointer.raw)?;
            if idx >= items.len() {
                return Err(format!(
                    "cannot replace '{}': index {idx} out of bounds for array of length {}",
                    pointer.raw,
                    items.len()
                ));
            }
            items[idx] = value;
            Ok(())
        }
        other => Err(format!(
            "cannot replace '{}': parent is {} (expected object or array)",
            pointer.raw,
            value_kind_name(other)
        )),
    }
}

/// Apply RFC 6902 patch operations transactionally to a cloned copy of `doc`.
///
/// If any operation fails (including `test`), the original `doc` is untouched.
pub fn apply_patch(doc: &Value, ops: &[PatchOp]) -> Result<Value, PatchError> {
    let mut working = doc.clone();

    for (idx, op) in ops.iter().enumerate() {
        match op {
            PatchOp::Add { path, value } => {
                apply_add(&mut working, path, value.clone())
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (add): {e}")))?;
            }
            PatchOp::Remove { path } => {
                apply_remove(&mut working, path)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (remove): {e}")))?;
            }
            PatchOp::Replace { path, value } => {
                apply_replace(&mut working, path, value.clone())
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (replace): {e}")))?;
            }
            PatchOp::Move { from, path } => {
                if from.tokens == path.tokens {
                    let _ = resolve_ref(&working, from)
                        .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (move): {e}")))?;
                } else {
                    let moved = apply_remove(&mut working, from)
                        .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (move): {e}")))?;
                    apply_add(&mut working, path, moved)
                        .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (move): {e}")))?;
                }
            }
            PatchOp::Copy { from, path } => {
                let copied = resolve_ref(&working, from)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (copy): {e}")))?
                    .clone();
                apply_add(&mut working, path, copied)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (copy): {e}")))?;
                check_value_depth(&working, 0)
                    .map_err(|e| PatchError::Invalid(format!("patch op #{idx} (copy): {e}")))?;
            }
            PatchOp::Test { path, value } => match resolve_ref(&working, path) {
                Ok(actual) => {
                    if !values_equal(actual, value, 0) {
                        return Err(PatchError::TestFailed {
                            op_index: idx,
                            path: path.raw.clone(),
                            expected: compact_preview(value),
                            actual: compact_preview(actual),
                        });
                    }
                }
                Err(_) => {
                    return Err(PatchError::TestFailed {
                        op_index: idx,
                        path: path.raw.clone(),
                        expected: compact_preview(value),
                        actual: "<missing>".to_string(),
                    });
                }
            },
        }
    }

    check_value_depth(&working, 0).map_err(PatchError::Invalid)?;
    Ok(working)
}

fn apply_merge_patch_inner(
    target: &Value,
    patch: &Value,
    depth: usize,
    edits: &mut usize,
) -> Result<Value, PatchError> {
    if depth > MAX_PATCH_DEPTH {
        return Err(PatchError::Invalid(format!(
            "merge patch exceeds maximum nesting depth of {MAX_PATCH_DEPTH}"
        )));
    }
    let Value::Object(patch_entries) = patch else {
        *edits += 1;
        return Ok(patch.clone());
    };

    let target_was_object = matches!(target, Value::Object(_));
    let mut out: Vec<Option<(String, Value)>> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    if let Value::Object(target_entries) = target {
        for (k, v) in effective_object_entries(target_entries) {
            positions.insert(k.to_string(), out.len());
            out.push(Some((k.to_string(), v.clone())));
        }
    }

    let effective_patch = effective_object_entries(patch_entries);
    if !target_was_object && effective_patch.is_empty() {
        *edits += 1;
    }

    for (name, val) in effective_patch {
        if matches!(val, Value::Null) {
            *edits += 1;
            if let Some(idx) = positions.remove(name) {
                out[idx] = None;
            }
        } else if let Some(&idx) = positions.get(name) {
            if let Some((_, ref mut existing)) = out[idx] {
                *existing = apply_merge_patch_inner(existing, val, depth + 1, edits)?;
            }
        } else {
            let merged = apply_merge_patch_inner(&Value::Null, val, depth + 1, edits)?;
            positions.insert(name.to_string(), out.len());
            out.push(Some((name.to_string(), merged)));
        }
    }

    Ok(Value::Object(out.into_iter().flatten().collect()))
}

fn apply_merge_patch_counted(target: &Value, patch: &Value) -> Result<(Value, usize), PatchError> {
    let mut edits = 0usize;
    let merged = apply_merge_patch_inner(target, patch, 0, &mut edits)?;
    check_value_depth(&merged, 0).map_err(PatchError::Invalid)?;
    Ok((merged, edits))
}

/// Apply an RFC 7396 JSON Merge Patch to a cloned copy of `target`.
///
/// Object members mapped to `null` are removed; other object members merge
/// recursively; arrays and scalar values replace the target value wholesale.
/// The original `target` is never mutated.
pub fn apply_merge_patch(target: &Value, patch: &Value) -> Result<Value, PatchError> {
    apply_merge_patch_counted(target, patch).map(|(val, _)| val)
}

fn load_raw_patch_value(path: &Path) -> Result<(Format, Value), PatchError> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin()
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| PatchError::Invalid(format!("Failed to read patch from stdin: {e}")))?;
        let parsed = parse_data(&text, Format::Json).map_err(|e| {
            PatchError::Invalid(format!("Failed to parse stdin patch as json: {e}"))
        })?;
        return Ok((Format::Json, parsed));
    }

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(PatchError::Invalid(format!(
                "Patch file not found: {}",
                path.display()
            )));
        }
        Err(e) => {
            return Err(PatchError::Invalid(format!(
                "Failed to stat patch {}: {e}",
                path.display()
            )));
        }
    };
    if meta.is_dir() {
        return Err(PatchError::Invalid(format!(
            "Patch path is a directory, not a file: {}",
            path.display()
        )));
    }
    let fmt = match detect_format(path) {
        Some(f @ (Format::Json | Format::Yaml | Format::Toml)) => f,
        Some(other) => {
            return Err(PatchError::Invalid(format!(
                "Unsupported patch file format '{other}' for {} (expected json, yaml, or toml)",
                path.display()
            )));
        }
        None => {
            return Err(PatchError::Invalid(format!(
                "Unrecognized patch file format for {} (expected .json, .yaml/.yml, or .toml)",
                path.display()
            )));
        }
    };
    let text = fs::read_to_string(path).map_err(|e| {
        PatchError::Invalid(format!("Failed to read patch {}: {e}", path.display()))
    })?;
    let parsed = parse_data(&text, fmt).map_err(|e| {
        PatchError::Invalid(format!(
            "Failed to parse patch {} as {fmt}: {e}",
            path.display()
        ))
    })?;
    Ok((fmt, parsed))
}

/// Load and validate an RFC 6902 patch file (JSON, YAML, or TOML; or stdin `-` as JSON).
pub fn load_patch_file(path: &Path) -> Result<(Format, Vec<PatchOp>), PatchError> {
    let (fmt, parsed) = load_raw_patch_value(path)?;
    let normalized = if fmt == Format::Toml {
        unwrap_toml_patch_array(parsed)?
    } else {
        parsed
    };
    let ops = parse_patch_ops(&normalized)?;
    Ok((fmt, ops))
}

/// Load an RFC 7396 JSON Merge Patch document (JSON, YAML, or TOML; or stdin `-` as JSON).
pub fn load_merge_patch_file(path: &Path) -> Result<(Format, Value), PatchError> {
    load_raw_patch_value(path)
}

fn resolve_output_format(
    input_format: Format,
    opts: &PatchOptions<'_>,
) -> Result<Format, PatchError> {
    if let Some(fmt) = opts.target_format {
        if fmt.family() != Family::Data {
            return Err(PatchError::Invalid(format!(
                "unsupported output format '{fmt}' ({}) for patch (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                fmt.family()
            )));
        }
        return Ok(fmt);
    }
    if opts.mode == PatchMode::Emit {
        if let Some(dest) = opts.out_path {
            if let Some(ext_fmt) = format_from_path(dest) {
                if ext_fmt.family() != Family::Data {
                    return Err(PatchError::Invalid(format!(
                        "unsupported output file extension '{ext_fmt}' ({}) for patch (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                        ext_fmt.family()
                    )));
                }
                return Ok(ext_fmt);
            }
        }
    }
    Ok(input_format)
}

/// Apply an RFC 6902 patch file (`patch_path`) transactionally to `doc_path` (or stdin `-`).
pub fn patch_file(
    doc_path: &Path,
    patch_path: &Path,
    opts: &PatchOptions<'_>,
) -> Result<PatchOutput, PatchError> {
    if doc_path == Path::new("-") && patch_path == Path::new("-") {
        return Err(PatchError::Invalid(
            "cannot read both document and patch from stdin '-' simultaneously".to_string(),
        ));
    }
    if opts.mode == PatchMode::InPlace && doc_path == Path::new("-") {
        return Err(PatchError::Invalid(
            "cannot use '--in-place' when reading document from stdin '-'".to_string(),
        ));
    }

    enum LoadedPatch {
        Rfc6902(Vec<PatchOp>),
        Rfc7396(Value),
    }

    let (patch_format, loaded_patch) = if opts.merge_patch {
        let (fmt, val) = load_merge_patch_file(patch_path)?;
        (fmt, LoadedPatch::Rfc7396(val))
    } else {
        let (fmt, ops) = load_patch_file(patch_path)?;
        (fmt, LoadedPatch::Rfc6902(ops))
    };

    let (input_format, doc_text) = if doc_path == Path::new("-") {
        let fmt = opts.from_format.unwrap_or(Format::Json);
        if fmt.family() != Family::Data {
            return Err(PatchError::Invalid(format!(
                "invalid --from format '{fmt}' ({}): patch supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
                fmt.family()
            )));
        }
        let mut text = String::new();
        std::io::stdin()
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| PatchError::Invalid(format!("Failed to read document from stdin: {e}")))?;
        (fmt, text)
    } else {
        let meta = match fs::metadata(doc_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(PatchError::Invalid(format!(
                    "Document file not found: {}",
                    doc_path.display()
                )));
            }
            Err(e) => {
                return Err(PatchError::Invalid(format!(
                    "Failed to stat {}: {e}",
                    doc_path.display()
                )));
            }
        };
        if meta.is_dir() {
            return Err(PatchError::Invalid(format!(
                "Cannot patch directory: {}",
                doc_path.display()
            )));
        }
        let fmt = match opts.from_format {
            Some(f) => f,
            None => detect_format(doc_path).ok_or_else(|| {
                PatchError::Invalid(format!(
                    "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv; or pass --from <fmt>)",
                    doc_path.display()
                ))
            })?,
        };
        if fmt.family() != Family::Data {
            return Err(PatchError::Invalid(format!(
                "{} is {} ({}), not a structured data file (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
                doc_path.display(),
                fmt,
                fmt.family()
            )));
        }
        let text = fs::read_to_string(doc_path).map_err(|e| {
            PatchError::Invalid(format!("Failed to read {}: {e}", doc_path.display()))
        })?;
        (fmt, text)
    };

    let output_format = resolve_output_format(input_format, opts)?;
    let doc = parse_data(&doc_text, input_format).map_err(|e| {
        PatchError::Invalid(format!(
            "Failed to parse {} as {input_format}: {e}",
            doc_path.display()
        ))
    })?;

    let (patched, ops_applied) = match loaded_patch {
        LoadedPatch::Rfc6902(ref ops) => (apply_patch(&doc, ops)?, ops.len()),
        LoadedPatch::Rfc7396(ref val) => apply_merge_patch_counted(&doc, val)?,
    };
    let rendered = emit_data_with_options(&patched, output_format, &opts.data_format)
        .map_err(PatchError::Invalid)?;
    let output_bytes = rendered.len();

    let output_path = match opts.mode {
        PatchMode::Check => None,
        PatchMode::InPlace => {
            write_file_atomic(doc_path, &rendered).map_err(PatchError::Invalid)?;
            Some(doc_path.to_path_buf())
        }
        PatchMode::Emit => {
            if let Some(dest) = opts.out_path {
                write_file_atomic(dest, &rendered).map_err(PatchError::Invalid)?;
                Some(dest.to_path_buf())
            } else {
                None
            }
        }
    };

    Ok(PatchOutput {
        input_format,
        patch_format,
        output_format,
        ops_applied,
        rendered,
        output_path,
        output_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{parse_env, parse_json, parse_toml, parse_yaml};

    #[test]
    fn parses_rfc6901_pointers_with_escapes_and_rejects_malformed() {
        assert_eq!(parse_json_pointer("").unwrap().tokens, Vec::<String>::new());
        assert_eq!(parse_json_pointer("/").unwrap().tokens, vec![""]);
        assert_eq!(
            parse_json_pointer("/a~1b/c~0d/~01/~10/0/-").unwrap().tokens,
            vec!["a/b", "c~d", "~1", "/0", "0", "-"]
        );

        for bad in ["no-leading-slash", "/bad~2escape", "/trailing~", "/~a"] {
            assert!(
                parse_json_pointer(bad).is_err(),
                "expected invalid pointer error for '{bad}'"
            );
        }

        // Strict array index parsing rejects leading zeros and negatives.
        assert_eq!(parse_strict_array_index("0", "/0").unwrap(), 0);
        assert_eq!(parse_strict_array_index("42", "/42").unwrap(), 42);
        for bad_idx in ["00", "01", "-1", "-", "abc", ""] {
            assert!(
                parse_strict_array_index(bad_idx, "/x").is_err(),
                "expected invalid array index for '{bad_idx}'"
            );
        }
    }

    #[test]
    fn applies_all_six_rfc6902_operations_and_handles_edge_cases() {
        let doc = parse_json(
            r#"{
              "a/b": 1,
              "c~d": "orig",
              "arr": ["first", "second"],
              "nested": {"keep": true, "drop": 99}
            }"#,
        )
        .unwrap();

        let patch_json = parse_json(
            r#"[
              {"op": "test",    "path": "/a~1b",       "value": 1.0},
              {"op": "add",     "path": "/arr/-",      "value": "third"},
              {"op": "add",     "path": "/arr/1",      "value": "inserted"},
              {"op": "replace", "path": "/c~0d",       "value": "updated"},
              {"op": "copy",    "path": "/copied",     "from": "/nested/keep"},
              {"op": "move",    "path": "/moved_drop", "from": "/nested/drop"},
              {"op": "remove",  "path": "/arr/0"},
              {"op": "move",    "path": "/copied",     "from": "/copied"}
            ]"#,
        )
        .unwrap();
        let ops = parse_patch_ops(&patch_json).unwrap();
        let patched = apply_patch(&doc, &ops).unwrap();

        assert_eq!(
            patched,
            parse_json(
                r#"{
                  "a/b": 1,
                  "c~d": "updated",
                  "arr": ["inserted", "second", "third"],
                  "nested": {"keep": true},
                  "copied": true,
                  "moved_drop": 99
                }"#
            )
            .unwrap()
        );

        // Root replacement via path "" works for add and replace.
        let root_ops = parse_patch_ops(
            &parse_json(r#"[{"op": "replace", "path": "", "value": {"replaced": true}}]"#).unwrap(),
        )
        .unwrap();
        assert_eq!(
            apply_patch(&doc, &root_ops).unwrap(),
            parse_json(r#"{"replaced": true}"#).unwrap()
        );
    }

    #[test]
    fn enforces_atomicity_on_test_failure_self_move_cycle_and_invalid_targets() {
        let doc = parse_json(r#"{"a": {"b": [1, 2]}, "ver": 1}"#).unwrap();

        // Failing `test` after a prior `replace` returns TestFailed without mutating `doc`.
        let failing_test = parse_patch_ops(
            &parse_json(
                r#"[
                  {"op": "replace", "path": "/ver", "value": 2},
                  {"op": "test",    "path": "/ver", "value": 99}
                ]"#,
            )
            .unwrap(),
        )
        .unwrap();
        let err = apply_patch(&doc, &failing_test).unwrap_err();
        assert!(matches!(
            err,
            PatchError::TestFailed {
                op_index: 1,
                ref path,
                ref expected,
                ref actual,
            } if path == "/ver" && expected == "99" && actual == "2"
        ));
        assert_eq!(
            doc,
            parse_json(r#"{"a": {"b": [1, 2]}, "ver": 1}"#).unwrap()
        );

        // Missing target in `test` returns TestFailed with "<missing>".
        let missing_test = parse_patch_ops(
            &parse_json(r#"[{"op": "test", "path": "/nope", "value": 1}]"#).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            apply_patch(&doc, &missing_test).unwrap_err(),
            PatchError::TestFailed { ref actual, .. } if actual == "<missing>"
        ));

        // Self-move into own descendant rejected at parse time (RFC 6902 §4.4).
        let self_move = parse_json(r#"[{"op": "move", "from": "/a", "path": "/a/b/0"}]"#).unwrap();
        assert!(matches!(
            parse_patch_ops(&self_move).unwrap_err(),
            PatchError::Invalid(ref m) if m.contains("proper prefix")
        ));

        // Leading-zero array index, out-of-bounds add, removing root, replacing missing key,
        // and invalid op name all return PatchError::Invalid.
        for bad_patch in [
            r#"{"op": "add"}"#,
            r#"[{"op": "bogus", "path": "/ver", "value": 1}]"#,
            r#"[{"op": "add", "path": "/a/b/01", "value": 3}]"#,
            r#"[{"op": "add", "path": "/a/b/5", "value": 3}]"#,
            r#"[{"op": "remove", "path": ""}]"#,
            r#"[{"op": "remove", "path": "/a/b/-"}]"#,
            r#"[{"op": "replace", "path": "/missing", "value": 1}]"#,
            r#"[{"op": "copy", "from": "/missing", "path": "/x"}]"#,
        ] {
            let pv = parse_json(bad_patch).unwrap();
            let res = parse_patch_ops(&pv).and_then(|ops| apply_patch(&doc, &ops));
            assert!(
                matches!(res, Err(PatchError::Invalid(_))),
                "expected PatchError::Invalid for {bad_patch}, got {res:?}"
            );
        }
    }

    #[test]
    fn supports_cross_format_yaml_toml_and_env_patching() {
        let yaml_doc = parse_yaml("server:\n  host: localhost\n  port: 8080\n").unwrap();
        let toml_patch = unwrap_toml_patch_array(
            parse_toml(
                "[[ops]]\nop = \"test\"\npath = \"/server/port\"\nvalue = 8080\n\n[[ops]]\nop = \"replace\"\npath = \"/server/port\"\nvalue = 9090\n\n[[ops]]\nop = \"add\"\npath = \"/server/tls\"\nvalue = true\n",
            )
            .unwrap(),
        )
        .unwrap();
        let ops = parse_patch_ops(&toml_patch).unwrap();
        let patched = apply_patch(&yaml_doc, &ops).unwrap();
        assert_eq!(
            patched,
            parse_json(r#"{"server":{"host":"localhost","port":9090,"tls":true}}"#).unwrap()
        );

        let env_doc = parse_env("APP_ENV=dev\nPORT=8080\n").unwrap();
        let env_ops = parse_patch_ops(
            &parse_yaml("- op: replace\n  path: /APP_ENV\n  value: prod\n- op: add\n  path: /LOG_LEVEL\n  value: info\n").unwrap(),
        )
        .unwrap();
        let patched_env = apply_patch(&env_doc, &env_ops).unwrap();
        assert_eq!(
            patched_env,
            parse_json(r#"{"APP_ENV":"prod","PORT":"8080","LOG_LEVEL":"info"}"#).unwrap()
        );
    }
}
