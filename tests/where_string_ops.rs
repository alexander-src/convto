use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(prefix: &str) -> PathBuf {
    let id = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let p = env::temp_dir().join(format!(
        "convto_where_ops_{prefix}_{}_{}",
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn run_convto(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_convto"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn cli_query_where_prefix_suffix_and_case_insensitive_contains() {
    let dir = temp_dir("ops");
    let json_path = dir.join("routes.json");
    fs::write(
        &json_path,
        r#"[
          {"id": 1, "path": "/api/v2/Users", "file": "report.JSON", "tags": ["Prod", "Fast"]},
          {"id": 2, "path": "/api/v1/Health", "file": "health.yaml", "tags": ["staging"]},
          {"id": 3, "path": "/static/app.js", "file": "app.js", "tags": ["CDN"]}
        ]"#,
    )
    .unwrap();

    let p_str = json_path.to_str().unwrap();

    // Prefix ^=
    let out_prefix = run_convto(&[
        "query",
        "--where",
        "path^=/api/v2",
        "--select",
        "id",
        "$",
        p_str,
    ]);
    assert!(out_prefix.status.success());
    assert!(String::from_utf8_lossy(&out_prefix.stdout).contains("\"id\": 1"));
    assert!(!String::from_utf8_lossy(&out_prefix.stdout).contains("\"id\": 2"));

    // Suffix $=
    let out_suffix = run_convto(&[
        "query",
        "--where",
        "file$=.yaml",
        "--select",
        "id",
        "$",
        p_str,
    ]);
    assert!(out_suffix.status.success());
    assert!(String::from_utf8_lossy(&out_suffix.stdout).contains("\"id\": 2"));
    assert!(!String::from_utf8_lossy(&out_suffix.stdout).contains("\"id\": 1"));

    // Case-insensitive contains ~*= on string
    let out_ic_str = run_convto(&[
        "query",
        "--where",
        "path~*=USERS",
        "--select",
        "id",
        "$",
        p_str,
    ]);
    assert!(out_ic_str.status.success());
    assert!(String::from_utf8_lossy(&out_ic_str.stdout).contains("\"id\": 1"));

    // Case-insensitive contains ~*= on array element
    let out_ic_arr = run_convto(&[
        "query",
        "--where",
        "tags~*=prod",
        "--select",
        "id",
        "$",
        p_str,
    ]);
    assert!(out_ic_arr.status.success());
    assert!(String::from_utf8_lossy(&out_ic_arr.stdout).contains("\"id\": 1"));
    assert!(!String::from_utf8_lossy(&out_ic_arr.stdout).contains("\"id\": 2"));

    // Malformed ~* or ^ exits 2 cleanly
    for bad in ["path~*api", "path^api", "$=api"] {
        let res = run_convto(&["query", "--where", bad, "$", p_str]);
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for bad --where '{bad}'"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
