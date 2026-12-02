use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use convto::convert::{convert_file, ConvertOptions, Outcome};
use convto::data::parse_json;
use convto::desktop::{install_menus, uninstall_menus, DesktopTarget};
use convto::detect::Backends;
use convto::format::{detect_format, Format};
use convto::shrink::{shrink_file, ShrinkGoal, ShrinkOptions, ShrinkOutcome};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    fn new(prefix: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("convto-test-{prefix}-{pid}-{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn data_conversions_roundtrip_end_to_end() {
    let dir = TempWorkDir::new("data");
    let backends = Backends::probe();
    let opts = ConvertOptions::default();

    let json_path = dir.path().join("config.json");
    fs::write(
        &json_path,
        r#"{
  "service": "convto",
  "retries": 3,
  "ratio": 0.75,
  "active": true,
  "tags": ["linux", "kde", "cli"],
  "limits": {
    "workers": 8,
    "label": "a: b # not comment"
  }
}
"#,
    )
    .unwrap();

    let Outcome::Converted {
        outputs: yaml_outs, ..
    } = convert_file(&json_path, Format::Yaml, &backends, &opts).unwrap()
    else {
        panic!("expected YAML conversion");
    };
    let yaml_path = &yaml_outs[0];
    assert!(yaml_path.ends_with("config.yaml"));

    let Outcome::Converted {
        outputs: toml_outs, ..
    } = convert_file(yaml_path, Format::Toml, &backends, &opts).unwrap()
    else {
        panic!("expected TOML conversion");
    };
    let toml_path = &toml_outs[0];
    assert!(toml_path.ends_with("config.toml"));

    // Converting back to JSON should avoid clobbering config.json -> config (1).json.
    let Outcome::Converted {
        outputs: back_outs, ..
    } = convert_file(toml_path, Format::Json, &backends, &opts).unwrap()
    else {
        panic!("expected JSON conversion");
    };
    let back_path = &back_outs[0];
    assert_eq!(back_path.file_name().unwrap(), "config (1).json");

    let orig = convto::data::parse_json(&fs::read_to_string(&json_path).unwrap()).unwrap();
    let round = convto::data::parse_json(&fs::read_to_string(back_path).unwrap()).unwrap();
    assert_eq!(orig, round);

    // CSV <-> TSV <-> JSON round-trip with quoted commas and leading-zero preservation.
    let csv_path = dir.path().join("table.csv");
    fs::write(
        &csv_path,
        "id,name,notes\n001,Alice,\"one, two\"\n002,Bob,\"quoted \"\"text\"\"\"\n",
    )
    .unwrap();
    let Outcome::Converted {
        outputs: tsv_outs, ..
    } = convert_file(&csv_path, Format::Tsv, &backends, &opts).unwrap()
    else {
        panic!("expected TSV conversion");
    };
    let Outcome::Converted {
        outputs: csv_back, ..
    } = convert_file(&tsv_outs[0], Format::Csv, &backends, &opts).unwrap()
    else {
        panic!("expected CSV roundtrip");
    };
    assert_eq!(csv_back[0].file_name().unwrap(), "table (1).csv");
    let orig_csv =
        convto::data::parse_delimited(&fs::read_to_string(&csv_path).unwrap(), ',').unwrap();
    let round_csv =
        convto::data::parse_delimited(&fs::read_to_string(&csv_back[0]).unwrap(), ',').unwrap();
    assert_eq!(orig_csv, round_csv);
}

#[test]
fn live_image_and_misnamed_magic_conversions() {
    let backends = Backends::probe();
    let Some(magick) = backends.image_tool() else {
        return;
    };
    let dir = TempWorkDir::new("img");
    let opts = ConvertOptions::default();

    // Generate a 64x64 RGBA PNG with spaces and brackets in the filename.
    let src_png = dir.path().join("sample shot [1].png");
    let status = Command::new(magick)
        .args(["-size", "64x64", "xc:rgba(30,144,255,0.5)"])
        .arg(&src_png)
        .status()
        .unwrap();
    assert!(status.success());

    // PNG -> WebP -> JPG -> ICO -> BMP -> TIFF -> PDF.
    let Outcome::Converted {
        outputs: webp_outs, ..
    } = convert_file(&src_png, Format::Webp, &backends, &opts).unwrap()
    else {
        panic!("expected WebP");
    };
    assert_eq!(detect_format(&webp_outs[0]), Some(Format::Webp));

    // Copy the WebP bytes under a deceptive `.jpg` extension: magic sniffing should still
    // recognize WebP and convert it cleanly to a real JPEG!
    let misnamed = dir.path().join("tricky.jpg");
    fs::copy(&webp_outs[0], &misnamed).unwrap();
    assert_eq!(detect_format(&misnamed), Some(Format::Webp));
    let Outcome::Converted {
        outputs: fixed_jpg,
        source_format,
        ..
    } = convert_file(&misnamed, Format::Jpg, &backends, &opts).unwrap()
    else {
        panic!("expected misnamed WebP->JPG conversion");
    };
    assert_eq!(source_format, Format::Webp);
    assert_eq!(fixed_jpg[0].file_name().unwrap(), "tricky (1).jpg");
    assert_eq!(detect_format(&fixed_jpg[0]), Some(Format::Jpg));

    // Same-format skip check on the real JPEG.
    let skipped = convert_file(&fixed_jpg[0], Format::Jpg, &backends, &opts).unwrap();
    assert!(matches!(skipped, Outcome::Skipped { .. }));

    // Transparent PNG -> ICO, BMP, PDF, GIF.
    for target in [Format::Ico, Format::Bmp, Format::Gif, Format::Pdf] {
        let Outcome::Converted { outputs, .. } =
            convert_file(&src_png, target, &backends, &opts).unwrap()
        else {
            panic!("expected {target}");
        };
        assert!(outputs[0].exists());
        assert!(fs::metadata(&outputs[0]).unwrap().len() > 0);
    }

    // SVG -> PNG.
    let svg_path = dir.path().join("icon.svg");
    fs::write(
        &svg_path,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><circle cx="32" cy="32" r="24" fill="#d94e28"/></svg>"##,
    )
    .unwrap();
    let Outcome::Converted {
        outputs: svg_png, ..
    } = convert_file(&svg_path, Format::Png, &backends, &opts).unwrap()
    else {
        panic!("expected SVG->PNG");
    };
    assert_eq!(detect_format(&svg_png[0]), Some(Format::Png));
}

#[test]
fn live_audio_video_and_gif_conversions() {
    let backends = Backends::probe();
    let Some(ffmpeg) = backends.ffmpeg.as_deref() else {
        return;
    };
    let dir = TempWorkDir::new("media");
    let opts = ConvertOptions::default();

    // Synthesize a 0.3s 440Hz WAV tone.
    let wav = dir.path().join("tone.wav");
    let st = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.3",
        ])
        .arg(&wav)
        .status()
        .unwrap();
    assert!(st.success());

    for target in [Format::Mp3, Format::Flac, Format::Opus] {
        let Outcome::Converted { outputs, .. } =
            convert_file(&wav, target, &backends, &opts).unwrap()
        else {
            panic!("expected WAV -> {target}");
        };
        assert!(fs::metadata(&outputs[0]).unwrap().len() > 100);
    }

    // Synthesize a tiny 0.4s MP4 clip with audio, convert to GIF and extract MP3.
    let mp4 = dir.path().join("clip.mp4");
    let st = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=10:duration=0.4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.4",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(&mp4)
        .status()
        .unwrap();
    assert!(st.success());

    let Outcome::Converted {
        outputs: gif_outs, ..
    } = convert_file(&mp4, Format::Gif, &backends, &opts).unwrap()
    else {
        panic!("expected MP4 -> GIF");
    };
    assert_eq!(detect_format(&gif_outs[0]), Some(Format::Gif));

    let Outcome::Converted {
        outputs: audio_outs,
        ..
    } = convert_file(&mp4, Format::Mp3, &backends, &opts).unwrap()
    else {
        panic!("expected MP4 -> MP3");
    };
    assert!(fs::metadata(&audio_outs[0]).unwrap().len() > 100);

    // GIF -> MP4.
    let Outcome::Converted {
        outputs: back_mp4, ..
    } = convert_file(&gif_outs[0], Format::Mp4, &backends, &opts).unwrap()
    else {
        panic!("expected GIF -> MP4");
    };
    assert_eq!(back_mp4[0].file_name().unwrap(), "clip (1).mp4");
    assert!(fs::metadata(&back_mp4[0]).unwrap().len() > 100);
}

#[test]
fn live_pdf_and_archive_conversions() {
    let backends = Backends::probe();
    let dir = TempWorkDir::new("pdf_arc");
    let opts = ConvertOptions::default();

    // PDF -> PNG via ImageMagick + pdftoppm.
    if let (Some(magick), Some(_)) = (backends.image_tool(), backends.pdftoppm.as_deref()) {
        let pdf = dir.path().join("doc.pdf");
        let st = Command::new(magick)
            .args(["-size", "100x100", "xc:white"])
            .arg(&pdf)
            .status()
            .unwrap();
        assert!(st.success());
        let Outcome::Converted { outputs, .. } =
            convert_file(&pdf, Format::Png, &backends, &opts).unwrap()
        else {
            panic!("expected PDF -> PNG");
        };
        assert_eq!(detect_format(&outputs[0]), Some(Format::Png));
    }

    // Archive: tar.gz -> zip -> tar.zst -> 7z.
    if let Some(tar) = backends.tar.as_deref() {
        let payload = dir.path().join("payload");
        fs::create_dir_all(payload.join("sub")).unwrap();
        fs::write(payload.join("hello.txt"), "hello convto\n").unwrap();
        fs::write(payload.join("sub/data.txt"), "nested\n").unwrap();

        let tgz = dir.path().join("bundle.tar.gz");
        let st = Command::new(tar)
            .current_dir(&payload)
            .args(["-czf"])
            .arg(&tgz)
            .args(["hello.txt", "sub"])
            .status()
            .unwrap();
        assert!(st.success());

        if backends.zip.is_some() || backends.bsdtar.is_some() || backends.seven_z.is_some() {
            let Outcome::Converted {
                outputs: zip_outs, ..
            } = convert_file(&tgz, Format::Zip, &backends, &opts).unwrap()
            else {
                panic!("expected tar.gz -> zip");
            };
            assert!(zip_outs[0].ends_with("bundle.zip"));
            assert!(fs::metadata(&zip_outs[0]).unwrap().len() > 20);

            if backends.zstd.is_some()
                && (backends.bsdtar.is_some()
                    || backends.unzip.is_some()
                    || backends.seven_z.is_some())
            {
                let Outcome::Converted {
                    outputs: zst_outs, ..
                } = convert_file(&zip_outs[0], Format::TarZst, &backends, &opts).unwrap()
                else {
                    panic!("expected zip -> tar.zst");
                };
                assert!(zst_outs[0].ends_with("bundle.tar.zst"));
                assert_eq!(detect_format(&zst_outs[0]), Some(Format::TarZst));
            }
        }
    }
}

#[test]
fn desktop_install_and_uninstall_preserve_existing_user_files() {
    let dir = TempWorkDir::new("desktop");
    let home = dir.path();
    let backends = Backends::probe();
    let fake_bin = Path::new("/usr/local/bin/convto");

    // Pre-seed an unrelated Dolphin menu and an unrelated Thunar custom action.
    let kio_dir = convto::desktop::dolphin_menu_dir(home, &backends);
    fs::create_dir_all(&kio_dir).unwrap();
    let other_desktop = kio_dir.join("other-app.desktop");
    fs::write(&other_desktop, "[Desktop Entry]\nName=Other\n").unwrap();

    let thunar_dir = home.join(".config/Thunar");
    fs::create_dir_all(&thunar_dir).unwrap();
    let uca = thunar_dir.join("uca.xml");
    fs::write(
        &uca,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<actions>\n<action><name>User Action</name></action>\n</actions>\n",
    )
    .unwrap();

    let report = install_menus(home, fake_bin, DesktopTarget::All, &backends, true).unwrap();
    assert!(!report.installed_files.is_empty());
    assert!(kio_dir.join("convto-image.desktop").exists());
    assert!(home
        .join(".local/share/nautilus-python/extensions/convto_nautilus.py")
        .exists());
    assert!(home
        .join(".local/share/nemo/actions/convto-image-png.nemo_action")
        .exists());
    let uca_after = fs::read_to_string(&uca).unwrap();
    assert!(uca_after.contains("User Action"));
    assert!(uca_after.contains("convto-managed:begin"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(kio_dir.join("convto-image.desktop"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "Dolphin .desktop must be executable");
    }

    let removed = uninstall_menus(home, DesktopTarget::All, &backends).unwrap();
    assert!(!removed.is_empty());
    assert!(!kio_dir.join("convto-image.desktop").exists());
    assert!(other_desktop.exists(), "unrelated Dolphin menu must remain");
    assert!(!home
        .join(".local/share/nautilus-python/extensions/convto_nautilus.py")
        .exists());
    let uca_final = fs::read_to_string(&uca).unwrap();
    assert!(
        uca_final.contains("User Action"),
        "unrelated Thunar action must remain"
    );
    assert!(!uca_final.contains("convto-managed:begin"));
}

#[test]
fn cli_parallel_batch_and_doctor() {
    let dir = TempWorkDir::new("cli");
    let bin = env!("CARGO_BIN_EXE_convto");

    for name in ["a.json", "b.json", "c.json"] {
        fs::write(dir.path().join(name), r#"{"ok":true,"n":42}"#).unwrap();
    }

    let out = Command::new(bin)
        .args(["yaml"])
        .arg(dir.path().join("a.json"))
        .arg(dir.path().join("b.json"))
        .arg(dir.path().join("c.json"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in ["a.yaml", "b.yaml", "c.yaml"] {
        assert!(dir.path().join(name).exists());
    }

    let doc = Command::new(bin).arg("doctor").output().unwrap();
    assert!(doc.status.success());
    let stdout = String::from_utf8_lossy(&doc.stdout);
    assert!(stdout.contains("[builtin]"));
    assert!(stdout.contains("shrink-ui"));
}

#[test]
fn live_shrink_images_video_audio_and_pdf() {
    let backends = Backends::probe();
    let dir = TempWorkDir::new("shrink");

    // 1. High-entropy noisy JPEG (~200+ KB) -> binary search target <= 35 KB!
    if let Some(magick) = backends.image_tool() {
        let noisy_jpg = dir.path().join("photo.jpg");
        let st = Command::new(magick)
            .args([
                "-size", "640x480", "xc:gray", "+noise", "Random", "-quality", "98",
            ])
            .arg(&noisy_jpg)
            .status()
            .unwrap();
        assert!(st.success());
        let orig_sz = fs::metadata(&noisy_jpg).unwrap().len();
        assert!(
            orig_sz > 80_000,
            "expected noisy JPEG > 80KB, got {orig_sz}"
        );

        let target = 35_000u64;
        let opts = ShrinkOptions {
            goal: ShrinkGoal::TargetBytes(target),
            ..Default::default()
        };
        let ShrinkOutcome::Shrunk {
            output,
            original_bytes,
            final_bytes,
            ..
        } = shrink_file(&noisy_jpg, &backends, &opts).unwrap()
        else {
            panic!("expected noisy JPEG to shrink");
        };
        assert_eq!(original_bytes, orig_sz);
        assert!(
            final_bytes <= target,
            "expected final_bytes ({final_bytes}) <= {target}"
        );
        assert_eq!(output.file_name().unwrap(), "photo-shrunk.jpg");
        assert_eq!(detect_format(&output), Some(Format::Jpg));

        // 2. Percentage mode + convert to WebP via CLI with --json output.
        let bin = env!("CARGO_BIN_EXE_convto");
        let cli = Command::new(bin)
            .args(["shrink", "--percent", "40", "--to", "webp", "--json"])
            .arg(&noisy_jpg)
            .output()
            .unwrap();
        assert!(
            cli.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&cli.stderr)
        );
        let out_json = String::from_utf8_lossy(&cli.stdout);
        assert!(out_json.contains("\"status\":\"shrunk\""), "{out_json}");
        let webp_out = dir.path().join("photo.webp");
        assert!(webp_out.exists());
        assert!(fs::metadata(&webp_out).unwrap().len() <= (orig_sz * 40 / 100) + 1024);

        // 3. PNG target-size shrink.
        let noisy_png = dir.path().join("shot.png");
        let st = Command::new(magick)
            .args(["-size", "320x240", "plasma:fractal"])
            .arg(&noisy_png)
            .status()
            .unwrap();
        assert!(st.success());
        let png_orig = fs::metadata(&noisy_png).unwrap().len();
        let png_opts = ShrinkOptions {
            goal: ShrinkGoal::SizePercent(45.0),
            ..Default::default()
        };
        let res = shrink_file(&noisy_png, &backends, &png_opts).unwrap();
        match res {
            ShrinkOutcome::Shrunk { final_bytes, .. } => {
                assert!(final_bytes < png_orig, "{final_bytes} vs {png_orig}");
            }
            ShrinkOutcome::AlreadyOptimal { .. } => panic!("expected plasma PNG to shrink"),
            ShrinkOutcome::DryRun { .. } => unreachable!(),
        }
    }

    // 4. Video 2-pass exact target-size shrink + audio target-size shrink.
    if let (Some(ffmpeg), Some(_)) = (backends.ffmpeg.as_deref(), backends.ffprobe.as_deref()) {
        let clip = dir.path().join("sample.mp4");
        let st = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=24:duration=2.0",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2.0",
                "-c:v",
                "libx264",
                "-crf",
                "14",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
            ])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(st.success());
        let orig_vid = fs::metadata(&clip).unwrap().len();
        let target_vid = (orig_vid / 2).max(40_000);
        let opts = ShrinkOptions {
            goal: ShrinkGoal::TargetBytes(target_vid),
            two_pass: true,
            ..Default::default()
        };
        let ShrinkOutcome::Shrunk {
            output,
            final_bytes,
            detail,
            ..
        } = shrink_file(&clip, &backends, &opts).unwrap()
        else {
            panic!("expected video to shrink");
        };
        assert!(detail.contains("2-pass"), "{detail}");
        assert!(final_bytes < orig_vid, "{final_bytes} vs {orig_vid}");
        assert!(output.exists());

        // Audio shrink (WAV -> MP3 target size).
        let wav = dir.path().join("voice.wav");
        let st = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2.0",
            ])
            .arg(&wav)
            .status()
            .unwrap();
        assert!(st.success());
        let audio_opts = ShrinkOptions {
            goal: ShrinkGoal::TargetBytes(25_000),
            target_format: Some(Format::Mp3),
            ..Default::default()
        };
        let ShrinkOutcome::Shrunk {
            final_bytes: mp3_bytes,
            ..
        } = shrink_file(&wav, &backends, &audio_opts).unwrap()
        else {
            panic!("expected WAV -> MP3 shrink");
        };
        assert!(mp3_bytes <= 30_000, "mp3_bytes={mp3_bytes}");
    }

    // 5. PDF Ghostscript shrink.
    if let (Some(magick), Some(_)) = (backends.image_tool(), backends.gs.as_deref()) {
        let big_pdf = dir.path().join("brochure.pdf");
        let st = Command::new(magick)
            .args(["-size", "600x600", "plasma:fractal", "-compress", "none"])
            .arg(&big_pdf)
            .status()
            .unwrap();
        assert!(st.success());
        let orig_pdf = fs::metadata(&big_pdf).unwrap().len();
        let pdf_opts = ShrinkOptions {
            goal: ShrinkGoal::SizePercent(35.0),
            ..Default::default()
        };
        let ShrinkOutcome::Shrunk { final_bytes, .. } =
            shrink_file(&big_pdf, &backends, &pdf_opts).unwrap()
        else {
            panic!("expected uncompressed PDF to shrink");
        };
        assert!(final_bytes < orig_pdf, "{final_bytes} vs {orig_pdf}");
    }
}

#[test]
fn cli_json_output_across_convert_targets_formats_and_doctor() {
    let dir = TempWorkDir::new("cli_json");
    let src = dir.path().join("config.json");
    fs::write(&src, "{\"name\":\"convto\",\"count\":3}\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. doctor --json
    let doctor = Command::new(bin)
        .args(["--json", "doctor"])
        .output()
        .unwrap();
    assert!(doctor.status.success());
    let doctor_out = String::from_utf8(doctor.stdout).unwrap();
    assert!(doctor_out.trim().starts_with('{'));
    assert!(doctor_out.contains("\"backends\":["));
    assert!(doctor_out.contains(
        "\"builtin\":[\"json\",\"jsonl\",\"yaml\",\"toml\",\"ini\",\"env\",\"xml\",\"csv\",\"tsv\"]"
    ));

    // 2. formats --json
    let formats = Command::new(bin)
        .args(["--json", "formats"])
        .output()
        .unwrap();
    assert!(formats.status.success());
    let formats_out = String::from_utf8(formats.stdout).unwrap();
    assert!(formats_out.contains("\"groups\":["));
    assert!(formats_out.contains("\"family\":\"image\""));

    // 3. targets --json
    let targets = Command::new(bin)
        .args(["--json", "targets"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(targets.status.success());
    let targets_out = String::from_utf8(targets.stdout).unwrap();
    assert!(targets_out.contains("\"format\":\"json\""));
    assert!(targets_out.contains("\"yaml\""));

    // 4. convert --dry-run --json
    let dry = Command::new(bin)
        .args(["--json", "--dry-run", "yaml"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(dry.status.success());
    let dry_out = String::from_utf8(dry.stdout).unwrap();
    assert!(dry_out.contains("\"status\":\"dry_run\""));
    assert!(dry_out.contains("\"target\":\"yaml\""));

    // 5. convert --json (actual built-in json -> yaml)
    let conv = Command::new(bin)
        .args(["--json", "yaml"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(conv.status.success());
    let conv_out = String::from_utf8(conv.stdout).unwrap();
    assert!(conv_out.contains("\"status\":\"converted\""));
    assert!(conv_out.contains("\"backend\":\"builtin\""));
    assert!(dir.path().join("config.yaml").exists());

    // 6. skipped same-format --json
    let skip = Command::new(bin)
        .args(["--json", "json"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(skip.status.success());
    let skip_out = String::from_utf8(skip.stdout).unwrap();
    assert!(skip_out.contains("\"status\":\"skipped\""));
}

#[test]
fn live_odd_dimension_video_converts_to_mp4_mkv_and_mov() {
    let backends = Backends::probe();
    let Some(ffmpeg) = backends.ffmpeg.as_deref() else {
        return;
    };
    let dir = TempWorkDir::new("odd_video");
    let odd_src = dir.path().join("screen_161x121.mkv");
    // Use yuv444p in MKV so ffmpeg produces a real odd-dimension video (161x121).
    let st = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=0.4:size=161x121:rate=10",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv444p",
        ])
        .arg(&odd_src)
        .status()
        .unwrap();
    assert!(st.success(), "failed to generate odd-dimension test video");

    let opts = ConvertOptions::default();
    for target in [Format::Mp4, Format::Mov] {
        let out = convert_file(&odd_src, target, &backends, &opts)
            .unwrap_or_else(|e| panic!("odd-dimension convert to {target} failed: {e}"));
        let Outcome::Converted { outputs, .. } = out else {
            panic!("expected Converted for {target}");
        };
        assert_eq!(outputs.len(), 1);
        assert!(outputs[0].exists());
    }

    // Also test MP4 -> MKV with odd dimensions via force-conversion from a WebM source.
    let odd_mp4 = dir.path().join("screen_161x121.mp4");
    assert!(odd_mp4.exists());
    let mkv_opts = ConvertOptions {
        force_same: true,
        ..Default::default()
    };
    let out = convert_file(&odd_src, Format::Mkv, &backends, &mkv_opts)
        .expect("odd-dimension convert to mkv failed");
    let Outcome::Converted { outputs, .. } = out else {
        panic!("expected Converted for mkv");
    };
    assert!(outputs[0].exists());
}

#[test]
fn cli_dry_run_out_dir_does_not_create_directory() {
    let dir = TempWorkDir::new("dry_run_outdir");
    let src = dir.path().join("sample.json");
    fs::write(&src, "{\"ok\": true}\n").unwrap();

    let missing_root = dir.path().join("should-not-exist");
    let nested_out = missing_root.join("nested");
    let bin = env!("CARGO_BIN_EXE_convto");

    let out = Command::new(bin)
        .args(["--dry-run", "--out-dir"])
        .arg(&nested_out)
        .arg("yaml")
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !missing_root.exists(),
        "--dry-run must not create --out-dir {}",
        missing_root.display()
    );
}

#[test]
fn live_pdf_imagemagick_fallback_renders_multipage_in_order() {
    let backends = Backends::probe();
    let Some(magick) = backends.image_tool() else {
        return;
    };
    let dir = TempWorkDir::new("pdf_magick_fallback");
    let pdf = dir.path().join("multi.pdf");

    // Generate a 2-page PDF. Skip cleanly if ImageMagick's distro policy blocks PDF coding.
    let create = Command::new(magick)
        .args(["-size", "64x64", "xc:red", "-size", "64x64", "xc:blue"])
        .arg(&pdf)
        .output()
        .unwrap();
    if !create.status.success() {
        let stderr = String::from_utf8_lossy(&create.stderr).to_ascii_lowercase();
        if stderr.contains("security policy") || stderr.contains("not authorized") {
            return;
        }
        panic!("failed to create 2-page test PDF: {stderr}");
    }

    let mut fallback_backends = backends.clone();
    fallback_backends.pdftoppm = None;
    let opts = ConvertOptions::default();

    match convert_file(&pdf, Format::Png, &fallback_backends, &opts) {
        Ok(Outcome::Converted {
            outputs, backend, ..
        }) => {
            assert!(
                matches!(backend.as_str(), "magick" | "convert"),
                "unexpected backend: {backend}"
            );
            assert_eq!(outputs.len(), 2);
            assert_eq!(outputs[0].file_name().unwrap(), "multi-page-1.png");
            assert_eq!(outputs[1].file_name().unwrap(), "multi-page-2.png");
            assert_eq!(detect_format(&outputs[0]), Some(Format::Png));
            assert_eq!(detect_format(&outputs[1]), Some(Format::Png));
        }
        Ok(other) => panic!("expected Converted outcome, got {other:?}"),
        Err(e) => {
            let lower = e.to_ascii_lowercase();
            if lower.contains("security policy") || lower.contains("not authorized") {
                return;
            }
            panic!("ImageMagick PDF fallback failed: {e}");
        }
    }
}

#[test]
fn live_archive_rejects_symlinks_and_repacks_special_filenames() {
    let backends = Backends::probe();
    let Some(tar) = backends.tar.as_deref().or(backends.bsdtar.as_deref()) else {
        return;
    };
    let dir = TempWorkDir::new("arc_hardening");
    let opts = ConvertOptions::default();

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let evil_src = dir.path().join("evil_payload");
        fs::create_dir_all(&evil_src).unwrap();
        fs::write(evil_src.join("ok.txt"), "hello\n").unwrap();
        symlink("/etc/passwd", evil_src.join("leak.txt")).unwrap();

        let evil_tgz = dir.path().join("evil.tar.gz");
        let st = Command::new(tar)
            .current_dir(&evil_src)
            .args(["-czf"])
            .arg(&evil_tgz)
            .args(["--", "./ok.txt", "./leak.txt"])
            .status()
            .unwrap();
        assert!(st.success());

        let err = convert_file(&evil_tgz, Format::Tar, &backends, &opts).unwrap_err();
        assert!(err.contains("symlink"), "unexpected error: {err}");
        assert!(!dir.path().join("evil.tar").exists());
    }

    // Archive containing filenames starting with '-' and '@' must repack cleanly.
    let special_src = dir.path().join("special_payload");
    fs::create_dir_all(&special_src).unwrap();
    fs::write(special_src.join("normal.txt"), "normal\n").unwrap();
    fs::write(special_src.join("-dash.txt"), "dash\n").unwrap();
    fs::write(special_src.join("@at.txt"), "at\n").unwrap();

    let special_tgz = dir.path().join("special.tar.gz");
    let st = Command::new(tar)
        .current_dir(&special_src)
        .args(["-czf"])
        .arg(&special_tgz)
        .args(["--", "./normal.txt", "./-dash.txt", "./@at.txt"])
        .status()
        .unwrap();
    assert!(st.success());

    let Outcome::Converted {
        outputs: tar_outs, ..
    } = convert_file(&special_tgz, Format::Tar, &backends, &opts).unwrap()
    else {
        panic!("expected tar.gz -> tar");
    };
    assert!(fs::metadata(&tar_outs[0]).unwrap().len() > 0);

    if backends.zip.is_some() || backends.bsdtar.is_some() || backends.seven_z.is_some() {
        let Outcome::Converted {
            outputs: zip_outs, ..
        } = convert_file(&special_tgz, Format::Zip, &backends, &opts).unwrap()
        else {
            panic!("expected tar.gz -> zip");
        };
        assert_eq!(detect_format(&zip_outs[0]), Some(Format::Zip));
    }

    if backends.seven_z.is_some() {
        let Outcome::Converted {
            outputs: sz_outs, ..
        } = convert_file(&special_tgz, Format::SevenZ, &backends, &opts).unwrap()
        else {
            panic!("expected tar.gz -> 7z");
        };
        assert_eq!(detect_format(&sz_outs[0]), Some(Format::SevenZ));
    }
}

#[test]
fn live_leading_dash_relative_image_via_cli() {
    let backends = Backends::probe();
    let Some(magick) = backends.image_tool() else {
        return;
    };
    let dir = TempWorkDir::new("dash_img");
    let dash_png = dir.path().join("-leading-dash.png");

    let st = Command::new(magick)
        .args(["-size", "32x32", "xc:navy"])
        .arg(&dash_png)
        .status()
        .unwrap();
    assert!(st.success());

    let bin = env!("CARGO_BIN_EXE_convto");
    let out = Command::new(bin)
        .current_dir(dir.path())
        .args(["jpg", "--", "-leading-dash.png"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dash_jpg = dir.path().join("-leading-dash.jpg");
    assert!(dash_jpg.exists());
    assert_eq!(detect_format(&dash_jpg), Some(Format::Jpg));
}

#[test]
fn cli_shrink_dry_run_out_dir_is_side_effect_free() {
    let dir = TempWorkDir::new("shrink_dry_run_outdir");
    let src = dir.path().join("photo.png");
    fs::write(&src, b"\x89PNG\r\n\x1a\n1234567890").unwrap();

    let missing_root = dir.path().join("never-created");
    let nested_out = missing_root.join("nested");
    let bin = env!("CARGO_BIN_EXE_convto");

    let out = Command::new(bin)
        .args(["shrink", "--dry-run", "--out-dir"])
        .arg(&nested_out)
        .args(["--quality", "80"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("[dry-run]"), "stdout: {stdout}");
    assert!(
        !missing_root.exists(),
        "shrink --dry-run must not create --out-dir"
    );
}

#[test]
fn live_shrink_same_dir_guard_and_tiny_target_best_effort() {
    let backends = Backends::probe();
    let Some(magick) = backends.image_tool() else {
        return;
    };
    let dir = TempWorkDir::new("shrink_guard_tiny");
    let src = dir.path().join("photo.jpg");

    let st = Command::new(magick)
        .args([
            "-size", "320x240", "xc:gray", "+noise", "Random", "-quality", "98",
        ])
        .arg(&src)
        .status()
        .unwrap();
    assert!(st.success());
    let orig_bytes = fs::read(&src).unwrap();

    // Pointing --out-dir at the same directory via a different lexical path with overwrite=true
    // and in_place=false must not clobber the source file.
    let same_dir_opts = ShrinkOptions {
        goal: ShrinkGoal::Quality(55),
        overwrite: true,
        in_place: false,
        out_dir: Some(dir.path().join(".")),
        ..Default::default()
    };
    let ShrinkOutcome::Shrunk {
        output,
        final_bytes,
        ..
    } = shrink_file(&src, &backends, &same_dir_opts).unwrap()
    else {
        panic!("expected JPEG to shrink");
    };
    assert_eq!(output.file_name().unwrap(), "photo (1).jpg");
    assert!(final_bytes < orig_bytes.len() as u64);
    assert_eq!(
        fs::read(&src).unwrap(),
        orig_bytes,
        "source file must remain untouched without --in-place"
    );

    // Very tight byte target should trigger downscaling and return a smaller best-effort result
    // without panicking or discarding smaller scaled candidates.
    let tiny_opts = ShrinkOptions {
        goal: ShrinkGoal::TargetBytes(3_000),
        ..Default::default()
    };
    let ShrinkOutcome::Shrunk {
        final_bytes: tiny_bytes,
        ..
    } = shrink_file(&src, &backends, &tiny_opts).unwrap()
    else {
        panic!("expected tiny-target JPEG shrink to succeed");
    };
    assert!(
        tiny_bytes < orig_bytes.len() as u64 / 4,
        "expected substantial reduction for tiny target, got {tiny_bytes} vs {}",
        orig_bytes.len()
    );
}

#[test]
fn cli_equals_flags_and_batch_json_source_on_errors() {
    let dir = TempWorkDir::new("cli_eq_json_err");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. --flag=value end-to-end on convert (built-in JSON -> YAML into --out-dir=...).
    let ok_json = dir.path().join("ok.json");
    fs::write(&ok_json, "{\"name\":\"convto\",\"n\":1}\n").unwrap();
    let bad_json = dir.path().join("broken.json");
    fs::write(&bad_json, "{not valid json").unwrap();
    let missing_json = dir.path().join("missing.json");
    let out_dir = dir.path().join("converted_out");

    let out_arg = format!("--out-dir={}", out_dir.display());
    let batch = Command::new(bin)
        .args(["--json", "--jobs=2", &out_arg, "to", "yaml"])
        .arg(&ok_json)
        .arg(&missing_json)
        .arg(&bad_json)
        .output()
        .unwrap();
    assert_eq!(batch.status.code(), Some(1));
    assert!(out_dir.join("ok.yaml").exists());

    let stdout = String::from_utf8(batch.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "stdout: {stdout}");

    let mut parsed_records = Vec::new();
    for line in &lines {
        parsed_records.push(
            convto::data::parse_json(line)
                .unwrap_or_else(|e| panic!("invalid JSON line '{line}': {e}")),
        );
    }
    let get_str = |val: &convto::data::Value, key: &str| -> String {
        let convto::data::Value::Object(entries) = val else {
            panic!("expected JSON object");
        };
        match entries.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
            Some(convto::data::Value::Str(s)) => s.clone(),
            other => panic!("missing string field '{key}' in {val:?}: {other:?}"),
        }
    };

    assert_eq!(get_str(&parsed_records[0], "status"), "converted");
    assert_eq!(
        get_str(&parsed_records[0], "source"),
        ok_json.display().to_string()
    );
    assert_eq!(get_str(&parsed_records[1], "status"), "error");
    assert_eq!(
        get_str(&parsed_records[1], "source"),
        missing_json.display().to_string()
    );
    assert_eq!(get_str(&parsed_records[2], "status"), "error");
    assert_eq!(
        get_str(&parsed_records[2], "source"),
        bad_json.display().to_string()
    );

    // 2. Batch shrink --json errors also include "source" for every failed input.
    let missing_png = dir.path().join("gone.png");
    let unsupported = dir.path().join("notes.json");
    fs::write(&unsupported, "{}").unwrap();
    let shrink_batch = Command::new(bin)
        .args(["shrink", "--json", "--quality=75", "--jobs=2"])
        .arg(&missing_png)
        .arg(&unsupported)
        .output()
        .unwrap();
    assert_eq!(shrink_batch.status.code(), Some(1));
    let shrink_stdout = String::from_utf8(shrink_batch.stdout).unwrap();
    let shrink_lines: Vec<&str> = shrink_stdout.lines().collect();
    assert_eq!(shrink_lines.len(), 2, "stdout: {shrink_stdout}");
    let s0 = convto::data::parse_json(shrink_lines[0]).unwrap();
    let s1 = convto::data::parse_json(shrink_lines[1]).unwrap();
    assert_eq!(get_str(&s0, "status"), "error");
    assert_eq!(get_str(&s0, "source"), missing_png.display().to_string());
    assert_eq!(get_str(&s1, "status"), "error");
    assert_eq!(get_str(&s1, "source"), unsupported.display().to_string());

    // 3. Boolean flags reject =value with exit code 2.
    for bad_flag in ["--dry-run=foo", "--overwrite=bar", "--json=baz"] {
        let res = Command::new(bin)
            .args([bad_flag, "yaml"])
            .arg(&ok_json)
            .output()
            .unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {bad_flag}, stderr: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // 4. Subcommand --help exits cleanly with usage info.
    let help = Command::new(bin)
        .args(["shrink", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_out = String::from_utf8(help.stdout).unwrap();
    assert!(help_out.contains("convto shrink"), "{help_out}");
}

#[test]
fn cli_shrink_profiles_conflicts_and_doctor_backends() {
    let dir = TempWorkDir::new("cli_profiles_doctor");
    let src = dir.path().join("photo.png");
    fs::write(&src, b"\x89PNG\r\n\x1a\n1234567890").unwrap();
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. --profile web dry-run applies 1 MB ceiling and default 1920px max-dim.
    let web_dry = Command::new(bin)
        .args(["shrink", "--dry-run", "--json", "--profile", "web"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        web_dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&web_dry.stderr)
    );
    let web_out = String::from_utf8(web_dry.stdout).unwrap();
    assert!(web_out.contains("\"status\":\"dry_run\""), "{web_out}");
    assert!(web_out.contains("1.00 MB"), "{web_out}");
    assert!(web_out.contains("max 1920px"), "{web_out}");

    // 2. --preset thumbnail with explicit --max-dim override applies 250 KB and 320px.
    let thumb_dry = Command::new(bin)
        .args([
            "shrink",
            "--dry-run",
            "--json",
            "--preset=thumbnail",
            "--max-dim=320",
        ])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        thumb_dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&thumb_dry.stderr)
    );
    let thumb_out = String::from_utf8(thumb_dry.stdout).unwrap();
    assert!(thumb_out.contains("250.0 KB"), "{thumb_out}");
    assert!(thumb_out.contains("max 320px"), "{thumb_out}");

    // 2b. --preset discord with --force previews the 10 MB ceiling without max-dim.
    let discord_dry = Command::new(bin)
        .args([
            "shrink",
            "--dry-run",
            "--force",
            "--json",
            "--preset=discord",
        ])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        discord_dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&discord_dry.stderr)
    );
    let discord_out = String::from_utf8(discord_dry.stdout).unwrap();
    assert!(discord_out.contains("10.00 MB"), "{discord_out}");
    assert!(!discord_out.contains("max "), "{discord_out}");

    // 3. Conflicting profile and explicit goal exits with code 2.
    for conflict_args in [
        vec!["shrink", "--profile", "web", "--target-size", "5MB"],
        vec!["shrink", "--preset=discord", "--percent=50"],
        vec!["shrink", "--profile=email", "--lossless"],
    ] {
        let res = Command::new(bin)
            .args(&conflict_args)
            .arg(&src)
            .output()
            .unwrap();
        assert_eq!(res.status.code(), Some(2), "args={conflict_args:?}");
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(
            stderr.contains("conflicting"),
            "args={conflict_args:?}, stderr={stderr}"
        );
    }

    // 4. shrink --help lists --profile and the named profiles.
    let help = Command::new(bin)
        .args(["shrink", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_out = String::from_utf8(help.stdout).unwrap();
    for needle in [
        "--profile",
        "discord",
        "discord-nitro",
        "email",
        "web",
        "thumbnail",
    ] {
        assert!(
            help_out.contains(needle),
            "missing {needle} in:\n{help_out}"
        );
    }

    // 5. doctor --json includes jpegoptim, zip, unzip, and unrar backend checks.
    let doctor = Command::new(bin)
        .args(["--json", "doctor"])
        .output()
        .unwrap();
    assert!(doctor.status.success());
    let doctor_out = String::from_utf8(doctor.stdout).unwrap();
    let parsed = convto::data::parse_json(&doctor_out)
        .unwrap_or_else(|e| panic!("invalid doctor json: {e}\n{doctor_out}"));
    let convto::data::Value::Object(root) = parsed else {
        panic!("expected JSON object from doctor");
    };
    let Some(convto::data::Value::Array(backends)) =
        root.iter().find(|(k, _)| k == "backends").map(|(_, v)| v)
    else {
        panic!("missing backends array in doctor JSON");
    };
    let names: Vec<&str> = backends
        .iter()
        .filter_map(|item| match item {
            convto::data::Value::Object(fields) => fields
                .iter()
                .find(|(k, _)| k == "name")
                .and_then(|(_, v)| match v {
                    convto::data::Value::Str(s) => Some(s.as_str()),
                    _ => None,
                }),
            _ => None,
        })
        .collect();
    for expected in ["jpegoptim", "zip", "unzip", "unrar"] {
        assert!(
            names.contains(&expected),
            "doctor --json missing backend '{expected}': {names:?}"
        );
    }
}

#[test]
fn cli_recursive_batch_preserves_subdirs_dry_run_and_directory_hint() {
    let dir = TempWorkDir::new("cli_recursive");
    let src_root = dir.path().join("input");
    let sub_a = src_root.join("alpha");
    let sub_b = src_root.join("beta/deep");
    fs::create_dir_all(&sub_a).unwrap();
    fs::create_dir_all(&sub_b).unwrap();

    fs::write(src_root.join("root.json"), "{\"where\":\"root\"}\n").unwrap();
    fs::write(sub_a.join("item.json"), "{\"where\":\"alpha\"}\n").unwrap();
    fs::write(sub_b.join("leaf.JSON"), "{\"where\":\"deep\"}\n").unwrap();
    // Unsupported and unrecognized files inside walked directories must be skipped cleanly.
    fs::write(sub_a.join("readme.txt"), "plain text note\n").unwrap();
    fs::write(sub_b.join("blob.unknownext"), b"\x00\x01\x02\x03").unwrap();
    // TOML file to verify --ext filtering excludes it when --ext json is passed.
    fs::write(sub_a.join("extra.toml"), "flag = true\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Passing a directory without -r fails with an actionable -r/--recursive hint.
    let no_r = Command::new(bin)
        .arg("yaml")
        .arg(&src_root)
        .output()
        .unwrap();
    assert_eq!(no_r.status.code(), Some(2));
    let no_r_err = String::from_utf8_lossy(&no_r.stderr);
    assert!(
        no_r_err.contains("-r/--recursive"),
        "expected recursive hint, got: {no_r_err}"
    );

    // 2. Recursive --dry-run creates zero output directories.
    let dry_out = dir.path().join("dry_out_never_created");
    let dry = Command::new(bin)
        .args(["-r", "--dry-run", "--ext", "json", "--out-dir"])
        .arg(&dry_out)
        .arg("yaml")
        .arg(&src_root)
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(
        !dry_out.exists(),
        "recursive --dry-run must not create --out-dir"
    );

    // 3. Recursive convert with --ext json preserves relative subdirectories under --out-dir.
    let real_out = dir.path().join("out");
    let conv = Command::new(bin)
        .args(["-r", "--ext=.json", "--out-dir"])
        .arg(&real_out)
        .arg("yaml")
        .arg(&src_root)
        .output()
        .unwrap();
    assert!(
        conv.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&conv.stderr)
    );
    assert!(real_out.join("root.yaml").exists());
    assert!(real_out.join("alpha/item.yaml").exists());
    assert!(real_out.join("beta/deep/leaf.yaml").exists());
    // Filtered-out TOML and unsupported files must not produce outputs.
    assert!(!real_out.join("alpha/extra.yaml").exists());
    assert!(!real_out.join("alpha/readme.yaml").exists());
    assert!(!real_out.join("beta/deep/blob.yaml").exists());

    // Verify converted content integrity.
    let deep_yaml = fs::read_to_string(real_out.join("beta/deep/leaf.yaml")).unwrap();
    assert!(deep_yaml.contains("deep"), "{deep_yaml}");

    // 4. Without --ext, recursive convert still skips unrecognized/incompatible files in dir
    //    while converting both json and toml cleanly.
    let all_out = dir.path().join("out_all");
    let conv_all = Command::new(bin)
        .args(["--recursive", "--out-dir"])
        .arg(&all_out)
        .arg("yaml")
        .arg(&src_root)
        .output()
        .unwrap();
    assert!(
        conv_all.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&conv_all.stderr)
    );
    assert!(all_out.join("alpha/extra.yaml").exists());
    assert!(all_out.join("alpha/item.yaml").exists());

    // 5. Explicitly passing an unsupported file alongside a recursive directory still fails loudly.
    let explicit_bad = dir.path().join("explicit.unknownext");
    fs::write(&explicit_bad, b"\x00\x01\x02").unwrap();
    let mixed = Command::new(bin)
        .args(["-r", "--out-dir"])
        .arg(dir.path().join("out_mixed"))
        .arg("yaml")
        .arg(&src_root)
        .arg(&explicit_bad)
        .output()
        .unwrap();
    assert_eq!(mixed.status.code(), Some(1));
}

#[test]
fn cli_parallel_same_stem_into_flat_out_dir_never_clobbers() {
    let dir = TempWorkDir::new("cli_parallel_dest_safety");
    let mut inputs = Vec::new();
    for (idx, sub) in ["a", "b", "c", "d"].iter().enumerate() {
        let sub_dir = dir.path().join(sub);
        fs::create_dir_all(&sub_dir).unwrap();
        let file = sub_dir.join("data.json");
        fs::write(&file, format!("{{\"slot\":{}}}\n", idx + 1)).unwrap();
        inputs.push(file);
    }

    let out_dir = dir.path().join("flat_out");
    let bin = env!("CARGO_BIN_EXE_convto");

    // Run 4 parallel workers converting 4 same-stem files into one flat --out-dir.
    let res = Command::new(bin)
        .args(["-j", "4", "--json", "--out-dir"])
        .arg(&out_dir)
        .arg("yaml")
        .args(&inputs)
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let expected_files = [
        out_dir.join("data.yaml"),
        out_dir.join("data (1).yaml"),
        out_dir.join("data (2).yaml"),
        out_dir.join("data (3).yaml"),
    ];
    let mut seen_slots = Vec::new();
    for path in &expected_files {
        assert!(
            path.exists(),
            "expected non-colliding output {}",
            path.display()
        );
        let text = fs::read_to_string(path).unwrap();
        let parsed = convto::data::parse_yaml(&text).unwrap();
        let convto::data::Value::Object(entries) = parsed else {
            panic!("expected YAML mapping in {}: {text}", path.display());
        };
        let slot = entries
            .iter()
            .find(|(k, _)| k == "slot")
            .and_then(|(_, v)| match v {
                convto::data::Value::Int(n) => Some(*n),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing slot in {text}"));
        seen_slots.push(slot);
    }
    seen_slots.sort();
    assert_eq!(
        seen_slots,
        vec![1, 2, 3, 4],
        "all 4 distinct payloads must survive without clobbering"
    );

    // Parallel shrink --dry-run with 4 same-stem files into a flat --out-dir also reserves 4 unique paths.
    let mut png_inputs = Vec::new();
    for sub in ["p1", "p2", "p3", "p4"] {
        let sub_dir = dir.path().join(sub);
        fs::create_dir_all(&sub_dir).unwrap();
        let file = sub_dir.join("shot.png");
        fs::write(&file, b"\x89PNG\r\n\x1a\n1234567890").unwrap();
        png_inputs.push(file);
    }
    let shrink_out = dir.path().join("shrink_flat_dry");
    let shrink_res = Command::new(bin)
        .args([
            "shrink",
            "-j",
            "4",
            "--dry-run",
            "--json",
            "--quality=75",
            "--out-dir",
        ])
        .arg(&shrink_out)
        .args(&png_inputs)
        .output()
        .unwrap();
    assert!(
        shrink_res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&shrink_res.stderr)
    );
    assert!(!shrink_out.exists(), "shrink --dry-run must not create dir");
    let stdout = String::from_utf8(shrink_res.stdout).unwrap();
    let mut dests = std::collections::HashSet::new();
    for line in stdout.lines() {
        let val = convto::data::parse_json(line).unwrap();
        let convto::data::Value::Object(fields) = val else {
            panic!("expected JSON object");
        };
        let dest = fields
            .iter()
            .find(|(k, _)| k == "destination")
            .and_then(|(_, v)| match v {
                convto::data::Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap();
        dests.insert(dest);
    }
    assert_eq!(
        dests.len(),
        4,
        "expected 4 unique reserved destinations, got: {dests:?}"
    );
}

#[test]
fn cli_info_probe_and_shell_completions() {
    let dir = TempWorkDir::new("cli_info_completions");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Craft minimal valid binary headers for PNG, GIF, BMP (top-down), and misnamed WebP (.jpg).
    let mut png_bytes = Vec::new();
    png_bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png_bytes.extend_from_slice(&13u32.to_be_bytes());
    png_bytes.extend_from_slice(b"IHDR");
    png_bytes.extend_from_slice(&1920u32.to_be_bytes());
    png_bytes.extend_from_slice(&1080u32.to_be_bytes());
    png_bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    let png_path = dir.path().join("hero.png");
    fs::write(&png_path, &png_bytes).unwrap();

    let mut gif_bytes = Vec::new();
    gif_bytes.extend_from_slice(b"GIF89a");
    gif_bytes.extend_from_slice(&320u16.to_le_bytes());
    gif_bytes.extend_from_slice(&240u16.to_le_bytes());
    gif_bytes.extend_from_slice(&[0x80, 0x00, 0x00]);
    let gif_path = dir.path().join("loop.gif");
    fs::write(&gif_path, &gif_bytes).unwrap();

    let mut bmp_bytes = vec![0u8; 54];
    bmp_bytes[0..2].copy_from_slice(b"BM");
    bmp_bytes[2..6].copy_from_slice(&54u32.to_le_bytes());
    bmp_bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp_bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp_bytes[18..22].copy_from_slice(&640i32.to_le_bytes());
    bmp_bytes[22..26].copy_from_slice(&(-480i32).to_le_bytes());
    let bmp_path = dir.path().join("topdown.bmp");
    fs::write(&bmp_path, &bmp_bytes).unwrap();

    let mut webp_bytes = vec![0u8; 25];
    webp_bytes[0..4].copy_from_slice(b"RIFF");
    webp_bytes[4..8].copy_from_slice(&17u32.to_le_bytes());
    webp_bytes[8..12].copy_from_slice(b"WEBP");
    webp_bytes[12..16].copy_from_slice(b"VP8L");
    webp_bytes[16..20].copy_from_slice(&5u32.to_le_bytes());
    webp_bytes[20] = 0x2f;
    let packed = (512u32 - 1) | ((256u32 - 1) << 14);
    webp_bytes[21..25].copy_from_slice(&packed.to_le_bytes());
    let misnamed_jpg = dir.path().join("actually_webp.jpg");
    fs::write(&misnamed_jpg, &webp_bytes).unwrap();

    // 2. `convto info --json` inspects all 4 files with exact dimensions and misnamed flag.
    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .arg(&png_path)
        .arg(&gif_path)
        .arg(&bmp_path)
        .arg(&misnamed_jpg)
        .output()
        .unwrap();
    assert!(
        info_json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&info_json.stderr)
    );
    let stdout = String::from_utf8(info_json.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "stdout: {stdout}");

    let parse_obj = |line: &str| -> Vec<(String, convto::data::Value)> {
        match convto::data::parse_json(line).unwrap() {
            convto::data::Value::Object(entries) => entries,
            other => panic!("expected object, got {other:?}"),
        }
    };
    let field = |entries: &[(String, convto::data::Value)], key: &str| -> convto::data::Value {
        entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing key '{key}' in {entries:?}"))
    };

    let r_png = parse_obj(lines[0]);
    assert_eq!(
        field(&r_png, "detected_format"),
        convto::data::Value::Str("png".into())
    );
    assert_eq!(field(&r_png, "width"), convto::data::Value::Int(1920));
    assert_eq!(field(&r_png, "height"), convto::data::Value::Int(1080));
    assert_eq!(field(&r_png, "misnamed"), convto::data::Value::Bool(false));
    assert_eq!(field(&r_png, "shrinkable"), convto::data::Value::Bool(true));

    let r_gif = parse_obj(lines[1]);
    assert_eq!(
        field(&r_gif, "detected_format"),
        convto::data::Value::Str("gif".into())
    );
    assert_eq!(field(&r_gif, "width"), convto::data::Value::Int(320));
    assert_eq!(field(&r_gif, "height"), convto::data::Value::Int(240));
    assert_eq!(field(&r_gif, "misnamed"), convto::data::Value::Bool(false));

    let r_bmp = parse_obj(lines[2]);
    assert_eq!(
        field(&r_bmp, "detected_format"),
        convto::data::Value::Str("bmp".into())
    );
    assert_eq!(field(&r_bmp, "width"), convto::data::Value::Int(640));
    assert_eq!(field(&r_bmp, "height"), convto::data::Value::Int(480));

    let r_mis = parse_obj(lines[3]);
    assert_eq!(
        field(&r_mis, "extension_format"),
        convto::data::Value::Str("jpg".into())
    );
    assert_eq!(
        field(&r_mis, "sniffed_format"),
        convto::data::Value::Str("webp".into())
    );
    assert_eq!(
        field(&r_mis, "detected_format"),
        convto::data::Value::Str("webp".into())
    );
    assert_eq!(field(&r_mis, "misnamed"), convto::data::Value::Bool(true));
    assert_eq!(field(&r_mis, "width"), convto::data::Value::Int(512));
    assert_eq!(field(&r_mis, "height"), convto::data::Value::Int(256));

    // 3. Human output via `probe` alias reports dimensions and misnamed warning.
    let probe_human = Command::new(bin)
        .arg("probe")
        .arg(&misnamed_jpg)
        .output()
        .unwrap();
    assert!(probe_human.status.success());
    let probe_out = String::from_utf8(probe_human.stdout).unwrap();
    assert!(probe_out.contains("misnamed"), "{probe_out}");
    assert!(probe_out.contains("512x256"), "{probe_out}");

    // 4. Missing file in `info --json` exits 1 with structured error record.
    let missing = dir.path().join("nope.png");
    let info_err = Command::new(bin)
        .args(["info", "--json"])
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(info_err.status.code(), Some(1));
    let err_obj = parse_obj(String::from_utf8(info_err.stdout).unwrap().trim());
    assert_eq!(
        field(&err_obj, "status"),
        convto::data::Value::Str("error".into())
    );

    // 5. `convto completions <bash|zsh|fish>` prints valid scripts; unknown shell exits 2.
    for (shell, marker, profile_flag, recursive_flag) in [
        ("bash", "_convto_completions", "--profile", "--recursive"),
        ("zsh", "#compdef convto", "--profile", "--recursive"),
        ("fish", "complete -c convto", "-l profile", "-l recursive"),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(
            comp.status.success(),
            "completions {shell} failed: {}",
            String::from_utf8_lossy(&comp.stderr)
        );
        let script = String::from_utf8(comp.stdout).unwrap();
        assert!(script.contains(marker), "{shell} missing {marker}");
        assert!(
            script.contains(profile_flag),
            "{shell} missing {profile_flag}"
        );
        assert!(
            script.contains(recursive_flag),
            "{shell} missing {recursive_flag}"
        );
        assert!(
            script.contains("discord-nitro"),
            "{shell} missing discord-nitro"
        );
    }

    let bad_shell = Command::new(bin)
        .args(["completions", "tcsh"])
        .output()
        .unwrap();
    assert_eq!(bad_shell.status.code(), Some(2));
}

#[test]
fn cli_convert_transform_flags_validation_dry_run_and_live() {
    let dir = TempWorkDir::new("cli_convert_transforms");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Help text documents all new convert transform flags.
    for help_args in [vec!["--help"], vec!["to", "--help"]] {
        let help = Command::new(bin).args(&help_args).output().unwrap();
        assert!(help.status.success());
        let text = String::from_utf8(help.stdout).unwrap();
        for needle in [
            "--resize",
            "--fps",
            "--audio-bitrate",
            "--strip-metadata",
            "--keep-metadata",
        ] {
            assert!(
                text.contains(needle),
                "help {help_args:?} missing '{needle}':\n{text}"
            );
        }
    }

    // 2. Shell completions expose the new convert transform flags.
    for (shell, expected) in [
        (
            "bash",
            ["--resize", "--fps", "--audio-bitrate", "--strip-metadata"],
        ),
        (
            "zsh",
            ["--resize", "--fps", "--audio-bitrate", "--strip-metadata"],
        ),
        (
            "fish",
            [
                "-l resize",
                "-l fps",
                "-l audio-bitrate",
                "-l strip-metadata",
            ],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for flag in expected {
            assert!(script.contains(flag), "{shell} missing '{flag}'");
        }
    }

    // 3. Cross-platform dry-run accepts all transform flags cleanly without touching disk.
    let json_src = dir.path().join("sample.json");
    fs::write(&json_src, "{\"ok\":true}\n").unwrap();
    let dry_out = dir.path().join("dry_never_created");
    let dry = Command::new(bin)
        .args([
            "--resize=800",
            "--fps=24",
            "--audio-bitrate=192K",
            "--strip-metadata",
            "--dry-run",
            "--json",
            "--out-dir",
        ])
        .arg(&dry_out)
        .arg("yaml")
        .arg(&json_src)
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!dry_out.exists(), "--dry-run must not create --out-dir");
    let dry_stdout = String::from_utf8(dry.stdout).unwrap();
    assert!(
        dry_stdout.contains("\"status\":\"dry_run\""),
        "{dry_stdout}"
    );

    // 4. Invalid transform values and conflicting metadata flags exit with code 2.
    let bad_invocations: &[&[&str]] = &[
        &["--resize=16", "yaml"],
        &["--max-dim=0", "yaml"],
        &["--resize=abc", "yaml"],
        &["--fps=0", "yaml"],
        &["--fps=241", "yaml"],
        &["--fps=NaN", "yaml"],
        &["--audio-bitrate=0k", "yaml"],
        &["--audio-bitrate=128kbps", "yaml"],
        &["--audio-bitrate=-128k", "yaml"],
        &["--strip-metadata=1", "yaml"],
        &["--strip-metadata", "--keep-metadata", "yaml"],
        &["--strip", "--keep-metadata", "yaml"],
    ];
    for args in bad_invocations {
        let out = Command::new(bin)
            .args(*args)
            .arg(&json_src)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {args:?}, got {:?} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 5. Backend-guarded live image resize + metadata strip test.
    let backends = Backends::probe();
    if backends.image_tool().is_some() {
        let ppm_src = dir.path().join("banner.ppm");
        let mut ppm = b"P6\n200 100\n255\n".to_vec();
        ppm.resize(ppm.len() + 200 * 100 * 3, 128);
        fs::write(&ppm_src, &ppm).unwrap();

        let img_res = Command::new(bin)
            .args(["--resize=64", "--strip-metadata", "png"])
            .arg(&ppm_src)
            .output()
            .unwrap();
        assert!(
            img_res.status.success(),
            "image resize failed: {}",
            String::from_utf8_lossy(&img_res.stderr)
        );
        let png_out = dir.path().join("banner.png");
        assert!(png_out.exists(), "expected {}", png_out.display());
        let info = convto::info::inspect_file(&png_out, &backends).unwrap();
        assert_eq!((info.width, info.height), (Some(64), Some(32)));

        // SVG -> PNG with --resize + --strip-metadata also succeeds and honors dimensions.
        let svg_src = dir.path().join("badge.svg");
        fs::write(
            &svg_src,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"100\"><rect width=\"200\" height=\"100\" fill=\"blue\"/></svg>",
        )
        .unwrap();
        let svg_res = Command::new(bin)
            .args(["--resize=80", "--strip-metadata", "png"])
            .arg(&svg_src)
            .output()
            .unwrap();
        assert!(
            svg_res.status.success(),
            "svg resize failed: {}",
            String::from_utf8_lossy(&svg_res.stderr)
        );
        let svg_png = dir.path().join("badge.png");
        let svg_info = convto::info::inspect_file(&svg_png, &backends).unwrap();
        let (w, h) = (
            svg_info.width.expect("svg output PNG width"),
            svg_info.height.expect("svg output PNG height"),
        );
        assert!(w <= 80 && h <= 80 && w.max(h) == 80, "got {w}x{h}");
    }

    // 6. Backend-guarded live audio bitrate + metadata strip test.
    if backends.ffmpeg.is_some() {
        let wav_src = dir.path().join("tone.wav");
        let sample_rate: u32 = 16_000;
        let num_samples: u32 = sample_rate / 4;
        let data_bytes: u32 = num_samples * 2;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        wav.resize(44 + data_bytes as usize, 0);
        fs::write(&wav_src, &wav).unwrap();

        let aud_res = Command::new(bin)
            .args(["--audio-bitrate=128k", "--strip-metadata", "mp3"])
            .arg(&wav_src)
            .output()
            .unwrap();
        assert!(
            aud_res.status.success(),
            "audio convert failed: {}",
            String::from_utf8_lossy(&aud_res.stderr)
        );
        let mp3_out = dir.path().join("tone.mp3");
        assert!(mp3_out.exists(), "expected {}", mp3_out.display());
        assert!(fs::metadata(&mp3_out).unwrap().len() > 100);
    }
}

#[test]
fn cli_info_extended_images_exif_audio_and_pdf() {
    let dir = TempWorkDir::new("cli_info_extended");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. TIFF (big-endian LONG dims 1600x900).
    let mut tiff = b"MM\0*".to_vec();
    tiff.extend_from_slice(&8u32.to_be_bytes());
    tiff.extend_from_slice(&2u16.to_be_bytes());
    tiff.extend_from_slice(&0x0100u16.to_be_bytes());
    tiff.extend_from_slice(&4u16.to_be_bytes());
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&1600u32.to_be_bytes());
    tiff.extend_from_slice(&0x0101u16.to_be_bytes());
    tiff.extend_from_slice(&4u16.to_be_bytes());
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&900u32.to_be_bytes());
    tiff.extend_from_slice(&0u32.to_be_bytes());
    let tiff_path = dir.path().join("scan.tif");
    fs::write(&tiff_path, &tiff).unwrap();

    // 2. ICO with 16x16 and 0x0 (=> 256x256).
    let mut ico = vec![0x00, 0x00, 0x01, 0x00, 0x02, 0x00];
    let mut e1 = [0u8; 16];
    e1[0] = 16;
    e1[1] = 16;
    ico.extend_from_slice(&e1);
    ico.extend_from_slice(&[0u8; 16]);
    let ico_path = dir.path().join("app.ico");
    fs::write(&ico_path, &ico).unwrap();

    // 3. QOI (512x256).
    let mut qoi = b"qoif".to_vec();
    qoi.extend_from_slice(&512u32.to_be_bytes());
    qoi.extend_from_slice(&256u32.to_be_bytes());
    qoi.extend_from_slice(&[4, 0]);
    let qoi_path = dir.path().join("sprite.qoi");
    fs::write(&qoi_path, &qoi).unwrap();

    // 4. SVG using viewBox fallback (800x600).
    let svg_path = dir.path().join("logo.svg");
    fs::write(
        &svg_path,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100%\" viewBox=\"0 0 800 600\"/>",
    )
    .unwrap();

    // 5. JPEG with EXIF APP1 orientation 6 (1200x800).
    let mut exif_tiff = b"II*\0".to_vec();
    exif_tiff.extend_from_slice(&8u32.to_le_bytes());
    exif_tiff.extend_from_slice(&1u16.to_le_bytes());
    exif_tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    exif_tiff.extend_from_slice(&3u16.to_le_bytes());
    exif_tiff.extend_from_slice(&1u32.to_le_bytes());
    exif_tiff.extend_from_slice(&6u16.to_le_bytes());
    exif_tiff.extend_from_slice(&0u16.to_le_bytes());
    exif_tiff.extend_from_slice(&0u32.to_le_bytes());
    let mut jpg = vec![0xff, 0xd8, 0xff, 0xe1];
    let exif_seg_len = (2 + 6 + exif_tiff.len()) as u16;
    jpg.extend_from_slice(&exif_seg_len.to_be_bytes());
    jpg.extend_from_slice(b"Exif\0\0");
    jpg.extend_from_slice(&exif_tiff);
    jpg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
    jpg.extend_from_slice(&800u16.to_be_bytes());
    jpg.extend_from_slice(&1200u16.to_be_bytes());
    jpg.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xff, 0xd9]);
    let jpg_path = dir.path().join("photo.jpg");
    fs::write(&jpg_path, &jpg).unwrap();

    // 6. Valid 0.5s 16 kHz mono 16-bit WAV (both pure-Rust and ffprobe agree).
    let sr: u32 = 16_000;
    let data_bytes: u32 = sr; // 8000 samples * 2 bytes = 16000 bytes = 0.5s
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    let wav_path = dir.path().join("voice.wav");
    fs::write(&wav_path, &wav).unwrap();

    // 7. FLAC STREAMINFO header (44.1 kHz stereo 24-bit, 2.0s).
    let mut flac = b"fLaC".to_vec();
    flac.push(0x80);
    flac.extend_from_slice(&[0x00, 0x00, 34]);
    let mut streaminfo = [0u8; 34];
    let packed = ((44_100u64 & 0x000f_ffff) << 44)
        | ((1u64 & 0x07) << 41)
        | ((23u64 & 0x1f) << 36)
        | (88_200u64 & 0x000f_ffff_ffff);
    streaminfo[10..18].copy_from_slice(&packed.to_be_bytes());
    flac.extend_from_slice(&streaminfo);
    let flac_path = dir.path().join("track.flac");
    fs::write(&flac_path, &flac).unwrap();

    // 8. Ogg Opus header (48 kHz, stereo).
    let mut opus_payload = vec![0u8; 19];
    opus_payload[0..8].copy_from_slice(b"OpusHead");
    opus_payload[8] = 1;
    opus_payload[9] = 2;
    let mut opus = vec![0u8; 28 + opus_payload.len()];
    opus[0..4].copy_from_slice(b"OggS");
    opus[5] = 0x02;
    opus[26] = 1;
    opus[27] = opus_payload.len() as u8;
    opus[28..].copy_from_slice(&opus_payload);
    let opus_path = dir.path().join("note.opus");
    fs::write(&opus_path, &opus).unwrap();

    // 9. MP3 with ID3v2 tag + 2 valid 192 kbps 44.1 kHz stereo frames.
    let mut mp3 = Vec::new();
    mp3.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x08");
    mp3.extend_from_slice(&[0u8; 8]);
    let frame_len = (144 * 192_000) / 44_100;
    for _ in 0..2 {
        mp3.extend_from_slice(&[0xff, 0xfb, 0xb0, 0x00]);
        mp3.resize(mp3.len() + frame_len - 4, 0);
    }
    let mp3_path = dir.path().join("clip.mp3");
    fs::write(&mp3_path, &mp3).unwrap();

    // 10. Pure-Rust PDF 1.7 with 2 pages (and /Type /Pages decoy).
    let pdf_path = dir.path().join("deck.pdf");
    fs::write(
        &pdf_path,
        b"%PDF-1.7\n\
          1 0 obj << /Type /Pages /Count 2 >> endobj\n\
          2 0 obj << /Type /Page /Parent 1 0 R >> endobj\n\
          3 0 obj << /Type /Page /Parent 1 0 R >> endobj\n\
          %%EOF\n",
    )
    .unwrap();

    let out = Command::new(bin)
        .args(["info", "--json"])
        .args([
            &tiff_path, &ico_path, &qoi_path, &svg_path, &jpg_path, &wav_path, &flac_path,
            &opus_path, &mp3_path, &pdf_path,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 10, "stdout:\n{stdout}");

    let parse_obj = |line: &str| -> Vec<(String, convto::data::Value)> {
        match convto::data::parse_json(line).unwrap() {
            convto::data::Value::Object(entries) => entries,
            other => panic!("expected object, got {other:?}"),
        }
    };
    let field = |entries: &[(String, convto::data::Value)], key: &str| -> convto::data::Value {
        entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing key '{key}' in {entries:?}"))
    };

    let r_tiff = parse_obj(lines[0]);
    assert_eq!(field(&r_tiff, "width"), convto::data::Value::Int(1600));
    assert_eq!(field(&r_tiff, "height"), convto::data::Value::Int(900));

    let r_ico = parse_obj(lines[1]);
    assert_eq!(field(&r_ico, "width"), convto::data::Value::Int(256));
    assert_eq!(field(&r_ico, "height"), convto::data::Value::Int(256));

    let r_qoi = parse_obj(lines[2]);
    assert_eq!(field(&r_qoi, "width"), convto::data::Value::Int(512));
    assert_eq!(field(&r_qoi, "height"), convto::data::Value::Int(256));

    let r_svg = parse_obj(lines[3]);
    assert_eq!(field(&r_svg, "width"), convto::data::Value::Int(800));
    assert_eq!(field(&r_svg, "height"), convto::data::Value::Int(600));

    let r_jpg = parse_obj(lines[4]);
    assert_eq!(field(&r_jpg, "width"), convto::data::Value::Int(1200));
    assert_eq!(field(&r_jpg, "height"), convto::data::Value::Int(800));
    assert_eq!(field(&r_jpg, "has_exif"), convto::data::Value::Bool(true));
    assert_eq!(
        field(&r_jpg, "exif_orientation"),
        convto::data::Value::Int(6)
    );

    let r_wav = parse_obj(lines[5]);
    assert_eq!(
        field(&r_wav, "sample_rate"),
        convto::data::Value::Int(16_000)
    );
    assert_eq!(field(&r_wav, "channels"), convto::data::Value::Int(1));
    assert_eq!(
        field(&r_wav, "bits_per_sample"),
        convto::data::Value::Int(16)
    );
    assert_eq!(field(&r_wav, "has_audio"), convto::data::Value::Bool(true));
    // Pure-Rust PCM stream bitrate is 256000; ffprobe container bitrate adds the 44-byte header.
    assert!(
        matches!(
            field(&r_wav, "bit_rate"),
            convto::data::Value::Int(br) if (256_000..=257_500).contains(&br)
        ),
        "unexpected wav bit_rate: {:?}",
        field(&r_wav, "bit_rate")
    );

    let r_flac = parse_obj(lines[6]);
    assert_eq!(
        field(&r_flac, "sample_rate"),
        convto::data::Value::Int(44_100)
    );
    assert_eq!(field(&r_flac, "channels"), convto::data::Value::Int(2));
    assert_eq!(
        field(&r_flac, "bits_per_sample"),
        convto::data::Value::Int(24)
    );

    let r_opus = parse_obj(lines[7]);
    assert_eq!(
        field(&r_opus, "sample_rate"),
        convto::data::Value::Int(48_000)
    );
    assert_eq!(field(&r_opus, "channels"), convto::data::Value::Int(2));

    let r_mp3 = parse_obj(lines[8]);
    assert_eq!(
        field(&r_mp3, "sample_rate"),
        convto::data::Value::Int(44_100)
    );
    assert_eq!(field(&r_mp3, "channels"), convto::data::Value::Int(2));
    assert!(
        matches!(
            field(&r_mp3, "bit_rate"),
            convto::data::Value::Int(br) if (190_000..=196_000).contains(&br)
        ),
        "unexpected mp3 bit_rate: {:?}",
        field(&r_mp3, "bit_rate")
    );

    let r_pdf = parse_obj(lines[9]);
    assert_eq!(
        field(&r_pdf, "pdf_version"),
        convto::data::Value::Str("1.7".into())
    );
    assert_eq!(field(&r_pdf, "pdf_pages"), convto::data::Value::Int(2));

    // Human output also prints EXIF, audio spec, and PDF lines cleanly.
    let human = Command::new(bin)
        .arg("info")
        .args([&jpg_path, &wav_path, &pdf_path])
        .output()
        .unwrap();
    assert!(human.status.success());
    let human_text = String::from_utf8(human.stdout).unwrap();
    assert!(
        human_text.contains("orientation 6"),
        "human output missing EXIF:\n{human_text}"
    );
    assert!(
        human_text.contains("16000 Hz, mono, 16-bit"),
        "human output missing audio spec:\n{human_text}"
    );
    assert!(
        human_text.contains("v1.7 (2 pages)"),
        "human output missing PDF info:\n{human_text}"
    );
}

#[test]
fn cli_walk_exclude_nested_out_dir_summary_manifest_and_man() {
    let dir = TempWorkDir::new("cli_walk_manifest_man");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Nested `--out-dir` non-re-ingestion regression test (`convto to -r`).
    let assets = dir.path().join("assets");
    let sub = assets.join("sub");
    let nested_out = assets.join("out");
    let build_dir = assets.join("build");
    let cache_dir = sub.join("cache");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&build_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();

    fs::write(assets.join("one.json"), "{\"id\":1,\"name\":\"alpha\"}\n").unwrap();
    fs::write(sub.join("two.json"), "{\"id\":2,\"name\":\"beta\"}\n").unwrap();
    fs::write(assets.join("draft.tmp.json"), "{\"skip\":true}\n").unwrap();
    fs::write(build_dir.join("gen.json"), "{\"skip\":true}\n").unwrap();
    fs::write(cache_dir.join("cached.json"), "{\"skip\":true}\n").unwrap();

    // First run writes YAML outputs into `assets/out` (nested inside `assets`).
    let run1 = Command::new(bin)
        .args([
            "to",
            "-r",
            "--exclude",
            "*.tmp.json",
            "--exclude=build/**",
            "--exclude=**/cache/**",
            "--summary",
            "--out-dir",
        ])
        .arg(&nested_out)
        .arg("yaml")
        .arg(&assets)
        .output()
        .unwrap();
    assert!(
        run1.status.success(),
        "run1 stderr: {}",
        String::from_utf8_lossy(&run1.stderr)
    );
    let run1_stdout = String::from_utf8(run1.stdout).unwrap();
    assert!(
        run1_stdout.contains("Summary (convert):"),
        "expected human summary:\n{run1_stdout}"
    );
    assert!(
        run1_stdout.contains("2 files (2 converted)"),
        "expected 2 files converted:\n{run1_stdout}"
    );
    assert!(nested_out.join("one.yaml").exists());
    assert!(nested_out.join("sub").join("two.yaml").exists());
    assert!(!nested_out.join("draft.tmp.yaml").exists());
    assert!(!nested_out.join("build").exists());
    assert!(!nested_out.join("sub").join("cache").exists());

    // Second run converts `assets` -> `toml` into the SAME nested `assets/out` with a manifest
    // also inside `assets`. Because `assets/out` contains `.yaml` files (valid TOML inputs) and
    // `assets/manifest.json` will be written inside `assets`, neither must ever be re-ingested!
    let manifest_path = assets.join("manifest.json");
    let run2 = Command::new(bin)
        .args([
            "to",
            "-r",
            "--exclude=*.tmp.json",
            "--exclude=build/**",
            "--exclude=**/cache/**",
            "--json",
            "--summary",
            "--manifest",
        ])
        .arg(&manifest_path)
        .arg("--out-dir")
        .arg(&nested_out)
        .arg("toml")
        .arg(&assets)
        .output()
        .unwrap();
    assert!(
        run2.status.success(),
        "run2 stderr: {}",
        String::from_utf8_lossy(&run2.stderr)
    );
    assert!(
        !nested_out.join("out").exists(),
        "nested --out-dir must never be re-ingested"
    );
    assert!(nested_out.join("one.toml").exists());
    assert!(nested_out.join("sub").join("two.toml").exists());

    // Verify `--json --summary` emits valid NDJSON ending with a summary record.
    let run2_stdout = String::from_utf8(run2.stdout).unwrap();
    let ndjson_lines: Vec<&str> = run2_stdout.lines().collect();
    assert_eq!(
        ndjson_lines.len(),
        3,
        "expected 2 records + 1 summary:\n{run2_stdout}"
    );
    let summary_obj = match convto::data::parse_json(ndjson_lines[2]).unwrap() {
        convto::data::Value::Object(entries) => entries,
        other => panic!("expected summary object, got {other:?}"),
    };
    assert!(summary_obj
        .iter()
        .any(|(k, v)| k == "status" && *v == convto::data::Value::Str("summary".into())));
    assert!(summary_obj
        .iter()
        .any(|(k, v)| k == "total" && *v == convto::data::Value::Int(2)));
    assert!(summary_obj
        .iter()
        .any(|(k, v)| k == "succeeded" && *v == convto::data::Value::Int(2)));

    // Run a third time with `--overwrite` while `manifest.json` ALREADY exists inside `assets`
    // to prove both atomic manifest overwrite and nested manifest exclusion.
    let run3 = Command::new(bin)
        .args([
            "to",
            "-r",
            "--overwrite",
            "--exclude=*.tmp.json",
            "--exclude=build/**",
            "--exclude=**/cache/**",
            "--manifest",
        ])
        .arg(&manifest_path)
        .arg("--out-dir")
        .arg(&nested_out)
        .arg("toml")
        .arg(&assets)
        .output()
        .unwrap();
    assert!(
        run3.status.success(),
        "run3 stderr: {}",
        String::from_utf8_lossy(&run3.stderr)
    );
    assert!(
        !nested_out.join("manifest.toml").exists(),
        "nested --manifest file must not be ingested as input"
    );

    // Verify manifest JSON structure and entries deterministically.
    let manifest_text = fs::read_to_string(&manifest_path).unwrap();
    let manifest_val = convto::data::parse_json(&manifest_text).unwrap();
    let convto::data::Value::Object(top) = manifest_val else {
        panic!("expected manifest object");
    };
    assert!(top
        .iter()
        .any(|(k, v)| k == "version" && *v == convto::data::Value::Int(1)));
    assert!(top
        .iter()
        .any(|(k, v)| k == "operation" && *v == convto::data::Value::Str("convert".into())));
    let entries_val = top
        .iter()
        .find(|(k, _)| k == "entries")
        .map(|(_, v)| v)
        .unwrap();
    let convto::data::Value::Array(entries) = entries_val else {
        panic!("expected entries array");
    };
    assert_eq!(entries.len(), 2, "manifest:\n{manifest_text}");
    for entry in entries {
        let convto::data::Value::Object(fields) = entry else {
            panic!("expected entry object");
        };
        assert!(fields
            .iter()
            .any(|(k, v)| k == "status" && *v == convto::data::Value::Str("converted".into())));
        assert!(fields
            .iter()
            .any(|(k, v)| k == "source_format" && *v == convto::data::Value::Str("json".into())));
        assert!(fields
            .iter()
            .any(|(k, v)| k == "target_format" && *v == convto::data::Value::Str("toml".into())));
        assert!(fields
            .iter()
            .any(|(k, v)| k == "error" && *v == convto::data::Value::Null));
        assert!(
            fields
                .iter()
                .any(|(k, v)| k == "input_bytes"
                    && matches!(v, convto::data::Value::Int(n) if *n > 0))
        );
        assert!(fields.iter().any(
            |(k, v)| k == "output_bytes" && matches!(v, convto::data::Value::Int(n) if *n > 0)
        ));
    }

    // 2. Nested `--out-dir` skip on `convto shrink -r --dry-run` + `--manifest`.
    let imgs = dir.path().join("imgs");
    let imgs_out = imgs.join("shrunk");
    fs::create_dir_all(&imgs_out).unwrap();
    let tiny_png = b"\x89PNG\r\n\x1a\n1234567890";
    fs::write(imgs.join("hero.png"), tiny_png).unwrap();
    fs::write(imgs_out.join("hero-shrunk.png"), tiny_png).unwrap();
    let shrink_manifest = dir.path().join("shrink_manifest.json");
    let shrink_dry = Command::new(bin)
        .args(["shrink", "-r", "--dry-run", "--summary", "--manifest"])
        .arg(&shrink_manifest)
        .arg("--out-dir")
        .arg(&imgs_out)
        .arg(&imgs)
        .output()
        .unwrap();
    assert!(
        shrink_dry.status.success(),
        "shrink dry stderr: {}",
        String::from_utf8_lossy(&shrink_dry.stderr)
    );
    let sm_text = fs::read_to_string(&shrink_manifest).unwrap();
    let convto::data::Value::Object(sm_top) = convto::data::parse_json(&sm_text).unwrap() else {
        panic!("expected shrink manifest object");
    };
    let convto::data::Value::Array(sm_entries) = sm_top
        .iter()
        .find(|(k, _)| k == "entries")
        .map(|(_, v)| v)
        .unwrap()
    else {
        panic!("expected entries array");
    };
    assert_eq!(
        sm_entries.len(),
        1,
        "shrink -r must skip nested --out-dir; got:\n{sm_text}"
    );

    // 3. `convto info -r --exclude` honors recursive glob exclusions cleanly.
    let info_walk = Command::new(bin)
        .args([
            "info",
            "-r",
            "--json",
            "--ext=json",
            "--exclude=*.tmp.json",
            "--exclude=build/**",
            "--exclude=**/cache/**",
            "--exclude=manifest.json",
        ])
        .arg(&assets)
        .output()
        .unwrap();
    assert!(info_walk.status.success());
    let info_stdout = String::from_utf8(info_walk.stdout).unwrap();
    assert_eq!(
        info_stdout.lines().count(),
        2,
        "expected 2 info lines:\n{info_stdout}"
    );

    // 4. `convto man` generates valid Unix roff man(1) page; extra args exit 2.
    let man_out = Command::new(bin).arg("man").output().unwrap();
    assert!(
        man_out.status.success(),
        "man stderr: {}",
        String::from_utf8_lossy(&man_out.stderr)
    );
    let roff = String::from_utf8(man_out.stdout).unwrap();
    assert!(roff.starts_with(".TH CONVTO 1 "));
    assert!(roff.contains(".SH NAME"));
    assert!(roff.contains(".SH SYNOPSIS"));
    assert!(roff.contains(".SH SUBCOMMANDS"));
    assert!(roff.contains(".SH OPTIONS"));
    assert!(roff.contains(".SH SHRINK PROFILES"));
    assert!(roff.contains(".SH EXIT STATUS"));
    assert!(roff.contains("\\-\\-exclude"));
    assert!(roff.contains("\\-\\-summary"));
    assert!(roff.contains("\\-\\-manifest"));
    assert!(!roff.contains('\u{2014}'));

    let bad_man = Command::new(bin).args(["man", "extra"]).output().unwrap();
    assert_eq!(bad_man.status.code(), Some(2));

    // 5. Shell completions expose `man`, `--exclude`, `--summary`, and `--manifest`.
    for (shell, expected) in [
        ("bash", ["man", "--exclude", "--summary", "--manifest"]),
        ("zsh", ["man", "--exclude", "--summary", "--manifest"]),
        ("fish", ["man", "-l exclude", "-l summary", "-l manifest"]),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_jsonl_ndjson_formatting_flags_info_and_powershell_completions() {
    let dir = TempWorkDir::new("cli_jsonl_fmt");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. JSONL / NDJSON <-> JSON / CSV / YAML / TOML conversions via CLI.
    let ndjson_path = dir.path().join("events.ndjson");
    fs::write(
        &ndjson_path,
        "{\"z\":10,\"a\":{\"d\":4,\"b\":2},\"user\":\"alice\"}\n\n{\"z\":20,\"a\":{\"d\":5,\"b\":1},\"user\":\"bob\"}\n",
    )
    .unwrap();

    // NDJSON -> sorted, 4-space indented JSON.
    let to_json = Command::new(bin)
        .args(["--sort-keys", "--indent", "4", "json"])
        .arg(&ndjson_path)
        .output()
        .unwrap();
    assert!(
        to_json.status.success(),
        "ndjson->json stderr: {}",
        String::from_utf8_lossy(&to_json.stderr)
    );
    let json_path = dir.path().join("events.json");
    let json_text = fs::read_to_string(&json_path).unwrap();
    assert!(
        json_text.contains("    {\n        \"a\": {\n            \"b\": 2,"),
        "unexpected 4-space sorted json:\n{json_text}"
    );

    // Same-format reformatting (`--compact --sort-keys`) works without `--force`.
    let compact_dir = dir.path().join("compact_out");
    let reformat = Command::new(bin)
        .args(["--compact", "--sort-keys", "--out-dir"])
        .arg(&compact_dir)
        .arg("json")
        .arg(&json_path)
        .output()
        .unwrap();
    assert!(
        reformat.status.success(),
        "compact reformat stderr: {}",
        String::from_utf8_lossy(&reformat.stderr)
    );
    let compact_text = fs::read_to_string(compact_dir.join("events.json")).unwrap();
    assert_eq!(compact_text.lines().count(), 1);
    assert_eq!(
        compact_text,
        "[{\"a\":{\"b\":2,\"d\":4},\"user\":\"alice\",\"z\":10},{\"a\":{\"b\":1,\"d\":5},\"user\":\"bob\",\"z\":20}]\n"
    );

    // NDJSON -> sorted CSV (headers derived in alphabetical order: a,user,z).
    let to_csv = Command::new(bin)
        .args(["--sort-keys", "csv"])
        .arg(&ndjson_path)
        .output()
        .unwrap();
    assert!(
        to_csv.status.success(),
        "ndjson->csv stderr: {}",
        String::from_utf8_lossy(&to_csv.stderr)
    );
    let csv_text = fs::read_to_string(dir.path().join("events.csv")).unwrap();
    assert!(
        csv_text.starts_with("a,user,z\n"),
        "expected sorted CSV headers:\n{csv_text}"
    );

    // CSV -> JSONL (streams compact records) and NDJSON -> sorted YAML with --indent 4.
    let csv_to_jsonl_dir = dir.path().join("from_csv");
    let csv_to_jsonl = Command::new(bin)
        .args(["--out-dir"])
        .arg(&csv_to_jsonl_dir)
        .args(["jsonl"])
        .arg(dir.path().join("events.csv"))
        .output()
        .unwrap();
    assert!(csv_to_jsonl.status.success());
    let csv_jsonl_text = fs::read_to_string(csv_to_jsonl_dir.join("events.jsonl")).unwrap();
    assert_eq!(csv_jsonl_text.lines().count(), 2);

    let to_yaml = Command::new(bin)
        .args(["--sort-keys", "--indent=4", "yaml"])
        .arg(&ndjson_path)
        .output()
        .unwrap();
    assert!(to_yaml.status.success());
    let yaml_text = fs::read_to_string(dir.path().join("events.yaml")).unwrap();
    assert!(
        yaml_text.contains("a:\n      b: 2\n      d: 4"),
        "{yaml_text}"
    );

    // 2. Malformed JSONL returns exit code 1 with 1-based line-numbered error.
    let bad_jsonl = dir.path().join("broken.jsonl");
    fs::write(&bad_jsonl, "{\"ok\":1}\n\n{not json}\n").unwrap();
    let bad_res = Command::new(bin)
        .args(["json"])
        .arg(&bad_jsonl)
        .output()
        .unwrap();
    assert_eq!(bad_res.status.code(), Some(1));
    let bad_err = String::from_utf8_lossy(&bad_res.stderr);
    assert!(
        bad_err.contains("JSONL line 3:"),
        "expected line-numbered JSONL error, got: {bad_err}"
    );

    // 3. `convto info` pure-Rust JSONL / NDJSON inspection (JSON + human output).
    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .arg(&ndjson_path)
        .arg(&bad_jsonl)
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let info_stdout = String::from_utf8(info_json.stdout).unwrap();
    let info_lines: Vec<&str> = info_stdout.lines().collect();
    assert_eq!(info_lines.len(), 2, "{info_stdout}");

    let rec0 = match convto::data::parse_json(info_lines[0]).unwrap() {
        convto::data::Value::Object(entries) => entries,
        other => panic!("expected info object, got {other:?}"),
    };
    let get = |obj: &[(String, convto::data::Value)], k: &str| {
        obj.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing key '{k}' in {obj:?}"))
    };
    assert_eq!(
        get(&rec0, "detected_format"),
        convto::data::Value::Str("jsonl".into())
    );
    assert_eq!(get(&rec0, "jsonl_records"), convto::data::Value::Int(2));
    assert_eq!(
        get(&rec0, "jsonl_invalid_lines"),
        convto::data::Value::Int(0)
    );
    assert_eq!(
        get(&rec0, "jsonl_types"),
        convto::data::Value::Array(vec![convto::data::Value::Str("object".into())])
    );
    assert_eq!(
        get(&rec0, "jsonl_keys"),
        convto::data::Value::Array(vec![
            convto::data::Value::Str("z".into()),
            convto::data::Value::Str("a".into()),
            convto::data::Value::Str("user".into()),
        ])
    );

    let rec1 = match convto::data::parse_json(info_lines[1]).unwrap() {
        convto::data::Value::Object(entries) => entries,
        other => panic!("expected info object, got {other:?}"),
    };
    assert_eq!(get(&rec1, "jsonl_records"), convto::data::Value::Int(1));
    assert_eq!(
        get(&rec1, "jsonl_invalid_lines"),
        convto::data::Value::Int(1)
    );

    let info_human = Command::new(bin)
        .args(["info"])
        .arg(&ndjson_path)
        .output()
        .unwrap();
    assert!(info_human.status.success());
    let human_out = String::from_utf8(info_human.stdout).unwrap();
    assert!(
        human_out.contains("format:     jsonl (data)"),
        "{human_out}"
    );
    assert!(human_out.contains("records:    2 (object)"), "{human_out}");
    assert!(human_out.contains("keys:       z, a, user"), "{human_out}");

    // 4. Invalid formatting flags and `--compact` + `--indent` conflict exit with code 2.
    for bad_args in [
        vec!["--indent=0", "json", "a.yaml"],
        vec!["--indent=9", "json", "a.yaml"],
        vec!["--compact", "--indent", "4", "json", "a.yaml"],
        vec!["--indent=2", "--compact", "json", "a.yaml"],
        vec!["--compact=true", "json", "a.yaml"],
        vec!["--sort-keys=1", "json", "a.yaml"],
    ] {
        let out = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 5. All 4 shells (bash, zsh, fish, powershell/pwsh) expose jsonl/ndjson and formatting flags.
    for (shell, expected) in [
        (
            "bash",
            ["jsonl", "ndjson", "--compact", "--sort-keys", "--indent"],
        ),
        (
            "zsh",
            ["jsonl", "ndjson", "--compact", "--sort-keys", "--indent"],
        ),
        (
            "fish",
            ["jsonl", "ndjson", "-l compact", "-l sort-keys", "-l indent"],
        ),
        (
            "powershell",
            ["jsonl", "ndjson", "--compact", "--sort-keys", "--indent"],
        ),
        (
            "pwsh",
            ["jsonl", "ndjson", "--compact", "--sort-keys", "--indent"],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(
            comp.status.success(),
            "completions {shell} failed: {}",
            String::from_utf8_lossy(&comp.stderr)
        );
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_semantic_diff_and_container_font_info_probes() {
    let dir = TempWorkDir::new("cli_diff_and_containers");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Cross-format equal diff (YAML vs JSON with different key ordering/formatting) -> exit 0.
    let yaml_a = dir.path().join("cfg.yaml");
    let json_b = dir.path().join("cfg.json");
    fs::write(
        &yaml_a,
        "server:\n  port: 8080\n  host: 127.0.0.1\nitems:\n  - name: alpha\n  - name: beta\n",
    )
    .unwrap();
    fs::write(
        &json_b,
        r#"{"items":[{"name":"alpha"},{"name":"beta"}],"server":{"host":"127.0.0.1","port":8080}}"#,
    )
    .unwrap();

    let eq_text = Command::new(bin)
        .args(["diff"])
        .arg(&yaml_a)
        .arg(&json_b)
        .output()
        .unwrap();
    assert_eq!(
        eq_text.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&eq_text.stderr)
    );
    assert!(
        String::from_utf8_lossy(&eq_text.stdout).starts_with("No differences ("),
        "{}",
        String::from_utf8_lossy(&eq_text.stdout)
    );

    let eq_json = Command::new(bin)
        .args(["diff", "--format=json"])
        .arg(&yaml_a)
        .arg(&json_b)
        .output()
        .unwrap();
    assert_eq!(eq_json.status.code(), Some(0));
    let eq_parsed = convto::data::parse_json(&String::from_utf8(eq_json.stdout).unwrap()).unwrap();
    let convto::data::Value::Object(eq_fields) = eq_parsed else {
        panic!("expected JSON diff object");
    };
    assert!(eq_fields
        .iter()
        .any(|(k, v)| k == "equal" && *v == convto::data::Value::Bool(true)));

    // Also test CSV vs TSV equality -> exit 0.
    let csv_path = dir.path().join("rows.csv");
    let tsv_path = dir.path().join("rows.tsv");
    fs::write(&csv_path, "id,name\n1,Alice\n2,Bob\n").unwrap();
    fs::write(&tsv_path, "id\tname\n1\tAlice\n2\tBob\n").unwrap();
    let csv_tsv = Command::new(bin)
        .args(["diff"])
        .arg(&csv_path)
        .arg(&tsv_path)
        .output()
        .unwrap();
    assert_eq!(csv_tsv.status.code(), Some(0));

    // 2. Cross-format unequal diff (TOML vs JSON with added, removed, changed, type_changed) -> exit 1.
    let toml_a = dir.path().join("a.toml");
    let json_c = dir.path().join("b.json");
    fs::write(
        &toml_a,
        "legacy = true\n\n[server]\nhost = \"localhost\"\nport = 8080\n",
    )
    .unwrap();
    fs::write(
        &json_c,
        r#"{"extra":"new","server":{"host":"0.0.0.0","port":"8080"}}"#,
    )
    .unwrap();

    let neq_text = Command::new(bin)
        .args(["diff"])
        .arg(&toml_a)
        .arg(&json_c)
        .output()
        .unwrap();
    assert_eq!(neq_text.status.code(), Some(1));
    let neq_stdout = String::from_utf8(neq_text.stdout).unwrap();
    assert!(neq_stdout.contains("+ $.extra"), "{neq_stdout}");
    assert!(neq_stdout.contains("- $.legacy"), "{neq_stdout}");
    assert!(neq_stdout.contains("~ $.server.host"), "{neq_stdout}");
    assert!(neq_stdout.contains("! $.server.port"), "{neq_stdout}");

    // `--format json --max-changes 2` caps changes array while reporting total_changes=4.
    let neq_capped = Command::new(bin)
        .args(["diff", "--format", "json", "--max-changes", "2"])
        .arg(&toml_a)
        .arg(&json_c)
        .output()
        .unwrap();
    assert_eq!(neq_capped.status.code(), Some(1));
    let convto::data::Value::Object(cap_obj) =
        convto::data::parse_json(&String::from_utf8(neq_capped.stdout).unwrap()).unwrap()
    else {
        panic!("expected JSON diff object");
    };
    let get = |obj: &[(String, convto::data::Value)], k: &str| {
        obj.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing key '{k}' in {obj:?}"))
    };
    assert_eq!(get(&cap_obj, "equal"), convto::data::Value::Bool(false));
    assert_eq!(get(&cap_obj, "total_changes"), convto::data::Value::Int(4));
    assert_eq!(get(&cap_obj, "truncated"), convto::data::Value::Bool(true));
    let convto::data::Value::Array(cap_changes) = get(&cap_obj, "changes") else {
        panic!("expected changes array");
    };
    assert_eq!(cap_changes.len(), 2);

    // 3. Usage, parse, and non-data file errors exit with code 2.
    let bad_json = dir.path().join("broken.json");
    fs::write(&bad_json, "{not json").unwrap();
    let png_path = dir.path().join("img.png");
    fs::write(&png_path, b"\x89PNG\r\n\x1a\n").unwrap();
    for bad_args in [
        vec!["diff".to_string()],
        vec!["diff".to_string(), yaml_a.display().to_string()],
        vec![
            "diff".to_string(),
            "--format=xml".to_string(),
            yaml_a.display().to_string(),
            json_b.display().to_string(),
        ],
        vec![
            "diff".to_string(),
            "--max-changes=0".to_string(),
            yaml_a.display().to_string(),
            json_b.display().to_string(),
        ],
        vec![
            "diff".to_string(),
            "--json".to_string(),
            "--format=text".to_string(),
            yaml_a.display().to_string(),
            json_b.display().to_string(),
        ],
        vec![
            "diff".to_string(),
            bad_json.display().to_string(),
            json_b.display().to_string(),
        ],
        vec![
            "diff".to_string(),
            png_path.display().to_string(),
            json_b.display().to_string(),
        ],
        vec![
            "diff".to_string(),
            dir.path().join("missing.json").display().to_string(),
            json_b.display().to_string(),
        ],
    ] {
        let out = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, got {:?}, stderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 4. Pure-Rust `convto info` container, archive, MP4, and font probes (JSON + human).
    // Build minimal valid ZIP with 1 entry (500 compressed / 2000 uncompressed).
    let zip_path = dir.path().join("bundle.zip");
    let mut zip_bytes = Vec::new();
    let entry_name = b"hello.txt";
    zip_bytes.extend_from_slice(b"PK\x03\x04");
    zip_bytes.extend_from_slice(&[20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    zip_bytes.extend_from_slice(&500u32.to_le_bytes());
    zip_bytes.extend_from_slice(&2000u32.to_le_bytes());
    zip_bytes.extend_from_slice(&(entry_name.len() as u16).to_le_bytes());
    zip_bytes.extend_from_slice(&0u16.to_le_bytes());
    zip_bytes.extend_from_slice(entry_name);
    zip_bytes.resize(zip_bytes.len() + 500, 0xab);
    let cd_off = zip_bytes.len() as u32;
    let mut cd = Vec::new();
    cd.extend_from_slice(b"PK\x01\x02");
    cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    cd.extend_from_slice(&500u32.to_le_bytes());
    cd.extend_from_slice(&2000u32.to_le_bytes());
    cd.extend_from_slice(&(entry_name.len() as u16).to_le_bytes());
    cd.extend_from_slice(&[0u8; 16]);
    cd.extend_from_slice(entry_name);
    let cd_size = cd.len() as u32;
    zip_bytes.extend_from_slice(&cd);
    zip_bytes.extend_from_slice(b"PK\x05\x06");
    zip_bytes.extend_from_slice(&0u32.to_le_bytes());
    zip_bytes.extend_from_slice(&1u16.to_le_bytes());
    zip_bytes.extend_from_slice(&1u16.to_le_bytes());
    zip_bytes.extend_from_slice(&cd_size.to_le_bytes());
    zip_bytes.extend_from_slice(&cd_off.to_le_bytes());
    zip_bytes.extend_from_slice(&0u16.to_le_bytes());
    fs::write(&zip_path, &zip_bytes).unwrap();

    // Minimal GZIP with FNAME="notes.txt", mtime=1700000000, ISIZE=4096.
    let gz_path = dir.path().join("notes.txt.gz");
    let mut gz_bytes = vec![0x1f, 0x8b, 0x08, 0x08];
    gz_bytes.extend_from_slice(&1_700_000_000u32.to_le_bytes());
    gz_bytes.extend_from_slice(&[0, 3]);
    gz_bytes.extend_from_slice(b"notes.txt\0");
    gz_bytes.extend_from_slice(&[0x03, 0x00, 0, 0, 0, 0]);
    gz_bytes.extend_from_slice(&4096u32.to_le_bytes());
    fs::write(&gz_path, &gz_bytes).unwrap();

    // Minimal MP4 with 8 KiB leading `mdat` before `moov` (1280x720, 3.0s, timescale 1000).
    let mp4_path = dir.path().join("demo.mp4");
    let wrap_box = |kind: &[u8; 4], payload: &[u8]| {
        let mut b = Vec::with_capacity(8 + payload.len());
        b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        b.extend_from_slice(kind);
        b.extend_from_slice(payload);
        b
    };
    let mut mp4_bytes = Vec::new();
    mp4_bytes.extend_from_slice(&wrap_box(b"ftyp", b"isom\x00\x00\x00\x00isom"));
    mp4_bytes.extend_from_slice(&wrap_box(b"mdat", &vec![0u8; 8192]));
    let mut mvhd = vec![0u8; 20];
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[16..20].copy_from_slice(&3000u32.to_be_bytes());
    let mut tkhd = vec![0u8; 84];
    tkhd[76..80].copy_from_slice(&(1280u32 << 16).to_be_bytes());
    tkhd[80..84].copy_from_slice(&(720u32 << 16).to_be_bytes());
    let mut moov = Vec::new();
    moov.extend_from_slice(&wrap_box(b"mvhd", &mvhd));
    moov.extend_from_slice(&wrap_box(b"trak", &wrap_box(b"tkhd", &tkhd)));
    mp4_bytes.extend_from_slice(&wrap_box(b"moov", &moov));
    fs::write(&mp4_path, &mp4_bytes).unwrap();

    // Minimal WOFF2 font with 14 tables.
    let font_path = dir.path().join("inter.woff2");
    let mut woff2 = vec![0u8; 48];
    woff2[0..4].copy_from_slice(b"wOF2");
    woff2[4..8].copy_from_slice(b"\x00\x01\x00\x00");
    woff2[8..12].copy_from_slice(&48u32.to_be_bytes());
    woff2[12..14].copy_from_slice(&14u16.to_be_bytes());
    fs::write(&font_path, &woff2).unwrap();

    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .args([&zip_path, &gz_path, &mp4_path, &font_path])
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let info_stdout = String::from_utf8(info_json.stdout).unwrap();
    let lines: Vec<&str> = info_stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{info_stdout}");

    let parse_obj = |line: &str| match convto::data::parse_json(line).unwrap() {
        convto::data::Value::Object(entries) => entries,
        other => panic!("expected JSON object, got {other:?}"),
    };

    let r_zip = parse_obj(lines[0]);
    assert_eq!(get(&r_zip, "zip_entries"), convto::data::Value::Int(1));
    assert_eq!(
        get(&r_zip, "zip_compressed_bytes"),
        convto::data::Value::Int(500)
    );
    assert_eq!(
        get(&r_zip, "zip_uncompressed_bytes"),
        convto::data::Value::Int(2000)
    );
    assert_eq!(
        get(&r_zip, "zip_compression_ratio"),
        convto::data::Value::Float(0.25)
    );

    let r_gz = parse_obj(lines[1]);
    assert_eq!(get(&r_gz, "gzip_flags"), convto::data::Value::Int(8));
    assert_eq!(
        get(&r_gz, "gzip_filename"),
        convto::data::Value::Str("notes.txt".into())
    );
    assert_eq!(
        get(&r_gz, "gzip_mtime"),
        convto::data::Value::Int(1_700_000_000)
    );
    assert_eq!(
        get(&r_gz, "gzip_uncompressed_size_mod32"),
        convto::data::Value::Int(4096)
    );

    let r_mp4 = parse_obj(lines[2]);
    assert_eq!(get(&r_mp4, "timescale"), convto::data::Value::Int(1000));
    assert_eq!(
        get(&r_mp4, "duration_secs"),
        convto::data::Value::Float(3.0)
    );
    assert_eq!(get(&r_mp4, "width"), convto::data::Value::Int(1280));
    assert_eq!(get(&r_mp4, "height"), convto::data::Value::Int(720));

    let r_font = parse_obj(lines[3]);
    assert_eq!(
        get(&r_font, "font_format"),
        convto::data::Value::Str("woff2".into())
    );
    assert_eq!(get(&r_font, "font_tables"), convto::data::Value::Int(14));

    let info_human = Command::new(bin)
        .args(["info"])
        .args([&zip_path, &gz_path, &mp4_path, &font_path])
        .output()
        .unwrap();
    assert!(info_human.status.success());
    let human = String::from_utf8(info_human.stdout).unwrap();
    assert!(human.contains("zip:        1 entry"), "{human}");
    assert!(human.contains("gzip:       name=notes.txt"), "{human}");
    assert!(human.contains("timescale:  1000"), "{human}");
    assert!(human.contains("dimensions: 1280x720"), "{human}");
    assert!(human.contains("font:       woff2 (14 tables)"), "{human}");

    // 5. All 4 shells expose `diff`, `--format`, and `--max-changes`.
    for (shell, expected) in [
        ("bash", ["diff", "--format", "--max-changes"]),
        ("zsh", ["diff", "--format", "--max-changes"]),
        ("fish", ["diff", "-l format", "-l max-changes"]),
        ("powershell", ["diff", "--format", "--max-changes"]),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_ini_format_info_diff_and_query_across_all_data_formats() {
    let dir = TempWorkDir::new("cli_ini_query");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. INI <-> JSON/YAML/TOML conversion + `convto diff` + `convto info` on `.ini`.
    let ini_path = dir.path().join("settings.ini");
    fs::write(
        &ini_path,
        "; app settings\napp = convto\n\n[server]\nhost = 127.0.0.1\nport = 8080\n\n[server.tls]\nenabled = true\n",
    )
    .unwrap();

    let ini_to_json = Command::new(bin)
        .args(["--sort-keys", "json"])
        .arg(&ini_path)
        .output()
        .unwrap();
    assert!(
        ini_to_json.status.success(),
        "ini->json stderr: {}",
        String::from_utf8_lossy(&ini_to_json.stderr)
    );
    let json_path = dir.path().join("settings.json");
    assert!(json_path.exists());

    // Cross-format semantic diff between INI and converted JSON -> exit 0!
    let diff_eq = Command::new(bin)
        .args(["diff"])
        .arg(&ini_path)
        .arg(&json_path)
        .output()
        .unwrap();
    assert_eq!(diff_eq.status.code(), Some(0));

    // `convto info` on `.ini` reports section count, key count, and section names.
    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .arg(&ini_path)
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let convto::data::Value::Object(info_obj) =
        convto::data::parse_json(&String::from_utf8(info_json.stdout).unwrap()).unwrap()
    else {
        panic!("expected info JSON object");
    };
    let get = |obj: &[(String, convto::data::Value)], k: &str| {
        obj.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing key '{k}' in {obj:?}"))
    };
    assert_eq!(
        get(&info_obj, "detected_format"),
        convto::data::Value::Str("ini".into())
    );
    assert_eq!(get(&info_obj, "ini_sections"), convto::data::Value::Int(2));
    assert_eq!(get(&info_obj, "ini_keys"), convto::data::Value::Int(4));
    assert_eq!(
        get(&info_obj, "ini_section_names"),
        convto::data::Value::Array(vec![
            convto::data::Value::Str("server".into()),
            convto::data::Value::Str("server.tls".into()),
        ])
    );

    let info_human = Command::new(bin)
        .args(["info"])
        .arg(&ini_path)
        .output()
        .unwrap();
    assert!(info_human.status.success());
    let human = String::from_utf8(info_human.stdout).unwrap();
    assert!(human.contains("format:     ini (data)"), "{human}");
    assert!(human.contains("ini:        2 sections, 4 keys"), "{human}");
    assert!(human.contains("sections:   server, server.tls"), "{human}");

    // 2. `convto query` across ALL 7 structured data formats!
    // 2a. TOML: query the repo's real Cargo.toml with `-r` raw flag!
    let cargo_toml = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let q_toml = Command::new(bin)
        .args(["query", "-r", "package.version"])
        .arg(&cargo_toml)
        .output()
        .unwrap();
    assert_eq!(q_toml.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(q_toml.stdout).unwrap().trim(),
        env!("CARGO_PKG_VERSION")
    );

    // 2b. INI: query nested section with `--format yaml --sort-keys`.
    let q_ini = Command::new(bin)
        .args(["query", "--format", "yaml", "--sort-keys", "server"])
        .arg(&ini_path)
        .output()
        .unwrap();
    assert_eq!(q_ini.status.code(), Some(0));
    let q_ini_out = String::from_utf8(q_ini.stdout).unwrap();
    assert!(q_ini_out.contains("host: 127.0.0.1"), "{q_ini_out}");
    assert!(q_ini_out.contains("port: 8080"), "{q_ini_out}");

    // 2c. JSON: wildcard projection with `-r`, quoted key, and `--compact --sort-keys`.
    let data_json = dir.path().join("data.json");
    fs::write(
        &data_json,
        r#"{"weird.key": 42, "items": [{"id": 1, "name": "alice"}, {"id": 2, "name": "bob"}]}"#,
    )
    .unwrap();

    let q_wc = Command::new(bin)
        .args(["query", "-r", "items[*].name"])
        .arg(&data_json)
        .output()
        .unwrap();
    assert_eq!(q_wc.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_wc.stdout).unwrap(), "alice\nbob\n");

    let q_quoted = Command::new(bin)
        .args(["query", "-r", r#"$["weird.key"]"#])
        .arg(&data_json)
        .output()
        .unwrap();
    assert_eq!(q_quoted.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_quoted.stdout).unwrap(), "42\n");

    let q_jsonl = Command::new(bin)
        .args(["query", "--format=jsonl", "--sort-keys", "items"])
        .arg(&data_json)
        .output()
        .unwrap();
    assert_eq!(q_jsonl.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(q_jsonl.stdout).unwrap(),
        "{\"id\":1,\"name\":\"alice\"}\n{\"id\":2,\"name\":\"bob\"}\n"
    );

    // 2d. JSONL: negative index `[-1].user`.
    let jsonl_path = dir.path().join("events.jsonl");
    fs::write(&jsonl_path, "{\"user\":\"first\"}\n{\"user\":\"last\"}\n").unwrap();
    let q_neg = Command::new(bin)
        .args(["query", "--raw", "$[-1].user"])
        .arg(&jsonl_path)
        .output()
        .unwrap();
    assert_eq!(q_neg.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_neg.stdout).unwrap(), "last\n");

    // 2e. YAML, CSV, and TSV queries.
    let yaml_path = dir.path().join("cfg.yaml");
    fs::write(&yaml_path, "env: prod\nports:\n  - 80\n  - 443\n").unwrap();
    let q_yaml = Command::new(bin)
        .args(["query", "-r", "ports[1]"])
        .arg(&yaml_path)
        .output()
        .unwrap();
    assert_eq!(q_yaml.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_yaml.stdout).unwrap(), "443\n");

    let csv_path = dir.path().join("users.csv");
    fs::write(&csv_path, "id,name\n1,Alice\n2,Bob\n").unwrap();
    let q_csv = Command::new(bin)
        .args(["query", "-r", "$[*].name"])
        .arg(&csv_path)
        .output()
        .unwrap();
    assert_eq!(q_csv.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_csv.stdout).unwrap(), "Alice\nBob\n");

    let tsv_path = dir.path().join("users.tsv");
    fs::write(&tsv_path, "id\tname\n1\tAlice\n2\tBob\n").unwrap();
    let q_tsv = Command::new(bin)
        .args(["query", "-r", "$[0].name"])
        .arg(&tsv_path)
        .output()
        .unwrap();
    assert_eq!(q_tsv.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_tsv.stdout).unwrap(), "Alice\n");

    // 3. Exit codes: 1 on missing path, 2 on invalid syntax / bad flags / non-data file.
    let q_missing = Command::new(bin)
        .args(["query", "server.nonexistent"])
        .arg(&ini_path)
        .output()
        .unwrap();
    assert_eq!(q_missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&q_missing.stderr).contains("path not found"));

    let png_path = dir.path().join("img.png");
    fs::write(&png_path, b"\x89PNG\r\n\x1a\n").unwrap();
    for bad in [
        vec![
            "query".to_string(),
            "items[".to_string(),
            data_json.display().to_string(),
        ],
        vec![
            "query".to_string(),
            "--format=png".to_string(),
            "items".to_string(),
            data_json.display().to_string(),
        ],
        vec![
            "query".to_string(),
            "-r".to_string(),
            "--format=json".to_string(),
            "items".to_string(),
            data_json.display().to_string(),
        ],
        vec![
            "query".to_string(),
            "a".to_string(),
            png_path.display().to_string(),
        ],
        vec![
            "query".to_string(),
            "a".to_string(),
            dir.path().join("nope.json").display().to_string(),
        ],
    ] {
        let out = Command::new(bin).args(&bad).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {bad:?}, got {:?}, stderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 4. All 4 shells expose `query`, `ini`, and `--raw`.
    for (shell, expected) in [
        ("bash", ["query", "ini", "--raw"]),
        ("zsh", ["query", "ini", "--raw"]),
        ("fish", ["query", "ini", "-l raw"]),
        ("powershell", ["query", "ini", "--raw"]),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_dotenv_xml_and_validate_end_to_end() {
    let dir = TempWorkDir::new("dotenv-xml-validate");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Cross-format conversions: .env / .env.local <-> json <-> yaml <-> toml <-> xml.
    let env_file = dir.path().join(".env");
    fs::write(
        &env_file,
        "# service config\r\nexport DATABASE_URL=postgres://localhost/app\r\nAPP_NAME=\"convto cli\"\r\nNOTE='raw\\path'\r\n",
    )
    .unwrap();
    let env_local = dir.path().join(".env.local");
    fs::write(&env_local, "MODE=local\nPORT=3000\n").unwrap();

    let to_json = Command::new(bin)
        .args(["--sort-keys", "json"])
        .arg(&env_file)
        .output()
        .unwrap();
    assert!(
        to_json.status.success(),
        "env->json failed: {}",
        String::from_utf8_lossy(&to_json.stderr)
    );
    let env_json = dir.path().join(".env.json");
    assert!(env_json.exists());
    let env_json_val = parse_json(&fs::read_to_string(&env_json).unwrap()).unwrap();
    assert_eq!(
        env_json_val,
        parse_json(
            r#"{"APP_NAME":"convto cli","DATABASE_URL":"postgres://localhost/app","NOTE":"raw\\path"}"#
        )
        .unwrap()
    );

    // .env.local preserves its variant stem -> .env.local.json.
    let local_to_json = Command::new(bin)
        .arg("json")
        .arg(&env_local)
        .output()
        .unwrap();
    assert!(local_to_json.status.success());
    assert!(dir.path().join(".env.local.json").exists());

    // Chain: .env.json -> yaml -> toml -> xml -> json.
    let env_yaml = dir.path().join(".env.yaml");
    assert!(Command::new(bin)
        .args(["yaml"])
        .arg(&env_json)
        .output()
        .unwrap()
        .status
        .success());
    assert!(env_yaml.exists());
    let env_toml = dir.path().join(".env.toml");
    assert!(Command::new(bin)
        .args(["toml"])
        .arg(&env_yaml)
        .output()
        .unwrap()
        .status
        .success());
    assert!(env_toml.exists());
    let env_xml = dir.path().join(".env.xml");
    assert!(Command::new(bin)
        .args(["--sort-keys", "xml"])
        .arg(&env_toml)
        .output()
        .unwrap()
        .status
        .success());
    assert!(env_xml.exists());

    // XML with attributes, CDATA, entities, and repeated siblings roundtrips cleanly.
    let catalog_xml = dir.path().join("catalog.xml");
    fs::write(
        &catalog_xml,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\
         <catalog ver=\"1\">\r\n\
           <book id=\"b1\"><title>A &amp; B</title><raw><![CDATA[<raw>]]></raw></book>\r\n\
           <book id=\"b2\"><title>Second</title></book>\r\n\
         </catalog>\r\n",
    )
    .unwrap();
    assert!(Command::new(bin)
        .args(["json"])
        .arg(&catalog_xml)
        .output()
        .unwrap()
        .status
        .success());
    let catalog_json = dir.path().join("catalog.json");
    assert!(catalog_json.exists());

    // 2. convto info on .env and .xml (JSON + human).
    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .arg(&env_file)
        .arg(&catalog_xml)
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let info_lines: Vec<&str> = std::str::from_utf8(&info_json.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(info_lines.len(), 2);
    assert!(info_lines[0].contains("\"detected_format\":\"env\""));
    assert!(info_lines[0].contains("\"env_keys_count\":3"));
    assert!(info_lines[0].contains("\"env_exports\":1"));
    assert!(info_lines[1].contains("\"detected_format\":\"xml\""));
    assert!(info_lines[1].contains("\"xml_root\":\"catalog\""));
    assert!(info_lines[1].contains("\"xml_elements\":6"));
    assert!(info_lines[1].contains("\"xml_max_depth\":3"));
    assert!(info_lines[1].contains("\"xml_declaration\":true"));

    let info_human = Command::new(bin)
        .arg("info")
        .arg(&env_file)
        .arg(&catalog_xml)
        .output()
        .unwrap();
    assert!(info_human.status.success());
    let human_txt = String::from_utf8(info_human.stdout).unwrap();
    assert!(human_txt.contains("env:        3 keys (1 export)"));
    assert!(human_txt.contains("xml:        <catalog> (6 elements, depth 3, <?xml?>)"));

    // 3. Cross-format diff and query on .env and .xml.
    let diff_env_eq = Command::new(bin)
        .arg("diff")
        .arg(&env_file)
        .arg(&env_json)
        .output()
        .unwrap();
    assert_eq!(diff_env_eq.status.code(), Some(0));

    let diff_xml_eq = Command::new(bin)
        .arg("diff")
        .arg(&catalog_xml)
        .arg(&catalog_json)
        .output()
        .unwrap();
    assert_eq!(diff_xml_eq.status.code(), Some(0));

    let q_env = Command::new(bin)
        .args(["query", "-r", "DATABASE_URL"])
        .arg(&env_file)
        .output()
        .unwrap();
    assert_eq!(q_env.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(q_env.stdout).unwrap(),
        "postgres://localhost/app\n"
    );

    let q_xml_attr = Command::new(bin)
        .args(["query", "-r", "catalog.book[0].@id"])
        .arg(&catalog_xml)
        .output()
        .unwrap();
    assert_eq!(q_xml_attr.status.code(), Some(0));
    assert_eq!(String::from_utf8(q_xml_attr.stdout).unwrap(), "b1\n");

    let q_xml_titles = Command::new(bin)
        .args(["query", "-r", "catalog.book[*].title"])
        .arg(&catalog_xml)
        .output()
        .unwrap();
    assert_eq!(q_xml_titles.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(q_xml_titles.stdout).unwrap(),
        "A & B\nSecond\n"
    );

    // 4. convto validate across recursive directories, --json, --fail-fast, --quiet, and --from.
    let tree = dir.path().join("tree");
    let sub = tree.join("nested");
    fs::create_dir_all(&sub).unwrap();
    fs::write(tree.join("a.json"), r#"{"ok":true}"#).unwrap();
    fs::write(tree.join("b.yaml"), "ok: true\n").unwrap();
    fs::write(tree.join("c.toml"), "ok = true\n").unwrap();
    fs::write(tree.join("d.ini"), "[s]\nk = v\n").unwrap();
    fs::write(tree.join("e.csv"), "k,v\na,1\n").unwrap();
    fs::write(tree.join("f.jsonl"), "{\"id\":1}\n{\"id\":2}\n").unwrap();
    fs::write(tree.join(".env"), "OK=1\n").unwrap();
    fs::write(sub.join("g.xml"), "<root><ok>1</ok></root>").unwrap();
    // Non-data file should be ignored by `-r` auto-walk when `--from`/`--ext` are unset.
    fs::write(sub.join("readme.txt"), "not structured data").unwrap();

    let val_ok = Command::new(bin)
        .args(["validate", "-r", "--json"])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(
        val_ok.status.code(),
        Some(0),
        "validate -r failed: stdout={} stderr={}",
        String::from_utf8_lossy(&val_ok.stdout),
        String::from_utf8_lossy(&val_ok.stderr)
    );
    let val_ok_out = String::from_utf8(val_ok.stdout).unwrap();
    let parsed_ok = parse_json(&val_ok_out).unwrap();
    assert!(val_ok_out.contains("\"valid\":true"));
    assert!(val_ok_out.contains("\"total\":8"));
    assert!(val_ok_out.contains("\"passed\":8"));
    assert!(val_ok_out.contains("\"failed\":0"));
    let _ = parsed_ok;

    // Quiet mode prints nothing and exits 0.
    let val_quiet_ok = Command::new(bin)
        .args(["validate", "-r", "--quiet"])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(val_quiet_ok.status.code(), Some(0));
    assert!(val_quiet_ok.stdout.is_empty());
    assert!(val_quiet_ok.stderr.is_empty());

    // Add two broken files and test full scan, --fail-fast, and -q.
    let bad_xml = sub.join("z_bad_1.xml");
    let bad_env = sub.join("z_bad_2.env");
    fs::write(&bad_xml, "<root><open></root>").unwrap();
    fs::write(&bad_env, "=no_key\n").unwrap();

    let val_fail = Command::new(bin)
        .args(["validate", "-r", "--json"])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(val_fail.status.code(), Some(1));
    let val_fail_out = String::from_utf8(val_fail.stdout).unwrap();
    assert!(parse_json(&val_fail_out).is_ok());
    assert!(val_fail_out.contains("\"valid\":false"));
    assert!(val_fail_out.contains("\"failed\":2"));
    assert!(val_fail_out.contains("\"bytes\":"));

    let val_fast = Command::new(bin)
        .args(["validate", "-r", "--fail-fast", "--json"])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(val_fast.status.code(), Some(1));
    let val_fast_out = String::from_utf8(val_fast.stdout).unwrap();
    assert!(val_fast_out.contains("\"failed\":1"));

    let val_quiet_fail = Command::new(bin)
        .args(["validate", "-q"])
        .arg(&bad_xml)
        .output()
        .unwrap();
    assert_eq!(val_quiet_fail.status.code(), Some(1));
    assert!(val_quiet_fail.stdout.is_empty());
    assert!(val_quiet_fail.stderr.is_empty());

    // --from overrides format detection cleanly on arbitrary extensions.
    let custom_blob = dir.path().join("custom_payload.txt");
    fs::write(&custom_blob, "<?xml version=\"1.0\"?><ok/>").unwrap();
    let from_xml_ok = Command::new(bin)
        .args(["validate", "--from", "xml"])
        .arg(&custom_blob)
        .output()
        .unwrap();
    assert_eq!(from_xml_ok.status.code(), Some(0));
    let from_json_fail = Command::new(bin)
        .args(["validate", "--from", "json"])
        .arg(&custom_blob)
        .output()
        .unwrap();
    assert_eq!(from_json_fail.status.code(), Some(1));

    // Invalid --from format exits 2.
    let bad_from = Command::new(bin)
        .args(["validate", "--from", "png"])
        .arg(&custom_blob)
        .output()
        .unwrap();
    assert_eq!(bad_from.status.code(), Some(2));

    // 5. All 4 shells expose `validate`, `env`, `xml`, `--from`, `--fail-fast`, and `--quiet`.
    for (shell, expected) in [
        (
            "bash",
            ["validate", "env", "xml", "--from", "--fail-fast", "--quiet"],
        ),
        (
            "zsh",
            ["validate", "env", "xml", "--from", "--fail-fast", "--quiet"],
        ),
        (
            "fish",
            [
                "validate",
                "env",
                "xml",
                "-l from",
                "-l fail-fast",
                "-l quiet",
            ],
        ),
        (
            "powershell",
            ["validate", "env", "xml", "--from", "--fail-fast", "--quiet"],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_merge_and_tar_sqlite_binary_info_probes() {
    let dir = TempWorkDir::new("merge-tar-sqlite-exec");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Multi-format deep merge: base.yaml + prod.toml + .env -> atomic -o merged.json
    let base_yaml = dir.path().join("base.yaml");
    let prod_toml = dir.path().join("prod.toml");
    let local_env = dir.path().join(".env");
    fs::write(
        &base_yaml,
        "app: convto\nserver:\n  host: 127.0.0.1\n  port: 8080\ntags:\n  - core\n  - base\n",
    )
    .unwrap();
    fs::write(
        &prod_toml,
        "tags = [\"base\", \"prod\"]\n[server]\nport = 443\ntls = true\n",
    )
    .unwrap();
    fs::write(&local_env, "DEPLOY_ENV=production\n").unwrap();

    let merged_json = dir.path().join("nested").join("merged.json");
    let m_out = Command::new(bin)
        .args(["merge", "--array-strategy", "unique", "--sort-keys", "-o"])
        .arg(&merged_json)
        .arg(&base_yaml)
        .arg(&prod_toml)
        .arg(&local_env)
        .output()
        .unwrap();
    assert!(
        m_out.status.success(),
        "merge failed: {}",
        String::from_utf8_lossy(&m_out.stderr)
    );
    assert!(merged_json.exists());
    let merged_val = parse_json(&fs::read_to_string(&merged_json).unwrap()).unwrap();
    assert_eq!(
        merged_val,
        parse_json(
            r#"{
                "DEPLOY_ENV": "production",
                "app": "convto",
                "server": {"host": "127.0.0.1", "port": 443, "tls": true},
                "tags": ["core", "base", "prod"]
            }"#
        )
        .unwrap()
    );

    // 2. Merge to stdout with replace and append array strategies + --to json --compact.
    let m_append = Command::new(bin)
        .args([
            "merge",
            "--array-strategy=append",
            "--compact",
            "--sort-keys",
            "--to",
            "json",
        ])
        .arg(&base_yaml)
        .arg(&prod_toml)
        .output()
        .unwrap();
    assert!(m_append.status.success());
    let append_stdout = String::from_utf8(m_append.stdout).unwrap();
    assert_eq!(
        parse_json(&append_stdout).unwrap(),
        parse_json(
            r#"{"app":"convto","server":{"host":"127.0.0.1","port":443,"tls":true},"tags":["core","base","base","prod"]}"#
        )
        .unwrap()
    );

    let m_replace = Command::new(bin)
        .args(["merge", "--to=json"])
        .arg(&base_yaml)
        .arg(&prod_toml)
        .output()
        .unwrap();
    assert!(m_replace.status.success());
    let replace_val = parse_json(&String::from_utf8(m_replace.stdout).unwrap()).unwrap();
    assert_eq!(
        replace_val,
        parse_json(
            r#"{"app":"convto","server":{"host":"127.0.0.1","port":443,"tls":true},"tags":["base","prod"]}"#
        )
        .unwrap()
    );

    // Invalid merge invocations return exit code 2.
    for bad in [
        vec!["merge".to_string(), base_yaml.display().to_string()],
        vec![
            "merge".to_string(),
            "--to".to_string(),
            "png".to_string(),
            base_yaml.display().to_string(),
            prod_toml.display().to_string(),
        ],
        vec![
            "merge".to_string(),
            "--array-strategy".to_string(),
            "invalid".to_string(),
            base_yaml.display().to_string(),
            prod_toml.display().to_string(),
        ],
    ] {
        let out = Command::new(bin).args(&bad).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "expected exit 2 for {bad:?}");
    }

    // 3. Synthetic TAR, SQLite 3 (WAL + 65536 page size), ELF64, Mach-O Fat, and PE32+ via `convto info`.
    let make_tar_hdr = |name: &str, size: u64, tf: u8| -> [u8; 512] {
        let mut h = [0u8; 512];
        let nb = name.as_bytes();
        h[..nb.len()].copy_from_slice(nb);
        h[100..108].copy_from_slice(b"0000644\0");
        h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        h[148..156].copy_from_slice(b"        ");
        h[156] = tf;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    };
    let mut tar_bytes = Vec::new();
    tar_bytes.extend_from_slice(&make_tar_hdr("dir/", 0, b'5'));
    tar_bytes.extend_from_slice(&make_tar_hdr("dir/hello.txt", 11, b'0'));
    let mut payload = [0u8; 512];
    payload[..11].copy_from_slice(b"hello world");
    tar_bytes.extend_from_slice(&payload);
    tar_bytes.extend_from_slice(&make_tar_hdr("link", 0, b'2'));
    tar_bytes.resize(tar_bytes.len() + 1024, 0);

    let tar_path = dir.path().join("archive.tar");
    let tar_misnamed = dir.path().join("disguised_tar.jpg");
    fs::write(&tar_path, &tar_bytes).unwrap();
    fs::write(&tar_misnamed, &tar_bytes).unwrap();

    let mut sqlite_bytes = vec![0u8; 100];
    sqlite_bytes[..16].copy_from_slice(b"SQLite format 3\0");
    sqlite_bytes[16..18].copy_from_slice(&1u16.to_be_bytes()); // 65536
    sqlite_bytes[18] = 2; // WAL
    sqlite_bytes[19] = 2; // WAL
    sqlite_bytes[28..32].copy_from_slice(&12u32.to_be_bytes());
    sqlite_bytes[40..44].copy_from_slice(&5u32.to_be_bytes());
    sqlite_bytes[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8
    sqlite_bytes[60..64].copy_from_slice(&9u32.to_be_bytes());
    sqlite_bytes[68..72].copy_from_slice(&0x1122_3344u32.to_be_bytes());
    let sqlite_path = dir.path().join("store.sqlite3");
    fs::write(&sqlite_path, &sqlite_bytes).unwrap();

    let mut elf_bytes = [0u8; 64];
    elf_bytes[0..4].copy_from_slice(b"\x7fELF");
    elf_bytes[4] = 2;
    elf_bytes[5] = 1;
    elf_bytes[18..20].copy_from_slice(&0x00b7u16.to_le_bytes()); // aarch64
    let elf_path = dir.path().join("tool_aarch64.bin");
    fs::write(&elf_path, elf_bytes).unwrap();

    let mut fat_bytes = vec![0u8; 8 + 2 * 20];
    fat_bytes[0..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
    fat_bytes[4..8].copy_from_slice(&2u32.to_be_bytes());
    fat_bytes[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
    fat_bytes[28..32].copy_from_slice(&0x0100_000cu32.to_be_bytes());
    let fat_path = dir.path().join("universal.macho");
    fs::write(&fat_path, &fat_bytes).unwrap();

    let mut pe_bytes = vec![0u8; 256];
    pe_bytes[0..2].copy_from_slice(b"MZ");
    pe_bytes[60..64].copy_from_slice(&128u32.to_le_bytes());
    pe_bytes[128..132].copy_from_slice(b"PE\0\0");
    pe_bytes[132..134].copy_from_slice(&0x8664u16.to_le_bytes());
    pe_bytes[148..150].copy_from_slice(&0x00f0u16.to_le_bytes());
    pe_bytes[152..154].copy_from_slice(&0x020bu16.to_le_bytes());
    let pe_path = dir.path().join("sample.exe");
    fs::write(&pe_path, &pe_bytes).unwrap();

    let info_json = Command::new(bin)
        .args(["info", "--json"])
        .arg(&tar_path)
        .arg(&tar_misnamed)
        .arg(&sqlite_path)
        .arg(&elf_path)
        .arg(&fat_path)
        .arg(&pe_path)
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let lines: Vec<&str> = std::str::from_utf8(&info_json.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(lines.len(), 6);
    for l in &lines {
        assert!(parse_json(l).is_ok(), "invalid NDJSON line: {l}");
    }
    assert!(lines[0].contains("\"tar_entries\":3"));
    assert!(lines[0].contains("\"tar_files\":1"));
    assert!(lines[0].contains("\"tar_dirs\":1"));
    assert!(lines[0].contains("\"tar_symlinks\":1"));
    assert!(lines[0].contains("\"tar_payload_bytes\":11"));
    assert!(lines[1].contains("\"misnamed\":true"));
    assert!(lines[1].contains("\"detected_format\":\"tar\""));
    assert!(lines[1].contains("\"tar_entries\":3"));
    assert!(lines[2].contains("\"sqlite_page_size\":65536"));
    assert!(lines[2].contains("\"sqlite_journal_mode\":\"wal\""));
    assert!(lines[2].contains("\"sqlite_page_count\":12"));
    assert!(lines[2].contains("\"sqlite_encoding\":\"UTF-8\""));
    assert!(lines[2].contains("\"sqlite_schema_cookie\":5"));
    assert!(lines[2].contains("\"sqlite_user_version\":9"));
    assert!(lines[2].contains("\"sqlite_application_id\":287454020"));
    assert!(lines[3].contains("\"exec_format\":\"ELF64\""));
    assert!(lines[3].contains("\"exec_arch\":\"aarch64\""));
    assert!(lines[3].contains("\"exec_endianness\":\"little\""));
    assert!(lines[4].contains("\"exec_format\":\"Mach-O Universal Fat (2 slices)\""));
    assert!(lines[4].contains("\"exec_arch\":\"x86_64, aarch64\""));
    assert!(lines[5].contains("\"exec_format\":\"PE32+\""));
    assert!(lines[5].contains("\"exec_arch\":\"x86_64\""));

    // Human output smoke check across TAR, SQLite, and ELF.
    let info_human = Command::new(bin)
        .arg("info")
        .arg(&tar_path)
        .arg(&sqlite_path)
        .arg(&elf_path)
        .output()
        .unwrap();
    assert!(info_human.status.success());
    let human = String::from_utf8(info_human.stdout).unwrap();
    assert!(human.contains("tar:        3 entries (1 file, 1 dir, 1 symlink, 11 B payload)"));
    assert!(human.contains("sqlite:     page_size=65536, journal=wal (v2/v2), pages=12, encoding=UTF-8, schema=5, user_version=9, app_id=0x11223344"));
    assert!(human.contains("binary:     ELF64 (aarch64, little-endian)"));

    // 4. All 4 shells expose `merge`, `--out`, and `--array-strategy`.
    for (shell, expected) in [
        ("bash", ["merge", "--out", "--array-strategy"]),
        ("zsh", ["merge", "--out", "--array-strategy"]),
        ("fish", ["merge", "-l out", "-l array-strategy"]),
        ("powershell", ["merge", "--out", "--array-strategy"]),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_fmt_and_stats_end_to_end() {
    let dir = TempWorkDir::new("fmt-and-stats");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Recursive convto fmt --check, --diff, --stdout, in-place atomic write, and idempotency.
    let tree = dir.path().join("configs");
    let skip_dir = tree.join("skip");
    fs::create_dir_all(&skip_dir).unwrap();

    let messy_json = tree.join("app.json");
    let messy_yaml = tree.join("service.yaml");
    let messy_toml = tree.join("settings.toml");
    let messy_env = tree.join(".env");
    let messy_xml = tree.join("catalog.xml");
    let excluded_json = skip_dir.join("ignored.json");
    let non_data = tree.join("notes.txt");

    fs::write(&messy_json, "{\"z\":1,\"a\":2}").unwrap();
    fs::write(&messy_yaml, "b: 2\na: 1\n").unwrap();
    fs::write(&messy_toml, "z=1\na=2\n").unwrap();
    fs::write(&messy_env, "Z_KEY=1\nA_KEY=2\n").unwrap();
    fs::write(&messy_xml, "<catalog><b/><a/></catalog>").unwrap();
    fs::write(&excluded_json, "{\"untouched\":true}").unwrap();
    fs::write(&non_data, "plain text").unwrap();

    // --check exits 1 and leaves files untouched.
    let check_fail = Command::new(bin)
        .args([
            "fmt",
            "--check",
            "-r",
            "--sort-keys",
            "--exclude",
            "skip/**",
            "--json",
        ])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(check_fail.status.code(), Some(1));
    let check_fail_out = String::from_utf8(check_fail.stdout).unwrap();
    assert!(parse_json(&check_fail_out).is_ok());
    assert!(check_fail_out.contains("\"ok\":false"));
    assert!(check_fail_out.contains("\"changed\":5"));
    assert_eq!(
        fs::read_to_string(&messy_json).unwrap(),
        "{\"z\":1,\"a\":2}"
    );

    // --diff exits 1 and prints unified diff without modifying files.
    let diff_out = Command::new(bin)
        .args(["fmt", "--diff", "--sort-keys"])
        .arg(&messy_json)
        .output()
        .unwrap();
    assert_eq!(diff_out.status.code(), Some(1));
    let diff_txt = String::from_utf8(diff_out.stdout).unwrap();
    assert!(diff_txt.contains("--- "));
    assert!(diff_txt.contains("+++ "));
    assert!(diff_txt.contains("@@ "));
    assert_eq!(
        fs::read_to_string(&messy_json).unwrap(),
        "{\"z\":1,\"a\":2}"
    );

    // --stdout formats a single file to stdout without modifying disk.
    let stdout_fmt = Command::new(bin)
        .args(["fmt", "--stdout", "--compact", "--sort-keys"])
        .arg(&messy_json)
        .output()
        .unwrap();
    assert_eq!(stdout_fmt.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(stdout_fmt.stdout).unwrap(),
        "{\"a\":2,\"z\":1}\n"
    );
    assert_eq!(
        fs::read_to_string(&messy_json).unwrap(),
        "{\"z\":1,\"a\":2}"
    );

    // In-place recursive format rewrites all 5 data files while skipping `skip/**` and `notes.txt`.
    let fmt_write = Command::new(bin)
        .args(["fmt", "-r", "--sort-keys", "--exclude", "skip/**", "--json"])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(fmt_write.status.code(), Some(0));
    let fmt_write_out = String::from_utf8(fmt_write.stdout).unwrap();
    assert!(parse_json(&fmt_write_out).is_ok());
    assert!(fmt_write_out.contains("\"ok\":true"));
    assert!(fmt_write_out.contains("\"changed\":5"));
    assert_eq!(
        fs::read_to_string(&messy_json).unwrap(),
        "{\n  \"a\": 2,\n  \"z\": 1\n}\n"
    );
    assert_eq!(
        fs::read_to_string(&messy_env).unwrap(),
        "A_KEY=2\nZ_KEY=1\n"
    );
    assert_eq!(
        fs::read_to_string(&excluded_json).unwrap(),
        "{\"untouched\":true}"
    );

    // Record mtime and verify second fmt run skips rewriting unchanged files (preserving mtime!).
    let mtime_before = fs::metadata(&messy_json).unwrap().modified().unwrap();
    let fmt_again = Command::new(bin)
        .args(["fmt", "--sort-keys", "--json"])
        .arg(&messy_json)
        .output()
        .unwrap();
    assert_eq!(fmt_again.status.code(), Some(0));
    let fmt_again_out = String::from_utf8(fmt_again.stdout).unwrap();
    assert!(fmt_again_out.contains("\"changed\":0"));
    assert!(fmt_again_out.contains("\"unchanged\":1"));
    assert_eq!(
        fs::metadata(&messy_json).unwrap().modified().unwrap(),
        mtime_before
    );

    // Now --check -q exits 0 with empty stdout/stderr!
    let check_pass = Command::new(bin)
        .args([
            "fmt",
            "--check",
            "-q",
            "-r",
            "--sort-keys",
            "--exclude",
            "skip/**",
        ])
        .arg(&tree)
        .output()
        .unwrap();
    assert_eq!(check_pass.status.code(), Some(0));
    assert!(check_pass.stdout.is_empty());
    assert!(check_pass.stderr.is_empty());

    // 2. convto stats across CSV, JSONL, JSON, YAML, TOML, INI, ENV, XML (exact numeric stats + --json + --from).
    let metrics_csv = dir.path().join("metrics.csv");
    fs::write(
        &metrics_csv,
        "user,age,score,flag,mixed\nalice,10,2.5,true,1\nbob,,7.5,false,two\ncarol,20,5.0,true,3\ndave,30,10.0,true,4\n",
    )
    .unwrap();
    let events_jsonl = dir.path().join("events.jsonl");
    fs::write(
        &events_jsonl,
        "{\"id\":1,\"ms\":10}\n{\"id\":2,\"ms\":30}\n{\"id\":3,\"ms\":null}\n",
    )
    .unwrap();
    let empty_json = dir.path().join("empty.json");
    fs::write(&empty_json, "[]\n").unwrap();
    let ini_file = dir.path().join("app.ini");
    fs::write(&ini_file, "port = 8080\n[server]\nhost = localhost\n").unwrap();
    let custom_tsv = dir.path().join("custom.txt");
    fs::write(&custom_tsv, "k\tv\na\t10\nb\t30\n").unwrap();

    let stats_json = Command::new(bin)
        .args(["stats", "--json"])
        .arg(&metrics_csv)
        .arg(&events_jsonl)
        .arg(&empty_json)
        .arg(&ini_file)
        .arg(&messy_yaml)
        .arg(&messy_toml)
        .arg(&messy_env)
        .arg(&messy_xml)
        .output()
        .unwrap();
    assert!(
        stats_json.status.success(),
        "stats --json failed: {}",
        String::from_utf8_lossy(&stats_json.stderr)
    );
    let lines: Vec<&str> = std::str::from_utf8(&stats_json.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(lines.len(), 8);
    for l in &lines {
        assert!(parse_json(l).is_ok(), "invalid stats NDJSON: {l}");
    }
    // metrics.csv: age min=10 max=30 mean=20 median=20 (null=1); score min=2.5 max=10 mean=6.25 median=6.25
    assert!(lines[0].contains("\"record_count\":4"));
    assert!(lines[0].contains("\"name\":\"age\",\"type\":\"int\",\"non_null\":3,\"null_count\":1,\"unique_count\":3,\"unique_capped\":false,\"min\":10,\"max\":30,\"mean\":20,\"median\":20"));
    assert!(lines[0].contains("\"name\":\"score\",\"type\":\"float\",\"non_null\":4,\"null_count\":0,\"unique_count\":4,\"unique_capped\":false,\"min\":2.5,\"max\":10,\"mean\":6.25,\"median\":6.25"));
    assert!(lines[0].contains("\"name\":\"mixed\",\"type\":\"mixed\""));
    // events.jsonl: ms min=10 max=30 mean=20 median=20 (null=1)
    assert!(lines[1].contains("\"name\":\"ms\",\"type\":\"int\",\"non_null\":2,\"null_count\":1,\"unique_count\":2,\"unique_capped\":false,\"min\":10,\"max\":30,\"mean\":20,\"median\":20"));
    // empty.json
    assert!(lines[2].contains("\"record_count\":0"));
    assert!(lines[2].contains("\"columns\":[]"));

    // --from tsv override on .txt file
    let stats_from = Command::new(bin)
        .args(["stats", "--from", "tsv", "--json"])
        .arg(&custom_tsv)
        .output()
        .unwrap();
    assert!(stats_from.status.success());
    let from_out = String::from_utf8(stats_from.stdout).unwrap();
    assert!(from_out.contains("\"format\":\"tsv\""));
    assert!(from_out.contains("\"mean\":20"));

    // Human output check
    let stats_human = Command::new(bin)
        .arg("stats")
        .arg(&metrics_csv)
        .output()
        .unwrap();
    assert!(stats_human.status.success());
    let human_txt = String::from_utf8(stats_human.stdout).unwrap();
    assert!(human_txt.contains("4 records, 5 columns, max depth 2"));
    assert!(human_txt.contains("min=10 max=30 mean=20 median=20"));

    // 3. All 4 shells expose `fmt`, `stats`, `--check`, `--diff`, `--stdout`, and `--write`.
    for (shell, expected) in [
        (
            "bash",
            ["fmt", "stats", "--check", "--diff", "--stdout", "--write"],
        ),
        (
            "zsh",
            ["fmt", "stats", "--check", "--diff", "--stdout", "--write"],
        ),
        (
            "fish",
            [
                "fmt",
                "stats",
                "-l check",
                "-l diff",
                "-l stdout",
                "-l write",
            ],
        ),
        (
            "powershell",
            ["fmt", "stats", "--check", "--diff", "--stdout", "--write"],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_query_where_select_sort_slice_count_across_formats() {
    let dir = TempWorkDir::new("query-pipeline-e2e");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. JSONL logs: all 7 --where operators, repeated AND, dotted paths, --sort-by/--desc,
    //    --offset/--limit, --select (order preserved), and --count (json + raw).
    let jsonl_path = dir.path().join("logs.jsonl");
    fs::write(
        &jsonl_path,
        concat!(
            "{\"id\":1,\"status\":200,\"latency_ms\":120,\"path\":\"/api/users\",\"user\":{\"name\":\"carol\",\"role\":\"admin\"}}\n",
            "{\"id\":2,\"status\":200,\"latency_ms\":45,\"path\":\"/health\",\"user\":{\"name\":\"bob\",\"role\":\"guest\"}}\n",
            "{\"id\":3,\"status\":500,\"latency_ms\":95,\"path\":\"/api/orders\",\"user\":{\"name\":\"alice\",\"role\":\"admin\"}}\n",
            "{\"id\":4,\"status\":200,\"latency_ms\":50,\"path\":\"/api/items\",\"user\":{\"name\":\"dave\",\"role\":\"editor\"}}\n",
            "{\"id\":5,\"status\":200,\"latency_ms\":null,\"path\":\"/api/null\",\"user\":{\"name\":\"erin\",\"role\":\"admin\"}}\n",
            "{\"id\":6,\"status\":200,\"latency_ms\":80,\"path\":\"/api/edge\",\"user\":{\"name\":\"frank\",\"role\":\"admin\"}}\n",
        ),
    )
    .unwrap();

    let out = Command::new(bin)
        .args([
            "query",
            "$",
            jsonl_path.to_str().unwrap(),
            "--where",
            "status==200",
            "--where",
            "latency_ms>=50",
            "--where",
            "latency_ms<=120",
            "--where",
            "user.role!=guest",
            "--where",
            "path~=/api/",
            "--sort-by",
            "latency_ms",
            "--desc",
            "--offset",
            "1",
            "--limit",
            "2",
            "--select",
            "user.name,id,latency_ms",
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    // Matched rows sorted desc by latency_ms: id 1 (120), id 6 (80), id 4 (50).
    // Offset 1, limit 2 -> id 6 (frank), id 4 (dave), preserving exact --select key order!
    assert_eq!(
        stdout,
        "[{\"user.name\":\"frank\",\"id\":6,\"latency_ms\":80},{\"user.name\":\"dave\",\"id\":4,\"latency_ms\":50}]\n"
    );

    // --count with --format json and -r/--raw
    let cnt_json = Command::new(bin)
        .args([
            "query",
            "$",
            jsonl_path.to_str().unwrap(),
            "--where",
            "status==200",
            "--where",
            "latency_ms>45",
            "--where",
            "latency_ms<120",
            "--count",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(cnt_json.status.success());
    assert_eq!(String::from_utf8(cnt_json.stdout).unwrap(), "2\n");

    let cnt_raw = Command::new(bin)
        .args([
            "query",
            "$",
            jsonl_path.to_str().unwrap(),
            "--where",
            "latency_ms==null",
            "--count",
            "-r",
        ])
        .output()
        .unwrap();
    assert!(cnt_raw.status.success());
    assert_eq!(String::from_utf8(cnt_raw.stdout).unwrap(), "1\n");

    // 2. CSV: numeric filtering & sorting on string-encoded numeric cells + --select.
    let csv_path = dir.path().join("metrics.csv");
    fs::write(
        &csv_path,
        "service,status,latency_ms\napi,200,9\nauth,200,120\nedge,200,45\nworker,500,300\n",
    )
    .unwrap();
    let csv_out = Command::new(bin)
        .args([
            "query",
            "$",
            csv_path.to_str().unwrap(),
            "--where",
            "status==200",
            "--where",
            "latency_ms>=45",
            "--sort-by",
            "latency_ms",
            "--desc",
            "--select",
            "service,latency_ms",
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(csv_out.status.success());
    assert_eq!(
        String::from_utf8(csv_out.stdout).unwrap(),
        "[{\"service\":\"auth\",\"latency_ms\":\"120\"},{\"service\":\"edge\",\"latency_ms\":\"45\"}]\n"
    );

    // 3. YAML + JSON single-object projection preserving field order.
    let yaml_path = dir.path().join("service.yaml");
    fs::write(
        &yaml_path,
        "name: billing\nserver:\n  host: 127.0.0.1\n  port: 8080\nreplicas: 3\n",
    )
    .unwrap();
    let yaml_proj = Command::new(bin)
        .args([
            "query",
            "$",
            yaml_path.to_str().unwrap(),
            "--select",
            "server.port,name,replicas",
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(yaml_proj.status.success());
    assert_eq!(
        String::from_utf8(yaml_proj.stdout).unwrap(),
        "{\"server.port\":8080,\"name\":\"billing\",\"replicas\":3}\n"
    );

    // 4. XML repeated elements filtered by numeric text & attribute + sorted.
    let xml_path = dir.path().join("catalog.xml");
    fs::write(
        &xml_path,
        "<catalog><book id=\"10\"><title>Rust</title><price>45</price></book><book id=\"2\"><title>Go</title><price>30</price></book><book id=\"3\"><title>C</title><price>9</price></book></catalog>",
    )
    .unwrap();
    let xml_out = Command::new(bin)
        .args([
            "query",
            "catalog.book",
            xml_path.to_str().unwrap(),
            "--where",
            "price>=20",
            "--sort-by",
            "@id",
            "--select",
            "@id,title",
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(
        xml_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&xml_out.stderr)
    );
    // Numeric sort on XML @id puts "2" before "10"!
    assert_eq!(
        String::from_utf8(xml_out.stdout).unwrap(),
        "[{\"@id\":\"2\",\"title\":\"Go\"},{\"@id\":\"10\",\"title\":\"Rust\"}]\n"
    );

    // 5. Invalid --where operator and --desc without --sort-by exit 2 cleanly.
    let bad_op = Command::new(bin)
        .args([
            "query",
            "$",
            jsonl_path.to_str().unwrap(),
            "--where",
            "status=200",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_op.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_op.stderr).contains("invalid operator"));

    let bad_desc = Command::new(bin)
        .args(["query", "$", jsonl_path.to_str().unwrap(), "--desc"])
        .output()
        .unwrap();
    assert_eq!(bad_desc.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_desc.stderr).contains("--sort-by"));

    // 6. Shell completions expose all new query pipeline flags.
    for (shell, expected) in [
        (
            "bash",
            [
                "--where",
                "--select",
                "--sort-by",
                "--desc",
                "--limit",
                "--offset",
                "--count",
            ],
        ),
        (
            "zsh",
            [
                "--where",
                "--select",
                "--sort-by",
                "--desc",
                "--limit",
                "--offset",
                "--count",
            ],
        ),
        (
            "fish",
            [
                "-l where",
                "-l select",
                "-l sort-by",
                "-l desc",
                "-l limit",
                "-l offset",
                "-l count",
            ],
        ),
        (
            "powershell",
            [
                "--where",
                "--select",
                "--sort-by",
                "--desc",
                "--limit",
                "--offset",
                "--count",
            ],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_info_streaming_wasm_zstd_xz_bzip2_and_parquet_probes() {
    let dir = TempWorkDir::new("binary-probes-round6");
    let bin = env!("CARGO_BIN_EXE_convto");

    // Helper for IEEE CRC32 (for synthetic valid XZ header + footer)
    fn crc32(data: &[u8]) -> u32 {
        let mut c: u32 = 0xffff_ffff;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if (c & 1) != 0 {
                    (c >> 1) ^ 0xedb8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    // 1. Large (> 4 KiB) WebAssembly binary with Code + Custom (`name`, `producers`) sections.
    let mut wasm = b"\0asm\x01\x00\x00\x00".to_vec();
    wasm.extend_from_slice(&[1, 1, 0]); // Type
    wasm.extend_from_slice(&[7, 1, 0]); // Export
    wasm.push(10); // Code (5000 bytes -> LEB128 0x88, 0x27)
    wasm.extend_from_slice(&[0x88, 0x27]);
    wasm.resize(wasm.len() + 5000, 0x0b);
    wasm.extend_from_slice(&[0, 6, 4]);
    wasm.extend_from_slice(b"name");
    wasm.push(0);
    wasm.extend_from_slice(&[0, 11, 9]);
    wasm.extend_from_slice(b"producers");
    wasm.push(0);
    let wasm_path = dir.path().join("module.wasm");
    fs::write(&wasm_path, &wasm).unwrap();

    // 2. Zstandard frame (single_segment=true, checksum=true, 4-byte dict_id=0x42, content_size=300)
    let mut zst = vec![0x28, 0xb5, 0x2f, 0xfd, 0x67]; // fcs=1, single=1, checksum=1, dict=3
    zst.extend_from_slice(&0x0000_0042u32.to_le_bytes());
    zst.extend_from_slice(&44u16.to_le_bytes()); // +256 = 300
    let zst_path = dir.path().join("payload.zst");
    fs::write(&zst_path, &zst).unwrap();

    // 3. XZ stream (SHA-256 check, > 4 KiB, valid footer + 4 bytes aligned NUL padding)
    let mut xz = Vec::new();
    xz.extend_from_slice(b"\xfd7zXZ\x00");
    let flags = [0x00u8, 0x0a]; // SHA-256
    xz.extend_from_slice(&flags);
    xz.extend_from_slice(&crc32(&flags).to_le_bytes());
    xz.resize(xz.len() + 5000, 0x00); // multiple of 4
    let mut footer_body = [0u8; 6];
    footer_body[0..4].copy_from_slice(&1u32.to_le_bytes());
    footer_body[4..6].copy_from_slice(&flags);
    xz.extend_from_slice(&crc32(&footer_body).to_le_bytes());
    xz.extend_from_slice(&footer_body);
    xz.extend_from_slice(b"YZ");
    xz.extend_from_slice(&[0, 0, 0, 0]); // 4 bytes aligned padding
    let xz_path = dir.path().join("backup.xz");
    fs::write(&xz_path, &xz).unwrap();

    // 4. Bzip2 stream (level 6 -> 600 KB block size)
    let bz2_path = dir.path().join("notes.bz2");
    fs::write(&bz2_path, b"BZh61AY&SY\x00\x00\x00\x00").unwrap();

    // 5. Large (> 4 KiB) Parquet file with leading & trailing PAR1 and 64-byte footer metadata
    let mut pq = Vec::new();
    pq.extend_from_slice(b"PAR1");
    pq.resize(4 + 5000 + 64, 0x22);
    pq.extend_from_slice(&64u32.to_le_bytes());
    pq.extend_from_slice(b"PAR1");
    let pq_path = dir.path().join("records.parquet");
    fs::write(&pq_path, &pq).unwrap();

    let json_out = Command::new(bin)
        .args([
            "info",
            "--json",
            wasm_path.to_str().unwrap(),
            zst_path.to_str().unwrap(),
            xz_path.to_str().unwrap(),
            bz2_path.to_str().unwrap(),
            pq_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        json_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let stdout = String::from_utf8(json_out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 5, "stdout:\n{stdout}");

    for line in &lines {
        assert!(convto::data::parse_json(line).is_ok(), "bad json: {line}");
    }
    assert!(lines[0].contains("\"wasm_version\":1"));
    assert!(
        lines[0].contains("\"wasm_sections\":{\"Type\":1,\"Export\":1,\"Code\":1,\"Custom\":2}")
    );
    assert!(lines[0].contains("\"wasm_custom_sections\":[\"name\",\"producers\"]"));

    assert!(lines[1].contains("\"zstd_content_size\":300"));
    assert!(lines[1].contains("\"zstd_window_size\":300"));
    assert!(lines[1].contains("\"zstd_single_segment\":true"));
    assert!(lines[1].contains("\"zstd_checksum\":true"));
    assert!(lines[1].contains("\"zstd_dict_id\":66"));

    assert!(lines[2].contains("\"xz_check\":\"SHA-256\""));
    assert!(lines[2].contains("\"xz_footer_valid\":true"));
    assert!(lines[2].contains("\"xz_padding_bytes\":4"));

    assert!(lines[3].contains("\"bzip2_level\":6"));
    assert!(lines[3].contains("\"bzip2_block_size_kb\":600"));

    assert!(lines[4].contains("\"parquet_footer_bytes\":64"));

    let text_out = Command::new(bin)
        .args([
            "info",
            wasm_path.to_str().unwrap(),
            zst_path.to_str().unwrap(),
            xz_path.to_str().unwrap(),
            bz2_path.to_str().unwrap(),
            pq_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(text_out.status.success());
    let human = String::from_utf8(text_out.stdout).unwrap();
    assert!(
        human.contains("wasm:       v1 (5 sections: Type, Export, Code, Custom x2)"),
        "{human}"
    );
    assert!(human.contains("wasm custom: name, producers"), "{human}");
    assert!(
        human.contains("zstd:       content_size=300 B (300 B), window=300 B, single_segment=yes, checksum=yes, dict_id=0x00000042"),
        "{human}"
    );
    assert!(
        human.contains("xz:         check=SHA-256, footer=valid (padding 4 B)"),
        "{human}"
    );
    assert!(
        human.contains("bzip2:      block_size=600 KB (level 6)"),
        "{human}"
    );
    assert!(human.contains("parquet:    PAR1 (footer 64 B)"), "{human}");
}

#[test]
fn cli_schema_draft_2020_12_across_all_formats_and_stdin() {
    use std::io::Write as _;
    use std::process::Stdio;

    let dir = TempWorkDir::new("schema-draft-2020-12");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. JSONL with heterogeneous records, nullable field, int+float widening, all 6 format hints,
    //    --title, --strict, and atomic -o/--out + --json status record.
    let jsonl_path = dir.path().join("users.jsonl");
    fs::write(
        &jsonl_path,
        concat!(
            "{\"id\":\"550e8400-e29b-41d4-a716-446655440000\",\"score\":10,\"email\":\"a@example.com\",\"url\":\"https://example.com/a\",\"ip\":\"10.0.0.1\",\"ts\":\"2026-11-30T10:00:00Z\",\"day\":\"2026-11-30\",\"extra\":\"hi\"}\n",
            "{\"id\":\"6ba7b810-9dad-11d1-80b4-00c04fd430c8\",\"score\":12.5,\"email\":\"b@example.org\",\"url\":\"https://example.org/b\",\"ip\":\"192.168.0.2\",\"ts\":\"2026-11-30T11:00:00+02:00\",\"day\":null}\n"
        ),
    )
    .unwrap();
    let out_schema_path = dir.path().join("out/users.schema.json");
    let out = Command::new(bin)
        .args([
            "schema",
            "--title",
            "Users",
            "--strict",
            "--json",
            "-o",
            out_schema_path.to_str().unwrap(),
            jsonl_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let status_json = String::from_utf8(out.stdout).unwrap();
    assert!(status_json.contains("\"status\":\"ok\""));
    assert!(status_json.contains("\"format\":\"json\""));

    let written = fs::read_to_string(&out_schema_path).unwrap();
    let parsed_schema = convto::data::parse_json(&written).unwrap();
    let expected = convto::data::parse_json(
        r#"{
          "$schema": "https://json-schema.org/draft/2020-12/schema",
          "title": "Users",
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": {"type": "string", "format": "uuid"},
              "score": {"type": "number"},
              "email": {"type": "string", "format": "email"},
              "url": {"type": "string", "format": "uri"},
              "ip": {"type": "string", "format": "ipv4"},
              "ts": {"type": "string", "format": "date-time"},
              "day": {"type": ["string", "null"], "format": "date"},
              "extra": {"type": "string"}
            },
            "required": ["id", "score", "email", "url", "ip", "ts", "day"],
            "additionalProperties": false
          }
        }"#,
    )
    .unwrap();
    assert_eq!(parsed_schema, expected);

    // 2. --no-formats + --compact on JSONL.
    let nf = Command::new(bin)
        .args([
            "schema",
            "--no-formats",
            "--compact",
            jsonl_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(nf.status.success());
    let nf_out = String::from_utf8(nf.stdout).unwrap();
    assert_eq!(nf_out.lines().count(), 1);
    assert!(!nf_out.contains("\"format\""));
    assert!(!nf_out.contains("additionalProperties"));

    // 3. CSV with YAML and TOML outputs.
    let csv_path = dir.path().join("metrics.csv");
    fs::write(&csv_path, "id,latency,joined\n1,10,2026-01-01\n2,9.5,\n").unwrap();
    for fmt in ["yaml", "toml"] {
        let res = Command::new(bin)
            .args([
                "schema",
                "--format",
                fmt,
                "--title",
                "Metrics",
                csv_path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "format={fmt} stderr: {}",
            String::from_utf8_lossy(&res.stderr)
        );
        let txt = String::from_utf8(res.stdout).unwrap();
        assert!(txt.contains("https://json-schema.org/draft/2020-12/schema"));
        assert!(txt.contains("Metrics"));
        assert!(txt.contains("date"));
    }

    // 4. Remaining structured formats: JSON, YAML, TOML, XML, INI, ENV.
    let cases = [
        ("empty.json", "[]", "\"type\": \"array\""),
        (
            "cfg.yaml",
            "host: 127.0.0.1\nport: 8080\n",
            "\"format\": \"ipv4\"",
        ),
        (
            "pkg.toml",
            "name = \"convto\"\ncount = 3\n",
            "\"type\": \"integer\"",
        ),
        (
            "cat.xml",
            "<catalog><book id=\"1\"><site>https://rust-lang.org</site></book></catalog>",
            "\"format\": \"uri\"",
        ),
        (
            "app.ini",
            "[server]\nport = 8080\nenabled = true\n",
            "\"type\": \"boolean\"",
        ),
        (
            "app.env",
            "ADMIN_EMAIL=ops@example.com\n",
            "\"format\": \"email\"",
        ),
    ];
    for (fname, content, needle) in cases {
        let p = dir.path().join(fname);
        fs::write(&p, content).unwrap();
        let res = Command::new(bin)
            .args(["schema", p.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{fname} stderr: {}",
            String::from_utf8_lossy(&res.stderr)
        );
        let txt = String::from_utf8(res.stdout).unwrap();
        assert!(convto::data::parse_json(&txt).is_ok(), "{fname}: {txt}");
        assert!(txt.contains(needle), "{fname} missing {needle}:\n{txt}");
    }

    // 5. Stdin `-` (default JSON + explicit `--from csv`).
    let mut child = Command::new(bin)
        .args(["schema", "--title", "Pipe", "--compact", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"id":1,"email":"pipe@example.com"}"#)
        .unwrap();
    let pipe_out = child.wait_with_output().unwrap();
    assert!(
        pipe_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&pipe_out.stderr)
    );
    let pipe_txt = String::from_utf8(pipe_out.stdout).unwrap();
    assert!(pipe_txt.contains("\"title\":\"Pipe\""));
    assert!(pipe_txt.contains("\"format\":\"email\""));

    let mut csv_child = Command::new(bin)
        .args(["schema", "--from", "csv", "--compact", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    csv_child
        .stdin
        .take()
        .unwrap()
        .write_all(b"k,v\na,1\nb,2.5\n")
        .unwrap();
    let csv_pipe_out = csv_child.wait_with_output().unwrap();
    assert!(csv_pipe_out.status.success());
    let csv_pipe_txt = String::from_utf8(csv_pipe_out.stdout).unwrap();
    assert!(csv_pipe_txt.contains("\"v\":{\"type\":\"number\"}"));

    // 6. All 4 shell completions include schema and its flags.
    for (shell, expected) in [
        ("bash", ["schema", "--title", "--strict", "--no-formats"]),
        ("zsh", ["schema", "--title", "--strict", "--no-formats"]),
        ("fish", ["schema", "-l title", "-l strict", "-l no-formats"]),
        (
            "powershell",
            ["schema", "--title", "--strict", "--no-formats"],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_validate_json_schema_enforcement_end_to_end() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempWorkDir::new("validate-json-schema");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Round-trip guarantee: `convto schema --strict <file> -o <schema>` -> `convto validate --schema <schema> <file>` exits 0 across 7 formats.
    let roundtrip_cases: &[(&str, &str)] = &[
        (
            "users.json",
            r#"{
              "users": [
                {"id": 1, "email": "alice@example.com", "joined": "2026-01-15", "role": "admin"},
                {"id": 2, "email": "bob@example.org", "joined": "2026-02-20", "role": "user"},
                {"id": 3, "email": "carol@example.net", "joined": "2026-03-10", "role": "user"}
              ]
            }"#,
        ),
        (
            "service.yaml",
            "host: 127.0.0.1\nport: 8080\nendpoint: https://api.example.com/v1\n",
        ),
        (
            "pkg.toml",
            "name = \"convto\"\nport = 8080\nowner = \"ops@example.com\"\n",
        ),
        (
            "events.jsonl",
            "{\"id\":\"550e8400-e29b-41d4-a716-446655440000\",\"ts\":\"2026-11-30T10:00:00Z\",\"ok\":true}\n{\"id\":\"6ba7b810-9dad-11d1-80b4-00c04fd430c8\",\"ts\":\"2026-11-30T11:00:00Z\",\"ok\":false}\n",
        ),
        (
            "metrics.csv",
            "id,score,joined\n1,10,2026-01-01\n2,9.5,\n",
        ),
        (
            "catalog.xml",
            "<catalog><book id=\"1\"><site>https://rust-lang.org</site></book></catalog>",
        ),
        (
            "app.env",
            "API_URL=https://api.example.com\nADMIN_EMAIL=ops@example.com\nEMPTY_VAL=\n",
        ),
    ];

    for (idx, (fname, content)) in roundtrip_cases.iter().enumerate() {
        let data_path = dir.path().join(fname);
        let schema_path = dir.path().join(format!("rt_{idx}.schema.json"));
        fs::write(&data_path, content).unwrap();

        let infer = Command::new(bin)
            .args([
                "schema",
                "--strict",
                data_path.to_str().unwrap(),
                "-o",
                schema_path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            infer.status.success(),
            "schema infer failed for {fname}: {}",
            String::from_utf8_lossy(&infer.stderr)
        );

        let check = Command::new(bin)
            .args([
                "validate",
                "--schema",
                schema_path.to_str().unwrap(),
                data_path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert_eq!(
            check.status.code(),
            Some(0),
            "round-trip validate failed for {fname}: stdout={} stderr={}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }

    // 2. Mutating required key, type, extra field under --strict, and format value reports exact JSON paths and exits 1.
    let users_schema = dir.path().join("rt_0.schema.json");
    let mutated_users = dir.path().join("users_mutated.json");
    fs::write(
        &mutated_users,
        r#"{
          "users": [
            {"id": 1, "email": "alice@example.com", "joined": "2026-01-15", "role": "admin", "extra": 99},
            {"id": "wrong-type", "email": "bob@example.org", "joined": "2026-02-20"},
            {"id": 3, "email": "not-an-email", "joined": "2026-03-10", "role": "user"}
          ]
        }"#,
    )
    .unwrap();

    let fail_text = Command::new(bin)
        .args([
            "validate",
            "--schema",
            users_schema.to_str().unwrap(),
            mutated_users.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(fail_text.status.code(), Some(1));
    let text_out = String::from_utf8(fail_text.stdout).unwrap();
    assert!(
        text_out.contains("$.users[0].extra [additionalProperties]:"),
        "missing additionalProperties violation:\n{text_out}"
    );
    assert!(
        text_out.contains("$.users[1].role [required]:"),
        "missing required violation:\n{text_out}"
    );
    assert!(
        text_out.contains("$.users[1].id [type]:"),
        "missing type violation:\n{text_out}"
    );
    assert!(
        text_out.contains("$.users[2].email [format]:"),
        "missing format violation:\n{text_out}"
    );

    let fail_json = Command::new(bin)
        .args([
            "validate",
            "--schema",
            users_schema.to_str().unwrap(),
            "--json",
            mutated_users.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(fail_json.status.code(), Some(1));
    let json_out = String::from_utf8(fail_json.stdout).unwrap();
    assert!(parse_json(&json_out).is_ok(), "invalid JSON:\n{json_out}");
    assert!(json_out.contains("\"valid\":false"));
    assert!(json_out.contains("\"schema\":"));
    assert!(json_out.contains("\"violations\":["));
    assert!(json_out.contains("\"path\":\"$.users[2].email\",\"keyword\":\"format\""));
    assert!(json_out.contains("\"path\":\"$.users[0].extra\",\"keyword\":\"additionalProperties\""));
    assert!(json_out.contains("\"path\":\"$.users[1].role\",\"keyword\":\"required\""));
    assert!(json_out.contains("\"path\":\"$.users[1].id\",\"keyword\":\"type\""));

    // 3. YAML and TOML schema files enforcing numeric/Unicode string/combinator rules.
    let yaml_schema = dir.path().join("rules.schema.yaml");
    fs::write(
        &yaml_schema,
        "type: object\nrequired:\n  - tag\n  - count\nproperties:\n  tag:\n    type: string\n    minLength: 2\n    maxLength: 2\n  count:\n    type: integer\n    minimum: 1\n    multipleOf: 5\n  ids:\n    type: array\n    uniqueItems: true\nadditionalProperties: false\n",
    )
    .unwrap();
    let unicode_ok = dir.path().join("unicode_ok.json");
    fs::write(&unicode_ok, r#"{"tag":"é😀","count":10,"ids":[1,2,3]}"#).unwrap();
    let y_ok = Command::new(bin)
        .args([
            "validate",
            "--schema",
            yaml_schema.to_str().unwrap(),
            unicode_ok.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        y_ok.status.code(),
        Some(0),
        "YAML schema failed: {}",
        String::from_utf8_lossy(&y_ok.stdout)
    );

    let toml_schema = dir.path().join("rules.schema.toml");
    fs::write(
        &toml_schema,
        "type = \"object\"\nrequired = [\"port\"]\nadditionalProperties = false\n\n[properties.port]\ntype = \"integer\"\nminimum = 1\nmaximum = 65535\n",
    )
    .unwrap();
    let port_bad = dir.path().join("port_bad.yaml");
    fs::write(&port_bad, "port: 70000\n").unwrap();
    let t_fail = Command::new(bin)
        .args([
            "validate",
            "--schema",
            toml_schema.to_str().unwrap(),
            "--json",
            port_bad.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(t_fail.status.code(), Some(1));
    let t_json = String::from_utf8(t_fail.stdout).unwrap();
    assert!(t_json.contains("\"path\":\"$.port\",\"keyword\":\"maximum\""));

    // 4. Stdin `-` with `--schema` (default JSON and `--from yaml`).
    let mut stdin_ok = Command::new(bin)
        .args(["validate", "--schema", toml_schema.to_str().unwrap(), "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin_ok
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"port":8080}"#)
        .unwrap();
    let stdin_ok_out = stdin_ok.wait_with_output().unwrap();
    assert_eq!(stdin_ok_out.status.code(), Some(0));

    let mut stdin_bad = Command::new(bin)
        .args([
            "validate",
            "--schema",
            yaml_schema.to_str().unwrap(),
            "--from",
            "yaml",
            "--json",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin_bad
        .stdin
        .take()
        .unwrap()
        .write_all("tag: \"é😀!\"\ncount: 7\nids:\n  - 1\n  - 1.0\n".as_bytes())
        .unwrap();
    let stdin_bad_out = stdin_bad.wait_with_output().unwrap();
    assert_eq!(stdin_bad_out.status.code(), Some(1));
    let stdin_bad_txt = String::from_utf8(stdin_bad_out.stdout).unwrap();
    assert!(parse_json(&stdin_bad_txt).is_ok());
    assert!(stdin_bad_txt.contains("\"path\":\"-\""));
    assert!(stdin_bad_txt.contains("\"path\":\"$.tag\",\"keyword\":\"maxLength\""));
    assert!(stdin_bad_txt.contains("\"path\":\"$.count\",\"keyword\":\"multipleOf\""));
    assert!(stdin_bad_txt.contains("\"path\":\"$.ids\",\"keyword\":\"uniqueItems\""));

    // 5. Batch `-r` directory validation against `--schema` placed inside the walked dir (auto-excluded).
    let batch_dir = dir.path().join("batch_configs");
    fs::create_dir_all(batch_dir.join("sub")).unwrap();
    let in_dir_schema = batch_dir.join("schema.json");
    fs::write(
        &in_dir_schema,
        r#"{"type":"object","required":["port"],"properties":{"port":{"type":"integer","minimum":1}},"additionalProperties":false}"#,
    )
    .unwrap();
    fs::write(batch_dir.join("a_ok.json"), r#"{"port":80}"#).unwrap();
    fs::write(batch_dir.join("sub").join("b_ok.yaml"), "port: 443\n").unwrap();
    fs::write(batch_dir.join("sub").join("c_bad.toml"), "port = 0\n").unwrap();

    let batch_res = Command::new(bin)
        .args([
            "validate",
            "-r",
            "--schema",
            in_dir_schema.to_str().unwrap(),
            "--json",
            batch_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(batch_res.status.code(), Some(1));
    let batch_json = String::from_utf8(batch_res.stdout).unwrap();
    assert!(parse_json(&batch_json).is_ok());
    // Schema file itself was excluded automatically -> exactly 3 data files validated: 2 passed, 1 failed.
    assert!(batch_json.contains("\"total\":3"), "batch:\n{batch_json}");
    assert!(batch_json.contains("\"passed\":2"), "batch:\n{batch_json}");
    assert!(batch_json.contains("\"failed\":1"), "batch:\n{batch_json}");
    assert!(batch_json.contains("\"path\":\"$.port\",\"keyword\":\"minimum\""));

    // 6. Malformed, overly deep, missing, and unsupported --schema files exit 2.
    let malformed_schema = dir.path().join("bad.schema.json");
    fs::write(&malformed_schema, r#"{"multipleOf": 0}"#).unwrap();
    let bad_schema_res = Command::new(bin)
        .args([
            "validate",
            "--schema",
            malformed_schema.to_str().unwrap(),
            unicode_ok.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_schema_res.status.code(), Some(2));

    let missing_schema_res = Command::new(bin)
        .args([
            "validate",
            "--schema",
            dir.path().join("no_such_schema.json").to_str().unwrap(),
            unicode_ok.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(missing_schema_res.status.code(), Some(2));

    let deep_schema_path = dir.path().join("deep.schema.json");
    let deep_json = format!("{}{}{}", "{\"not\":".repeat(130), "true", "}".repeat(130));
    fs::write(&deep_schema_path, deep_json).unwrap();
    let deep_res = Command::new(bin)
        .args([
            "validate",
            "--schema",
            deep_schema_path.to_str().unwrap(),
            unicode_ok.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(deep_res.status.code(), Some(2));

    // 7. All 4 shells expose `--schema` (`-l schema` for fish).
    for (shell, needle) in [
        ("bash", "--schema"),
        ("zsh", "--schema"),
        ("fish", "-l schema"),
        ("powershell", "--schema"),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        assert!(
            script.contains(needle),
            "{shell} completion missing '{needle}'"
        );
    }
}

#[test]
fn cli_query_group_by_aggregations_across_formats_and_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempWorkDir::new("query-group-by");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. JSONL: single-positional `convto query <file> --where ... --group-by ... --avg/--min/--max --sort-by`.
    let jsonl = dir.path().join("metrics.jsonl");
    fs::write(
        &jsonl,
        concat!(
            "{\"arch\":\"x86_64\",\"ok\":true,\"wall_ms\":12.5,\"bytes\":100}\n",
            "{\"arch\":\"aarch64\",\"ok\":true,\"wall_ms\":8.0,\"bytes\":200}\n",
            "{\"arch\":\"x86_64\",\"ok\":true,\"wall_ms\":17.5,\"bytes\":300}\n",
            "{\"arch\":\"x86_64\",\"ok\":false,\"wall_ms\":999.0,\"bytes\":999}\n",
            "{\"arch\":\"aarch64\",\"ok\":true,\"wall_ms\":12.0,\"bytes\":250}\n",
            "{\"ok\":true,\"wall_ms\":null,\"bytes\":50}\n",
        ),
    )
    .unwrap();

    let jsonl_out = Command::new(bin)
        .args([
            "query",
            jsonl.to_str().unwrap(),
            "--where",
            "ok==true",
            "--group-by",
            "arch",
            "--sum",
            "bytes",
            "--avg",
            "wall_ms",
            "--min",
            "wall_ms",
            "--max",
            "wall_ms",
            "--sort-by",
            "avg",
            "--compact",
        ])
        .output()
        .unwrap();
    assert_eq!(
        jsonl_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&jsonl_out.stderr)
    );
    assert_eq!(
        String::from_utf8(jsonl_out.stdout).unwrap(),
        concat!(
            "[",
            "{\"key\":\"aarch64\",\"count\":2,\"sum\":450,\"avg\":10.0,\"min\":8.0,\"max\":12.0},",
            "{\"key\":\"x86_64\",\"count\":2,\"sum\":400,\"avg\":15.0,\"min\":12.5,\"max\":17.5},",
            "{\"key\":null,\"count\":1,\"sum\":50,\"avg\":null,\"min\":null,\"max\":null}",
            "]\n"
        )
    );

    // 2. JSON with nested expression (`$.events`) + dotted group-by key + --sort-by count --desc + --limit.
    let json_path = dir.path().join("events.json");
    fs::write(
        &json_path,
        r#"{
          "events": [
            {"host": {"region": "us-east"}, "bytes": 100},
            {"host": {"region": "eu-west"}, "bytes": 400},
            {"host": {"region": "us-east"}, "bytes": 200},
            {"host": {"region": "us-east"}, "bytes": 300},
            {"host": {"region": "ap-south"}, "bytes": 50}
          ]
        }"#,
    )
    .unwrap();
    let json_out = Command::new(bin)
        .args([
            "query",
            "$.events",
            json_path.to_str().unwrap(),
            "--group-by",
            "host.region",
            "--sum",
            "bytes",
            "--sort-by",
            "count",
            "--desc",
            "--limit",
            "2",
            "--format",
            "jsonl",
        ])
        .output()
        .unwrap();
    assert_eq!(json_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(json_out.stdout).unwrap(),
        "{\"key\":\"us-east\",\"count\":3,\"sum\":600}\n{\"key\":\"eu-west\",\"count\":1,\"sum\":400}\n"
    );

    // 3. CSV with numeric string coercion + --format csv + --format yaml + --format toml.
    let csv_path = dir.path().join("sales.csv");
    fs::write(
        &csv_path,
        "region,revenue\nus,10.5\neu,40\nus,19.5\neu,20\n",
    )
    .unwrap();

    let csv_out = Command::new(bin)
        .args([
            "query",
            csv_path.to_str().unwrap(),
            "--group-by",
            "region",
            "--sum",
            "revenue",
            "--avg",
            "revenue",
            "--min",
            "revenue",
            "--max",
            "revenue",
            "--sort-by",
            "sum",
            "--desc",
            "--format",
            "csv",
        ])
        .output()
        .unwrap();
    assert_eq!(
        csv_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&csv_out.stderr)
    );
    assert_eq!(
        String::from_utf8(csv_out.stdout).unwrap(),
        "key,count,sum,avg,min,max\neu,2,60,30,20,40\nus,2,30,15,10.5,19.5\n"
    );

    let toml_out = Command::new(bin)
        .args([
            "query",
            csv_path.to_str().unwrap(),
            "--group-by",
            "region",
            "--sum",
            "revenue",
            "--format",
            "toml",
        ])
        .output()
        .unwrap();
    assert_eq!(toml_out.status.code(), Some(0));
    let toml_txt = String::from_utf8(toml_out.stdout).unwrap();
    assert!(convto::data::parse_toml(&toml_txt).is_ok(), "{toml_txt}");
    assert!(toml_txt.contains("key = \"us\""));
    assert!(toml_txt.contains("key = \"eu\""));

    // 4. YAML input + --offset/--limit + --format yaml.
    let yaml_path = dir.path().join("jobs.yaml");
    fs::write(
        &yaml_path,
        "- tier: gold\n  ms: 10\n- tier: silver\n  ms: 30\n- tier: bronze\n  ms: 50\n- tier: gold\n  ms: 20\n",
    )
    .unwrap();
    let yaml_out = Command::new(bin)
        .args([
            "query",
            yaml_path.to_str().unwrap(),
            "--group-by",
            "tier",
            "--avg",
            "ms",
            "--sort-by",
            "key",
            "--offset",
            "1",
            "--limit",
            "2",
            "--format",
            "yaml",
        ])
        .output()
        .unwrap();
    assert_eq!(yaml_out.status.code(), Some(0));
    let yaml_txt = String::from_utf8(yaml_out.stdout).unwrap();
    let parsed_yaml = convto::data::parse_yaml(&yaml_txt).unwrap();
    assert_eq!(
        parsed_yaml,
        parse_json(
            r#"[{"key":"gold","count":2,"avg":15.0},{"key":"silver","count":1,"avg":30.0}]"#
        )
        .unwrap()
    );

    // 5. Stdin `-` with `--from jsonl` and default JSON.
    let mut child = Command::new(bin)
        .args([
            "query",
            "-",
            "--from",
            "jsonl",
            "--group-by",
            "status",
            "--avg",
            "ms",
            "--sort-by",
            "count",
            "--desc",
            "--compact",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"{\"status\":200,\"ms\":10}\n{\"status\":500,\"ms\":80}\n{\"status\":200,\"ms\":20}\n",
        )
        .unwrap();
    let pipe_out = child.wait_with_output().unwrap();
    assert_eq!(
        pipe_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&pipe_out.stderr)
    );
    assert_eq!(
        String::from_utf8(pipe_out.stdout).unwrap(),
        "[{\"key\":200,\"count\":2,\"avg\":15.0},{\"key\":500,\"count\":1,\"avg\":80.0}]\n"
    );

    // 6. Clean exit-2 errors for missing --group-by or conflicting flags.
    for bad_args in [
        vec!["query", "$", jsonl.to_str().unwrap(), "--sum", "bytes"],
        vec!["query", "$", jsonl.to_str().unwrap(), "--avg", "wall_ms"],
        vec!["query", "$", jsonl.to_str().unwrap(), "--min", "wall_ms"],
        vec!["query", "$", jsonl.to_str().unwrap(), "--max", "wall_ms"],
        vec![
            "query",
            jsonl.to_str().unwrap(),
            "--group-by",
            "arch",
            "--count",
        ],
        vec![
            "query",
            jsonl.to_str().unwrap(),
            "--group-by",
            "arch",
            "--select",
            "arch",
        ],
        vec!["query", json_path.to_str().unwrap(), "--group-by", "events"],
    ] {
        let res = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, got {:?} stderr={}",
            res.status.code(),
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // 7. All 4 shells expose --group-by, --sum, --avg, --min, and --max.
    for (shell, expected) in [
        ("bash", ["--group-by", "--sum", "--avg", "--min", "--max"]),
        ("zsh", ["--group-by", "--sum", "--avg", "--min", "--max"]),
        (
            "fish",
            ["-l group-by", "-l sum", "-l avg", "-l min", "-l max"],
        ),
        (
            "powershell",
            ["--group-by", "--sum", "--avg", "--min", "--max"],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_flatten_and_unflatten_across_formats_stdin_and_guards() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempWorkDir::new("flatten-unflatten");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Exact round-trip `convto flatten --preserve-empty` -> `convto unflatten -` on nested objects,
    //    arrays, matrices, nulls, and empty containers.
    let nested_path = dir.path().join("config.json");
    let nested_src = r#"{
      "server": {
        "host": "localhost",
        "ports": [8080, 8443],
        "tls": {"enabled": true, "cert": null}
      },
      "empty_obj": {},
      "empty_arr": [],
      "users": [
        {"name": "alice", "roles": ["admin", "dev"]},
        {"name": "bob", "roles": ["viewer"]}
      ]
    }"#;
    fs::write(&nested_path, nested_src).unwrap();

    let flat_out = Command::new(bin)
        .args(["flatten", "--preserve-empty", nested_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        flat_out.status.code(),
        Some(0),
        "flatten stderr: {}",
        String::from_utf8_lossy(&flat_out.stderr)
    );
    let flat_txt = String::from_utf8(flat_out.stdout).unwrap();
    assert!(flat_txt.contains("\"server.ports.0\": 8080"));
    assert!(flat_txt.contains("\"server.host\": \"localhost\""));
    assert!(flat_txt.contains("\"empty_obj\": {}"));
    assert!(flat_txt.contains("\"empty_arr\": []"));

    let mut unflat_child = Command::new(bin)
        .args(["unflatten", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    unflat_child
        .stdin
        .take()
        .unwrap()
        .write_all(flat_txt.as_bytes())
        .unwrap();
    let unflat_out = unflat_child.wait_with_output().unwrap();
    assert_eq!(
        unflat_out.status.code(),
        Some(0),
        "unflatten stderr: {}",
        String::from_utf8_lossy(&unflat_out.stderr)
    );
    assert_eq!(
        parse_json(&String::from_utf8(unflat_out.stdout).unwrap()).unwrap(),
        parse_json(nested_src).unwrap()
    );

    // 2. Output formats: env (with custom --delimiter _), csv/tsv (key,value rows), yaml, toml, ini,
    //    and atomic -o/--out with --json status report.
    let yaml_in = dir.path().join("app.yaml");
    fs::write(
        &yaml_in,
        "db:\n  host: localhost\n  port: 5432\nserver:\n  ports:\n    - 8080\n    - 8443\n",
    )
    .unwrap();

    let env_out = Command::new(bin)
        .args([
            "flatten",
            "--delimiter",
            "_",
            "--format",
            "env",
            "--sort-keys",
            yaml_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(env_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(env_out.stdout).unwrap(),
        "db_host=localhost\ndb_port=5432\nserver_ports_0=8080\nserver_ports_1=8443\n"
    );

    let csv_file = dir.path().join("flat.csv");
    let csv_write = Command::new(bin)
        .args([
            "flatten",
            "--sort-keys",
            "--json",
            "-o",
            csv_file.to_str().unwrap(),
            yaml_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(csv_write.status.code(), Some(0));
    let csv_status = String::from_utf8(csv_write.stdout).unwrap();
    assert!(csv_status.contains("\"status\":\"ok\""));
    assert!(csv_status.contains("\"format\":\"csv\""));
    let csv_contents = fs::read_to_string(&csv_file).unwrap();
    assert_eq!(
        csv_contents,
        "key,value\ndb.host,localhost\ndb.port,5432\nserver.ports.0,8080\nserver.ports.1,8443\n"
    );

    // Unflatten CSV key,value file directly into YAML via -o atomic write.
    let nested_yaml_out = dir.path().join("rebuilt.yaml");
    let unflat_csv = Command::new(bin)
        .args([
            "unflatten",
            csv_file.to_str().unwrap(),
            "-o",
            nested_yaml_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(unflat_csv.status.code(), Some(0));
    let rebuilt_yaml =
        convto::data::parse_yaml(&fs::read_to_string(&nested_yaml_out).unwrap()).unwrap();
    assert_eq!(
        rebuilt_yaml,
        parse_json(
            r#"{"db":{"host":"localhost","port":"5432"},"server":{"ports":["8080","8443"]}}"#
        )
        .unwrap()
    );

    // TOML, XML, INI, JSONL, TSV inputs flatten cleanly too.
    let toml_in = dir.path().join("cfg.toml");
    fs::write(&toml_in, "[pkg]\nname = \"convto\"\nports = [80, 443]\n").unwrap();
    let toml_flat = Command::new(bin)
        .args([
            "flatten",
            "--to",
            "ini",
            "--compact",
            toml_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(toml_flat.status.code(), Some(0));
    let ini_txt = String::from_utf8(toml_flat.stdout).unwrap();
    assert!(ini_txt.contains("pkg.name=convto"));
    assert!(ini_txt.contains("pkg.ports.0=80"));

    // 3. --no-arrays treats numeric segments as object keys and allows high numeric IDs (> 10_000).
    let ids_path = dir.path().join("ids.json");
    fs::write(
        &ids_path,
        r#"{"users.90210.name":"alice","users.90211.name":"bob"}"#,
    )
    .unwrap();
    let no_arr_out = Command::new(bin)
        .args([
            "unflatten",
            "--no-arrays",
            "--compact",
            ids_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(no_arr_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(no_arr_out.stdout).unwrap(),
        "{\"users\":{\"90210\":{\"name\":\"alice\"},\"90211\":{\"name\":\"bob\"}}}\n"
    );

    // 4. Clean exit-2 guards: empty delimiter, structural conflicts, DoS array index > 10_000.
    let conflict_scalar = dir.path().join("conflict_scalar.json");
    fs::write(&conflict_scalar, r#"{"a": 1, "a.b": 2}"#).unwrap();

    let conflict_mixed = dir.path().join("conflict_mixed.json");
    fs::write(&conflict_mixed, r#"{"a.0": 1, "a.b": 2}"#).unwrap();

    for bad_args in [
        vec!["flatten", "--delimiter", "", nested_path.to_str().unwrap()],
        vec!["unflatten", "--delimiter", "", ids_path.to_str().unwrap()],
        vec!["unflatten", conflict_scalar.to_str().unwrap()],
        vec!["unflatten", conflict_mixed.to_str().unwrap()],
        vec!["unflatten", ids_path.to_str().unwrap()],
        vec!["flatten", "--no-arrays", nested_path.to_str().unwrap()],
        vec!["unflatten", "--preserve-empty", ids_path.to_str().unwrap()],
    ] {
        let res = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, got {:?} stderr={}",
            res.status.code(),
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // 5. All 4 shells expose flatten, unflatten, --delimiter, --preserve-empty, and --no-arrays.
    for (shell, expected) in [
        (
            "bash",
            [
                "flatten",
                "unflatten",
                "--delimiter",
                "--preserve-empty",
                "--no-arrays",
            ],
        ),
        (
            "zsh",
            [
                "flatten",
                "unflatten",
                "--delimiter",
                "--preserve-empty",
                "--no-arrays",
            ],
        ),
        (
            "fish",
            [
                "flatten",
                "unflatten",
                "-l delimiter",
                "-l preserve-empty",
                "-l no-arrays",
            ],
        ),
        (
            "powershell",
            [
                "flatten",
                "unflatten",
                "--delimiter",
                "--preserve-empty",
                "--no-arrays",
            ],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_rfc6902_json_patch_end_to_end() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempWorkDir::new("rfc6902-patch");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. Cross-format YAML doc patched with JSON patch (all 6 ops + ~0/~1 escapes + `-` append) -> atomic `-o`.
    let yaml_doc = dir.path().join("config.yaml");
    fs::write(
        &yaml_doc,
        "\"a/b\": 1\n\"c~d\": old\nports:\n  - 80\n  - 443\nmeta:\n  env: staging\n  temp: dropme\n",
    )
    .unwrap();
    let json_patch = dir.path().join("changes.json");
    fs::write(
        &json_patch,
        r#"[
          {"op": "test",    "path": "/a~1b",       "value": 1},
          {"op": "replace", "path": "/c~0d",       "value": "new"},
          {"op": "add",     "path": "/ports/-",    "value": 8080},
          {"op": "copy",    "path": "/env_backup", "from": "/meta/env"},
          {"op": "move",    "path": "/moved_temp", "from": "/meta/temp"},
          {"op": "remove",  "path": "/ports/0"}
        ]"#,
    )
    .unwrap();

    // Dry-run `--check --json` exits 0 without creating any output file.
    let check_ok = Command::new(bin)
        .args([
            "patch",
            "--check",
            "--json",
            yaml_doc.to_str().unwrap(),
            json_patch.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        check_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&check_ok.stderr)
    );
    let check_txt = String::from_utf8(check_ok.stdout).unwrap();
    assert!(check_txt.contains("\"status\":\"ok\""));
    assert!(check_txt.contains("\"ops_applied\":6"));

    let out_json = dir.path().join("patched.json");
    let apply_out = Command::new(bin)
        .args([
            "patch",
            yaml_doc.to_str().unwrap(),
            json_patch.to_str().unwrap(),
            "-o",
            out_json.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        apply_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&apply_out.stderr)
    );
    let patched_val = parse_json(&fs::read_to_string(&out_json).unwrap()).unwrap();
    assert_eq!(
        patched_val,
        parse_json(
            r#"{
              "a/b": 1,
              "c~d": "new",
              "ports": [443, 8080],
              "meta": {"env": "staging"},
              "env_backup": "staging",
              "moved_temp": "dropme"
            }"#
        )
        .unwrap()
    );

    // 2. TOML document patched `--in-place` with a YAML patch file.
    let toml_doc = dir.path().join("app.toml");
    fs::write(&toml_doc, "name = \"convto\"\nversion = \"0.8.0\"\n").unwrap();
    let yaml_patch = dir.path().join("bump.yaml");
    fs::write(
        &yaml_patch,
        "- op: test\n  path: /version\n  value: \"0.8.0\"\n- op: replace\n  path: /version\n  value: \"0.9.0\"\n",
    )
    .unwrap();
    let ip_res = Command::new(bin)
        .args([
            "patch",
            "--in-place",
            toml_doc.to_str().unwrap(),
            yaml_patch.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(ip_res.status.code(), Some(0));
    let updated_toml = convto::data::parse_toml(&fs::read_to_string(&toml_doc).unwrap()).unwrap();
    assert_eq!(
        updated_toml,
        parse_json(r#"{"name":"convto","version":"0.9.0"}"#).unwrap()
    );

    // 3. Atomic transactional failure on `test` mismatch: exits 1 and leaves BOTH `--in-place`
    //    source and `-o` destination untouched even after earlier `replace` ops!
    let atomic_doc = dir.path().join("atomic.json");
    let orig_atomic = "{\"ver\":1,\"mode\":\"safe\"}\n";
    fs::write(&atomic_doc, orig_atomic).unwrap();
    let dest_sentinel = dir.path().join("dest_untouched.json");
    let orig_dest = "{\"sentinel\":true}\n";
    fs::write(&dest_sentinel, orig_dest).unwrap();

    let failing_toml_patch = dir.path().join("fail.toml");
    fs::write(
        &failing_toml_patch,
        "[[ops]]\nop = \"replace\"\npath = \"/ver\"\nvalue = 2\n\n[[ops]]\nop = \"test\"\npath = \"/mode\"\nvalue = \"unsafe\"\n",
    )
    .unwrap();

    let fail_out = Command::new(bin)
        .args([
            "patch",
            "--json",
            atomic_doc.to_str().unwrap(),
            failing_toml_patch.to_str().unwrap(),
            "-o",
            dest_sentinel.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(1));
    let fail_json = String::from_utf8(fail_out.stdout).unwrap();
    assert!(fail_json.contains("\"status\":\"test_failed\""));
    assert!(fail_json.contains("\"path\":\"/mode\""));
    assert_eq!(fs::read_to_string(&dest_sentinel).unwrap(), orig_dest);

    let fail_ip = Command::new(bin)
        .args([
            "patch",
            "--in-place",
            atomic_doc.to_str().unwrap(),
            failing_toml_patch.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(fail_ip.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&atomic_doc).unwrap(), orig_atomic);

    // 4. Stdin `-` with `--from yaml` and `--to json --compact`.
    let mut stdin_child = Command::new(bin)
        .args([
            "patch",
            "--from",
            "yaml",
            "--to",
            "json",
            "--compact",
            "-",
            yaml_patch.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin_child
        .stdin
        .take()
        .unwrap()
        .write_all(b"name: piped\nversion: \"0.8.0\"\n")
        .unwrap();
    let stdin_out = stdin_child.wait_with_output().unwrap();
    assert_eq!(stdin_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(stdin_out.stdout).unwrap(),
        "{\"name\":\"piped\",\"version\":\"0.9.0\"}\n"
    );

    // 5. Exit-2 guards: malformed patch, invalid `~2` escape, leading-zero index, self-move cycle.
    let bad_escape = dir.path().join("bad_esc.json");
    fs::write(&bad_escape, r#"[{"op":"add","path":"/a~2b","value":1}]"#).unwrap();
    let bad_idx = dir.path().join("bad_idx.json");
    fs::write(&bad_idx, r#"[{"op":"add","path":"/ports/01","value":9}]"#).unwrap();
    let bad_move = dir.path().join("bad_move.json");
    fs::write(
        &bad_move,
        r#"[{"op":"move","from":"/meta","path":"/meta/sub"}]"#,
    )
    .unwrap();
    let bad_shape = dir.path().join("bad_shape.json");
    fs::write(&bad_shape, r#"{"op":"add","path":"/x","value":1}"#).unwrap();

    for patch_file_path in [&bad_escape, &bad_idx, &bad_move, &bad_shape] {
        let res = Command::new(bin)
            .args([
                "patch",
                yaml_doc.to_str().unwrap(),
                patch_file_path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {}, got {:?} stderr={}",
            patch_file_path.display(),
            res.status.code(),
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // 6. All 4 shells expose `patch`.
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        assert!(
            script.contains("patch"),
            "{shell} completion missing 'patch'"
        );
    }
}

#[test]
fn cli_redact_secrets_and_pii_across_formats_and_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempWorkDir::new("redact-multi-format");
    let bin = env!("CARGO_BIN_EXE_convto");

    // 1. .env with --default-secrets --keep-prefix 4 --output safe.env + idempotent --presets --report --fail-if-found.
    let env_in = dir.path().join("prod.env");
    let env_safe = dir.path().join("safe.env");
    fs::write(
        &env_in,
        concat!(
            "APP_NAME=convto\n",
            "WEDNESDAY_MODE=enabled\n",
            "DATABASE_DSN=postgres://admin:supersecret@db.internal:5432/app\n",
            "GITHUB_TOKEN=ghp_1234567890abcdef123456\n",
            "EMPTY_SECRET=\n",
        ),
    )
    .unwrap();

    let env_out = Command::new(bin)
        .args([
            "redact",
            env_in.to_str().unwrap(),
            "--default-secrets",
            "--keep-prefix",
            "4",
            "--output",
            env_safe.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        env_out.status.code(),
        Some(0),
        "env redact stderr: {}",
        String::from_utf8_lossy(&env_out.stderr)
    );
    let safe_txt = fs::read_to_string(&env_safe).unwrap();
    assert!(safe_txt.contains("APP_NAME=convto"), "{safe_txt}");
    assert!(safe_txt.contains("WEDNESDAY_MODE=enabled"), "{safe_txt}");
    assert!(
        safe_txt.contains("DATABASE_DSN=post[REDACTED]"),
        "{safe_txt}"
    );
    assert!(
        safe_txt.contains("GITHUB_TOKEN=ghp_[REDACTED]"),
        "{safe_txt}"
    );
    assert!(
        !safe_txt.contains("supersecret"),
        "leaked secret: {safe_txt}"
    );
    assert!(
        !safe_txt.contains("1234567890abcdef"),
        "leaked token: {safe_txt}"
    );

    // Re-scanning the already-redacted .env with --presets --report --fail-if-found exits 0 (idempotent).
    let rescan = Command::new(bin)
        .args([
            "redact",
            env_safe.to_str().unwrap(),
            "--presets",
            "--report",
            "--fail-if-found",
        ])
        .output()
        .unwrap();
    assert_eq!(
        rescan.status.code(),
        Some(0),
        "idempotent rescan failed: stdout={} stderr={}",
        String::from_utf8_lossy(&rescan.stdout),
        String::from_utf8_lossy(&rescan.stderr)
    );
    let rescan_txt = String::from_utf8(rescan.stdout).unwrap();
    assert!(rescan_txt.contains("Redacted 0 values."), "{rescan_txt}");

    // 2. TOML with --default-secrets --report --json --fail-if-found exits 1 and leaks zero secret values.
    let toml_in = dir.path().join("secrets.toml");
    fs::write(
        &toml_in,
        concat!(
            "app = \"demo\"\n",
            "\n",
            "[auth]\n",
            "client_secret = \"ultra-sensitive-client-value\"\n",
            "aws_note = \"AKIAIOSFODNN7EXAMPLE\"\n",
            "private_pem = \"-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqh\\n-----END PRIVATE KEY-----\"\n",
        ),
    )
    .unwrap();
    let toml_report = Command::new(bin)
        .args([
            "redact",
            toml_in.to_str().unwrap(),
            "--default-secrets",
            "--report",
            "--json",
            "--fail-if-found",
        ])
        .output()
        .unwrap();
    assert_eq!(
        toml_report.status.code(),
        Some(1),
        "expected exit 1, stderr: {}",
        String::from_utf8_lossy(&toml_report.stderr)
    );
    let report_json = String::from_utf8(toml_report.stdout).unwrap();
    let report_err = String::from_utf8(toml_report.stderr).unwrap();
    assert!(
        parse_json(&report_json).is_ok(),
        "invalid JSON:\n{report_json}"
    );
    assert!(
        report_json.contains("\"redacted_count\":3"),
        "{report_json}"
    );
    assert!(
        report_json.contains("\"$.auth.client_secret\""),
        "{report_json}"
    );
    assert!(report_json.contains("\"$.auth.aws_note\""), "{report_json}");
    assert!(
        report_json.contains("\"$.auth.private_pem\""),
        "{report_json}"
    );
    for leaked in [
        "ultra-sensitive-client-value",
        "AKIAIOSFODNN7EXAMPLE",
        "MIIEvQIBADANBgkqh",
    ] {
        assert!(!report_json.contains(leaked), "leaked {leaked} in stdout");
        assert!(!report_err.contains(leaked), "leaked {leaked} in stderr");
    }

    // 3. YAML -> JSON with --keys, --key-contains, --paths (JSON Pointer + wildcard dot path),
    //    --replacement, and multi-byte UTF-8 --keep-prefix 2.
    let yaml_in = dir.path().join("app.yaml");
    fs::write(
        &yaml_in,
        concat!(
            "auth:\n",
            "  token: \"é😀my-secret\"\n",
            "  public_id: \"pub-123\"\n",
            "custom_pin: \"9876\"\n",
            "user_credit_card: \"4111-1111\"\n",
            "users:\n",
            "  - name: alice\n",
            "    ssn: \"123-45-6789\"\n",
            "  - name: bob\n",
            "    ssn: \"987-65-4321\"\n",
        ),
    )
    .unwrap();
    let yaml_out = Command::new(bin)
        .args([
            "redact",
            yaml_in.to_str().unwrap(),
            "-t",
            "json",
            "--compact",
            "--keys",
            "custom_pin",
            "--key-contains",
            "credit",
            "--paths",
            "/auth/token,users[*].ssn",
            "--replacement",
            "[MASKED]",
            "--keep-prefix",
            "2",
        ])
        .output()
        .unwrap();
    assert_eq!(
        yaml_out.status.code(),
        Some(0),
        "yaml redact stderr: {}",
        String::from_utf8_lossy(&yaml_out.stderr)
    );
    let yaml_json = String::from_utf8(yaml_out.stdout).unwrap();
    let parsed = parse_json(&yaml_json).unwrap();
    assert_eq!(
        parsed,
        parse_json(
            r#"{
              "auth":{"token":"é😀[MASKED]","public_id":"pub-123"},
              "custom_pin":"98[MASKED]",
              "user_credit_card":"41[MASKED]",
              "users":[
                {"name":"alice","ssn":"12[MASKED]"},
                {"name":"bob","ssn":"98[MASKED]"}
              ]
            }"#
        )
        .unwrap()
    );

    // 4. CSV + JSONL redaction (including Bearer and sk- value prefix detection) + XML @attr.
    let csv_in = dir.path().join("rows.csv");
    fs::write(
        &csv_in,
        "user,api_key,note\nalice,sk-live-secret999,hello\nbob,plain-val,Bearer eyJhbGciOi\n",
    )
    .unwrap();
    let csv_out = Command::new(bin)
        .args(["redact", csv_in.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(csv_out.status.code(), Some(0));
    let csv_txt = String::from_utf8(csv_out.stdout).unwrap();
    assert!(csv_txt.contains("alice,[REDACTED],hello"), "{csv_txt}");
    assert!(csv_txt.contains("bob,[REDACTED],[REDACTED]"), "{csv_txt}");

    let jsonl_in = dir.path().join("events.jsonl");
    fs::write(
        &jsonl_in,
        concat!(
            "{\"event\":\"login\",\"authorization\":\"Bearer topsecret123\"}\n",
            "{\"event\":\"call\",\"note\":\"sk-proj-abc12345\"}\n",
        ),
    )
    .unwrap();
    let jsonl_out = Command::new(bin)
        .args(["redact", jsonl_in.to_str().unwrap(), "--fail-if-found"])
        .output()
        .unwrap();
    assert_eq!(jsonl_out.status.code(), Some(1));
    let jsonl_txt = String::from_utf8(jsonl_out.stdout).unwrap();
    assert!(
        jsonl_txt.contains("\"authorization\":\"[REDACTED]\""),
        "{jsonl_txt}"
    );
    assert!(jsonl_txt.contains("\"note\":\"[REDACTED]\""), "{jsonl_txt}");
    assert!(!jsonl_txt.contains("topsecret123"));
    assert!(!jsonl_txt.contains("sk-proj-abc12345"));

    let xml_in = dir.path().join("cfg.xml");
    fs::write(
        &xml_in,
        "<service api_key=\"secret-attr\"><name>edge</name><password>pw123</password></service>",
    )
    .unwrap();
    let xml_out = Command::new(bin)
        .args([
            "redact",
            xml_in.to_str().unwrap(),
            "--to",
            "json",
            "--compact",
        ])
        .output()
        .unwrap();
    assert_eq!(xml_out.status.code(), Some(0));
    let xml_json = String::from_utf8(xml_out.stdout).unwrap();
    assert!(
        xml_json.contains("\"@api_key\":\"[REDACTED]\""),
        "{xml_json}"
    );
    assert!(
        xml_json.contains("\"password\":\"[REDACTED]\""),
        "{xml_json}"
    );
    assert!(xml_json.contains("\"name\":\"edge\""), "{xml_json}");

    // 5. Stdin `-` with `--from yaml --to json --pretty --sort-keys`.
    let mut stdin_child = Command::new(bin)
        .args([
            "redact",
            "-",
            "--from",
            "yaml",
            "--to",
            "json",
            "--pretty",
            "--sort-keys",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin_child
        .stdin
        .take()
        .unwrap()
        .write_all(b"zeta: ok\nalpha_password: s3cr3t\n")
        .unwrap();
    let stdin_out = stdin_child.wait_with_output().unwrap();
    assert_eq!(
        stdin_out.status.code(),
        Some(0),
        "stdin stderr: {}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    let stdin_txt = String::from_utf8(stdin_out.stdout).unwrap();
    assert_eq!(
        stdin_txt,
        "{\n  \"alpha_password\": \"[REDACTED]\",\n  \"zeta\": \"ok\"\n}\n"
    );

    // 6. Exit-2 guards: empty --keys, invalid --paths, conflicting --pretty + --compact, missing file.
    for bad_args in [
        vec!["redact", yaml_in.to_str().unwrap(), "--keys", " , "],
        vec!["redact", yaml_in.to_str().unwrap(), "--paths", "/a~2b"],
        vec!["redact", yaml_in.to_str().unwrap(), "--pretty", "--compact"],
        vec!["redact", dir.path().join("missing.json").to_str().unwrap()],
    ] {
        let res = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, got {:?} stderr={}",
            res.status.code(),
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // 7. All 4 shells expose `redact` and its flags.
    for (shell, expected) in [
        (
            "bash",
            [
                "redact",
                "--default-secrets",
                "--keep-prefix",
                "--fail-if-found",
            ],
        ),
        (
            "zsh",
            [
                "redact",
                "--default-secrets",
                "--keep-prefix",
                "--fail-if-found",
            ],
        ),
        (
            "fish",
            [
                "redact",
                "-l default-secrets",
                "-l keep-prefix",
                "-l fail-if-found",
            ],
        ),
        (
            "powershell",
            [
                "redact",
                "--default-secrets",
                "--keep-prefix",
                "--fail-if-found",
            ],
        ),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}

#[test]
fn cli_diff_patch_export_round_trips_into_convto_patch_cross_format() {
    let dir = TempWorkDir::new("cli-diff-patch");
    let bin = env!("CARGO_BIN_EXE_convto");

    let left_yaml = dir.path().join("old.yaml");
    let right_toml = dir.path().join("new.toml");
    let patch_file = dir.path().join("changes.patch.json");
    let patched_toml = dir.path().join("patched.toml");

    fs::write(
        &left_yaml,
        "service:\n  name: api\n  port: 8080\n  legacy: true\ntags:\n  - alpha\n  - beta\n  - gamma\n",
    )
    .unwrap();
    fs::write(
        &right_toml,
        "tags = [\"alpha\", \"beta-v2\"]\n\n[service]\nname = \"api\"\nport = 9090\ntls = true\n",
    )
    .unwrap();

    // 1. Generate guarded RFC 6902 patch atomically via -o (exit 1 = differences found).
    let diff_out = Command::new(bin)
        .args(["diff", "--patch", "--test-ops", "-o"])
        .arg(&patch_file)
        .arg(&left_yaml)
        .arg(&right_toml)
        .output()
        .unwrap();
    assert_eq!(
        diff_out.status.code(),
        Some(1),
        "stderr={}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    assert!(diff_out.stdout.is_empty());
    let patch_text = fs::read_to_string(&patch_file).unwrap();
    assert!(patch_text.contains("\"op\": \"test\""), "{patch_text}");
    assert!(patch_text.contains("\"op\": \"replace\""), "{patch_text}");
    assert!(patch_text.contains("\"op\": \"remove\""), "{patch_text}");
    assert!(patch_text.contains("\"op\": \"add\""), "{patch_text}");

    // 2. Apply generated patch directly to old.yaml and emit TOML; result must equal new.toml.
    let patch_out = Command::new(bin)
        .args(["patch", "--to", "toml", "-o"])
        .arg(&patched_toml)
        .arg(&left_yaml)
        .arg(&patch_file)
        .output()
        .unwrap();
    assert_eq!(
        patch_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&patch_out.stderr)
    );

    // 3. Semantic diff between patched.toml and new.toml must return exit 0 and empty `[]`.
    let verify_out = Command::new(bin)
        .args(["diff", "--format=patch"])
        .arg(&patched_toml)
        .arg(&right_toml)
        .output()
        .unwrap();
    assert_eq!(verify_out.status.code(), Some(0));
    assert_eq!(String::from_utf8(verify_out.stdout).unwrap(), "[]\n");

    // 4. Applying the --test-ops patch to a drifted left file fails cleanly with exit 1.
    let drifted_yaml = dir.path().join("drifted.yaml");
    fs::write(
        &drifted_yaml,
        "service:\n  name: api\n  port: 7777\n  legacy: true\ntags:\n  - alpha\n  - beta\n  - gamma\n",
    )
    .unwrap();
    let drift_out = Command::new(bin)
        .args(["patch", "--check"])
        .arg(&drifted_yaml)
        .arg(&patch_file)
        .output()
        .unwrap();
    assert_eq!(drift_out.status.code(), Some(1));

    // 5. Conflicting flag combinations exit 2.
    for bad in [
        vec!["diff", "--test-ops"],
        vec!["diff", "--patch", "--max-changes", "5"],
        vec!["diff", "--patch", "--json"],
    ] {
        let out = Command::new(bin)
            .args(&bad)
            .arg(&left_yaml)
            .arg(&right_toml)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "expected exit 2 for {bad:?}");
    }

    // 6. All 4 shells expose --patch and --test-ops.
    for (shell, expected) in [
        ("bash", ["--patch", "--test-ops"]),
        ("zsh", ["--patch", "--test-ops"]),
        ("fish", ["-l patch", "-l test-ops"]),
        ("powershell", ["--patch", "--test-ops"]),
    ] {
        let comp = Command::new(bin)
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(comp.status.success());
        let script = String::from_utf8(comp.stdout).unwrap();
        for tok in expected {
            assert!(script.contains(tok), "{shell} completion missing '{tok}'");
        }
    }
}
