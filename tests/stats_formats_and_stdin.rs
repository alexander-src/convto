use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_convto")
}

fn temp_dir(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("convto_stats_{tag}_{}_{}", std::process::id(), id));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_stats_supports_stdin_markdown_csv_and_atomic_out_file() {
    let dir = temp_dir("formats");
    let csv_in = dir.join("metrics,raw.csv");
    fs::write(&csv_in, "service,lat_ms\napi,10\napi,25\ndb,100\n").unwrap();

    // 1. Stdin '-' with --from csv and --format md
    let mut child = Command::new(bin())
        .args(["stats", "--from", "csv", "--format", "md", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"k,v\nx,2\ny,6\n")
        .unwrap();
    let out_md = child.wait_with_output().unwrap();
    assert!(
        out_md.status.success(),
        "stdin stats md failed: {}",
        String::from_utf8_lossy(&out_md.stderr)
    );
    let md_txt = String::from_utf8_lossy(&out_md.stdout);
    assert!(md_txt.contains("### `-`"));
    assert!(md_txt.contains("| `v` | `int` | 2 | 0 | 2 | 2 | 6 | 4 | 4 |"));

    // 2. --format csv -o nested/stats.csv with --json status output
    let out_csv_path = dir.join("reports/stats.csv");
    let out_csv = Command::new(bin())
        .args([
            "stats",
            "--format",
            "csv",
            "--json",
            "-o",
            out_csv_path.to_str().unwrap(),
            csv_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out_csv.status.success(),
        "stats csv -o failed: {}",
        String::from_utf8_lossy(&out_csv.stderr)
    );
    let status_json = String::from_utf8_lossy(&out_csv.stdout);
    assert!(status_json.contains("\"status\":\"ok\""));
    assert!(status_json.contains("\"format\":\"csv\""));

    let written_csv = fs::read_to_string(&out_csv_path).unwrap();
    assert!(written_csv.starts_with("path,format,bytes,root_kind,"));
    assert!(written_csv.contains("metrics,raw.csv\",csv,"));
    assert!(written_csv.contains(",lat_ms,int,3,0,3,false,10,100,45,25\n"));

    // 3. Reject conflicting --json + --format md without -o, and invalid -r with -
    let conflict = Command::new(bin())
        .args([
            "stats",
            "--json",
            "--format",
            "md",
            csv_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));

    let stdin_rec = Command::new(bin())
        .args(["stats", "-r", "-"])
        .output()
        .unwrap();
    assert_eq!(stdin_rec.status.code(), Some(2));

    let _ = fs::remove_dir_all(&dir);
}
