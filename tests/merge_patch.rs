use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use convto::data::{parse_json, parse_toml, parse_yaml, Value};
use convto::diff::{diff_to_merge_patch, diff_values, DiffOutputFormat};
use convto::patch::{apply_merge_patch, PatchError, MAX_PATCH_DEPTH};

const CONVTO: &str = env!("CARGO_BIN_EXE_convto");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "convto_merge_patch_test_{}_{}",
        name,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn applies_all_rfc7396_appendix_a_test_vectors() {
    let cases = [
        (r#"{"a":"b"}"#, r#"{"a":"c"}"#, r#"{"a":"c"}"#),
        (r#"{"a":"b"}"#, r#"{"b":"c"}"#, r#"{"a":"b","b":"c"}"#),
        (r#"{"a":"b"}"#, r#"{"a":null}"#, r#"{}"#),
        (r#"{"a":"b","b":"c"}"#, r#"{"a":null}"#, r#"{"b":"c"}"#),
        (r#"{"a":["b"]}"#, r#"{"a":"c"}"#, r#"{"a":"c"}"#),
        (r#"{"a":"c"}"#, r#"{"a":["b"]}"#, r#"{"a":["b"]}"#),
        (
            r#"{"a":{"b":"c"}}"#,
            r#"{"a":{"b":"d","c":null}}"#,
            r#"{"a":{"b":"d"}}"#,
        ),
        (r#"{"a":[{"b":"c"}]}"#, r#"{"a":[1]}"#, r#"{"a":[1]}"#),
        (r#"["a","b"]"#, r#"["c","d"]"#, r#"["c","d"]"#),
        (r#"{"a":"b"}"#, r#"["c"]"#, r#"["c"]"#),
        (r#"{"a":"foo"}"#, r#"null"#, r#"null"#),
        (r#"{"a":"foo"}"#, r#""bar""#, r#""bar""#),
        (r#"{"e":null}"#, r#"{"a":1}"#, r#"{"e":null,"a":1}"#),
        (r#"[1,2]"#, r#"{"a":"b","c":null}"#, r#"{"a":"b"}"#),
        (
            r#"{}"#,
            r#"{"a":{"bb":{"ccc":null}}}"#,
            r#"{"a":{"bb":{}}}"#,
        ),
    ];

    for (idx, (target_raw, patch_raw, expected_raw)) in cases.iter().enumerate() {
        let target = parse_json(target_raw).unwrap();
        let patch = parse_json(patch_raw).unwrap();
        let expected = parse_json(expected_raw).unwrap();
        let actual = apply_merge_patch(&target, &patch)
            .unwrap_or_else(|e| panic!("RFC 7396 case #{idx} failed: {e}"));
        assert!(
            diff_values(&actual, &expected, None).equal,
            "RFC 7396 case #{idx} mismatch: expected {expected:?}, got {actual:?}"
        );
    }

    // Empty object merge patch leaves objects intact and converts non-objects to {}.
    assert_eq!(
        apply_merge_patch(&parse_json(r#"{"k":1}"#).unwrap(), &Value::Object(vec![])).unwrap(),
        parse_json(r#"{"k":1}"#).unwrap()
    );
    assert_eq!(
        apply_merge_patch(&parse_json(r#"[1,2]"#).unwrap(), &Value::Object(vec![])).unwrap(),
        Value::Object(vec![])
    );

    // Duplicate keys resolve last-wins in both target and patch.
    let dup_target = Value::Object(vec![
        ("a".to_string(), Value::Int(1)),
        ("a".to_string(), Value::Int(2)),
        ("b".to_string(), Value::Int(3)),
    ]);
    let dup_patch = Value::Object(vec![
        ("a".to_string(), Value::Null),
        ("a".to_string(), Value::Int(9)),
        ("b".to_string(), Value::Null),
    ]);
    assert_eq!(
        apply_merge_patch(&dup_target, &dup_patch).unwrap(),
        Value::Object(vec![("a".to_string(), Value::Int(9))])
    );
}

#[test]
fn diff_to_merge_patch_handles_nulls_and_non_object_roots() {
    assert_eq!(
        DiffOutputFormat::parse("merge-patch"),
        Some(DiffOutputFormat::MergePatch)
    );
    assert_eq!(
        DiffOutputFormat::parse("json-merge-patch"),
        Some(DiffOutputFormat::MergePatch)
    );
    assert_eq!(
        DiffOutputFormat::parse("RFC7396"),
        Some(DiffOutputFormat::MergePatch)
    );
    assert_eq!(DiffOutputFormat::MergePatch.as_str(), "merge-patch");

    // Unchanged null object member is preserved via omission.
    let left = parse_json(r#"{"keep_null":null,"port":8080,"drop":true}"#).unwrap();
    let right = parse_json(r#"{"keep_null":null,"port":9090,"add":"ok"}"#).unwrap();
    let patch = diff_to_merge_patch(&left, &right).unwrap();
    assert_eq!(
        patch,
        parse_json(r#"{"add":"ok","drop":null,"port":9090}"#).unwrap()
    );
    let applied = apply_merge_patch(&left, &patch).unwrap();
    assert!(diff_values(&applied, &right, None).equal);

    // Arrays containing nulls or objects with null members are valid (replaced wholesale).
    let arr_left = parse_json(r#"{"items":[1,2]}"#).unwrap();
    let arr_right = parse_json(r#"{"items":[null,{"x":null},3]}"#).unwrap();
    let arr_patch = diff_to_merge_patch(&arr_left, &arr_right).unwrap();
    assert!(
        diff_values(
            &apply_merge_patch(&arr_left, &arr_patch).unwrap(),
            &arr_right,
            None
        )
        .equal
    );

    // Root null replacement is valid.
    let root_null = diff_to_merge_patch(&left, &Value::Null).unwrap();
    assert_eq!(root_null, Value::Null);
    assert_eq!(apply_merge_patch(&left, &root_null).unwrap(), Value::Null);

    // Equal non-object roots return the value itself so piping back into apply_merge_patch stays safe.
    let arr = parse_json(r#"[1,2]"#).unwrap();
    let id_arr = diff_to_merge_patch(&arr, &arr).unwrap();
    assert_eq!(apply_merge_patch(&arr, &id_arr).unwrap(), arr);

    // Added or modified literal null object members are rejected (including inside new objects).
    for (l, r, expected_path) in [
        (r#"{"a":1}"#, r#"{"a":null}"#, "$.a"),
        (r#"{}"#, r#"{"a":null}"#, "$.a"),
        (r#"{"a":1}"#, r#"{"a":{"nested":null}}"#, "$.a.nested"),
        (r#"[1]"#, r#"{"x":null}"#, "$.x"),
        (r#"{}"#, r#"{"a":{"b":null}}"#, "$.a.b"),
    ] {
        let err = diff_to_merge_patch(&parse_json(l).unwrap(), &parse_json(r).unwrap())
            .expect_err(&format!("expected null-member error for {l} -> {r}"));
        assert!(
            err.contains(expected_path) && err.contains("--patch"),
            "unexpected error for {l} -> {r}: {err}"
        );
    }

    // Shadowed duplicate null in `right` followed by non-null is accepted.
    let shadowed_right = Value::Object(vec![
        ("a".to_string(), Value::Null),
        ("a".to_string(), Value::Int(5)),
    ]);
    let p = diff_to_merge_patch(&Value::Int(1), &shadowed_right).unwrap();
    assert_eq!(
        apply_merge_patch(&Value::Int(1), &p).unwrap(),
        parse_json(r#"{"a":5}"#).unwrap()
    );
}

#[test]
fn enforces_max_patch_depth_for_merge_patch() {
    let mut deep = Value::Int(1);
    for _ in 0..=MAX_PATCH_DEPTH {
        deep = Value::Object(vec![("n".to_string(), deep)]);
    }
    let err = apply_merge_patch(&Value::Object(vec![]), &deep).unwrap_err();
    assert!(matches!(err, PatchError::Invalid(ref m) if m.contains("depth")));

    let diff_err = diff_to_merge_patch(&Value::Object(vec![]), &deep).unwrap_err();
    assert!(diff_err.contains("depth"));
}

#[test]
fn cli_merge_patch_round_trips_cross_format_and_supports_all_modes() {
    let dir = temp_dir("cli_roundtrip");
    let old_yaml = dir.join("old.yaml");
    let new_toml = dir.join("new.toml");
    let patch_json = dir.join("overlay.merge.json");
    let out_toml = dir.join("result.toml");

    fs::write(
        &old_yaml,
        "title: Goodbye!\nauthor:\n  givenName: John\n  familyName: Doe\ntags:\n  - example\n  - sample\ncontent: This will be unchanged\n",
    )
    .unwrap();
    fs::write(
        &new_toml,
        "title = \"Hello!\"\ntags = [\"example\"]\ncontent = \"This will be unchanged\"\nphoneNumber = \"+01-123-456-7890\"\n\n[author]\ngivenName = \"John\"\n",
    )
    .unwrap();

    // 1. diff --merge-patch YAML vs TOML -> JSON file (exit 1 = differences found).
    let diff_out = Command::new(CONVTO)
        .args([
            "diff",
            "--merge-patch",
            "--compact",
            old_yaml.to_str().unwrap(),
            new_toml.to_str().unwrap(),
            "-o",
            patch_json.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        diff_out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let patch_text = fs::read_to_string(&patch_json).unwrap();
    assert_eq!(
        parse_json(&patch_text).unwrap(),
        parse_json(
            r#"{"author":{"familyName":null},"phoneNumber":"+01-123-456-7890","tags":["example"],"title":"Hello!"}"#
        )
        .unwrap()
    );

    // 2. patch --check --merge-patch --json (exit 0).
    let check_out = Command::new(CONVTO)
        .args([
            "patch",
            "--merge-patch",
            "--check",
            "--json",
            old_yaml.to_str().unwrap(),
            patch_json.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(check_out.status.code(), Some(0));
    let check_json: Value = parse_json(&String::from_utf8(check_out.stdout).unwrap()).unwrap();
    let check_str = convto::data::emit_json_with_options(
        &check_json,
        &convto::data::DataFormatOptions {
            compact: true,
            sort_keys: true,
            indent: None,
        },
    );
    assert!(check_str.contains("\"merge_patch\":true"));
    assert!(check_str.contains("\"ops_applied\":4"));

    // 3. patch --merge-patch YAML -> TOML via -o (exit 0).
    let apply_out = Command::new(CONVTO)
        .args([
            "patch",
            "--rfc7396",
            old_yaml.to_str().unwrap(),
            patch_json.to_str().unwrap(),
            "-o",
            out_toml.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(apply_out.status.code(), Some(0));
    let apply_stdout = String::from_utf8(apply_out.stdout).unwrap();
    assert!(parse_json(&apply_stdout).is_ok());
    assert!(apply_stdout.contains("\"merge_patch\":true"));
    let expected = parse_toml(&fs::read_to_string(&new_toml).unwrap()).unwrap();
    let actual = parse_toml(&fs::read_to_string(&out_toml).unwrap()).unwrap();
    assert!(diff_values(&actual, &expected, None).equal);

    // 4. Plain TOML and YAML merge patch files work directly (no [[ops]] wrapper needed).
    let toml_overlay = dir.join("overlay.toml");
    fs::write(
        &toml_overlay,
        "title = \"TOML\"\n[author]\nrole = \"dev\"\n",
    )
    .unwrap();
    let inplace_yaml = dir.join("inplace.yaml");
    fs::copy(&old_yaml, &inplace_yaml).unwrap();
    let ip_out = Command::new(CONVTO)
        .args([
            "patch",
            "--merge-patch",
            "--in-place",
            inplace_yaml.to_str().unwrap(),
            toml_overlay.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(ip_out.status.code(), Some(0));
    assert!(String::from_utf8(ip_out.stdout)
        .unwrap()
        .contains("merge patch, 2 edits"));
    let ip_val = parse_yaml(&fs::read_to_string(&inplace_yaml).unwrap()).unwrap();
    assert!(diff_values(
        &ip_val,
        &parse_json(r#"{"title":"TOML","author":{"givenName":"John","familyName":"Doe","role":"dev"},"tags":["example","sample"],"content":"This will be unchanged"}"#).unwrap(),
        None
    )
    .equal);

    let yaml_overlay = dir.join("overlay.yaml");
    fs::write(&yaml_overlay, "content: null\ntitle: YAML\n").unwrap();
    let y_out = Command::new(CONVTO)
        .args([
            "patch",
            "--merge-patch",
            inplace_yaml.to_str().unwrap(),
            yaml_overlay.to_str().unwrap(),
            "--to",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(y_out.status.code(), Some(0));
    let y_val = parse_json(&String::from_utf8(y_out.stdout).unwrap()).unwrap();
    assert!(diff_values(
        &y_val,
        &parse_json(r#"{"title":"YAML","author":{"givenName":"John","familyName":"Doe","role":"dev"},"tags":["example","sample"]}"#).unwrap(),
        None
    )
    .equal);

    // 5. Pipe merge patch via stdin `-` using --format rfc7396.
    let mut child = Command::new(CONVTO)
        .args([
            "patch",
            "--merge-patch",
            old_yaml.to_str().unwrap(),
            "-",
            "--to",
            "json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch_text.as_bytes())
        .unwrap();
    let piped = child.wait_with_output().unwrap();
    assert_eq!(piped.status.code(), Some(0));
    assert!(
        diff_values(
            &parse_json(&String::from_utf8(piped.stdout).unwrap()).unwrap(),
            &expected,
            None
        )
        .equal
    );

    // 6. Equal non-object roots exit 0 and emit the value itself; literal null member exits 2.
    let arr_a = dir.join("arr_a.json");
    let arr_b = dir.join("arr_b.json");
    fs::write(&arr_a, "[1, 2]\n").unwrap();
    fs::write(&arr_b, "[1, 2]\n").unwrap();
    let eq_out = Command::new(CONVTO)
        .args([
            "diff",
            "--format",
            "rfc7396",
            "--compact",
            arr_a.to_str().unwrap(),
            arr_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(eq_out.status.code(), Some(0));
    assert_eq!(String::from_utf8(eq_out.stdout).unwrap().trim(), "[1,2]");

    let null_a = dir.join("null_a.json");
    let null_b = dir.join("null_b.json");
    fs::write(&null_a, r#"{"a":1}"#).unwrap();
    fs::write(&null_b, r#"{"a":null}"#).unwrap();
    let null_out = Command::new(CONVTO)
        .args([
            "diff",
            "--merge-patch",
            null_a.to_str().unwrap(),
            null_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(null_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&null_out.stderr).contains("$.a"));

    // 7. Conflicting options exit 2.
    for bad in [
        vec!["diff", "--patch", "--merge-patch", "a.json", "b.json"],
        vec!["diff", "--merge-patch", "--json", "a.json", "b.json"],
        vec![
            "diff",
            "--merge-patch",
            "--format",
            "text",
            "a.json",
            "b.json",
        ],
        vec!["diff", "--merge-patch", "--test-ops", "a.json", "b.json"],
        vec![
            "diff",
            "--format=merge-patch",
            "--max-changes",
            "5",
            "a.json",
            "b.json",
        ],
        vec!["diff", "--merge-patch=true", "a.json", "b.json"],
        vec!["patch", "--patch", "--merge-patch", "a.json", "p.json"],
    ] {
        let res = Command::new(CONVTO).args(&bad).output().unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {bad:?}, got {:?} (stderr: {})",
            res.status.code(),
            String::from_utf8_lossy(&res.stderr)
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
