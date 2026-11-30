use convto::data::{
    convert_data, convert_data_with_options, emit_delimited, emit_env, emit_ini, emit_json,
    emit_json_with_options, emit_jsonl, emit_jsonl_with_options, emit_toml, emit_toml_with_options,
    emit_xml, emit_yaml, emit_yaml_with_options, parse_delimited, parse_env, parse_ini, parse_json,
    parse_jsonl, parse_toml, parse_xml, parse_yaml, sort_value_keys, DataFormatOptions, Value,
};
use convto::diff::diff_values;
use convto::flatten::{flatten_value, unflatten_value};
use convto::fmt_cmd::unified_line_diff;
use convto::format::{sniff_magic, Format};
use convto::info::{
    probe_audio_header, probe_binary_exec_info, probe_bzip2_info, probe_env_info, probe_font_info,
    probe_gzip_info, probe_image_dimensions, probe_ini_info, probe_jpeg_exif, probe_jsonl_info,
    probe_mp4_info, probe_parquet_info, probe_pdf_info, probe_sqlite_info, probe_tar_info,
    probe_wasm_info, probe_xml_info, probe_xz_info, probe_zip_info, probe_zstd_info,
};
use convto::merge::{merge_values, ArrayMergeStrategy};
use convto::patch::{apply_patch, parse_json_pointer, parse_patch_ops};
use convto::query::{
    apply_query_options, eval_query, parse_query_path, parse_select_fields, parse_where_clause,
    QueryOptions,
};
use convto::redact::{parse_redact_paths, redact_value, RedactRules};
use convto::schema::{
    infer_schema_value, is_valid_date, is_valid_date_time, is_valid_email, is_valid_ipv4,
    is_valid_uri, is_valid_uuid, validate_value_against_schema, SchemaInferOptions,
};
use convto::stats::{format_stats_json_line, stats_value};
use std::path::Path;

struct Xorshift64(u64);

impl Xorshift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn gen_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }

    fn gen_bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.gen_range(max_len + 1);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xff) as u8);
        }
        out
    }
}

const SYNTAX_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ":",
    ": ",
    ",",
    "\"",
    "'",
    "\"\"\"",
    "'''",
    "\\",
    "\\uD83D",
    "\\uDE00",
    "\\u0000",
    "\\n",
    "\\t",
    "|",
    "|-",
    "|+",
    "|2",
    ">",
    ">-",
    ">+",
    ">2",
    "---",
    "...",
    "# comment",
    "  ",
    "\t",
    "\n",
    "\r\n",
    "=",
    " = ",
    "[[",
    "]]",
    ".",
    "- ",
    "-",
    "true",
    "false",
    "null",
    "~",
    "0",
    "-1",
    "1.5e2",
    "0x1f",
    "0o77",
    "0b101",
    "NaN",
    "inf",
    "a",
    "key",
    "<",
    ">",
    "</",
    "/>",
    "<!--",
    "-->",
    "<![CDATA[",
    "]]>",
    "<?xml",
    "?>",
    "<!DOCTYPE",
    "&amp;",
    "&#65;",
    "&#x1F600;",
    "export ",
    "\x00",
    "\x1f",
    "\u{feff}",
    "😀",
    "日本語",
];

fn gen_adversarial_text(rng: &mut Xorshift64, max_tokens: usize) -> String {
    let count = 1 + rng.gen_range(max_tokens);
    let mut s = String::new();
    for _ in 0..count {
        s.push_str(SYNTAX_TOKENS[rng.gen_range(SYNTAX_TOKENS.len())]);
    }
    s
}

fn gen_random_utf8(rng: &mut Xorshift64, max_chars: usize) -> String {
    let count = rng.gen_range(max_chars + 1);
    let mut s = String::with_capacity(count);
    for _ in 0..count {
        let pick = rng.gen_range(10);
        let ch = match pick {
            0..=6 => (rng.gen_range(128) as u8) as char,
            7 => '\u{00e9}',
            8 => '\u{4e2d}',
            _ => '\u{1f600}',
        };
        s.push(ch);
    }
    s
}

#[test]
fn fuzz_parsers_never_panic_on_adversarial_and_random_inputs() {
    let mut rng = Xorshift64::new(0x00c0_ffee_2026_1130);
    let formats = [
        Format::Json,
        Format::Jsonl,
        Format::Yaml,
        Format::Toml,
        Format::Ini,
        Format::Env,
        Format::Xml,
        Format::Csv,
        Format::Tsv,
    ];

    // 1. 1,500 adversarial syntax-soup strings across every data parser, query parser, and convert_data.
    for _ in 0..1_500 {
        let input = gen_adversarial_text(&mut rng, 28);
        let _ = parse_json(&input);
        let _ = parse_jsonl(&input);
        let _ = parse_yaml(&input);
        let _ = parse_toml(&input);
        let _ = parse_ini(&input);
        let _ = parse_env(&input);
        let _ = parse_xml(&input);
        let _ = parse_delimited(&input, ',');
        let _ = parse_delimited(&input, '\t');
        if let Ok(qp) = parse_query_path(&input) {
            let _ = eval_query(&Value::Object(Vec::new()), &qp);
        }
        if let Ok(clause) = parse_where_clause(&input) {
            let _ = apply_query_options(
                Value::Array(vec![Value::Object(vec![("a".into(), Value::Int(1))])]),
                &QueryOptions {
                    where_clauses: vec![clause],
                    ..Default::default()
                },
            );
        }
        let _ = parse_select_fields(&input);
        let _ = parse_json_pointer(&input);
        let _ = parse_redact_paths(&input);

        let src_fmt = formats[rng.gen_range(formats.len())];
        let dst_fmt = formats[rng.gen_range(formats.len())];
        let _ = convert_data(&input, src_fmt, dst_fmt);
    }

    // 2. 1,000 arbitrary UTF-8 strings (including control bytes and multibyte chars).
    for _ in 0..1_000 {
        let input = gen_random_utf8(&mut rng, 96);
        let _ = parse_json(&input);
        let _ = parse_jsonl(&input);
        let _ = parse_yaml(&input);
        let _ = parse_toml(&input);
        let _ = parse_ini(&input);
        let _ = parse_env(&input);
        let _ = parse_xml(&input);
        let _ = parse_delimited(&input, ',');
        let _ = parse_delimited(&input, '\t');
        let _ = parse_query_path(&input);
        let _ = parse_where_clause(&input);
        let _ = parse_select_fields(&input);
        let _ = is_valid_date(&input);
        let _ = is_valid_date_time(&input);
        let _ = is_valid_uuid(&input);
        let _ = is_valid_uri(&input);
        let _ = is_valid_email(&input);
        let _ = is_valid_ipv4(&input);
        let _ = parse_json_pointer(&input);
    }

    // 3. Adversarial deep-nesting bombs across JSON, JSONL, YAML (block + flow), TOML, INI, and XML.
    for depth in [129usize, 256, 512] {
        let json_arr = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse_json(&json_arr).is_err());
        assert!(parse_jsonl(&json_arr).is_err());

        let json_obj = format!("{}\"x\":0{}", "{\"a\":".repeat(depth), "}".repeat(depth));
        assert!(parse_json(&json_obj).is_err());
        assert!(parse_jsonl(&json_obj).is_err());

        let mut yaml_map = String::new();
        let mut yaml_seq = String::new();
        for i in 0..depth {
            let pad = " ".repeat(i * 2);
            yaml_map.push_str(&pad);
            yaml_map.push_str("a:\n");
            yaml_seq.push_str(&pad);
            yaml_seq.push_str("-\n");
        }
        assert!(parse_yaml(&yaml_map).is_err());
        assert!(parse_yaml(&yaml_seq).is_err());

        let yaml_flow = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse_yaml(&yaml_flow).is_err());

        let toml_arr = format!("k = {}1{}\n", "[".repeat(depth), "]".repeat(depth));
        assert!(parse_toml(&toml_arr).is_err());

        let toml_tbl = format!("k = {}1{}\n", "{a=".repeat(depth), "}".repeat(depth));
        assert!(parse_toml(&toml_tbl).is_err());

        let toml_dotted = format!("{} = 1\n", vec!["k"; depth].join("."));
        assert!(parse_toml(&toml_dotted).is_err());

        let ini_dotted = format!("[{}]\nk = 1\n", vec!["s"; depth].join("."));
        assert!(parse_ini(&ini_dotted).is_err());

        let xml_bomb = format!("{}x{}", "<a>".repeat(depth), "</a>".repeat(depth));
        assert!(parse_xml(&xml_bomb).is_err());
    }
}

#[test]
fn fuzz_magic_sniffing_and_image_dimension_probes_never_panic() {
    let mut rng = Xorshift64::new(0xdead_beef_cafe_1234);

    // Seed with real binary headers across every supported magic/dimension format.
    let seeds: Vec<Vec<u8>> = vec![
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x01\x00\x00\x00\x01\x00\x08\x06\x00\x00\x00"
            .to_vec(),
        vec![
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x06, b'J', b'F', b'I', b'F', 0xff, 0xc0, 0x00, 0x0b,
            0x08, 0x00, 0x40, 0x00, 0x80, 0x01, 0x01, 0x11, 0x00, 0xff, 0xd9,
        ],
        b"GIF89a\x40\x01\xf0\x00\x80\x00\x00".to_vec(),
        b"RIFF\x16\x00\x00\x00WEBPVP8 \x0a\x00\x00\x00\x10\x00\x00\x9d\x01\x2a\x80\x02\xe0\x01"
            .to_vec(),
        b"RIFF\x11\x00\x00\x00WEBPVP8L\x05\x00\x00\x00\x2f\xff\x01\x00\x00".to_vec(),
        b"RIFF\x16\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00\x00\x00\x00\x00\xff\x03\x00\xff\x01\x00"
            .to_vec(),
        b"BM\x36\x00\x00\x00\x00\x00\x00\x00\x36\x00\x00\x00\x28\x00\x00\x00\x20\x00\x00\x00\xe0\xff\xff\xff"
            .to_vec(),
        b"\x00\x00\x00\x1cftypmif1\x00\x00\x00\x00mif1avif".to_vec(),
        b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x08OpusHead"
            .to_vec(),
        b"PK\x03\x04\x14\x00\x00\x00".to_vec(),
        b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec(),
        b"Rar!\x1a\x07\x01\x00".to_vec(),
        b"%PDF-1.7\n1 0 obj << /Type /Page >> endobj\n".to_vec(),
        b"II*\0\x08\x00\x00\x00\x02\x00\x00\x01\x03\x00\x01\x00\x00\x00\x40\x00\x00\x00\x01\x01\x03\x00\x01\x00\x00\x00\x20\x00\x00\x00".to_vec(),
        b"qoif\x00\x00\x01\x00\x00\x00\x00\x80\x04\x00".to_vec(),
        b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00\x00\x04\x00\x00\x00\x40\x00\x00\x00\x80\x00\x08\x00\x03".to_vec(),
        b"P6\n# fuzz\n64 32\n255\n\x00".to_vec(),
        b"<svg width=\"100\" viewBox=\"0 0 200 100\"/>".to_vec(),
        b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x02\x00\x80\xbb\x00\x00\x00\xee\x02\x00\x04\x00\x10\x00data\x00\x00\x00\x00".to_vec(),
        b"fLaC\x80\x00\x00\x22\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x0a\xc4\x42\xf0\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        b"ID3\x03\x00\x00\x00\x00\x00\x00\xff\xfb\xb0\x00".to_vec(),
        // Empty ZIP EOCD + GZIP header/trailer + MP4 ftyp/moov + TrueType/OpenType/WOFF/WOFF2.
        b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        b"\x1f\x8b\x08\x08\x00\x00\x00\x00\x00\x03a.txt\x00\x03\x00\x00\x00\x00\x00\x05\x00\x00\x00".to_vec(),
        b"\x00\x00\x00\x14ftypisom\x00\x00\x00\x00isom\x00\x00\x00\x24moov\x00\x00\x00\x1cmvhd\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x03\xe8\x00\x00\x07\xd0".to_vec(),
        b"\x00\x01\x00\x00\x00\x09\x00\x80\x00\x03\x00\x10".to_vec(),
        b"OTTO\x00\x08\x00\x80\x00\x03\x00\x00".to_vec(),
        b"wOFF\x00\x01\x00\x00\x00\x00\x00\x2c\x00\x0a\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        b"wOF2\x00\x01\x00\x00\x00\x00\x00\x30\x00\x0c\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        // SQLite 3 header (100 bytes), ELF64, Mach-O 64-bit, Mach-O Fat, PE32+, and ustar TAR header.
        {
            let mut s = vec![0u8; 100];
            s[..16].copy_from_slice(b"SQLite format 3\0");
            s[16..18].copy_from_slice(&1u16.to_be_bytes());
            s[18] = 2;
            s[19] = 2;
            s[56..60].copy_from_slice(&1u32.to_be_bytes());
            s
        },
        b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00".to_vec(),
        b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01\x00\x00\x00\x00".to_vec(),
        b"\xca\xfe\xba\xbe\x00\x00\x00\x01\x01\x00\x00\x07\x00\x00\x00\x03\x00\x00\x10\x00\x00\x00\x10\x00\x00\x00\x00\x0c".to_vec(),
        {
            let mut pe = vec![0u8; 160];
            pe[0..2].copy_from_slice(b"MZ");
            pe[60..64].copy_from_slice(&128u32.to_le_bytes());
            pe[128..132].copy_from_slice(b"PE\0\0");
            pe[132..134].copy_from_slice(&0x8664u16.to_le_bytes());
            pe[148..150].copy_from_slice(&0x00f0u16.to_le_bytes());
            pe[152..154].copy_from_slice(&0x020bu16.to_le_bytes());
            pe
        },
        {
            let mut tar = vec![0u8; 1024];
            tar[0..5].copy_from_slice(b"a.txt");
            tar[124..136].copy_from_slice(b"00000000000\0");
            tar[148..156].copy_from_slice(b"        ");
            tar[156] = b'0';
            tar[257..263].copy_from_slice(b"ustar\0");
            let sum: u32 = tar[..512].iter().map(|&b| b as u32).sum();
            tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            tar
        },
        // WebAssembly, Zstandard, XZ, Bzip2, and Parquet seeds.
        b"\0asm\x01\x00\x00\x00\x01\x01\x00\x00\x06\x04name\x00".to_vec(),
        b"\x28\xb5\x2f\xfd\x67\x42\x00\x00\x00\x2c\x00".to_vec(),
        b"\xfd7zXZ\x00\x00\x04\xe6\xd6\xb4\x46\x00\x00\x00\x00\x00\x00\x00\x00\x1f\xb6\xf3\x7d\x01\x00\x00\x00\x00\x04YZ".to_vec(),
        b"BZh91AY&SY\x19\x31\x65\x3d\x00\x00".to_vec(),
        b"PAR1\x00\x01\x02\x03\x04\x00\x00\x00PAR1".to_vec(),
    ];

    // 1. 2,000 pure random byte buffers of lengths 0..=128.
    for _ in 0..2_000 {
        let buf = rng.gen_bytes(128);
        let _ = sniff_magic(&buf);
        let _ = probe_image_dimensions(&buf);
        let _ = probe_jpeg_exif(&buf);
        let _ = probe_audio_header(&buf, buf.len() as u64, None);
        let _ = probe_pdf_info(&buf);
        let _ = probe_jsonl_info(&buf);
        let _ = probe_ini_info(&buf);
        let _ = probe_env_info(&buf);
        let _ = probe_xml_info(&buf);
        let _ = probe_zip_info(&buf);
        let _ = probe_tar_info(&buf);
        let _ = probe_gzip_info(&buf);
        let _ = probe_mp4_info(&buf);
        let _ = probe_font_info(&buf);
        let _ = probe_sqlite_info(&buf);
        let _ = probe_binary_exec_info(&buf);
        let _ = probe_wasm_info(&buf);
        let _ = probe_zstd_info(&buf);
        let _ = probe_xz_info(&buf);
        let _ = probe_bzip2_info(&buf);
        let _ = probe_parquet_info(&buf);
    }

    // 2. 2,000 mutated / truncated / extended variants of real binary headers.
    for _ in 0..2_000 {
        let mut buf = seeds[rng.gen_range(seeds.len())].clone();
        let mutations = 1 + rng.gen_range(5);
        for _ in 0..mutations {
            match rng.gen_range(4) {
                0 if !buf.is_empty() => {
                    let idx = rng.gen_range(buf.len());
                    buf[idx] = (rng.next_u64() & 0xff) as u8;
                }
                1 if !buf.is_empty() => {
                    let cut = rng.gen_range(buf.len());
                    buf.truncate(cut);
                }
                2 => {
                    let extra = rng.gen_bytes(16);
                    buf.extend_from_slice(&extra);
                }
                _ if buf.len() >= 2 => {
                    let idx = rng.gen_range(buf.len() - 1);
                    let marker = if rng.gen_bool() { 0x00 } else { 0xff };
                    buf[idx] = marker;
                    buf[idx + 1] = marker;
                }
                _ => {}
            }
        }
        let _ = sniff_magic(&buf);
        let _ = probe_image_dimensions(&buf);
        let _ = probe_jpeg_exif(&buf);
        let _ = probe_audio_header(&buf, buf.len() as u64, Some(Format::Mp3));
        let _ = probe_pdf_info(&buf);
        let _ = probe_jsonl_info(&buf);
        let _ = probe_ini_info(&buf);
        let _ = probe_env_info(&buf);
        let _ = probe_xml_info(&buf);
        let _ = probe_zip_info(&buf);
        let _ = probe_tar_info(&buf);
        let _ = probe_gzip_info(&buf);
        let _ = probe_mp4_info(&buf);
        let _ = probe_font_info(&buf);
        let _ = probe_sqlite_info(&buf);
        let _ = probe_binary_exec_info(&buf);
        let _ = probe_wasm_info(&buf);
        let _ = probe_zstd_info(&buf);
        let _ = probe_xz_info(&buf);
        let _ = probe_bzip2_info(&buf);
        let _ = probe_parquet_info(&buf);
    }
}

fn gen_safe_string(rng: &mut Xorshift64, allow_multiline: bool) -> String {
    let alphabet: &[&str] = if allow_multiline {
        &[
            "a", "b", " ", "1", ":", "#", "\"", "'", "\\", "-", "|", ">", "\n", "\t", "é", "😀",
            "true", "null", "007", "...",
        ]
    } else {
        &[
            "a", "b", " ", "1", ":", "#", "\"", "'", "\\", "-", "|", ">", "é", "😀", "true",
            "null", "007",
        ]
    };
    let len = rng.gen_range(8);
    let mut s = String::new();
    for _ in 0..len {
        s.push_str(alphabet[rng.gen_range(alphabet.len())]);
    }
    s
}

fn gen_value(rng: &mut Xorshift64, depth: usize, allow_null: bool) -> Value {
    if depth >= 3 {
        return match rng.gen_range(if allow_null { 5 } else { 4 }) {
            0 => Value::Bool(rng.gen_bool()),
            1 => Value::Int((rng.next_u64() as i64) % 100_000),
            2 => Value::Float((((rng.next_u64() % 10_000) as f64) - 5_000.0) / 16.0),
            3 => Value::Str(gen_safe_string(rng, true)),
            _ => Value::Null,
        };
    }
    match rng.gen_range(if allow_null { 7 } else { 6 }) {
        0 => Value::Bool(rng.gen_bool()),
        1 => Value::Int((rng.next_u64() as i64) % 100_000),
        2 => Value::Float((((rng.next_u64() % 10_000) as f64) - 5_000.0) / 16.0),
        3 => Value::Str(gen_safe_string(rng, true)),
        4 => {
            let len = rng.gen_range(4);
            let mut items = Vec::with_capacity(len);
            for _ in 0..len {
                items.push(gen_value(rng, depth + 1, allow_null));
            }
            Value::Array(items)
        }
        5 => {
            let len = rng.gen_range(4);
            let mut entries = Vec::with_capacity(len);
            for i in 0..len {
                let key = format!("k_{i}_{}", rng.gen_range(10));
                if !entries.iter().any(|(k, _)| k == &key) {
                    entries.push((key, gen_value(rng, depth + 1, allow_null)));
                }
            }
            Value::Object(entries)
        }
        _ => Value::Null,
    }
}

#[test]
fn fuzz_structured_roundtrip_invariants() {
    let mut rng = Xorshift64::new(0x1337_babe_4242_9999);

    // 1. 200 random nested Value trees round-trip losslessly through JSON and YAML
    //    (including --compact, --sort-keys, and custom --indent widths 1 and 4).
    let compact_sorted = DataFormatOptions {
        compact: true,
        sort_keys: true,
        indent: None,
    };
    let indent4_sorted = DataFormatOptions {
        compact: false,
        sort_keys: true,
        indent: Some(4),
    };
    let indent1 = DataFormatOptions {
        compact: false,
        sort_keys: false,
        indent: Some(1),
    };
    for _ in 0..200 {
        let val = gen_value(&mut rng, 0, true);
        let mut sorted_val = val.clone();
        sort_value_keys(&mut sorted_val);

        let json = emit_json(&val);
        let from_json = parse_json(&json)
            .unwrap_or_else(|e| panic!("JSON roundtrip parse failed: {e}\n{json}"));
        assert_eq!(from_json, val, "JSON roundtrip mismatch:\n{json}");

        let json_compact = emit_json_with_options(&val, &compact_sorted);
        assert_eq!(json_compact.lines().count(), 1);
        assert_eq!(parse_json(&json_compact).unwrap(), sorted_val);

        let json_i4 = emit_json_with_options(&val, &indent4_sorted);
        assert_eq!(parse_json(&json_i4).unwrap(), sorted_val);

        let yaml = emit_yaml(&val);
        let from_yaml = parse_yaml(&yaml)
            .unwrap_or_else(|e| panic!("YAML roundtrip parse failed: {e}\n{yaml}"));
        assert_eq!(from_yaml, val, "YAML roundtrip mismatch:\n{yaml}");

        let yaml_i4 = emit_yaml_with_options(&val, &indent4_sorted);
        assert_eq!(
            parse_yaml(&yaml_i4)
                .unwrap_or_else(|e| panic!("YAML indent=4 parse failed: {e}\n{yaml_i4}")),
            sorted_val
        );

        let yaml_i1 = emit_yaml_with_options(&val, &indent1);
        assert_eq!(
            parse_yaml(&yaml_i1)
                .unwrap_or_else(|e| panic!("YAML indent=1 parse failed: {e}\n{yaml_i1}")),
            val
        );

        let yaml_compact = emit_yaml_with_options(&val, &compact_sorted);
        assert_eq!(
            parse_yaml(&yaml_compact)
                .unwrap_or_else(|e| panic!("YAML compact parse failed: {e}\n{yaml_compact}")),
            sorted_val
        );
    }

    // 1b. 100 random arrays of mixed JSON values round-trip through JSONL (default + sorted).
    for _ in 0..100 {
        let len = rng.gen_range(8);
        let mut items = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(gen_value(&mut rng, 1, true));
        }
        let arr = Value::Array(items);
        let mut sorted_arr = arr.clone();
        sort_value_keys(&mut sorted_arr);

        let jsonl = emit_jsonl(&arr);
        assert_eq!(jsonl.lines().count(), len);
        assert_eq!(parse_jsonl(&jsonl).unwrap(), arr);

        let jsonl_sorted = emit_jsonl_with_options(&arr, &compact_sorted);
        assert_eq!(jsonl_sorted.lines().count(), len);
        assert_eq!(parse_jsonl(&jsonl_sorted).unwrap(), sorted_arr);

        let via_convert =
            convert_data_with_options(&jsonl, Format::Jsonl, Format::Json, &indent4_sorted)
                .unwrap();
        assert_eq!(parse_json(&via_convert).unwrap(), sorted_arr);
    }

    // 2. 100 random object-rooted null-free trees round-trip JSON -> YAML -> TOML -> JSON.
    for _ in 0..100 {
        let len = 1 + rng.gen_range(4);
        let mut entries = Vec::with_capacity(len);
        for i in 0..len {
            let key = format!("field_{i}");
            // Keep TOML values simple scalars / flat arrays / nested tables without nulls.
            let v = match rng.gen_range(5) {
                0 => Value::Bool(rng.gen_bool()),
                1 => Value::Int((rng.next_u64() as i64) % 100_000),
                2 => Value::Float((((rng.next_u64() % 10_000) as f64) - 5_000.0) / 16.0),
                3 => Value::Str(gen_safe_string(&mut rng, true)),
                _ => Value::Array(vec![
                    Value::Str(gen_safe_string(&mut rng, false)),
                    Value::Str(gen_safe_string(&mut rng, false)),
                ]),
            };
            entries.push((key, v));
        }
        let root = Value::Object(entries);
        let json = emit_json(&root);
        let yaml = convert_data(&json, Format::Json, Format::Yaml).unwrap();
        let toml = convert_data(&yaml, Format::Yaml, Format::Toml).unwrap();
        let back_json = convert_data(&toml, Format::Toml, Format::Json).unwrap();
        assert_eq!(
            parse_json(&back_json).unwrap(),
            root,
            "JSON->YAML->TOML->JSON mismatch\nyaml:\n{yaml}\ntoml:\n{toml}"
        );
    }

    // 3. 100 random tabular CSV/TSV datasets with commas, tabs, quotes, newlines, and leading zeros.
    let cell_parts = [
        "alpha", "00123", ",", "\t", "\"", "\n", "\r\n", " ", "é", "🚀",
    ];
    for _ in 0..100 {
        let cols = 1 + rng.gen_range(4);
        let rows = 1 + rng.gen_range(5);
        let headers: Vec<String> = (0..cols).map(|c| format!("col_{c}")).collect();
        let mut table = Vec::with_capacity(rows);
        for _ in 0..rows {
            let mut row = Vec::with_capacity(cols);
            for h in &headers {
                let parts = rng.gen_range(5);
                let mut cell = String::new();
                for _ in 0..parts {
                    cell.push_str(cell_parts[rng.gen_range(cell_parts.len())]);
                }
                row.push((h.clone(), Value::Str(cell)));
            }
            table.push(Value::Object(row));
        }
        let val = Value::Array(table);
        for sep in [',', '\t'] {
            let encoded = emit_delimited(&val, sep).unwrap();
            let decoded = parse_delimited(&encoded, sep)
                .unwrap_or_else(|e| panic!("delimited roundtrip failed: {e}\n{encoded:?}"));
            assert_eq!(decoded, val, "delimited roundtrip mismatch (sep={sep:?})");
        }
    }

    // Also verify emit_toml directly on a non-empty null-free object (normal + compact/sorted).
    let sample = Value::Object(vec![
        ("z".to_string(), Value::Int(1)),
        ("a".to_string(), Value::Bool(true)),
    ]);
    let toml_text = emit_toml(&sample).unwrap();
    assert_eq!(parse_toml(&toml_text).unwrap(), sample);
    let toml_compact = emit_toml_with_options(&sample, &compact_sorted).unwrap();
    let mut sorted_sample = sample.clone();
    sort_value_keys(&mut sorted_sample);
    assert_eq!(parse_toml(&toml_compact).unwrap(), sorted_sample);

    // 4. Semantic diff reflexivity (key-order invariant) and symmetry over 100 random trees.
    for _ in 0..100 {
        let a = gen_value(&mut rng, 0, true);
        let b = gen_value(&mut rng, 0, true);
        let mut a_sorted = a.clone();
        sort_value_keys(&mut a_sorted);
        assert!(diff_values(&a, &a_sorted, None).equal);
        let ab = diff_values(&a, &b, None);
        let ba = diff_values(&b, &a, None);
        assert_eq!(ab.equal, ba.equal);
        assert_eq!(ab.total_changes, ba.total_changes);
    }

    // 5. 100 random scalar+section INI objects round-trip losslessly through emit_ini/parse_ini.
    for _ in 0..100 {
        let sec_entries = vec![
            (
                "label".to_string(),
                Value::Str(gen_safe_string(&mut rng, true)),
            ),
            ("flag".to_string(), Value::Null),
        ];
        let root_entries = vec![
            (
                "root_str".to_string(),
                Value::Str(gen_safe_string(&mut rng, true)),
            ),
            (
                "root_int".to_string(),
                Value::Int((rng.next_u64() as i64) % 10_000),
            ),
            ("root_bool".to_string(), Value::Bool(rng.gen_bool())),
            ("section".to_string(), Value::Object(sec_entries)),
        ];
        let obj = Value::Object(root_entries);
        let encoded = emit_ini(&obj).unwrap();
        let decoded = parse_ini(&encoded)
            .unwrap_or_else(|e| panic!("INI roundtrip parse failed: {e}\n{encoded}"));
        assert_eq!(decoded, obj, "INI roundtrip mismatch:\n{encoded}");
    }

    // 6. 100 random ENV flat string maps round-trip losslessly through emit_env/parse_env.
    let env_parts = [
        "hello",
        " ",
        "\t",
        "\n",
        "\"",
        "'",
        "\\",
        "#tag",
        " #comment",
        "00123",
        "true",
        "",
        "é",
        "🚀",
    ];
    for _ in 0..100 {
        let mut entries = Vec::new();
        for idx in 0..(1 + rng.gen_range(5)) {
            let parts = rng.gen_range(5);
            let mut val = String::new();
            for _ in 0..parts {
                val.push_str(env_parts[rng.gen_range(env_parts.len())]);
            }
            entries.push((format!("VAR_{idx}"), Value::Str(val)));
        }
        let obj = Value::Object(entries);
        let encoded = emit_env(&obj).unwrap();
        let decoded = parse_env(&encoded)
            .unwrap_or_else(|e| panic!("ENV roundtrip parse failed: {e}\n{encoded}"));
        assert_eq!(decoded, obj, "ENV roundtrip mismatch:\n{encoded}");
    }

    // 7. 100 random XML documents with attributes, entities, and repeated siblings round-trip cleanly.
    let xml_parts = [
        "alpha", " & ", "<tag>", "\"q\"", "'a'", "  sp  ", "é", "🚀", "",
    ];
    for _ in 0..100 {
        let mk_text = |r: &mut Xorshift64| -> String {
            let mut s = String::new();
            for _ in 0..r.gen_range(4) {
                s.push_str(xml_parts[r.gen_range(xml_parts.len())]);
            }
            s
        };
        let item_count = 2 + rng.gen_range(3);
        let mut items = Vec::with_capacity(item_count);
        for i in 0..item_count {
            let attr_val = mk_text(&mut rng);
            let title_val = mk_text(&mut rng);
            items.push(Value::Object(vec![
                ("@id".to_string(), Value::Str(format!("i{i}"))),
                ("@label".to_string(), Value::Str(attr_val)),
                ("title".to_string(), Value::Str(title_val)),
            ]));
        }
        let doc = Value::Object(vec![(
            "catalog".to_string(),
            Value::Object(vec![
                ("@ver".to_string(), Value::Str("1".to_string())),
                ("item".to_string(), Value::Array(items)),
            ]),
        )]);
        let encoded = emit_xml(&doc).unwrap();
        let decoded = parse_xml(&encoded)
            .unwrap_or_else(|e| panic!("XML roundtrip parse failed: {e}\n{encoded}"));
        assert_eq!(decoded, doc, "XML roundtrip mismatch:\n{encoded}");
    }

    // 8. Merge, stats, and unified diff invariants over 100 random trees.
    for _ in 0..100 {
        let a = gen_value(&mut rng, 0, true);
        let b = gen_value(&mut rng, 0, true);
        let aa_rep = merge_values(a.clone(), a.clone(), ArrayMergeStrategy::Replace);
        assert!(diff_values(&a, &aa_rep, None).equal);
        let ab_uniq = merge_values(a.clone(), b.clone(), ArrayMergeStrategy::Unique);
        let ab_uniq_again = merge_values(ab_uniq.clone(), b.clone(), ArrayMergeStrategy::Unique);
        assert!(diff_values(&ab_uniq, &ab_uniq_again, None).equal);

        let st = stats_value(Path::new("fuzz.json").to_path_buf(), Format::Json, 0, &a);
        let st_json = format_stats_json_line(&st);
        assert!(parse_json(&st_json).is_ok());

        let sch = infer_schema_value(
            &a,
            &SchemaInferOptions {
                title: Some("Fuzz"),
                strict: true,
                detect_formats: true,
            },
        );
        let sch_json = emit_json(&sch);
        assert!(parse_json(&sch_json).is_ok());
        let sch_yaml = emit_yaml(&sch);
        assert!(parse_yaml(&sch_yaml).is_ok());
        let sch_toml = emit_toml(&sch).unwrap();
        assert!(parse_toml(&sch_toml).is_ok());
        let rt_violations = validate_value_against_schema(&a, &sch).unwrap();
        assert!(
            rt_violations.is_empty(),
            "inferred strict schema failed to validate its own value: {rt_violations:?}"
        );
        // Arbitrary random trees treated as schemas must never panic.
        let _ = validate_value_against_schema(&b, &a);

        let _ = apply_query_options(
            a.clone(),
            &QueryOptions {
                group_by: Some(parse_query_path("a").unwrap()),
                sum: Some(parse_query_path("b").unwrap()),
                avg: Some(parse_query_path("b").unwrap()),
                min: Some(parse_query_path("b").unwrap()),
                max: Some(parse_query_path("b").unwrap()),
                sort_by: Some(parse_query_path("count").unwrap()),
                desc: true,
                ..Default::default()
            },
        );
        // Arbitrary random trees never panic in flatten / unflatten, and collision-free
        // delimiter round-trips preserve nested object/array structures faithfully.
        if let Ok(flat) = flatten_value(&a, "\x1f", true) {
            if let Ok(rebuilt) = unflatten_value(&flat, "\x1f", false) {
                if !matches!(a, Value::Array(ref items) if items.is_empty()) {
                    assert!(
                        diff_values(&a, &rebuilt, None).equal,
                        "flatten/unflatten round-trip mismatch"
                    );
                }
            }
        }
        let _ = flatten_value(&a, ".", false);
        let _ = unflatten_value(&a, ".", false);
        let _ = unflatten_value(&a, ".", true);
        // Arbitrary random trees treated as RFC 6902 patch arrays never panic.
        if let Ok(ops) = parse_patch_ops(&b) {
            let _ = apply_patch(&a, &ops);
        }
        let _ = redact_value(
            &a,
            &RedactRules {
                default_secrets: true,
                keep_prefix: Some(3),
                ..Default::default()
            },
        );
        let ja = emit_json(&a);
        let jb = emit_json(&b);
        let _ = unified_line_diff(Path::new("fuzz.json"), &ja, &jb);
    }
}
