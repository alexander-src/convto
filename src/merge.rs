use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::data::{emit_data_with_options, parse_data, DataFormatOptions, Value};
use crate::format::{detect_format, format_from_path, Family, Format};

const MAX_MERGE_DEPTH: usize = 128;
static MERGE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Strategy for combining two arrays at the same path during `convto merge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArrayMergeStrategy {
    /// Replace the base array with the overlay array (default).
    #[default]
    Replace,
    /// Concatenate overlay array items after base array items.
    Append,
    /// Concatenate overlay items while deduplicating semantically equal elements in first-seen order.
    Unique,
}

impl ArrayMergeStrategy {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "replace" => Some(Self::Replace),
            "append" => Some(Self::Append),
            "unique" => Some(Self::Unique),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Append => "append",
            Self::Unique => "unique",
        }
    }
}

/// Options controlling `merge_files`.
#[derive(Debug, Clone, Default)]
pub struct MergeOptions<'a> {
    pub from_format: Option<Format>,
    pub target_format: Option<Format>,
    pub out_path: Option<&'a Path>,
    pub array_strategy: ArrayMergeStrategy,
    pub data_format: DataFormatOptions,
}

/// Result produced by `merge_files`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutput {
    pub format: Format,
    pub rendered: String,
    pub output_path: Option<PathBuf>,
    pub input_count: usize,
    pub output_bytes: usize,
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

fn values_semantically_equal(a: &Value, b: &Value, depth: usize) -> bool {
    if depth >= MAX_MERGE_DEPTH {
        return a == b;
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => (x.is_nan() && y.is_nan()) || x == y,
        (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => int_eq_float(*i, *f),
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| values_semantically_equal(x, y, depth + 1))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            if xs.len() != ys.len() {
                return false;
            }
            if xs.len() >= 16 {
                let map: HashMap<&str, &Value> = ys.iter().map(|(k, v)| (k.as_str(), v)).collect();
                xs.iter().all(|(k, vx)| {
                    map.get(k.as_str())
                        .is_some_and(|vy| values_semantically_equal(vx, vy, depth + 1))
                })
            } else {
                xs.iter().all(|(k, vx)| {
                    ys.iter()
                        .find(|(ky, _)| ky == k)
                        .is_some_and(|(_, vy)| values_semantically_equal(vx, vy, depth + 1))
                })
            }
        }
        _ => false,
    }
}

fn merge_values_depth(
    base: Value,
    overlay: Value,
    strategy: ArrayMergeStrategy,
    depth: usize,
) -> Value {
    if depth >= MAX_MERGE_DEPTH {
        return overlay;
    }
    match (base, overlay) {
        (Value::Object(mut base_entries), Value::Object(overlay_entries)) => {
            if base_entries.len() + overlay_entries.len() >= 16 {
                let mut index: HashMap<String, usize> =
                    HashMap::with_capacity(base_entries.len() + overlay_entries.len());
                for (idx, (k, _)) in base_entries.iter().enumerate() {
                    index.insert(k.clone(), idx);
                }
                for (k, ov) in overlay_entries {
                    if let Some(&idx) = index.get(&k) {
                        let prev = std::mem::replace(&mut base_entries[idx].1, Value::Null);
                        base_entries[idx].1 = merge_values_depth(prev, ov, strategy, depth + 1);
                    } else {
                        let idx = base_entries.len();
                        index.insert(k.clone(), idx);
                        base_entries.push((k, ov));
                    }
                }
            } else {
                for (k, ov) in overlay_entries {
                    if let Some((_, existing)) = base_entries.iter_mut().find(|(bk, _)| bk == &k) {
                        let prev = std::mem::replace(existing, Value::Null);
                        *existing = merge_values_depth(prev, ov, strategy, depth + 1);
                    } else {
                        base_entries.push((k, ov));
                    }
                }
            }
            Value::Object(base_entries)
        }
        (Value::Array(mut base_items), Value::Array(overlay_items)) => match strategy {
            ArrayMergeStrategy::Replace => Value::Array(overlay_items),
            ArrayMergeStrategy::Append => {
                base_items.extend(overlay_items);
                Value::Array(base_items)
            }
            ArrayMergeStrategy::Unique => {
                let mut out = Vec::with_capacity(base_items.len() + overlay_items.len());
                for item in base_items.into_iter().chain(overlay_items) {
                    if !out
                        .iter()
                        .any(|existing| values_semantically_equal(existing, &item, depth + 1))
                    {
                        out.push(item);
                    }
                }
                Value::Array(out)
            }
        },
        (_, overlay_val) => overlay_val,
    }
}

/// Deep-merge `overlay` into `base`.
///
/// - Nested `Value::Object` values merge recursively with overlay keys winning on conflict while
///   preserving base key order.
/// - `Value::Array` pairs follow `strategy` (`replace`, `append`, or `unique`).
/// - Scalars and mismatched value types are replaced by `overlay`.
pub fn merge_values(base: Value, overlay: Value, strategy: ArrayMergeStrategy) -> Value {
    merge_values_depth(base, overlay, strategy, 0)
}

fn load_merge_input(path: &Path, forced: Option<Format>) -> Result<(Format, Value), String> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot merge directory: {}", path.display()));
    }
    let fmt = match forced {
        Some(f) => f,
        None => detect_format(path).ok_or_else(|| {
            format!(
                "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv; or pass --from <fmt>)",
                path.display()
            )
        })?,
    };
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

struct MergeTempGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for MergeTempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Atomically write merged output to `dest` via sibling temp file + `sync_all` + `rename`.
pub fn write_file_atomic(dest: &Path, content: &str) -> Result<(), String> {
    if dest.is_dir() {
        return Err(format!(
            "Output path {} is a directory (expected a file path)",
            dest.display()
        ));
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create output directory {}: {e}",
            parent.display()
        )
    })?;

    let seq = MERGE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".convto-merge-{}-{seq}.tmp", std::process::id()));
    let mut guard = MergeTempGuard {
        path: tmp_path.clone(),
        armed: true,
    };

    let mut file = File::create(&tmp_path).map_err(|e| {
        format!(
            "Failed to create temporary file {}: {e}",
            tmp_path.display()
        )
    })?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("Failed to write temporary file {}: {e}", tmp_path.display()))?;
    file.sync_all()
        .map_err(|e| format!("Failed to flush temporary file {}: {e}", tmp_path.display()))?;
    drop(file);

    fs::rename(&tmp_path, dest).map_err(|e| {
        format!(
            "Failed to commit merged output {} -> {}: {e}",
            tmp_path.display(),
            dest.display()
        )
    })?;
    guard.armed = false;
    Ok(())
}

/// Deep-merge two or more structured data files in left-to-right order and emit the result
/// (writing atomically to `opts.out_path` when provided).
pub fn merge_files(paths: &[PathBuf], opts: &MergeOptions<'_>) -> Result<MergeOutput, String> {
    if paths.len() < 2 {
        return Err(
            "'convto merge' requires at least two files: convto merge <base> <overlay>..."
                .to_string(),
        );
    }
    if let Some(f) = opts.from_format {
        if f.family() != Family::Data {
            return Err(format!(
                "invalid --from format '{f}' ({}): merge supports structured data formats only",
                f.family()
            ));
        }
    }
    if let Some(t) = opts.target_format {
        if t.family() != Family::Data {
            return Err(format!(
                "invalid --to format '{t}' ({}): merge supports structured data formats only",
                t.family()
            ));
        }
    }

    let (first_fmt, mut acc) = load_merge_input(&paths[0], opts.from_format)?;
    for path in &paths[1..] {
        let (_, overlay) = load_merge_input(path, opts.from_format)?;
        acc = merge_values(acc, overlay, opts.array_strategy);
    }

    let out_fmt = if let Some(t) = opts.target_format {
        t
    } else if let Some(dest) = opts.out_path {
        match format_from_path(dest) {
            Some(f) if f.family() == Family::Data => f,
            Some(f) => {
                return Err(format!(
                    "output file {} has non-data format '{f}' ({}); pass --to <fmt> explicitly",
                    dest.display(),
                    f.family()
                ));
            }
            None => first_fmt,
        }
    } else {
        first_fmt
    };

    let rendered = emit_data_with_options(&acc, out_fmt, &opts.data_format)?;
    if let Some(dest) = opts.out_path {
        write_file_atomic(dest, &rendered)?;
    }

    let output_bytes = rendered.len();
    Ok(MergeOutput {
        format: out_fmt,
        rendered,
        output_path: opts.out_path.map(Path::to_path_buf),
        input_count: paths.len(),
        output_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_json;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "convto-merge-test-{label}-{}-{id}",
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
    fn merges_nested_objects_and_all_three_array_strategies() {
        let base = parse_json(
            r#"{
                "server": {"host": "127.0.0.1", "port": 8080, "tls": {"enabled": false}},
                "tags": ["base", "shared", {"id": 1, "name": "a"}],
                "nums": [1, 2]
            }"#,
        )
        .unwrap();
        let overlay = parse_json(
            r#"{
                "server": {"port": 9090, "tls": {"cert": "/etc/cert.pem"}},
                "tags": ["shared", {"name": "a", "id": 1}, "prod"],
                "nums": [2.0, 3],
                "extra": true
            }"#,
        )
        .unwrap();

        let replaced = merge_values(base.clone(), overlay.clone(), ArrayMergeStrategy::Replace);
        assert_eq!(
            replaced,
            parse_json(
                r#"{
                    "server": {"host": "127.0.0.1", "port": 9090, "tls": {"enabled": false, "cert": "/etc/cert.pem"}},
                    "tags": ["shared", {"name": "a", "id": 1}, "prod"],
                    "nums": [2.0, 3],
                    "extra": true
                }"#
            )
            .unwrap()
        );

        let appended = merge_values(base.clone(), overlay.clone(), ArrayMergeStrategy::Append);
        assert_eq!(
            appended,
            parse_json(
                r#"{
                    "server": {"host": "127.0.0.1", "port": 9090, "tls": {"enabled": false, "cert": "/etc/cert.pem"}},
                    "tags": ["base", "shared", {"id": 1, "name": "a"}, "shared", {"name": "a", "id": 1}, "prod"],
                    "nums": [1, 2, 2.0, 3],
                    "extra": true
                }"#
            )
            .unwrap()
        );

        let unique = merge_values(base, overlay, ArrayMergeStrategy::Unique);
        assert_eq!(
            unique,
            parse_json(
                r#"{
                    "server": {"host": "127.0.0.1", "port": 9090, "tls": {"enabled": false, "cert": "/etc/cert.pem"}},
                    "tags": ["base", "shared", {"id": 1, "name": "a"}, "prod"],
                    "nums": [1, 2, 3],
                    "extra": true
                }"#
            )
            .unwrap()
        );
    }

    #[test]
    fn merges_multi_format_files_and_writes_atomically() {
        let dir = TempDir::new("multi");
        let base_yaml = dir.write(
            "base.yaml",
            "app: convto\nserver:\n  host: localhost\n  port: 8080\ntags:\n  - core\n",
        );
        let prod_toml = dir.write(
            "prod.toml",
            "tags = [\"core\", \"prod\"]\n[server]\nport = 443\ntls = true\n",
        );
        let local_env = dir.write(".env", "ENV_NAME=production\n");
        let out_json = dir.path.join("out").join("merged.json");

        let res = merge_files(
            &[base_yaml, prod_toml, local_env],
            &MergeOptions {
                from_format: None,
                target_format: None,
                out_path: Some(&out_json),
                array_strategy: ArrayMergeStrategy::Unique,
                data_format: DataFormatOptions {
                    compact: false,
                    sort_keys: true,
                    indent: Some(2),
                },
            },
        )
        .unwrap();

        assert_eq!(res.format, Format::Json);
        assert_eq!(res.input_count, 3);
        assert!(out_json.exists());
        let disk_text = fs::read_to_string(&out_json).unwrap();
        assert_eq!(disk_text, res.rendered);
        let parsed = parse_json(&disk_text).unwrap();
        assert_eq!(
            parsed,
            parse_json(
                r#"{
                    "ENV_NAME": "production",
                    "app": "convto",
                    "server": {"host": "localhost", "port": 443, "tls": true},
                    "tags": ["core", "prod"]
                }"#
            )
            .unwrap()
        );
    }
}
