use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use convto::data::{parse_json, Value};
use convto::query::{apply_query_options, parse_query_path, QueryOptions};

const CONVTO: &str = env!("CARGO_BIN_EXE_convto");
static TMP_ID: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "convto_distinct_median_{}_{}_{}",
            std::process::id(),
            id,
            label
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn distinct_deduplicates_scalars_numbers_and_key_order_independent_objects() {
    let input = parse_json(
        r#"[1, 1.0, -0.0, 0, "a", "a", {"b": 2, "a": 1}, {"a": 1, "b": 2}, null, null, [1, 2], [1, 2]]"#,
    )
    .unwrap();

    let out = apply_query_options(
        input,
        &QueryOptions {
            distinct: true,
            ..Default::default()
        },
    )
    .unwrap();

    let Value::Array(items) = out else {
        panic!("expected array");
    };
    assert_eq!(items.len(), 6);
    assert_eq!(items[0], Value::Int(1));
    assert_eq!(items[1], Value::Float(-0.0));
    assert_eq!(items[2], Value::Str("a".to_string()));
    assert_eq!(
        items[3],
        Value::Object(vec![
            ("b".to_string(), Value::Int(2)),
            ("a".to_string(), Value::Int(1)),
        ])
    );
    assert_eq!(items[4], Value::Null);
    assert_eq!(items[5], Value::Array(vec![Value::Int(1), Value::Int(2)]));
}

#[test]
fn distinct_by_after_sort_keeps_latest_row_per_key_and_handles_missing_keys() {
    let input = parse_json(
        r#"[
            {"ts": 100, "user": {"id": "u1"}, "msg": "first"},
            {"ts": 300, "user": {"id": "u1"}, "msg": "latest"},
            {"ts": 200, "user": {"id": "u2"}, "msg": "only"},
            {"ts": 250, "msg": "missing_a"},
            {"ts": 150, "user": {"id": null}, "msg": "missing_b"}
        ]"#,
    )
    .unwrap();

    let out = apply_query_options(
        input,
        &QueryOptions {
            sort_by: Some(parse_query_path("ts").unwrap()),
            desc: true,
            distinct_by: Some(parse_query_path("user.id").unwrap()),
            ..Default::default()
        },
    )
    .unwrap();

    let Value::Array(rows) = out else {
        panic!("expected array");
    };
    assert_eq!(rows.len(), 3);
    // Order after sort ts desc: u1 (300), missing_a (250), u2 (200).
    let expected = parse_json(
        r#"[
            {"ts": 300, "user": {"id": "u1"}, "msg": "latest"},
            {"ts": 250, "msg": "missing_a"},
            {"ts": 200, "user": {"id": "u2"}, "msg": "only"}
        ]"#,
    )
    .unwrap();
    assert_eq!(Value::Array(rows), expected);
}

#[test]
fn group_by_median_computes_exact_odd_even_large_int_and_null_groups() {
    let input = parse_json(&format!(
        r#"[
            {{"g": "odd", "v": 30}},
            {{"g": "odd", "v": 10}},
            {{"g": "odd", "v": 20}},
            {{"g": "even_int", "v": 10}},
            {{"g": "even_int", "v": 20}},
            {{"g": "even_half", "v": 10}},
            {{"g": "even_half", "v": 21}},
            {{"g": "float_mix", "v": 1.5}},
            {{"g": "float_mix", "v": 2.5}},
            {{"g": "large", "v": {max}}},
            {{"g": "large", "v": {max}}},
            {{"g": "empty", "v": "not-a-number"}}
        ]"#,
        max = i64::MAX
    ))
    .unwrap();

    let out = apply_query_options(
        input,
        &QueryOptions {
            group_by: Some(parse_query_path("g").unwrap()),
            median: Some(parse_query_path("v").unwrap()),
            ..Default::default()
        },
    )
    .unwrap();

    let expected = parse_json(&format!(
        r#"[
            {{"key": "odd", "count": 3, "median": 20}},
            {{"key": "even_int", "count": 2, "median": 15}},
            {{"key": "even_half", "count": 2, "median": 15.5}},
            {{"key": "float_mix", "count": 2, "median": 2.0}},
            {{"key": "large", "count": 2, "median": {max}}},
            {{"key": "empty", "count": 1, "median": null}}
        ]"#,
        max = i64::MAX
    ))
    .unwrap();
    assert_eq!(out, expected);
}

#[test]
fn query_options_validate_rejects_conflicting_distinct_and_median_flags() {
    let g = Some(parse_query_path("a").unwrap());
    let f = Some(parse_query_path("b").unwrap());

    assert!(QueryOptions {
        median: f.clone(),
        ..Default::default()
    }
    .validate()
    .is_err());

    assert!(QueryOptions {
        distinct: true,
        distinct_by: f.clone(),
        ..Default::default()
    }
    .validate()
    .is_err());

    assert!(QueryOptions {
        group_by: g.clone(),
        distinct: true,
        ..Default::default()
    }
    .validate()
    .is_err());

    assert!(QueryOptions {
        group_by: g,
        distinct_by: f,
        ..Default::default()
    }
    .validate()
    .is_err());

    let non_arr = apply_query_options(
        Value::Object(Vec::new()),
        &QueryOptions {
            distinct: true,
            ..Default::default()
        },
    );
    assert!(non_arr.is_err());
}

#[test]
fn cli_query_distinct_unique_distinct_by_and_group_median_across_formats() {
    let tmp = TempDir::new("cli");
    let csv_path = tmp.path.join("metrics.csv");
    fs::write(
        &csv_path,
        "region,user,ms\n\
         eu,alice,10\n\
         eu,alice,30\n\
         eu,bob,20\n\
         us,carol,40\n\
         us,carol,50\n\
         us,dave,\n",
    )
    .unwrap();

    // 1. --group-by + --median + --avg + --sort-by median --desc on CSV (string-coerced numbers)
    let grp = Command::new(CONVTO)
        .args(["query"])
        .arg(&csv_path)
        .args([
            "--group-by",
            "region",
            "--median",
            "ms",
            "--avg",
            "ms",
            "--sort-by",
            "median",
            "--desc",
        ])
        .output()
        .unwrap();
    assert!(
        grp.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&grp.stderr)
    );
    let grp_val = parse_json(&String::from_utf8_lossy(&grp.stdout)).unwrap();
    let expected_grp = parse_json(
        r#"[
            {"key": "us", "count": 3, "avg": 45.0, "median": 45},
            {"key": "eu", "count": 3, "avg": 20.0, "median": 20}
        ]"#,
    )
    .unwrap();
    assert_eq!(grp_val, expected_grp);

    // 2. --distinct-by without explicit <expr> (defaults to $) + --sort-by ms --desc + --select
    let dby = Command::new(CONVTO)
        .args(["query"])
        .arg(&csv_path)
        .args([
            "--sort-by",
            "ms",
            "--desc",
            "--distinct-by",
            "user",
            "--select",
            "user,ms",
            "--limit",
            "2",
        ])
        .output()
        .unwrap();
    assert!(
        dby.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dby.stderr)
    );
    let dby_val = parse_json(&String::from_utf8_lossy(&dby.stdout)).unwrap();
    let expected_dby = parse_json(
        r#"[
            {"user": "carol", "ms": "50"},
            {"user": "alice", "ms": "30"}
        ]"#,
    )
    .unwrap();
    assert_eq!(dby_val, expected_dby);

    // 3. --unique alias on stdin JSONL + --count
    let mut child = Command::new(CONVTO)
        .args([
            "query", "$.*.tag", "-", "--from", "jsonl", "--unique", "--count",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"{\"tag\":\"a\"}\n{\"tag\":\"b\"}\n{\"tag\":\"a\"}\n{\"tag\":\"c\"}\n")
        .unwrap();
    let uniq_out = child.wait_with_output().unwrap();
    assert!(
        uniq_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&uniq_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&uniq_out.stdout).trim(), "3");

    // 4. Reject --median without --group-by and --distinct=true
    let bad_med = Command::new(CONVTO)
        .args(["query", "$"])
        .arg(&csv_path)
        .args(["--median", "ms"])
        .output()
        .unwrap();
    assert_eq!(bad_med.status.code(), Some(2));

    let bad_bool = Command::new(CONVTO)
        .args(["query", "$"])
        .arg(&csv_path)
        .args(["--distinct=true"])
        .output()
        .unwrap();
    assert_eq!(bad_bool.status.code(), Some(2));

    // 5. --stddev and --count-distinct with --group-by across CSV rows + rejection without --group-by
    let grp_sd = Command::new(CONVTO)
        .args(["query"])
        .arg(&csv_path)
        .args([
            "--group-by",
            "region",
            "--stddev",
            "ms",
            "--count-distinct",
            "user",
            "--sort-by",
            "key",
        ])
        .output()
        .unwrap();
    assert!(
        grp_sd.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&grp_sd.stderr)
    );
    let sd_val = parse_json(&String::from_utf8_lossy(&grp_sd.stdout)).unwrap();
    let convto::data::Value::Array(sd_rows) = sd_val else {
        panic!("expected array from grouped stddev query");
    };
    assert_eq!(sd_rows.len(), 2);
    let convto::data::Value::Object(ref eu) = sd_rows[0] else {
        panic!("expected eu object");
    };
    assert!(eu.contains(&(
        "key".to_string(),
        convto::data::Value::Str("eu".to_string())
    )));
    assert!(eu.contains(&("count_distinct".to_string(), convto::data::Value::Int(2))));
    let sd_num = eu
        .iter()
        .find(|(k, _)| k == "stddev")
        .and_then(|(_, v)| match v {
            convto::data::Value::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap();
    assert!((sd_num - 10.0_f64).abs() < 1e-12);

    let bad_sd = Command::new(CONVTO)
        .args(["query", "$"])
        .arg(&csv_path)
        .args(["--stddev", "ms"])
        .output()
        .unwrap();
    assert_eq!(bad_sd.status.code(), Some(2));
}
