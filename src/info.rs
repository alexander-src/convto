use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::data::Value;
use crate::detect::Backends;
use crate::format::{
    detect_format_from_prefix, format_from_path, sniff_magic, tar_header_checksum_valid, Family,
    Format,
};
use crate::shrink::{probe_media, validate_shrink_pair};

const INITIAL_HEADER_PROBE_BYTES: usize = 4096;
const MAX_HEADER_PROBE_BYTES: usize = 256 * 1024;
const MAX_PDF_STREAM_SCAN_BYTES: u64 = 16 * 1024 * 1024;
const MAX_JSONL_STREAM_SCAN_BYTES: u64 = 32 * 1024 * 1024;
const MAX_JSONL_FIRST_KEYS: usize = 64;
const MAX_INI_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INI_SECTION_NAMES: usize = 64;
const MAX_ENV_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ENV_KEYS: usize = 64;
const MAX_XML_SCAN_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ZIP_EOCD_TAIL_BYTES: usize = 65_557;
const MAX_ZIP_CD_SCAN_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ZIP_CD_ENTRIES: usize = 1_000_000;
const MAX_MP4_TOP_LEVEL_BOXES: usize = 256;
const MAX_MP4_MOOV_BYTES: u64 = 8 * 1024 * 1024;
const TAR_BLOCK_SIZE: u64 = 512;
const MAX_TAR_ENTRIES: u64 = 1_000_000;
const MAX_WASM_SECTIONS: usize = 4096;
const MAX_WASM_CUSTOM_SECTIONS: usize = 64;
const MAX_WASM_CUSTOM_NAME_BYTES: usize = 256;
const MAX_XZ_TAIL_BYTES: u64 = 65_536;

/// Structured metadata returned by `inspect_file` (`convto info` / `convto probe`).
#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub extension_format: Option<Format>,
    pub sniffed_format: Option<Format>,
    pub detected_format: Option<Format>,
    pub family: Option<Family>,
    pub misnamed: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub has_exif: bool,
    pub exif_orientation: Option<u16>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits_per_sample: Option<u16>,
    pub duration_secs: Option<f64>,
    pub timescale: Option<u32>,
    pub bit_rate: Option<u64>,
    pub has_audio: Option<bool>,
    pub pdf_version: Option<String>,
    pub pdf_pages: Option<u32>,
    pub jsonl_records: Option<u64>,
    pub jsonl_invalid_lines: Option<u64>,
    pub jsonl_types: Option<Vec<String>>,
    pub jsonl_keys: Option<Vec<String>>,
    pub ini_sections: Option<usize>,
    pub ini_keys: Option<usize>,
    pub ini_section_names: Option<Vec<String>>,
    pub env_keys_count: Option<usize>,
    pub env_exports: Option<usize>,
    pub env_keys: Option<Vec<String>>,
    pub xml_root: Option<String>,
    pub xml_elements: Option<usize>,
    pub xml_max_depth: Option<usize>,
    pub xml_declaration: Option<bool>,
    pub zip_entries: Option<u64>,
    pub zip_compressed_bytes: Option<u64>,
    pub zip_uncompressed_bytes: Option<u64>,
    pub zip_compression_ratio: Option<f64>,
    pub gzip_flags: Option<u8>,
    pub gzip_filename: Option<String>,
    pub gzip_mtime: Option<u32>,
    pub gzip_uncompressed_size_mod32: Option<u32>,
    pub font_format: Option<String>,
    pub font_tables: Option<u16>,
    pub tar_entries: Option<u64>,
    pub tar_files: Option<u64>,
    pub tar_dirs: Option<u64>,
    pub tar_symlinks: Option<u64>,
    pub tar_payload_bytes: Option<u64>,
    pub sqlite_page_size: Option<u32>,
    pub sqlite_write_version: Option<u8>,
    pub sqlite_read_version: Option<u8>,
    pub sqlite_journal_mode: Option<String>,
    pub sqlite_page_count: Option<u32>,
    pub sqlite_encoding: Option<String>,
    pub sqlite_schema_cookie: Option<u32>,
    pub sqlite_user_version: Option<u32>,
    pub sqlite_application_id: Option<u32>,
    pub exec_format: Option<String>,
    pub exec_arch: Option<String>,
    pub exec_endianness: Option<String>,
    pub wasm_version: Option<u32>,
    pub wasm_sections: Option<Vec<(String, u32)>>,
    pub wasm_custom_sections: Option<Vec<String>>,
    pub zstd_content_size: Option<u64>,
    pub zstd_window_size: Option<u64>,
    pub zstd_single_segment: Option<bool>,
    pub zstd_checksum: Option<bool>,
    pub zstd_dict_id: Option<u32>,
    pub xz_check: Option<String>,
    pub xz_footer_valid: Option<bool>,
    pub xz_padding_bytes: Option<u64>,
    pub bzip2_level: Option<u8>,
    pub bzip2_block_size_kb: Option<u32>,
    pub parquet_footer_bytes: Option<u32>,
    pub valid_targets: Vec<Format>,
    pub shrinkable: bool,
}

/// EXIF metadata extracted from a JPEG `APP1` (`Exif\0\0`) segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExifInfo {
    pub orientation: Option<u16>,
}

/// Audio stream metadata extracted directly from container/frame headers without `ffprobe`.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioHeaderInfo {
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits_per_sample: Option<u16>,
    pub duration_secs: Option<f64>,
    pub bit_rate: Option<u64>,
}

/// PDF header metadata extracted without external tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfHeaderInfo {
    pub version: String,
    pub pages: Option<u32>,
}

/// JSONL / NDJSON stream metadata extracted without external tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonlInfo {
    pub record_count: u64,
    pub invalid_lines: u64,
    pub record_types: Vec<String>,
    pub first_record_keys: Vec<String>,
}

/// INI configuration metadata extracted without external tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniInfo {
    pub section_count: usize,
    pub key_count: usize,
    pub section_names: Vec<String>,
}

/// ENV / dotenv metadata extracted without external tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvInfo {
    pub key_count: usize,
    pub export_count: usize,
    pub keys: Vec<String>,
}

/// XML document metadata extracted without external tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlInfo {
    pub root_element: String,
    pub element_count: usize,
    pub max_depth: usize,
    pub has_declaration: bool,
}

/// ZIP container metadata extracted from the End of Central Directory and Central Directory.
#[derive(Debug, Clone, PartialEq)]
pub struct ZipInfo {
    pub entry_count: u64,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub compression_ratio: Option<f64>,
}

/// GZIP header and trailer metadata extracted per RFC 1952.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GzipInfo {
    pub flags: u8,
    pub flag_names: Vec<String>,
    pub filename: Option<String>,
    pub mtime: u32,
    pub uncompressed_size_mod32: Option<u32>,
}

/// ISO BMFF (MP4 / MOV / M4A / M4V / 3GP) metadata extracted from `moov` -> `mvhd` and `tkhd`.
#[derive(Debug, Clone, PartialEq)]
pub struct Mp4Info {
    pub timescale: Option<u32>,
    pub duration_secs: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Font container metadata extracted from SFNT (TrueType / OpenType) or WOFF / WOFF2 headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontInfo {
    pub format: &'static str,
    pub table_count: u16,
}

/// TAR archive metadata extracted by walking 512-byte POSIX ustar / GNU tar headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarInfo {
    pub entry_count: u64,
    pub regular_files: u64,
    pub directories: u64,
    pub symlinks: u64,
    pub total_payload_bytes: u64,
}

/// SQLite 3 database header metadata extracted from the 100-byte database header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteInfo {
    pub page_size: u32,
    pub write_version: u8,
    pub read_version: u8,
    pub journal_mode: &'static str,
    pub page_count: u32,
    pub text_encoding: &'static str,
    pub schema_cookie: u32,
    pub user_version: u32,
    pub application_id: u32,
}

/// Native executable or shared library metadata extracted from ELF, Mach-O / Fat, or PE headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryExecInfo {
    pub format: String,
    pub arch: String,
    pub endianness: &'static str,
}

/// WebAssembly binary module metadata extracted by walking LEB128 section headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmInfo {
    pub version: u32,
    pub sections: Vec<(String, u32)>,
    pub custom_sections: Vec<String>,
}

/// Zstandard frame header metadata extracted per RFC 8878.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZstdInfo {
    pub content_size: Option<u64>,
    pub window_size: Option<u64>,
    pub single_segment: bool,
    pub checksum: bool,
    pub dict_id: Option<u32>,
}

/// XZ stream header check type and tail footer/padding sanity metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XzInfo {
    pub check_type: &'static str,
    pub footer_valid: bool,
    pub padding_bytes: Option<u64>,
}

/// Bzip2 stream header metadata (`BZh[1-9]`, block size `100 KB..900 KB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bzip2Info {
    pub level: u8,
    pub block_size_kb: u32,
}

/// Apache Parquet container header/footer magic and metadata length check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParquetInfo {
    pub footer_bytes: u32,
}

/// Pure-Rust binary and text header dimension parser for PNG, JPEG (SOF0/SOF1/SOF2+),
/// GIF, WebP (VP8, VP8L, VP8X), BMP (core and >=40-byte DIB), TIFF (LE/BE), ICO,
/// QOI, PSD, AVIF/HEIC (`ispe`), Netpbm (P1..P6), and SVG (`width`/`height`/`viewBox`).
///
/// Returns `None` cleanly on unsupported, invalid, or truncated inputs without panicking.
pub fn probe_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if let Some(dim) = probe_png_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_jpeg_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_gif_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_webp_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_bmp_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_tiff_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_ico_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_qoi_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_psd_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_isobmff_image_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_netpbm_dimensions(bytes) {
        return Some(dim);
    }
    probe_svg_dimensions(bytes)
}

fn probe_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len < 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    if &bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a" {
        return None;
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 22 || &bytes[0..2] != b"BM" || bytes[6..10] != [0, 0, 0, 0] {
        return None;
    }
    let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    if dib_size == 12 {
        let width = u16::from_le_bytes([bytes[18], bytes[19]]) as u32;
        let height = u16::from_le_bytes([bytes[20], bytes[21]]) as u32;
        if width == 0 || height == 0 {
            return None;
        }
        return Some((width, height));
    }
    if !matches!(dib_size, 40 | 52 | 56 | 64 | 108 | 124) || bytes.len() < 26 {
        return None;
    }
    let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    if raw_w <= 0 {
        return None;
    }
    let width = raw_w as u32;
    let height = raw_h.unsigned_abs();
    if height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            if bytes.len() < 30 {
                return None;
            }
            let w_minus_1 =
                (bytes[24] as u32) | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16);
            let h_minus_1 =
                (bytes[27] as u32) | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16);
            Some((w_minus_1 + 1, h_minus_1 + 1))
        }
        b"VP8 " => {
            if bytes.len() < 30 {
                return None;
            }
            // Keyframe bit (bit 0 of 3-byte frame tag) must be 0, followed by VP8 start code.
            if (bytes[20] & 0x01) != 0 || bytes[23..26] != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
            if width == 0 || height == 0 {
                return None;
            }
            Some((width, height))
        }
        b"VP8L" => {
            if bytes.len() < 25 || bytes[20] != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let width = (bits & 0x3fff) + 1;
            let height = ((bits >> 14) & 0x3fff) + 1;
            Some((width, height))
        }
        _ => None,
    }
}

fn probe_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut pos = 2usize;
    while pos < bytes.len() {
        if bytes[pos] != 0xff {
            return None;
        }
        // Skip one or more 0xFF fill bytes before the marker code.
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        match marker {
            // Stuffed zero, SOI, TEM, and RST0..RST7 carry no length field.
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            // EOI or Start of Scan reached before any SOF marker.
            0xd9 | 0xda => return None,
            _ => {}
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }

        // SOF markers (SOF0 baseline, SOF1 extended, SOF2 progressive, and other frame headers).
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if seg_len < 7 || pos + 7 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            if width == 0 || height == 0 {
                return None;
            }
            return Some((width, height));
        }

        pos = pos.checked_add(seg_len)?;
    }
    None
}

#[derive(Debug, Clone, Copy, Default)]
struct TiffIfd0 {
    width: Option<u32>,
    height: Option<u32>,
    orientation: Option<u16>,
}

fn tiff_read_u16(bytes: &[u8], off: usize, little: bool) -> Option<u16> {
    let end = off.checked_add(2)?;
    let slice = bytes.get(off..end)?;
    Some(if little {
        u16::from_le_bytes([slice[0], slice[1]])
    } else {
        u16::from_be_bytes([slice[0], slice[1]])
    })
}

fn tiff_read_u32(bytes: &[u8], off: usize, little: bool) -> Option<u32> {
    let end = off.checked_add(4)?;
    let slice = bytes.get(off..end)?;
    Some(if little {
        u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
    } else {
        u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
    })
}

fn tiff_entry_scalar_u32(bytes: &[u8], entry_off: usize, little: bool) -> Option<u32> {
    let field_type = tiff_read_u16(bytes, entry_off.checked_add(2)?, little)?;
    let count = tiff_read_u32(bytes, entry_off.checked_add(4)?, little)?;
    if count != 1 {
        return None;
    }
    let val_off = entry_off.checked_add(8)?;
    match field_type {
        1 => bytes.get(val_off).map(|&b| b as u32), // BYTE
        3 => tiff_read_u16(bytes, val_off, little).map(|v| v as u32), // SHORT (left-justified)
        4 => tiff_read_u32(bytes, val_off, little), // LONG
        _ => None,
    }
}

fn parse_tiff_ifd0(bytes: &[u8]) -> Option<TiffIfd0> {
    if bytes.len() < 8 {
        return None;
    }
    let little = match &bytes[0..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let ifd_off = tiff_read_u32(bytes, 4, little)? as usize;
    if ifd_off < 8 || ifd_off.checked_add(2)? > bytes.len() {
        return None;
    }
    let count = (tiff_read_u16(bytes, ifd_off, little)? as usize).min(4096);
    let mut out = TiffIfd0::default();
    let entries_start = ifd_off.checked_add(2)?;
    for idx in 0..count {
        let entry_off = entries_start.checked_add(idx.checked_mul(12)?)?;
        if entry_off.checked_add(12)? > bytes.len() {
            break;
        }
        let tag = tiff_read_u16(bytes, entry_off, little)?;
        match tag {
            0x0100 => {
                if let Some(w) = tiff_entry_scalar_u32(bytes, entry_off, little) {
                    if w > 0 {
                        out.width = Some(w);
                    }
                }
            }
            0x0101 => {
                if let Some(h) = tiff_entry_scalar_u32(bytes, entry_off, little) {
                    if h > 0 {
                        out.height = Some(h);
                    }
                }
            }
            0x0112 => {
                if let Some(v) = tiff_entry_scalar_u32(bytes, entry_off, little) {
                    if (1..=8).contains(&v) {
                        out.orientation = Some(v as u16);
                    }
                }
            }
            _ => {}
        }
    }
    Some(out)
}

fn probe_tiff_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let ifd = parse_tiff_ifd0(bytes)?;
    match (ifd.width, ifd.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    }
}

fn probe_ico_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 22 || &bytes[0..4] != b"\x00\x00\x01\x00" {
        return None;
    }
    let declared = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if declared == 0 {
        return None;
    }
    let available = (bytes.len() - 6) / 16;
    let count = declared.min(available).min(1024);
    if count == 0 {
        return None;
    }
    let mut best: Option<(u32, u32)> = None;
    let mut best_area: u64 = 0;
    for idx in 0..count {
        let off = 6 + idx * 16;
        let w = match bytes[off] {
            0 => 256u32,
            n => n as u32,
        };
        let h = match bytes[off + 1] {
            0 => 256u32,
            n => n as u32,
        };
        let area = (w as u64) * (h as u64);
        if area > best_area
            || (area == best_area && best.map_or(true, |(bw, bh)| w.max(h) > bw.max(bh)))
        {
            best_area = area;
            best = Some((w, h));
        }
    }
    best
}

fn probe_qoi_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 14 || &bytes[0..4] != b"qoif" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let height = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let channels = bytes[12];
    let colorspace = bytes[13];
    if width == 0 || height == 0 || !matches!(channels, 3 | 4) || !matches!(colorspace, 0 | 1) {
        return None;
    }
    Some((width, height))
}

fn probe_psd_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 26 || &bytes[0..4] != b"8BPS" {
        return None;
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if !matches!(version, 1 | 2) || bytes[6..12] != [0; 6] {
        return None;
    }
    let channels = u16::from_be_bytes([bytes[12], bytes[13]]);
    let height = u32::from_be_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    let width = u32::from_be_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let depth = u16::from_be_bytes([bytes[22], bytes[23]]);
    if channels == 0 || width == 0 || height == 0 || !matches!(depth, 1 | 8 | 16 | 32) {
        return None;
    }
    Some((width, height))
}

fn next_isobmff_box(slice: &[u8]) -> Option<([u8; 4], &[u8], usize)> {
    if slice.len() < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let kind = [slice[4], slice[5], slice[6], slice[7]];
    let (header_len, box_end) = match size32 {
        0 => (8usize, slice.len()),
        1 => {
            if slice.len() < 16 {
                return None;
            }
            let size64 = u64::from_be_bytes([
                slice[8], slice[9], slice[10], slice[11], slice[12], slice[13], slice[14],
                slice[15],
            ]);
            if size64 < 16 {
                return None;
            }
            let end = usize::try_from(size64)
                .unwrap_or(slice.len())
                .min(slice.len());
            (16usize, end)
        }
        2..=7 => return None,
        n => (8usize, (n as usize).min(slice.len())),
    };
    if box_end < header_len {
        return None;
    }
    Some((kind, &slice[header_len..box_end], box_end))
}

fn find_ispe_in_ipco(ipco_payload: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 0usize;
    let mut best: Option<(u32, u32)> = None;
    let mut best_area: u64 = 0;
    for _ in 0..256 {
        let Some((kind, payload, consumed)) = next_isobmff_box(&ipco_payload[pos..]) else {
            break;
        };
        if &kind == b"ispe" && payload.len() >= 12 {
            // ispe is a FullBox: 4 bytes version/flags, then BE u32 width and height.
            let w = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let h = u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
            if w > 0 && h > 0 {
                let area = (w as u64) * (h as u64);
                if area > best_area {
                    best_area = area;
                    best = Some((w, h));
                }
            }
        }
        pos = pos.checked_add(consumed)?;
        if pos >= ipco_payload.len() {
            break;
        }
    }
    best
}

fn find_ispe_in_meta_children(children: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 0usize;
    for _ in 0..64 {
        let Some((kind, payload, consumed)) = next_isobmff_box(&children[pos..]) else {
            break;
        };
        if &kind == b"iprp" {
            let mut iprp_pos = 0usize;
            for _ in 0..64 {
                let Some((sub_kind, sub_payload, sub_consumed)) =
                    next_isobmff_box(&payload[iprp_pos..])
                else {
                    break;
                };
                if &sub_kind == b"ipco" {
                    if let Some(dim) = find_ispe_in_ipco(sub_payload) {
                        return Some(dim);
                    }
                }
                iprp_pos = iprp_pos.checked_add(sub_consumed)?;
                if iprp_pos >= payload.len() {
                    break;
                }
            }
        }
        pos = pos.checked_add(consumed)?;
        if pos >= children.len() {
            break;
        }
    }
    None
}

fn probe_isobmff_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    if !matches!(sniff_magic(bytes), Some(Format::Avif | Format::Heic)) {
        return None;
    }
    let mut pos = 0usize;
    for _ in 0..64 {
        let Some((kind, payload, consumed)) = next_isobmff_box(&bytes[pos..]) else {
            break;
        };
        if &kind == b"meta" {
            // ISO BMFF / HEIF / AVIF `meta` is a FullBox (4-byte version + flags prefix).
            if let Some(children) = payload.get(4..) {
                if let Some(dim) = find_ispe_in_meta_children(children) {
                    return Some(dim);
                }
            }
            // Fallback for legacy unversioned `meta` container boxes.
            if let Some(dim) = find_ispe_in_meta_children(payload) {
                return Some(dim);
            }
        }
        pos = pos.checked_add(consumed)?;
        if pos >= bytes.len() {
            break;
        }
    }
    None
}

fn is_netpbm_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
}

fn read_netpbm_u32(bytes: &[u8], pos: &mut usize, require_trailing_delim: bool) -> Option<u32> {
    loop {
        while *pos < bytes.len() && is_netpbm_ws(bytes[*pos]) {
            *pos += 1;
        }
        if *pos < bytes.len() && bytes[*pos] == b'#' {
            while *pos < bytes.len() && bytes[*pos] != b'\n' && bytes[*pos] != b'\r' {
                *pos += 1;
            }
            continue;
        }
        break;
    }
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == start {
        return None;
    }
    if *pos < bytes.len() {
        if !is_netpbm_ws(bytes[*pos]) && bytes[*pos] != b'#' {
            return None;
        }
    } else if require_trailing_delim {
        return None;
    }
    let s = std::str::from_utf8(&bytes[start..*pos]).ok()?;
    s.parse::<u32>().ok()
}

fn probe_netpbm_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 7 || bytes[0] != b'P' || !matches!(bytes[1], b'1'..=b'6') {
        return None;
    }
    if !is_netpbm_ws(bytes[2]) && bytes[2] != b'#' {
        return None;
    }
    let kind = bytes[1];
    let has_maxval = matches!(kind, b'2' | b'3' | b'5' | b'6');
    let mut pos = 2usize;
    let width = read_netpbm_u32(bytes, &mut pos, true)?;
    let height = read_netpbm_u32(bytes, &mut pos, true)?;
    if width == 0 || height == 0 {
        return None;
    }
    if has_maxval {
        let maxval = read_netpbm_u32(bytes, &mut pos, true)?;
        if maxval == 0 || maxval > 65535 {
            return None;
        }
    }
    Some((width, height))
}

fn parse_svg_length(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let mut num_end = 0usize;
    let b = s.as_bytes();
    while num_end < b.len() {
        let c = b[num_end];
        if c.is_ascii_digit() || matches!(c, b'.' | b'+' | b'-' | b'e' | b'E') {
            num_end += 1;
        } else {
            break;
        }
    }
    if num_end == 0 {
        return None;
    }
    let val = s[..num_end].parse::<f64>().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    let unit = s[num_end..].trim().to_ascii_lowercase();
    let scale = match unit.as_str() {
        "" | "px" => 1.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        _ => return None,
    };
    let px = val * scale;
    if !px.is_finite() || px <= 0.0 || px > u32::MAX as f64 {
        return None;
    }
    Some(px)
}

fn parse_svg_viewbox(raw: &str) -> Option<(f64, f64)> {
    let mut nums = [0.0f64; 4];
    let mut count = 0usize;
    for tok in raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
    {
        if count >= 4 {
            return None;
        }
        let v = tok.parse::<f64>().ok()?;
        if !v.is_finite() {
            return None;
        }
        nums[count] = v;
        count += 1;
    }
    if count != 4 || nums[2] <= 0.0 || nums[3] <= 0.0 {
        return None;
    }
    Some((nums[2], nums[3]))
}

fn round_svg_dim(v: f64) -> Option<u32> {
    if !v.is_finite() || v <= 0.0 || v > u32::MAX as f64 {
        return None;
    }
    let rounded = v.round().max(1.0);
    if rounded > u32::MAX as f64 {
        return None;
    }
    Some(rounded as u32)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn probe_svg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let scan_limit = bytes.len().min(16 * 1024);
    let mut slice = &bytes[..scan_limit];
    if slice.starts_with(b"\xef\xbb\xbf") {
        slice = &slice[3..];
    }

    // Skip leading whitespace, XML processing instructions, comments, and DOCTYPE prologs.
    let mut pos = 0usize;
    for _ in 0..64 {
        while pos < slice.len() && slice[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let rest = &slice[pos..];
        if rest.starts_with(b"<?") {
            let end = find_subslice(rest, b"?>")?;
            pos += end + 2;
            continue;
        }
        if rest.starts_with(b"<!--") {
            let end = find_subslice(rest, b"-->")?;
            pos += end + 3;
            continue;
        }
        if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case(b"<!doctype") {
            // Advance to closing '>' while honoring internal [...] subset if present.
            let mut in_bracket = false;
            let mut found = None;
            for (idx, &b) in rest.iter().enumerate().skip(9) {
                if b == b'[' {
                    in_bracket = true;
                } else if b == b']' {
                    in_bracket = false;
                } else if b == b'>' && !in_bracket {
                    found = Some(idx);
                    break;
                }
            }
            pos += found? + 1;
            continue;
        }
        break;
    }

    let rest = &slice[pos..];
    if rest.len() < 5 || !rest[..4].eq_ignore_ascii_case(b"<svg") {
        return None;
    }
    if !rest[4].is_ascii_whitespace() && rest[4] != b'>' && rest[4] != b'/' {
        return None;
    }

    // Find closing '>' of the opening <svg ...> tag while honoring quoted attributes.
    let mut quote: Option<u8> = None;
    let mut tag_end = None;
    for (idx, &b) in rest.iter().enumerate().skip(4) {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            tag_end = Some(idx);
            break;
        }
    }
    let attrs_bytes = &rest[4..tag_end?];
    let attrs = std::str::from_utf8(attrs_bytes).ok()?;

    let mut width_attr: Option<f64> = None;
    let mut height_attr: Option<f64> = None;
    let mut viewbox_attr: Option<(f64, f64)> = None;

    let ab = attrs.as_bytes();
    let mut i = 0usize;
    while i < ab.len() {
        while i < ab.len() && (ab[i].is_ascii_whitespace() || ab[i] == b'/') {
            i += 1;
        }
        if i >= ab.len() {
            break;
        }
        let name_start = i;
        while i < ab.len() && !ab[i].is_ascii_whitespace() && ab[i] != b'=' && ab[i] != b'/' {
            i += 1;
        }
        let name = &attrs[name_start..i];
        while i < ab.len() && ab[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= ab.len() || ab[i] != b'=' {
            continue;
        }
        i += 1; // skip '='
        while i < ab.len() && ab[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= ab.len() {
            break;
        }
        let val = if ab[i] == b'"' || ab[i] == b'\'' {
            let q = ab[i];
            i += 1;
            let val_start = i;
            while i < ab.len() && ab[i] != q {
                i += 1;
            }
            if i >= ab.len() {
                break;
            }
            let v = &attrs[val_start..i];
            i += 1; // skip closing quote
            v
        } else {
            let val_start = i;
            while i < ab.len() && !ab[i].is_ascii_whitespace() && ab[i] != b'/' {
                i += 1;
            }
            &attrs[val_start..i]
        };

        if name.eq_ignore_ascii_case("width") {
            width_attr = parse_svg_length(val);
        } else if name.eq_ignore_ascii_case("height") {
            height_attr = parse_svg_length(val);
        } else if name.eq_ignore_ascii_case("viewbox") {
            viewbox_attr = parse_svg_viewbox(val);
        }
    }

    let (w, h) = match (width_attr, height_attr, viewbox_attr) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((vw, vh))) => (w, w * vh / vw),
        (None, Some(h), Some((vw, vh))) => (h * vw / vh, h),
        (None, None, Some((vw, vh))) => (vw, vh),
        _ => return None,
    };
    Some((round_svg_dim(w)?, round_svg_dim(h)?))
}

/// Pure-Rust JPEG `APP1` (`Exif\0\0`) probe returning whether EXIF is present
/// and its TIFF IFD0 orientation tag (`0x0112`, values `1..=8`) if present.
///
/// Returns `None` when no `Exif\0\0` segment is found or on non-JPEG/truncated data.
pub fn probe_jpeg_exif(bytes: &[u8]) -> Option<ExifInfo> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut pos = 2usize;
    while pos < bytes.len() {
        if bytes[pos] != 0xff {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        match marker {
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            0xd9 | 0xda => return None,
            _ => {}
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }

        if marker == 0xe1 {
            let payload_start = pos + 2;
            let payload_end = pos.saturating_add(seg_len).min(bytes.len());
            if let Some(payload) = bytes.get(payload_start..payload_end) {
                if let Some(tiff_bytes) = payload.strip_prefix(b"Exif\0\0") {
                    let orientation = parse_tiff_ifd0(tiff_bytes).and_then(|ifd| ifd.orientation);
                    return Some(ExifInfo { orientation });
                }
            }
        }

        pos = pos.checked_add(seg_len)?;
    }
    None
}

/// Pure-Rust audio header probe supporting WAV, FLAC, Ogg Opus/Vorbis, and MP3
/// without invoking `ffprobe`.
pub fn probe_audio_header(
    bytes: &[u8],
    file_size: u64,
    format_hint: Option<Format>,
) -> Option<AudioHeaderInfo> {
    if let Some(info) = probe_wav_header(bytes, file_size) {
        return Some(info);
    }
    if let Some(info) = probe_flac_header(bytes, file_size) {
        return Some(info);
    }
    if let Some(info) = probe_ogg_header(bytes) {
        return Some(info);
    }
    let allow_mp3_scan = matches!(format_hint, Some(Format::Mp3))
        || bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xe0) == 0xe0);
    if allow_mp3_scan {
        return probe_mp3_header(bytes, file_size);
    }
    None
}

fn probe_wav_header(bytes: &[u8], file_size: u64) -> Option<AudioHeaderInfo> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut byte_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data_bytes: Option<u64> = None;
    let mut data_offset: u64 = 0;

    for _ in 0..256 {
        if pos.checked_add(8)? > bytes.len() {
            break;
        }
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let payload_start = pos + 8;

        if chunk_id == b"fmt " && chunk_size >= 16 && payload_start.checked_add(16)? <= bytes.len()
        {
            let ch = u16::from_le_bytes([bytes[payload_start + 2], bytes[payload_start + 3]]);
            let sr = u32::from_le_bytes([
                bytes[payload_start + 4],
                bytes[payload_start + 5],
                bytes[payload_start + 6],
                bytes[payload_start + 7],
            ]);
            let br = u32::from_le_bytes([
                bytes[payload_start + 8],
                bytes[payload_start + 9],
                bytes[payload_start + 10],
                bytes[payload_start + 11],
            ]);
            let bps = u16::from_le_bytes([bytes[payload_start + 14], bytes[payload_start + 15]]);
            if ch > 0 {
                channels = Some(ch);
            }
            if sr > 0 {
                sample_rate = Some(sr);
            }
            if br > 0 {
                byte_rate = Some(br);
            }
            if bps > 0 {
                bits_per_sample = Some(bps);
            }
        } else if chunk_id == b"data" {
            data_bytes = Some(chunk_size as u64);
            data_offset = payload_start as u64;
            if sample_rate.is_some() {
                break;
            }
        }

        let padded = match chunk_size.checked_add(chunk_size & 1) {
            Some(p) => p,
            None => break,
        };
        let next_pos = match payload_start.checked_add(padded) {
            Some(np) if np <= bytes.len() => np,
            _ => break,
        };
        pos = next_pos;
    }

    let sr = sample_rate?;
    let ch = channels?;
    let eff_byte_rate: Option<u64> = byte_rate.map(|b| b as u64).or_else(|| {
        let bps = bits_per_sample? as u64;
        if bps >= 8 && bps % 8 == 0 {
            Some(
                (sr as u64)
                    .saturating_mul(ch as u64)
                    .saturating_mul(bps / 8),
            )
        } else {
            None
        }
    });
    let bit_rate = eff_byte_rate.map(|br| br.saturating_mul(8));
    let duration_secs = match (data_bytes, eff_byte_rate) {
        (Some(mut db), Some(br)) if br > 0 => {
            if db == u32::MAX as u64 && file_size > data_offset {
                db = file_size - data_offset;
            }
            let dur = db as f64 / br as f64;
            if dur.is_finite() && dur > 0.0 {
                Some(dur)
            } else {
                None
            }
        }
        _ => None,
    };

    Some(AudioHeaderInfo {
        sample_rate: Some(sr),
        channels: Some(ch),
        bits_per_sample,
        duration_secs,
        bit_rate,
    })
}

fn probe_flac_header(bytes: &[u8], file_size: u64) -> Option<AudioHeaderInfo> {
    if bytes.len() < 42 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    let block_type = bytes[4] & 0x7f;
    let block_len = ((bytes[5] as usize) << 16) | ((bytes[6] as usize) << 8) | (bytes[7] as usize);
    if block_type != 0 || block_len < 34 {
        return None;
    }
    let s = &bytes[8..42];
    let packed = u64::from_be_bytes([s[10], s[11], s[12], s[13], s[14], s[15], s[16], s[17]]);
    let sample_rate = ((packed >> 44) & 0x000f_ffff) as u32;
    let channels = (((packed >> 41) & 0x07) + 1) as u16;
    let bits_per_sample = (((packed >> 36) & 0x1f) + 1) as u16;
    let total_samples = packed & 0x000f_ffff_ffff;
    if sample_rate == 0 {
        return None;
    }
    let duration_secs = if total_samples > 0 {
        Some(total_samples as f64 / sample_rate as f64)
    } else {
        None
    };
    let bit_rate = match duration_secs {
        Some(dur) if dur > 0.0 && file_size > 42 => {
            let br = ((file_size as f64) * 8.0 / dur).round();
            if br.is_finite() && br > 0.0 {
                Some(br as u64)
            } else {
                None
            }
        }
        _ => None,
    };

    Some(AudioHeaderInfo {
        sample_rate: Some(sample_rate),
        channels: Some(channels),
        bits_per_sample: Some(bits_per_sample),
        duration_secs,
        bit_rate,
    })
}

fn find_ogg_eos_granule(bytes: &[u8]) -> Option<u64> {
    // Search backward for the final OggS page with EOS flag (0x04) within the buffer.
    let mut pos = bytes.len().checked_sub(27)?;
    loop {
        if &bytes[pos..pos + 4] == b"OggS" && bytes[pos + 4] == 0 {
            let header_type = bytes[pos + 5];
            if (header_type & 0x04) != 0 {
                let granule = u64::from_le_bytes([
                    bytes[pos + 6],
                    bytes[pos + 7],
                    bytes[pos + 8],
                    bytes[pos + 9],
                    bytes[pos + 10],
                    bytes[pos + 11],
                    bytes[pos + 12],
                    bytes[pos + 13],
                ]);
                if granule != u64::MAX {
                    return Some(granule);
                }
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    None
}

fn probe_ogg_header(bytes: &[u8]) -> Option<AudioHeaderInfo> {
    if bytes.len() < 28 || &bytes[0..4] != b"OggS" || bytes[4] != 0 {
        return None;
    }
    let page_segments = bytes[26] as usize;
    let payload_start = 27usize.checked_add(page_segments)?;
    let payload = bytes.get(payload_start..)?;

    if payload.len() >= 19 && &payload[0..8] == b"OpusHead" {
        let version = payload[8];
        let channels = payload[9] as u16;
        if (version & 0xf0) != 0 || channels == 0 {
            return None;
        }
        let pre_skip = u16::from_le_bytes([payload[10], payload[11]]) as u64;
        let duration_secs = find_ogg_eos_granule(bytes).and_then(|g| {
            if g > pre_skip {
                Some((g - pre_skip) as f64 / 48_000.0)
            } else {
                None
            }
        });
        return Some(AudioHeaderInfo {
            sample_rate: Some(48_000),
            channels: Some(channels),
            bits_per_sample: None,
            duration_secs,
            bit_rate: None,
        });
    }

    if payload.len() >= 30 && &payload[0..7] == b"\x01vorbis" {
        let version = u32::from_le_bytes([payload[7], payload[8], payload[9], payload[10]]);
        let channels = payload[11] as u16;
        let sample_rate = u32::from_le_bytes([payload[12], payload[13], payload[14], payload[15]]);
        if version != 0 || channels == 0 || sample_rate == 0 {
            return None;
        }
        let nominal_br = i32::from_le_bytes([payload[20], payload[21], payload[22], payload[23]]);
        let bit_rate = if nominal_br > 0 {
            Some(nominal_br as u64)
        } else {
            None
        };
        let duration_secs = find_ogg_eos_granule(bytes).and_then(|g| {
            if g > 0 {
                Some(g as f64 / sample_rate as f64)
            } else {
                None
            }
        });
        return Some(AudioHeaderInfo {
            sample_rate: Some(sample_rate),
            channels: Some(channels),
            bits_per_sample: None,
            duration_secs,
            bit_rate,
        });
    }

    None
}

#[derive(Debug, Clone, Copy)]
struct Mp3FrameHeader {
    version: u8,
    sample_rate: u32,
    bitrate_bps: u64,
    channels: u16,
    frame_len: usize,
    samples_per_frame: u64,
}

fn parse_mp3_frame_header(bytes: &[u8], pos: usize) -> Option<Mp3FrameHeader> {
    let hdr = bytes.get(pos..pos.checked_add(4)?)?;
    if hdr[0] != 0xff || (hdr[1] & 0xe0) != 0xe0 {
        return None;
    }
    let version = (hdr[1] >> 3) & 0x03;
    let layer = (hdr[1] >> 1) & 0x03;
    if version == 1 || layer != 1 {
        // Reject reserved version and non-Layer-III frames.
        return None;
    }
    let bitrate_idx = ((hdr[2] >> 4) & 0x0f) as usize;
    let sr_idx = ((hdr[2] >> 2) & 0x03) as usize;
    let padding = ((hdr[2] >> 1) & 0x01) as usize;
    let channel_mode = (hdr[3] >> 6) & 0x03;

    if bitrate_idx == 0 || bitrate_idx == 15 || sr_idx == 3 {
        return None;
    }

    const MPEG1_L3_KBPS: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const MPEG2_L3_KBPS: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];

    let kbps = if version == 3 {
        MPEG1_L3_KBPS[bitrate_idx]
    } else {
        MPEG2_L3_KBPS[bitrate_idx]
    };
    let sample_rate = match version {
        3 => [44_100u32, 48_000, 32_000][sr_idx],
        2 => [22_050u32, 24_000, 16_000][sr_idx],
        0 => [11_025u32, 12_000, 8_000][sr_idx],
        _ => return None,
    };
    let bitrate_bps = (kbps as u64) * 1000;
    let (coef, samples_per_frame) = if version == 3 {
        (144u64, 1152u64)
    } else {
        (72u64, 576u64)
    };
    let frame_len = ((coef * bitrate_bps) / (sample_rate as u64)) as usize + padding;
    if frame_len < 4 {
        return None;
    }
    let channels = if channel_mode == 3 { 1 } else { 2 };

    Some(Mp3FrameHeader {
        version,
        sample_rate,
        bitrate_bps,
        channels,
        frame_len,
        samples_per_frame,
    })
}

fn probe_mp3_header(bytes: &[u8], file_size: u64) -> Option<AudioHeaderInfo> {
    let mut start = 0usize;
    // Skip up to 4 leading ID3v2 tags using synchsafe 28-bit size integers.
    for _ in 0..4 {
        let Some(tag) = bytes.get(start..start.checked_add(10)?) else {
            break;
        };
        if &tag[0..3] != b"ID3" {
            break;
        }
        if (tag[6] | tag[7] | tag[8] | tag[9]) & 0x80 != 0 {
            return None;
        }
        let tag_size = ((tag[6] as usize) << 21)
            | ((tag[7] as usize) << 14)
            | ((tag[8] as usize) << 7)
            | (tag[9] as usize);
        let footer = if (tag[5] & 0x10) != 0 { 10 } else { 0 };
        start = start
            .checked_add(10)?
            .checked_add(tag_size)?
            .checked_add(footer)?;
        if start >= bytes.len() {
            return None;
        }
    }

    let search_end = bytes.len().min(start.saturating_add(16 * 1024));
    let mut first_candidate: Option<(usize, Mp3FrameHeader)> = None;
    let mut confirmed: Option<(usize, Mp3FrameHeader)> = None;

    for pos in start..search_end {
        let Some(hdr) = parse_mp3_frame_header(bytes, pos) else {
            continue;
        };
        if first_candidate.is_none() {
            first_candidate = Some((pos, hdr));
        }
        if let Some(next_pos) = pos.checked_add(hdr.frame_len) {
            if next_pos.checked_add(4).is_some_and(|e| e <= bytes.len()) {
                if let Some(next_hdr) = parse_mp3_frame_header(bytes, next_pos) {
                    if next_hdr.version == hdr.version && next_hdr.sample_rate == hdr.sample_rate {
                        confirmed = Some((pos, hdr));
                        break;
                    }
                }
            } else {
                // Single-frame or header-only prefix: accept valid frame directly.
                confirmed = Some((pos, hdr));
                break;
            }
        }
    }

    let (frame_pos, hdr) =
        confirmed.or_else(|| first_candidate.filter(|(pos, _)| *pos == start))?;

    // Check for Xing / Info VBR header inside the first frame for accurate VBR duration/bitrate.
    let side_info_len = match (hdr.version == 3, hdr.channels == 1) {
        (true, true) => 17usize,
        (true, false) => 32usize,
        (false, true) => 9usize,
        (false, false) => 17usize,
    };
    let mut duration_secs: Option<f64> = None;
    let mut bit_rate = hdr.bitrate_bps;

    if let Some(xing_off) = frame_pos
        .checked_add(4)
        .and_then(|p| p.checked_add(side_info_len))
    {
        if let Some(xing) = bytes.get(xing_off..xing_off.saturating_add(16)) {
            if &xing[0..4] == b"Xing" || &xing[0..4] == b"Info" {
                let flags = u32::from_be_bytes([xing[4], xing[5], xing[6], xing[7]]);
                let mut cursor = 8usize;
                let frames = if (flags & 0x01) != 0 && xing.len() >= cursor + 4 {
                    let v = u32::from_be_bytes([
                        xing[cursor],
                        xing[cursor + 1],
                        xing[cursor + 2],
                        xing[cursor + 3],
                    ]) as u64;
                    cursor += 4;
                    Some(v)
                } else {
                    None
                };
                let vbr_bytes = if (flags & 0x02) != 0 && xing.len() >= cursor + 4 {
                    Some(u32::from_be_bytes([
                        xing[cursor],
                        xing[cursor + 1],
                        xing[cursor + 2],
                        xing[cursor + 3],
                    ]) as u64)
                } else {
                    None
                };
                if let Some(total_frames) = frames {
                    if total_frames > 0 {
                        let dur =
                            (total_frames * hdr.samples_per_frame) as f64 / hdr.sample_rate as f64;
                        if dur.is_finite() && dur > 0.0 {
                            duration_secs = Some(dur);
                            let payload_bytes = vbr_bytes
                                .unwrap_or_else(|| file_size.saturating_sub(frame_pos as u64));
                            if payload_bytes > 0 {
                                bit_rate = ((payload_bytes as f64 * 8.0) / dur).round() as u64;
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback to CBR duration when file holds at least one full audio frame.
    if duration_secs.is_none() {
        let audio_bytes = file_size.saturating_sub(frame_pos as u64);
        if audio_bytes >= hdr.frame_len as u64 && bit_rate > 0 {
            let dur = (audio_bytes as f64 * 8.0) / (bit_rate as f64);
            if dur.is_finite() && dur > 0.0 {
                duration_secs = Some(dur);
            }
        }
    }

    Some(AudioHeaderInfo {
        sample_rate: Some(hdr.sample_rate),
        channels: Some(hdr.channels),
        bits_per_sample: None,
        duration_secs,
        bit_rate: Some(bit_rate),
    })
}

fn is_pdf_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0a | 0x0c | 0x0d | 0x20)
}

fn is_pdf_delim_or_ws(b: u8) -> bool {
    is_pdf_ws(b)
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn parse_pdf_version(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    let rest = &bytes[5..bytes.len().min(16)];
    let mut end = 0usize;
    while end < rest.len() && (rest[end].is_ascii_digit() || rest[end] == b'.') {
        end += 1;
    }
    if end < 3 {
        return None;
    }
    let ver = std::str::from_utf8(&rest[..end]).ok()?;
    let (major, minor) = ver.split_once('.')?;
    if major.is_empty()
        || minor.is_empty()
        || !major.bytes().all(|b| b.is_ascii_digit())
        || !minor.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(ver.to_string())
}

fn count_pdf_page_markers_up_to(bytes: &[u8], limit: usize) -> u32 {
    let mut count = 0u32;
    let mut i = 0usize;
    let end = limit.min(bytes.len());
    while i < end {
        if bytes[i] == b'/' && bytes[i..].starts_with(b"/Type") {
            let after_type = i + 5;
            if after_type < bytes.len()
                && (is_pdf_ws(bytes[after_type]) || bytes[after_type] == b'/')
            {
                let mut j = after_type;
                while j < bytes.len() && is_pdf_ws(bytes[j]) {
                    j += 1;
                }
                if bytes[j..].starts_with(b"/Page") {
                    let after_page = j + 5;
                    let valid_boundary =
                        after_page >= bytes.len() || is_pdf_delim_or_ws(bytes[after_page]);
                    if valid_boundary {
                        count = count.saturating_add(1);
                        i = after_page;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    count
}

fn scan_pdf_pages_count_attr(bytes: &[u8]) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes[i..].starts_with(b"/Type") {
            let mut j = i + 5;
            if j < bytes.len() && (is_pdf_ws(bytes[j]) || bytes[j] == b'/') {
                while j < bytes.len() && is_pdf_ws(bytes[j]) {
                    j += 1;
                }
                if bytes[j..].starts_with(b"/Pages") {
                    let after_pages = j + 6;
                    if after_pages >= bytes.len() || is_pdf_delim_or_ws(bytes[after_pages]) {
                        // Look within the enclosing dictionary (up to 256 bytes) for `/Count N`.
                        let window_end = after_pages.saturating_add(256).min(bytes.len());
                        let mut k = after_pages;
                        while k < window_end {
                            if bytes[k..window_end].starts_with(b">>")
                                || bytes[k..window_end].starts_with(b"endobj")
                            {
                                break;
                            }
                            if bytes[k] == b'/' && bytes[k..window_end].starts_with(b"/Count") {
                                let mut m = k + 6;
                                if m < window_end && is_pdf_ws(bytes[m]) {
                                    while m < window_end && is_pdf_ws(bytes[m]) {
                                        m += 1;
                                    }
                                    let d_start = m;
                                    while m < window_end && bytes[m].is_ascii_digit() {
                                        m += 1;
                                    }
                                    if m > d_start {
                                        if let Ok(s) = std::str::from_utf8(&bytes[d_start..m]) {
                                            if let Ok(n) = s.parse::<u32>() {
                                                if n > 0 {
                                                    best = Some(best.map_or(n, |b| b.max(n)));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            k += 1;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    best
}

/// Pure-Rust PDF version and page count probe without external tools.
///
/// Parses `%PDF-x.y` and counts `/Type /Page` entries (excluding `/Type /Pages` and
/// `/PageLabel` etc.), falling back to `/Type /Pages ... /Count N` when page objects
/// are inside compressed object streams.
pub fn probe_pdf_info(bytes: &[u8]) -> Option<PdfHeaderInfo> {
    let version = parse_pdf_version(bytes)?;
    let direct_pages = count_pdf_page_markers_up_to(bytes, bytes.len());
    let pages = if direct_pages > 0 {
        Some(direct_pages)
    } else {
        scan_pdf_pages_count_attr(bytes)
    };
    Some(PdfHeaderInfo { version, pages })
}

fn stream_count_pdf_pages(path: &Path) -> Option<u32> {
    const OVERLAP: usize = 32;
    const CHUNK: usize = 64 * 1024;

    let mut f = File::open(path).ok()?;
    let mut total_direct = 0u32;
    let mut best_count_attr: Option<u32> = None;
    let mut buf = Vec::with_capacity(OVERLAP + CHUNK);
    let mut chunk = vec![0u8; CHUNK];

    loop {
        let n = match f.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        buf.extend_from_slice(&chunk[..n]);
        let limit = buf.len().saturating_sub(OVERLAP);
        if limit > 0 {
            total_direct = total_direct.saturating_add(count_pdf_page_markers_up_to(&buf, limit));
            if total_direct == 0 {
                if let Some(c) = scan_pdf_pages_count_attr(&buf) {
                    best_count_attr = Some(best_count_attr.map_or(c, |b| b.max(c)));
                }
            }
            let tail = buf[limit..].to_vec();
            buf.clear();
            buf.extend_from_slice(&tail);
        }
    }

    if !buf.is_empty() {
        total_direct = total_direct.saturating_add(count_pdf_page_markers_up_to(&buf, buf.len()));
        if total_direct == 0 {
            if let Some(c) = scan_pdf_pages_count_attr(&buf) {
                best_count_attr = Some(best_count_attr.map_or(c, |b| b.max(c)));
            }
        }
    }

    if total_direct > 0 {
        Some(total_direct)
    } else {
        best_count_attr
    }
}

fn json_value_type_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) | Value::Float(_) => "number",
        Value::Str(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

struct JsonlProbeState {
    record_count: u64,
    invalid_lines: u64,
    record_types: Vec<String>,
    first_record_keys: Vec<String>,
    saw_first_valid: bool,
}

impl JsonlProbeState {
    fn new() -> Self {
        Self {
            record_count: 0,
            invalid_lines: 0,
            record_types: Vec::new(),
            first_record_keys: Vec::new(),
            saw_first_valid: false,
        }
    }

    fn feed_line(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        match crate::data::parse_json(trimmed) {
            Ok(val) => {
                self.record_count += 1;
                let ty = json_value_type_name(&val);
                if !self.record_types.iter().any(|existing| existing == ty) {
                    self.record_types.push(ty.to_string());
                }
                if !self.saw_first_valid {
                    self.saw_first_valid = true;
                    if let Value::Object(entries) = val {
                        self.first_record_keys = entries
                            .into_iter()
                            .take(MAX_JSONL_FIRST_KEYS)
                            .map(|(k, _)| k)
                            .collect();
                    }
                }
            }
            Err(_) => {
                self.invalid_lines += 1;
            }
        }
    }

    fn finish(self) -> JsonlInfo {
        JsonlInfo {
            record_count: self.record_count,
            invalid_lines: self.invalid_lines,
            record_types: self.record_types,
            first_record_keys: self.first_record_keys,
        }
    }
}

/// Pure-Rust JSONL / NDJSON probe counting valid JSON records, invalid non-empty lines,
/// distinct top-level JSON value types, and first-record object keys.
///
/// Returns `None` cleanly on invalid UTF-8 without panicking.
pub fn probe_jsonl_info(bytes: &[u8]) -> Option<JsonlInfo> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let mut state = JsonlProbeState::new();
    for line in text.lines() {
        state.feed_line(line);
    }
    Some(state.finish())
}

fn probe_jsonl_prefix_only(bytes: &[u8]) -> Option<JsonlInfo> {
    // Only scan complete lines in a truncated prefix so a split final line is not counted invalid.
    let end = bytes.iter().rposition(|&b| b == b'\n')?;
    probe_jsonl_info(&bytes[..end])
}

fn stream_probe_jsonl(path: &Path) -> Option<JsonlInfo> {
    let f = File::open(path).ok()?;
    let mut reader = BufReader::new(f);
    let mut state = JsonlProbeState::new();
    let mut line = String::new();
    let mut first = true;
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let slice = if first {
                    first = false;
                    line.trim_start_matches('\u{feff}')
                } else {
                    line.as_str()
                };
                state.feed_line(slice);
            }
            Err(_) => return None,
        }
    }
    Some(state.finish())
}

fn collect_ini_stats(
    entries: &[(String, Value)],
    prefix: &str,
    section_count: &mut usize,
    key_count: &mut usize,
    section_names: &mut Vec<String>,
) {
    for (k, v) in entries {
        if let Value::Object(sub) = v {
            *section_count += 1;
            let full = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            if section_names.len() < MAX_INI_SECTION_NAMES {
                section_names.push(full.clone());
            }
            collect_ini_stats(sub, &full, section_count, key_count, section_names);
        } else {
            *key_count += 1;
        }
    }
}

/// Pure-Rust INI metadata probe extracting section count, key count, and section names.
/// Returns `None` cleanly on invalid UTF-8 or malformed INI without panicking.
pub fn probe_ini_info(bytes: &[u8]) -> Option<IniInfo> {
    let text = std::str::from_utf8(bytes).ok()?;
    let Value::Object(entries) = crate::data::parse_ini(text).ok()? else {
        return None;
    };
    let mut section_count = 0usize;
    let mut key_count = 0usize;
    let mut section_names = Vec::new();
    collect_ini_stats(
        &entries,
        "",
        &mut section_count,
        &mut key_count,
        &mut section_names,
    );
    Some(IniInfo {
        section_count,
        key_count,
        section_names,
    })
}

/// Pure-Rust `.env` / dotenv metadata probe extracting variable count, `export` count,
/// and variable names (capped to 64). Returns `None` cleanly on invalid UTF-8 or malformed `.env`.
pub fn probe_env_info(bytes: &[u8]) -> Option<EnvInfo> {
    let text = std::str::from_utf8(bytes).ok()?;
    let Value::Object(entries) = crate::data::parse_env(text).ok()? else {
        return None;
    };
    let clean = text.trim_start_matches('\u{feff}');
    let export_count = clean
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            trimmed
                .strip_prefix("export")
                .is_some_and(|rest| rest.starts_with([' ', '\t']))
        })
        .count();
    let keys: Vec<String> = entries
        .iter()
        .take(MAX_ENV_KEYS)
        .map(|(k, _)| k.clone())
        .collect();
    Some(EnvInfo {
        key_count: entries.len(),
        export_count,
        keys,
    })
}

fn collect_xml_value_stats(val: &Value, depth: usize, count: &mut usize, max_depth: &mut usize) {
    if depth > *max_depth {
        *max_depth = depth;
    }
    match val {
        Value::Object(entries) => {
            for (k, v) in entries {
                if k.starts_with('@') || k == "#text" {
                    continue;
                }
                match v {
                    Value::Array(items) => {
                        for item in items {
                            *count += 1;
                            collect_xml_value_stats(item, depth + 1, count, max_depth);
                        }
                    }
                    other => {
                        *count += 1;
                        collect_xml_value_stats(other, depth + 1, count, max_depth);
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                *count += 1;
                collect_xml_value_stats(item, depth + 1, count, max_depth);
            }
        }
        _ => {}
    }
}

/// Pure-Rust XML metadata probe extracting root element name, total element count,
/// maximum element depth, and presence of an `<?xml ...?>` declaration.
/// Returns `None` cleanly on invalid UTF-8 or malformed XML without panicking.
pub fn probe_xml_info(bytes: &[u8]) -> Option<XmlInfo> {
    let text = std::str::from_utf8(bytes).ok()?;
    let Value::Object(entries) = crate::data::parse_xml(text).ok()? else {
        return None;
    };
    let (root_name, root_val) = entries.first()?;
    let clean = text.trim_start_matches('\u{feff}').trim_start();
    let has_declaration = clean.starts_with("<?xml")
        && clean
            .as_bytes()
            .get(5)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'?'));
    let mut element_count = 1usize;
    let mut max_depth = 1usize;
    collect_xml_value_stats(root_val, 1, &mut element_count, &mut max_depth);
    Some(XmlInfo {
        root_element: root_name.clone(),
        element_count,
        max_depth,
        has_declaration,
    })
}

// ============================================================================
// Pure-Rust ZIP, GZIP, ISO BMFF (MP4/MOV/M4A), and Font Header Probes
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct ZipEocd {
    eocd_pos_in_tail: usize,
    entry_count: u64,
    cd_size: u64,
    cd_offset: u64,
}

fn find_zip_eocd(tail: &[u8]) -> Option<ZipEocd> {
    if tail.len() < 22 {
        return None;
    }
    let max_start = tail.len() - 22;
    let mut pos = max_start;
    loop {
        if &tail[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([tail[pos + 20], tail[pos + 21]]) as usize;
            if pos + 22 + comment_len == tail.len() {
                let entry_count = u16::from_le_bytes([tail[pos + 10], tail[pos + 11]]) as u64;
                let cd_size = u32::from_le_bytes([
                    tail[pos + 12],
                    tail[pos + 13],
                    tail[pos + 14],
                    tail[pos + 15],
                ]) as u64;
                let cd_offset = u32::from_le_bytes([
                    tail[pos + 16],
                    tail[pos + 17],
                    tail[pos + 18],
                    tail[pos + 19],
                ]) as u64;
                return Some(ZipEocd {
                    eocd_pos_in_tail: pos,
                    entry_count,
                    cd_size,
                    cd_offset,
                });
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    None
}

fn parse_zip64_extra_sizes(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
) -> (Option<u64>, Option<u64>) {
    let mut pos = 0usize;
    for _ in 0..64 {
        if pos + 4 > extra.len() {
            break;
        }
        let header_id = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let data_len = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        let data_start = pos + 4;
        let Some(data_end) = data_start.checked_add(data_len) else {
            break;
        };
        if data_end > extra.len() {
            break;
        }
        if header_id == 0x0001 {
            let data = &extra[data_start..data_end];
            let mut cur = 0usize;
            let uncomp = if need_uncomp && cur + 8 <= data.len() {
                let v = u64::from_le_bytes([
                    data[cur],
                    data[cur + 1],
                    data[cur + 2],
                    data[cur + 3],
                    data[cur + 4],
                    data[cur + 5],
                    data[cur + 6],
                    data[cur + 7],
                ]);
                cur += 8;
                Some(v)
            } else {
                None
            };
            let comp = if need_comp && cur + 8 <= data.len() {
                Some(u64::from_le_bytes([
                    data[cur],
                    data[cur + 1],
                    data[cur + 2],
                    data[cur + 3],
                    data[cur + 4],
                    data[cur + 5],
                    data[cur + 6],
                    data[cur + 7],
                ]))
            } else {
                None
            };
            return (uncomp, comp);
        }
        pos = data_end;
    }
    (None, None)
}

fn sum_zip_central_directory(cd: &[u8], expected_entries: u64) -> Option<(u64, u64, u64)> {
    let limit = (expected_entries as usize).min(MAX_ZIP_CD_ENTRIES);
    let mut pos = 0usize;
    let mut parsed = 0u64;
    let mut total_compressed = 0u64;
    let mut total_uncompressed = 0u64;

    for _ in 0..limit {
        if pos.checked_add(46)? > cd.len() {
            return None;
        }
        if &cd[pos..pos + 4] != b"PK\x01\x02" {
            return None;
        }
        let comp32 = u32::from_le_bytes([cd[pos + 20], cd[pos + 21], cd[pos + 22], cd[pos + 23]]);
        let uncomp32 = u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]);
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;

        let extra_start = pos.checked_add(46)?.checked_add(name_len)?;
        let extra_end = extra_start.checked_add(extra_len)?;
        let next_pos = extra_end.checked_add(comment_len)?;
        if next_pos > cd.len() {
            return None;
        }

        let mut comp = comp32 as u64;
        let mut uncomp = uncomp32 as u64;
        if comp32 == u32::MAX || uncomp32 == u32::MAX {
            let (u64_uncomp, u64_comp) = parse_zip64_extra_sizes(
                &cd[extra_start..extra_end],
                uncomp32 == u32::MAX,
                comp32 == u32::MAX,
            );
            if let Some(u) = u64_uncomp {
                uncomp = u;
            }
            if let Some(c) = u64_comp {
                comp = c;
            }
        }

        total_compressed = total_compressed.saturating_add(comp);
        total_uncompressed = total_uncompressed.saturating_add(uncomp);
        parsed += 1;
        pos = next_pos;
    }

    Some((parsed, total_compressed, total_uncompressed))
}

fn finalize_zip_info(entry_count: u64, compressed_bytes: u64, uncompressed_bytes: u64) -> ZipInfo {
    let compression_ratio = if uncompressed_bytes > 0 {
        let r = compressed_bytes as f64 / uncompressed_bytes as f64;
        if r.is_finite() {
            Some(r)
        } else {
            None
        }
    } else {
        None
    };
    ZipInfo {
        entry_count,
        compressed_bytes,
        uncompressed_bytes,
        compression_ratio,
    }
}

fn parse_zip64_eocd_record(buf: &[u8]) -> Option<(u64, u64, u64)> {
    if buf.len() < 56 || &buf[0..4] != b"PK\x06\x06" {
        return None;
    }
    let entries = u64::from_le_bytes([
        buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
    ]);
    let cd_size = u64::from_le_bytes([
        buf[40], buf[41], buf[42], buf[43], buf[44], buf[45], buf[46], buf[47],
    ]);
    let cd_offset = u64::from_le_bytes([
        buf[48], buf[49], buf[50], buf[51], buf[52], buf[53], buf[54], buf[55],
    ]);
    Some((entries, cd_size, cd_offset))
}

/// Pure-Rust ZIP archive probe parsing EOCD (with ZIP64 support) and Central Directory entries
/// from an in-memory buffer. Returns `None` cleanly on non-ZIP or truncated inputs.
pub fn probe_zip_info(bytes: &[u8]) -> Option<ZipInfo> {
    if bytes.len() < 22 {
        return None;
    }
    if !matches!(&bytes[0..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08") {
        return None;
    }
    let tail_start = bytes.len().saturating_sub(MAX_ZIP_EOCD_TAIL_BYTES);
    let tail = &bytes[tail_start..];
    let mut eocd = find_zip_eocd(tail)?;

    let needs_zip64 = eocd.entry_count == u16::MAX as u64
        || eocd.cd_size == u32::MAX as u64
        || eocd.cd_offset == u32::MAX as u64;
    if needs_zip64 && eocd.eocd_pos_in_tail >= 20 {
        let loc = &tail[eocd.eocd_pos_in_tail - 20..eocd.eocd_pos_in_tail];
        if &loc[0..4] == b"PK\x06\x07" {
            let z64_off = u64::from_le_bytes([
                loc[8], loc[9], loc[10], loc[11], loc[12], loc[13], loc[14], loc[15],
            ]) as usize;
            if let Some(slice) = bytes.get(z64_off..z64_off.checked_add(56)?) {
                if let Some((entries, cd_size, cd_offset)) = parse_zip64_eocd_record(slice) {
                    eocd.entry_count = entries;
                    eocd.cd_size = cd_size;
                    eocd.cd_offset = cd_offset;
                }
            }
        }
    }

    if eocd.entry_count == 0 {
        return Some(finalize_zip_info(0, 0, 0));
    }
    let cd_start = usize::try_from(eocd.cd_offset).ok()?;
    let cd_len = usize::try_from(eocd.cd_size).ok()?;
    let cd_end = cd_start.checked_add(cd_len)?;
    let cd = bytes.get(cd_start..cd_end)?;
    let (parsed, comp, uncomp) = sum_zip_central_directory(cd, eocd.entry_count)?;
    Some(finalize_zip_info(parsed, comp, uncomp))
}

fn read_exact_at(file: &mut File, offset: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    let mut total = 0usize;
    while total < len {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    if total < len {
        return None;
    }
    Some(buf)
}

fn probe_zip_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<ZipInfo> {
    if size_bytes < 22 || prefix.len() < 4 {
        return None;
    }
    if !matches!(&prefix[0..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08") {
        return None;
    }
    if size_bytes <= prefix.len() as u64 {
        return probe_zip_info(prefix);
    }

    let mut file = File::open(path).ok()?;
    let tail_len = (size_bytes as usize).min(MAX_ZIP_EOCD_TAIL_BYTES);
    let tail_start = size_bytes - tail_len as u64;
    let tail = read_exact_at(&mut file, tail_start, tail_len)?;
    let mut eocd = find_zip_eocd(&tail)?;

    let needs_zip64 = eocd.entry_count == u16::MAX as u64
        || eocd.cd_size == u32::MAX as u64
        || eocd.cd_offset == u32::MAX as u64;
    if needs_zip64 && eocd.eocd_pos_in_tail >= 20 {
        let loc = &tail[eocd.eocd_pos_in_tail - 20..eocd.eocd_pos_in_tail];
        if &loc[0..4] == b"PK\x06\x07" {
            let z64_off = u64::from_le_bytes([
                loc[8], loc[9], loc[10], loc[11], loc[12], loc[13], loc[14], loc[15],
            ]);
            if z64_off.checked_add(56)? <= size_bytes {
                let z64_buf = read_exact_at(&mut file, z64_off, 56)?;
                if let Some((entries, cd_size, cd_offset)) = parse_zip64_eocd_record(&z64_buf) {
                    eocd.entry_count = entries;
                    eocd.cd_size = cd_size;
                    eocd.cd_offset = cd_offset;
                }
            }
        }
    }

    if eocd.entry_count == 0 {
        return Some(finalize_zip_info(0, 0, 0));
    }
    let cd_end = eocd.cd_offset.checked_add(eocd.cd_size)?;
    if cd_end > size_bytes || eocd.cd_size > MAX_ZIP_CD_SCAN_BYTES {
        return None;
    }

    // Reuse the tail buffer directly when the Central Directory already sits inside it.
    if eocd.cd_offset >= tail_start {
        let rel_start = (eocd.cd_offset - tail_start) as usize;
        let rel_end = rel_start.checked_add(eocd.cd_size as usize)?;
        let cd = tail.get(rel_start..rel_end)?;
        let (parsed, comp, uncomp) = sum_zip_central_directory(cd, eocd.entry_count)?;
        return Some(finalize_zip_info(parsed, comp, uncomp));
    }

    let cd_buf = read_exact_at(&mut file, eocd.cd_offset, eocd.cd_size as usize)?;
    let (parsed, comp, uncomp) = sum_zip_central_directory(&cd_buf, eocd.entry_count)?;
    Some(finalize_zip_info(parsed, comp, uncomp))
}

/// Decode RFC 1952 GZIP header flag bits into symbolic flag names.
pub fn decode_gzip_flag_names(flags: u8) -> Vec<&'static str> {
    let mut names = Vec::new();
    if (flags & 0x01) != 0 {
        names.push("FTEXT");
    }
    if (flags & 0x02) != 0 {
        names.push("FHCRC");
    }
    if (flags & 0x04) != 0 {
        names.push("FEXTRA");
    }
    if (flags & 0x08) != 0 {
        names.push("FNAME");
    }
    if (flags & 0x10) != 0 {
        names.push("FCOMMENT");
    }
    names
}

fn parse_gzip_header(bytes: &[u8]) -> Option<GzipInfo> {
    if bytes.len() < 10 || &bytes[0..3] != b"\x1f\x8b\x08" {
        return None;
    }
    let flags = bytes[3];
    // Bits 5..7 are reserved and must be zero per RFC 1952.
    if (flags & 0xe0) != 0 {
        return None;
    }
    let mtime = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let mut pos = 10usize;

    if (flags & 0x04) != 0 {
        if pos + 2 > bytes.len() {
            return None;
        }
        let xlen = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos = pos.checked_add(2)?.checked_add(xlen)?;
        if pos > bytes.len() {
            return None;
        }
    }

    let filename = if (flags & 0x08) != 0 {
        let search_end = pos.saturating_add(4096).min(bytes.len());
        let nul_rel = bytes[pos..search_end].iter().position(|&b| b == 0)?;
        let raw_name = &bytes[pos..pos + nul_rel];
        let decoded = String::from_utf8_lossy(raw_name).into_owned();
        if decoded.is_empty() {
            None
        } else {
            Some(decoded)
        }
    } else {
        None
    };

    Some(GzipInfo {
        flags,
        flag_names: decode_gzip_flag_names(flags)
            .into_iter()
            .map(str::to_string)
            .collect(),
        filename,
        mtime,
        uncompressed_size_mod32: None,
    })
}

/// Pure-Rust GZIP (RFC 1952) header and trailer probe extracting flags, `FNAME`, `MTIME`,
/// and `ISIZE` (uncompressed size modulo 2^32 from the final 4 bytes).
pub fn probe_gzip_info(bytes: &[u8]) -> Option<GzipInfo> {
    let mut info = parse_gzip_header(bytes)?;
    if bytes.len() >= 18 {
        let n = bytes.len();
        info.uncompressed_size_mod32 = Some(u32::from_le_bytes([
            bytes[n - 4],
            bytes[n - 3],
            bytes[n - 2],
            bytes[n - 1],
        ]));
    }
    Some(info)
}

fn probe_gzip_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<GzipInfo> {
    if size_bytes <= prefix.len() as u64 {
        return probe_gzip_info(prefix);
    }
    let mut info = parse_gzip_header(prefix)?;
    if size_bytes >= 18 {
        if let Ok(mut file) = File::open(path) {
            if let Some(tail4) = read_exact_at(&mut file, size_bytes - 4, 4) {
                info.uncompressed_size_mod32 =
                    Some(u32::from_le_bytes([tail4[0], tail4[1], tail4[2], tail4[3]]));
            }
        }
    }
    Some(info)
}

fn parse_mp4_mvhd(payload: &[u8]) -> Option<(u32, Option<f64>)> {
    let &version = payload.first()?;
    let (timescale, duration, unknown_dur) = match version {
        0 => {
            if payload.len() < 20 {
                return None;
            }
            let ts = u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
            let dur =
                u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]) as u64;
            (ts, dur, dur == u32::MAX as u64)
        }
        1 => {
            if payload.len() < 32 {
                return None;
            }
            let ts = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
            let dur = u64::from_be_bytes([
                payload[24],
                payload[25],
                payload[26],
                payload[27],
                payload[28],
                payload[29],
                payload[30],
                payload[31],
            ]);
            (ts, dur, dur == u64::MAX)
        }
        _ => return None,
    };
    if timescale == 0 {
        return None;
    }
    let duration_secs = if duration > 0 && !unknown_dur {
        let secs = duration as f64 / timescale as f64;
        if secs.is_finite() && secs > 0.0 {
            Some(secs)
        } else {
            None
        }
    } else {
        None
    };
    Some((timescale, duration_secs))
}

fn parse_mp4_tkhd_dimensions(payload: &[u8]) -> Option<(u32, u32)> {
    let &version = payload.first()?;
    let off = match version {
        0 => {
            if payload.len() < 84 {
                return None;
            }
            76usize
        }
        1 => {
            if payload.len() < 96 {
                return None;
            }
            88usize
        }
        _ => return None,
    };
    let w_fixed = u32::from_be_bytes([
        payload[off],
        payload[off + 1],
        payload[off + 2],
        payload[off + 3],
    ]);
    let h_fixed = u32::from_be_bytes([
        payload[off + 4],
        payload[off + 5],
        payload[off + 6],
        payload[off + 7],
    ]);
    let w = ((w_fixed as u64 + 32_768) >> 16) as u32;
    let h = ((h_fixed as u64 + 32_768) >> 16) as u32;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn parse_mp4_moov(moov_payload: &[u8]) -> Option<Mp4Info> {
    let mut timescale: Option<u32> = None;
    let mut duration_secs: Option<f64> = None;
    let mut best_dim: Option<(u32, u32)> = None;
    let mut best_area: u64 = 0;

    let mut pos = 0usize;
    for _ in 0..128 {
        let Some((kind, payload, consumed)) = next_isobmff_box(&moov_payload[pos..]) else {
            break;
        };
        if consumed == 0 {
            break;
        }
        if &kind == b"mvhd" && timescale.is_none() {
            if let Some((ts, dur)) = parse_mp4_mvhd(payload) {
                timescale = Some(ts);
                duration_secs = dur;
            }
        } else if &kind == b"trak" {
            let mut tpos = 0usize;
            for _ in 0..64 {
                let Some((tkind, tpayload, tconsumed)) = next_isobmff_box(&payload[tpos..]) else {
                    break;
                };
                if tconsumed == 0 {
                    break;
                }
                if &tkind == b"tkhd" {
                    if let Some((w, h)) = parse_mp4_tkhd_dimensions(tpayload) {
                        let area = (w as u64) * (h as u64);
                        if area > best_area {
                            best_area = area;
                            best_dim = Some((w, h));
                        }
                    }
                    break;
                }
                tpos = match tpos.checked_add(tconsumed) {
                    Some(n) if n < payload.len() => n,
                    _ => break,
                };
            }
        }
        pos = match pos.checked_add(consumed) {
            Some(n) if n < moov_payload.len() => n,
            _ => break,
        };
    }

    if timescale.is_none() && duration_secs.is_none() && best_dim.is_none() {
        return None;
    }
    Some(Mp4Info {
        timescale,
        duration_secs,
        width: best_dim.map(|(w, _)| w),
        height: best_dim.map(|(_, h)| h),
    })
}

/// Pure-Rust ISO BMFF (MP4 / MOV / M4A / M4V / 3GP) probe parsing `moov` -> `mvhd`
/// (timescale and duration) and `trak` -> `tkhd` (width x height) from an in-memory buffer.
pub fn probe_mp4_info(bytes: &[u8]) -> Option<Mp4Info> {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    if !matches!(
        sniff_magic(bytes),
        Some(Format::Mp4 | Format::Mov | Format::M4a | Format::ThreeGp)
    ) {
        return None;
    }
    let mut pos = 0usize;
    for _ in 0..MAX_MP4_TOP_LEVEL_BOXES {
        let Some((kind, payload, consumed)) = next_isobmff_box(&bytes[pos..]) else {
            break;
        };
        if consumed == 0 {
            break;
        }
        if &kind == b"moov" {
            return parse_mp4_moov(payload);
        }
        pos = match pos.checked_add(consumed) {
            Some(n) if n < bytes.len() => n,
            _ => break,
        };
    }
    None
}

fn probe_mp4_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<Mp4Info> {
    if size_bytes < 12 || prefix.len() < 12 || &prefix[4..8] != b"ftyp" {
        return None;
    }
    if !matches!(
        sniff_magic(prefix),
        Some(Format::Mp4 | Format::Mov | Format::M4a | Format::ThreeGp)
    ) {
        return None;
    }
    if size_bytes <= prefix.len() as u64 {
        return probe_mp4_info(prefix);
    }
    if let Some(info) = probe_mp4_info(prefix) {
        return Some(info);
    }

    // Walk top-level ISO BMFF boxes by seeking past `mdat` so tail-located `moov` atoms
    // are probed cleanly without loading video payloads into memory.
    let mut file = File::open(path).ok()?;
    let mut pos = 0u64;
    let mut hdr = [0u8; 16];
    for _ in 0..MAX_MP4_TOP_LEVEL_BOXES {
        if pos.checked_add(8)? > size_bytes {
            break;
        }
        file.seek(SeekFrom::Start(pos)).ok()?;
        let to_read = (size_bytes - pos).min(16) as usize;
        let mut got = 0usize;
        while got < to_read {
            match file.read(&mut hdr[got..to_read]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        if got < 8 {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (header_len, box_size) = match size32 {
            0 => (8u64, size_bytes - pos),
            1 => {
                if got < 16 {
                    break;
                }
                let size64 = u64::from_be_bytes([
                    hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15],
                ]);
                if size64 < 16 {
                    break;
                }
                (16u64, size64)
            }
            2..=7 => break,
            n => (8u64, n as u64),
        };
        let remaining = size_bytes - pos;
        let clamped_size = box_size.min(remaining);
        if clamped_size < header_len {
            break;
        }
        if &kind == b"moov" {
            let payload_len = clamped_size - header_len;
            if payload_len == 0 || payload_len > MAX_MP4_MOOV_BYTES {
                return None;
            }
            let moov_buf = read_exact_at(&mut file, pos + header_len, payload_len as usize)?;
            return parse_mp4_moov(&moov_buf);
        }
        let next_pos = pos.checked_add(box_size)?;
        if next_pos <= pos || next_pos >= size_bytes {
            break;
        }
        pos = next_pos;
    }
    None
}

fn sfnt_header_valid(
    num_tables: u16,
    search_range: u16,
    entry_selector: u16,
    range_shift: u16,
) -> bool {
    if num_tables == 0 || num_tables > 512 {
        return false;
    }
    let max_pow2 = 1u32 << (15 - num_tables.leading_zeros());
    let exp_search_range = (max_pow2 * 16) as u16;
    let exp_entry_selector = max_pow2.trailing_zeros() as u16;
    let exp_range_shift = (num_tables as u32 * 16 - exp_search_range as u32) as u16;
    search_range == exp_search_range
        && entry_selector == exp_entry_selector
        && range_shift == exp_range_shift
}

/// Pure-Rust font container probe recognizing TrueType (`00 01 00 00` / `true`),
/// OpenType (`OTTO`), WOFF (`wOFF`), and WOFF2 (`wOF2`) headers and reporting table count.
pub fn probe_font_info(bytes: &[u8]) -> Option<FontInfo> {
    if bytes.len() < 12 {
        return None;
    }
    match &bytes[0..4] {
        b"wOF2" => {
            if bytes.len() < 48 {
                return None;
            }
            let table_count = u16::from_be_bytes([bytes[12], bytes[13]]);
            let reserved = u16::from_be_bytes([bytes[14], bytes[15]]);
            if table_count == 0 || reserved != 0 {
                return None;
            }
            Some(FontInfo {
                format: "woff2",
                table_count,
            })
        }
        b"wOFF" => {
            if bytes.len() < 44 {
                return None;
            }
            let table_count = u16::from_be_bytes([bytes[12], bytes[13]]);
            let reserved = u16::from_be_bytes([bytes[14], bytes[15]]);
            if table_count == 0 || reserved != 0 {
                return None;
            }
            Some(FontInfo {
                format: "woff",
                table_count,
            })
        }
        b"OTTO" => {
            let table_count = u16::from_be_bytes([bytes[4], bytes[5]]);
            if table_count == 0 || table_count > 512 {
                return None;
            }
            Some(FontInfo {
                format: "opentype",
                table_count,
            })
        }
        b"\x00\x01\x00\x00" | b"true" => {
            let table_count = u16::from_be_bytes([bytes[4], bytes[5]]);
            let search_range = u16::from_be_bytes([bytes[6], bytes[7]]);
            let entry_selector = u16::from_be_bytes([bytes[8], bytes[9]]);
            let range_shift = u16::from_be_bytes([bytes[10], bytes[11]]);
            if !sfnt_header_valid(table_count, search_range, entry_selector, range_shift) {
                return None;
            }
            Some(FontInfo {
                format: "truetype",
                table_count,
            })
        }
        _ => None,
    }
}

// ============================================================================
// Pure-Rust TAR, SQLite 3, and Native Executable (ELF / Mach-O / PE) Probes
// ============================================================================

fn is_tar_zero_block(block: &[u8]) -> bool {
    block.len() >= 512 && block[..512].iter().all(|&b| b == 0)
}

fn is_ustar_magic(block: &[u8]) -> bool {
    block.len() >= 263 && (&block[257..263] == b"ustar\0" || &block[257..263] == b"ustar ")
}

fn parse_tar_size(field: &[u8]) -> Option<u64> {
    if field.len() != 12 {
        return None;
    }
    // GNU tar base-256 binary size encoding (MSB set on byte 0).
    if (field[0] & 0x80) != 0 {
        if (field[0] & 0x40) != 0 {
            return None; // Negative base-256 size is invalid.
        }
        if (field[0] & 0x7f) != 0 || field[1] != 0 || field[2] != 0 || field[3] != 0 {
            return None; // Exceeds u64.
        }
        return Some(u64::from_be_bytes([
            field[4], field[5], field[6], field[7], field[8], field[9], field[10], field[11],
        ]));
    }
    let nul_end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let s = std::str::from_utf8(&field[..nul_end]).ok()?.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

fn tar_padded_size(size: u64) -> Option<u64> {
    let rem = size % TAR_BLOCK_SIZE;
    if rem == 0 {
        Some(size)
    } else {
        size.checked_add(TAR_BLOCK_SIZE - rem)
    }
}

fn record_tar_header(block: &[u8], info: &mut TarInfo) -> Option<u64> {
    let entry_size = parse_tar_size(&block[124..136])?;
    let typeflag = block[156];
    // Skip internal GNU/PAX metadata pseudo-headers from user-visible entry counts.
    match typeflag {
        b'L' | b'K' | b'x' | b'g' | b'X' => {}
        b'5' => {
            info.entry_count += 1;
            info.directories += 1;
        }
        b'2' => {
            info.entry_count += 1;
            info.symlinks += 1;
        }
        b'0' | 0 | b'7' | b'S' => {
            info.entry_count += 1;
            info.regular_files += 1;
            info.total_payload_bytes = info.total_payload_bytes.saturating_add(entry_size);
        }
        _ => {
            info.entry_count += 1;
            info.total_payload_bytes = info.total_payload_bytes.saturating_add(entry_size);
        }
    }
    Some(entry_size)
}

/// Pure-Rust POSIX `ustar` / GNU TAR archive header walker over an in-memory byte slice.
/// Returns `None` cleanly on non-TAR, corrupted, or empty buffers without panicking.
pub fn probe_tar_info(bytes: &[u8]) -> Option<TarInfo> {
    if bytes.len() < TAR_BLOCK_SIZE as usize {
        return None;
    }
    if !is_ustar_magic(bytes) || !tar_header_checksum_valid(&bytes[..512]) {
        return None;
    }

    let mut info = TarInfo {
        entry_count: 0,
        regular_files: 0,
        directories: 0,
        symlinks: 0,
        total_payload_bytes: 0,
    };
    let mut pos = 0usize;
    let max_headers = (MAX_TAR_ENTRIES * 2) as usize;
    let mut saw_header = false;

    for _ in 0..max_headers {
        let Some(end_hdr) = pos.checked_add(TAR_BLOCK_SIZE as usize) else {
            break;
        };
        if end_hdr > bytes.len() {
            break;
        }
        let block = &bytes[pos..end_hdr];
        if is_tar_zero_block(block) {
            break;
        }
        if !tar_header_checksum_valid(block) {
            break;
        }
        let Some(entry_size) = record_tar_header(block, &mut info) else {
            break;
        };
        saw_header = true;
        if info.entry_count >= MAX_TAR_ENTRIES {
            break;
        }
        let Some(padded) = tar_padded_size(entry_size) else {
            break;
        };
        let Ok(padded_usize) = usize::try_from(padded) else {
            break;
        };
        let Some(next_pos) = end_hdr.checked_add(padded_usize) else {
            break;
        };
        if next_pos <= pos || next_pos > bytes.len() {
            break;
        }
        pos = next_pos;
    }

    if saw_header {
        Some(info)
    } else {
        None
    }
}

fn probe_tar_file(
    path: &Path,
    size_bytes: u64,
    prefix: &[u8],
    allow_v7_without_ustar: bool,
) -> Option<TarInfo> {
    if size_bytes < TAR_BLOCK_SIZE || prefix.len() < TAR_BLOCK_SIZE as usize {
        return None;
    }
    let first_valid = if is_ustar_magic(prefix) {
        tar_header_checksum_valid(&prefix[..512])
    } else if allow_v7_without_ustar {
        !is_tar_zero_block(prefix) && tar_header_checksum_valid(&prefix[..512])
    } else {
        false
    };
    if !first_valid {
        return None;
    }
    if size_bytes <= prefix.len() as u64 && is_ustar_magic(prefix) {
        return probe_tar_info(prefix);
    }

    // Stream 512-byte headers by seeking over entry payloads without buffering file data.
    let mut file = File::open(path).ok()?;
    let mut block = [0u8; 512];
    let mut pos = 0u64;
    let mut info = TarInfo {
        entry_count: 0,
        regular_files: 0,
        directories: 0,
        symlinks: 0,
        total_payload_bytes: 0,
    };
    let mut saw_header = false;
    let max_headers = MAX_TAR_ENTRIES.saturating_mul(2);

    for _ in 0..max_headers {
        let Some(end_hdr) = pos.checked_add(TAR_BLOCK_SIZE) else {
            break;
        };
        if end_hdr > size_bytes {
            break;
        }
        if file.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut got = 0usize;
        while got < block.len() {
            match file.read(&mut block[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return if saw_header { Some(info) } else { None },
            }
        }
        if got < block.len() || is_tar_zero_block(&block) {
            break;
        }
        if !tar_header_checksum_valid(&block) {
            break;
        }
        let Some(entry_size) = record_tar_header(&block, &mut info) else {
            break;
        };
        saw_header = true;
        if info.entry_count >= MAX_TAR_ENTRIES {
            break;
        }
        let Some(padded) = tar_padded_size(entry_size) else {
            break;
        };
        let Some(next_pos) = end_hdr.checked_add(padded) else {
            break;
        };
        if next_pos <= pos || next_pos > size_bytes {
            break;
        }
        pos = next_pos;
    }

    if saw_header {
        Some(info)
    } else {
        None
    }
}

/// Pure-Rust SQLite 3 database header probe parsing the 100-byte header (`"SQLite format 3\0"`):
/// page size (`1` mapped to `65536`), write/read format versions (`2` = WAL vs `1` = rollback),
/// page count, text encoding, schema cookie, user version, and application ID.
pub fn probe_sqlite_info(bytes: &[u8]) -> Option<SqliteInfo> {
    if bytes.len() < 100 || &bytes[0..16] != b"SQLite format 3\0" {
        return None;
    }
    let raw_page = u16::from_be_bytes([bytes[16], bytes[17]]);
    let page_size: u32 = if raw_page == 1 {
        65_536
    } else if raw_page >= 512 && raw_page.is_power_of_two() {
        raw_page as u32
    } else {
        return None;
    };
    let write_version = bytes[18];
    let read_version = bytes[19];
    if write_version == 0 || read_version == 0 {
        return None;
    }
    let journal_mode = if write_version == 2 || read_version == 2 {
        "wal"
    } else {
        "rollback"
    };
    let page_count = u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let schema_cookie = u32::from_be_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
    let text_encoding = match u32::from_be_bytes([bytes[56], bytes[57], bytes[58], bytes[59]]) {
        1 => "UTF-8",
        2 => "UTF-16le",
        3 => "UTF-16be",
        _ => "unknown",
    };
    let user_version = u32::from_be_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]);
    let application_id = u32::from_be_bytes([bytes[68], bytes[69], bytes[70], bytes[71]]);

    Some(SqliteInfo {
        page_size,
        write_version,
        read_version,
        journal_mode,
        page_count,
        text_encoding,
        schema_cookie,
        user_version,
        application_id,
    })
}

fn macho_cputype_info(cputype: u32) -> Option<(&'static str, &'static str)> {
    match cputype {
        0x0100_0007 => Some(("x86_64", "little")),
        0x0000_0007 => Some(("x86", "little")),
        0x0100_000c => Some(("aarch64", "little")),
        0x0200_000c => Some(("arm64_32", "little")),
        0x0000_000c => Some(("arm", "little")),
        0x0100_0012 => Some(("ppc64", "big")),
        0x0000_0012 => Some(("ppc", "big")),
        _ => None,
    }
}

/// Pure-Rust native executable and shared-library probe identifying ELF32/ELF64,
/// Mach-O 32/64-bit, Mach-O Universal Fat (disambiguated from Java `.class`),
/// and PE32/PE32+ (`MZ` + `PE\0\0`) containers with architecture and endianness.
pub fn probe_binary_exec_info(bytes: &[u8]) -> Option<BinaryExecInfo> {
    if bytes.len() < 4 {
        return None;
    }

    // 1. ELF (`\x7fELF`)
    if &bytes[0..4] == b"\x7fELF" {
        if bytes.len() < 20 {
            return None;
        }
        let format = match bytes[4] {
            1 => "ELF32",
            2 => "ELF64",
            _ => return None,
        };
        let (endianness, e_machine) = match bytes[5] {
            1 => ("little", u16::from_le_bytes([bytes[18], bytes[19]])),
            2 => ("big", u16::from_be_bytes([bytes[18], bytes[19]])),
            _ => return None,
        };
        let arch = match e_machine {
            0x0003 => "x86".to_string(),
            0x0008 => "mips".to_string(),
            0x0014 => "ppc".to_string(),
            0x0015 => "ppc64".to_string(),
            0x0016 => "s390x".to_string(),
            0x0028 => "arm".to_string(),
            0x003e => "x86_64".to_string(),
            0x00b7 => "aarch64".to_string(),
            0x00f3 => {
                if bytes[4] == 2 {
                    "riscv64".to_string()
                } else {
                    "riscv32".to_string()
                }
            }
            0x0102 => {
                if bytes[4] == 2 {
                    "loongarch64".to_string()
                } else {
                    "loongarch32".to_string()
                }
            }
            other => format!("unknown(0x{other:04x})"),
        };
        return Some(BinaryExecInfo {
            format: format.to_string(),
            arch,
            endianness,
        });
    }

    // 2. Mach-O single-architecture and Universal Fat headers
    match &bytes[0..4] {
        [0xfe, 0xed, 0xfa, 0xce] | [0xce, 0xfa, 0xed, 0xfe] => {
            if bytes.len() < 12 {
                return None;
            }
            let big = bytes[0] == 0xfe;
            let cputype = if big {
                u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])
            } else {
                u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])
            };
            let arch = macho_cputype_info(cputype)
                .map(|(a, _)| a.to_string())
                .unwrap_or_else(|| format!("unknown(0x{cputype:08x})"));
            return Some(BinaryExecInfo {
                format: "Mach-O 32-bit".to_string(),
                arch,
                endianness: if big { "big" } else { "little" },
            });
        }
        [0xfe, 0xed, 0xfa, 0xcf] | [0xcf, 0xfa, 0xed, 0xfe] => {
            if bytes.len() < 12 {
                return None;
            }
            let big = bytes[0] == 0xfe;
            let cputype = if big {
                u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])
            } else {
                u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])
            };
            let arch = macho_cputype_info(cputype)
                .map(|(a, _)| a.to_string())
                .unwrap_or_else(|| format!("unknown(0x{cputype:08x})"));
            return Some(BinaryExecInfo {
                format: "Mach-O 64-bit".to_string(),
                arch,
                endianness: if big { "big" } else { "little" },
            });
        }
        [0xca, 0xfe, 0xba, 0xbe] | [0xca, 0xfe, 0xba, 0xbf] => {
            // Strictly disambiguate Mach-O Universal Fat from Java `.class` files (whose
            // major version in bytes 6..8 is >= 45) by capping slice count and validating
            // every fat_arch cputype.
            if bytes.len() < 8 {
                return None;
            }
            let is_fat64 = bytes[3] == 0xbf;
            let entry_size = if is_fat64 { 32usize } else { 20usize };
            let nfat = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
            if nfat == 0 || nfat > 32 {
                return None;
            }
            let needed = 8usize.checked_add(nfat.checked_mul(entry_size)?)?;
            if bytes.len() < needed {
                return None;
            }
            let mut arches: Vec<&'static str> = Vec::with_capacity(nfat);
            let mut saw_little = false;
            let mut saw_big = false;
            for i in 0..nfat {
                let off = 8 + i * entry_size;
                let cputype = u32::from_be_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]);
                let (arch_name, slice_endian) = macho_cputype_info(cputype)?;
                if !arches.contains(&arch_name) {
                    arches.push(arch_name);
                }
                if slice_endian == "little" {
                    saw_little = true;
                } else {
                    saw_big = true;
                }
            }
            let endianness = match (saw_little, saw_big) {
                (true, false) => "little",
                (false, true) => "big",
                _ => "mixed",
            };
            let noun = if nfat == 1 { "slice" } else { "slices" };
            return Some(BinaryExecInfo {
                format: format!("Mach-O Universal Fat ({nfat} {noun})"),
                arch: arches.join(", "),
                endianness,
            });
        }
        _ => {}
    }

    // 3. PE / COFF (`MZ` DOS header + `e_lfanew` -> `PE\0\0`)
    if &bytes[0..2] == b"MZ" && bytes.len() >= 64 {
        let pe_off = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]) as usize;
        let coff_end = pe_off.checked_add(24)?;
        if pe_off < 4 || coff_end > bytes.len() {
            return None;
        }
        if &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
            return None;
        }
        let machine = u16::from_le_bytes([bytes[pe_off + 4], bytes[pe_off + 5]]);
        let arch = match machine {
            0x8664 => "x86_64".to_string(),
            0x014c => "x86".to_string(),
            0xaa64 => "aarch64".to_string(),
            0x01c0 | 0x01c4 => "arm".to_string(),
            0x5032 => "riscv32".to_string(),
            0x5064 => "riscv64".to_string(),
            0x6264 => "loongarch64".to_string(),
            other => format!("unknown(0x{other:04x})"),
        };
        let opt_size = u16::from_le_bytes([bytes[pe_off + 20], bytes[pe_off + 21]]) as usize;
        let format = if opt_size >= 2 && pe_off + 26 <= bytes.len() {
            match u16::from_le_bytes([bytes[pe_off + 24], bytes[pe_off + 25]]) {
                0x020b => "PE32+",
                0x010b => "PE32",
                0x0107 => "PE ROM",
                _ => "PE",
            }
        } else {
            "PE"
        };
        return Some(BinaryExecInfo {
            format: format.to_string(),
            arch,
            endianness: "little",
        });
    }

    None
}

// ============================================================================
// Pure-Rust Streaming WebAssembly, Zstandard, XZ, Bzip2, and Parquet Probes
// ============================================================================

fn wasm_section_name(id: u8) -> Option<&'static str> {
    match id {
        0 => Some("Custom"),
        1 => Some("Type"),
        2 => Some("Import"),
        3 => Some("Function"),
        4 => Some("Table"),
        5 => Some("Memory"),
        6 => Some("Global"),
        7 => Some("Export"),
        8 => Some("Start"),
        9 => Some("Element"),
        10 => Some("Code"),
        11 => Some("Data"),
        12 => Some("DataCount"),
        _ => None,
    }
}

fn read_leb128_u32(bytes: &[u8]) -> Option<(u32, usize)> {
    let mut result = 0u32;
    let mut shift = 0u32;
    for (idx, &b) in bytes.iter().enumerate().take(5) {
        if idx == 4 && (b & 0xf0) != 0 {
            // Overlong (> 5 bytes) or value exceeds u32::MAX.
            return None;
        }
        result |= ((b & 0x7f) as u32) << shift;
        if (b & 0x80) == 0 {
            return Some((result, idx + 1));
        }
        shift += 7;
    }
    None
}

fn record_wasm_section(sections: &mut Vec<(String, u32)>, name: &str) {
    if let Some((_, count)) = sections.iter_mut().find(|(k, _)| k == name) {
        *count = count.saturating_add(1);
    } else {
        sections.push((name.to_string(), 1));
    }
}

/// Pure-Rust WebAssembly binary header and LEB128 section walker over an in-memory buffer.
/// Validates `\0asm` magic, version `1`, every LEB128 section size, and custom section UTF-8
/// names with strict truncation and overflow guards.
pub fn probe_wasm_info(bytes: &[u8]) -> Option<WasmInfo> {
    if bytes.len() < 8 || &bytes[0..4] != b"\0asm" {
        return None;
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 1 {
        return None;
    }
    let mut pos = 8usize;
    let mut sections: Vec<(String, u32)> = Vec::new();
    let mut custom_sections: Vec<String> = Vec::new();
    let mut walked = 0usize;

    while pos < bytes.len() {
        if walked >= MAX_WASM_SECTIONS {
            break;
        }
        let sec_id = bytes[pos];
        let sec_name = wasm_section_name(sec_id)?;
        let (sec_size, leb_len) = read_leb128_u32(bytes.get(pos + 1..)?)?;
        let payload_start = pos.checked_add(1)?.checked_add(leb_len)?;
        let payload_end = payload_start.checked_add(sec_size as usize)?;
        if payload_end > bytes.len() {
            return None;
        }
        if sec_id == 0 {
            let payload = &bytes[payload_start..payload_end];
            let (name_len, name_leb_len) = read_leb128_u32(payload)?;
            let name_end = (name_leb_len as u64).checked_add(name_len as u64)?;
            if name_end > sec_size as u64 {
                return None;
            }
            if (name_len as usize) <= MAX_WASM_CUSTOM_NAME_BYTES {
                let name_slice = payload.get(name_leb_len..name_leb_len + name_len as usize)?;
                let name = std::str::from_utf8(name_slice).ok()?;
                if custom_sections.len() < MAX_WASM_CUSTOM_SECTIONS {
                    custom_sections.push(name.to_string());
                }
            }
        }
        record_wasm_section(&mut sections, sec_name);
        pos = payload_end;
        walked += 1;
    }

    Some(WasmInfo {
        version,
        sections,
        custom_sections,
    })
}

fn probe_wasm_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<WasmInfo> {
    if size_bytes < 8 || prefix.len() < 8 || &prefix[0..4] != b"\0asm" {
        return None;
    }
    let version = u32::from_le_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
    if version != 1 {
        return None;
    }
    if size_bytes <= prefix.len() as u64 {
        return probe_wasm_info(prefix);
    }

    // Stream LEB128 section headers by seeking past section payloads so large Wasm binaries
    // never get buffered in memory.
    let mut file = File::open(path).ok()?;
    let mut pos = 8u64;
    let mut sections: Vec<(String, u32)> = Vec::new();
    let mut custom_sections: Vec<String> = Vec::new();
    let mut hdr = [0u8; 272];
    let mut walked = 0usize;

    while pos < size_bytes {
        if walked >= MAX_WASM_SECTIONS {
            break;
        }
        file.seek(SeekFrom::Start(pos)).ok()?;
        let to_read = (size_bytes - pos).min(hdr.len() as u64) as usize;
        let mut got = 0usize;
        while got < to_read {
            match file.read(&mut hdr[got..to_read]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        if got < 2 {
            return None;
        }
        let sec_id = hdr[0];
        let sec_name = wasm_section_name(sec_id)?;
        let (sec_size, leb_len) = read_leb128_u32(&hdr[1..got])?;
        let payload_off = 1 + leb_len;
        let payload_start = pos.checked_add(payload_off as u64)?;
        let next_pos = payload_start.checked_add(sec_size as u64)?;
        if next_pos > size_bytes {
            return None;
        }
        if sec_id == 0 {
            let avail = got.saturating_sub(payload_off).min(sec_size as usize);
            let payload_head = &hdr[payload_off..payload_off + avail];
            let (name_len, name_leb_len) = read_leb128_u32(payload_head)?;
            let name_end = (name_leb_len as u64).checked_add(name_len as u64)?;
            if name_end > sec_size as u64 {
                return None;
            }
            if (name_len as usize) <= MAX_WASM_CUSTOM_NAME_BYTES {
                let name_slice =
                    payload_head.get(name_leb_len..name_leb_len + name_len as usize)?;
                let name = std::str::from_utf8(name_slice).ok()?;
                if custom_sections.len() < MAX_WASM_CUSTOM_SECTIONS {
                    custom_sections.push(name.to_string());
                }
            }
        }
        record_wasm_section(&mut sections, sec_name);
        pos = next_pos;
        walked += 1;
    }

    Some(WasmInfo {
        version,
        sections,
        custom_sections,
    })
}

/// Pure-Rust Zstandard frame header probe per RFC 8878 (`28 B5 2F FD`).
/// Extracts `content_size` (when present), `window_size`, `single_segment`, `checksum`, and `dict_id`.
pub fn probe_zstd_info(bytes: &[u8]) -> Option<ZstdInfo> {
    if bytes.len() < 5 || &bytes[0..4] != b"\x28\xb5\x2f\xfd" {
        return None;
    }
    let fhd = bytes[4];
    // RFC 8878 §3.1.1.1.1.4: Reserved bit (bit 3) MUST be zero.
    if (fhd & 0x08) != 0 {
        return None;
    }
    let fcs_flag = (fhd >> 6) & 0x03;
    let single_segment = ((fhd >> 5) & 0x01) != 0;
    let checksum = ((fhd >> 2) & 0x01) != 0;
    let dict_id_flag = fhd & 0x03;

    let mut pos = 5usize;
    let mut window_size: Option<u64> = None;
    if !single_segment {
        let wd = *bytes.get(pos)?;
        pos += 1;
        let exponent = (wd >> 3) as u32;
        let mantissa = (wd & 0x07) as u64;
        let window_base = 1u64.checked_shl(10 + exponent)?;
        let window_add = (window_base >> 3).checked_mul(mantissa)?;
        window_size = Some(window_base.checked_add(window_add)?);
    }

    let dict_id_len: usize = match dict_id_flag {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let dict_slice = bytes.get(pos..pos.checked_add(dict_id_len)?)?;
    let dict_id = match dict_id_len {
        0 => None,
        1 => Some(dict_slice[0] as u32),
        2 => Some(u16::from_le_bytes([dict_slice[0], dict_slice[1]]) as u32),
        4 => Some(u32::from_le_bytes([
            dict_slice[0],
            dict_slice[1],
            dict_slice[2],
            dict_slice[3],
        ])),
        _ => unreachable!(),
    };
    pos += dict_id_len;

    let fcs_len: usize = match (fcs_flag, single_segment) {
        (0, false) => 0,
        (0, true) => 1,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let fcs_slice = bytes.get(pos..pos.checked_add(fcs_len)?)?;
    let content_size = match fcs_len {
        0 => None,
        1 => Some(fcs_slice[0] as u64),
        2 => Some(u16::from_le_bytes([fcs_slice[0], fcs_slice[1]]) as u64 + 256),
        4 => Some(
            u32::from_le_bytes([fcs_slice[0], fcs_slice[1], fcs_slice[2], fcs_slice[3]]) as u64,
        ),
        8 => Some(u64::from_le_bytes([
            fcs_slice[0],
            fcs_slice[1],
            fcs_slice[2],
            fcs_slice[3],
            fcs_slice[4],
            fcs_slice[5],
            fcs_slice[6],
            fcs_slice[7],
        ])),
        _ => unreachable!(),
    };

    if single_segment {
        window_size = content_size;
    }

    Some(ZstdInfo {
        content_size,
        window_size,
        single_segment,
        checksum,
        dict_id,
    })
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn parse_xz_header_check(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 12 || &bytes[0..6] != b"\xfd7zXZ\x00" {
        return None;
    }
    if bytes[6] != 0x00 || (bytes[7] & 0xf0) != 0x00 {
        return None;
    }
    let stored_crc = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if crc32_ieee(&bytes[6..8]) != stored_crc {
        return None;
    }
    match bytes[7] & 0x0f {
        0x00 => Some("None"),
        0x01 => Some("CRC32"),
        0x04 => Some("CRC64"),
        0x0a => Some("SHA-256"),
        _ => None,
    }
}

fn validate_xz_tail(tail: &[u8], file_size: u64) -> (bool, Option<u64>) {
    if file_size < 32 || (file_size % 4) != 0 || tail.len() < 12 || (tail.len() % 4) != 0 {
        return (false, None);
    }
    let mut end = tail.len();
    let mut padding_bytes = 0u64;
    while end >= 4 && tail[end - 4..end] == [0, 0, 0, 0] {
        padding_bytes += 4;
        end -= 4;
    }
    if end < 12 {
        return (false, None);
    }
    let footer = &tail[end - 12..end];
    if &footer[10..12] != b"YZ" {
        return (false, None);
    }
    if footer[8] != 0x00 || (footer[9] & 0xf0) != 0x00 {
        return (false, None);
    }
    let stored_crc = u32::from_le_bytes([footer[0], footer[1], footer[2], footer[3]]);
    if crc32_ieee(&footer[4..10]) != stored_crc {
        return (false, None);
    }
    let stored_bw = u32::from_le_bytes([footer[4], footer[5], footer[6], footer[7]]) as u64;
    let Some(real_bw) = stored_bw.checked_add(1).and_then(|v| v.checked_mul(4)) else {
        return (false, None);
    };
    let Some(footer_offset) = file_size
        .checked_sub(padding_bytes)
        .and_then(|v| v.checked_sub(12))
    else {
        return (false, None);
    };
    if footer_offset < 12u64.saturating_add(real_bw) {
        return (false, None);
    }
    (true, Some(padding_bytes))
}

/// Pure-Rust XZ (`.xz`) stream header and footer/padding sanity probe over an in-memory buffer.
pub fn probe_xz_info(bytes: &[u8]) -> Option<XzInfo> {
    let check_type = parse_xz_header_check(bytes)?;
    let (footer_valid, padding_bytes) = validate_xz_tail(bytes, bytes.len() as u64);
    Some(XzInfo {
        check_type,
        footer_valid,
        padding_bytes,
    })
}

fn probe_xz_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<XzInfo> {
    let check_type = parse_xz_header_check(prefix)?;
    if size_bytes <= prefix.len() as u64 {
        let (footer_valid, padding_bytes) = validate_xz_tail(prefix, size_bytes);
        return Some(XzInfo {
            check_type,
            footer_valid,
            padding_bytes,
        });
    }
    if size_bytes < 32 || (size_bytes % 4) != 0 {
        return Some(XzInfo {
            check_type,
            footer_valid: false,
            padding_bytes: None,
        });
    }
    let tail_len = (size_bytes.min(MAX_XZ_TAIL_BYTES) as usize) & !3;
    let (footer_valid, padding_bytes) = if let Ok(mut file) = File::open(path) {
        match read_exact_at(&mut file, size_bytes - tail_len as u64, tail_len) {
            Some(tail) => validate_xz_tail(&tail, size_bytes),
            None => (false, None),
        }
    } else {
        (false, None)
    };
    Some(XzInfo {
        check_type,
        footer_valid,
        padding_bytes,
    })
}

/// Pure-Rust Bzip2 (`.bz2`) stream header probe validating `BZh[1-9]` plus the 48-bit
/// block (`1AY&SY`) or empty-stream (`17 72 45 38 50 90`) signature and reporting block size (`100..=900 KB`).
pub fn probe_bzip2_info(bytes: &[u8]) -> Option<Bzip2Info> {
    if bytes.len() < 10 || &bytes[0..3] != b"BZh" || !matches!(bytes[3], b'1'..=b'9') {
        return None;
    }
    if &bytes[4..10] != b"1AY&SY" && &bytes[4..10] != b"\x17\x72\x45\x38\x50\x90" {
        return None;
    }
    let level = bytes[3] - b'0';
    let block_size_kb = (level as u32) * 100;
    Some(Bzip2Info {
        level,
        block_size_kb,
    })
}

/// Pure-Rust Apache Parquet (`.parquet`) header/trailer probe validating leading and trailing
/// `PAR1` magic bytes and footer metadata length bounds over an in-memory buffer.
pub fn probe_parquet_info(bytes: &[u8]) -> Option<ParquetInfo> {
    if bytes.len() < 12 || &bytes[0..4] != b"PAR1" {
        return None;
    }
    let n = bytes.len();
    if &bytes[n - 4..n] != b"PAR1" {
        return None;
    }
    let footer_bytes = u32::from_le_bytes([bytes[n - 8], bytes[n - 7], bytes[n - 6], bytes[n - 5]]);
    if footer_bytes == 0 || (footer_bytes as u64) > (n as u64 - 12) {
        return None;
    }
    Some(ParquetInfo { footer_bytes })
}

fn probe_parquet_file(path: &Path, size_bytes: u64, prefix: &[u8]) -> Option<ParquetInfo> {
    if size_bytes < 12 || prefix.len() < 4 || &prefix[0..4] != b"PAR1" {
        return None;
    }
    if size_bytes <= prefix.len() as u64 {
        return probe_parquet_info(prefix);
    }
    let mut file = File::open(path).ok()?;
    let tail8 = read_exact_at(&mut file, size_bytes - 8, 8)?;
    if &tail8[4..8] != b"PAR1" {
        return None;
    }
    let footer_bytes = u32::from_le_bytes([tail8[0], tail8[1], tail8[2], tail8[3]]);
    if footer_bytes == 0 || (footer_bytes as u64) > size_bytes - 12 {
        return None;
    }
    Some(ParquetInfo { footer_bytes })
}

/// Return true when a file's extension format disagrees with its binary magic bytes,
/// while treating legitimate container overlaps (ZIP-based Office/EPUB documents,
/// Ogg/Opus, MP4/M4A/MOV/3GP, and MKV/WebM/MKA) as matching.
pub fn is_misnamed_pair(ext_fmt: Option<Format>, sniffed_fmt: Option<Format>) -> bool {
    let (Some(ext), Some(sniffed)) = (ext_fmt, sniffed_fmt) else {
        return false;
    };
    if ext == sniffed {
        return false;
    }
    if ext.family() == Family::Document && sniffed == Format::Zip {
        return false;
    }
    if matches!(ext, Format::Opus | Format::Ogg) && matches!(sniffed, Format::Opus | Format::Ogg) {
        return false;
    }
    if matches!(
        ext,
        Format::M4a | Format::Mp4 | Format::Mov | Format::ThreeGp
    ) && matches!(
        sniffed,
        Format::M4a | Format::Mp4 | Format::Mov | Format::ThreeGp
    ) {
        return false;
    }
    if matches!(ext, Format::Mkv | Format::Webm | Format::Mka)
        && matches!(sniffed, Format::Mkv | Format::Webm | Format::Mka)
    {
        return false;
    }
    true
}

fn read_exact_up_to(file: &mut File, buf: &mut [u8], path: &Path) -> Result<usize, String> {
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Failed to read {}: {e}", path.display())),
        }
    }
    Ok(total)
}

fn extend_prefix(
    file: &mut File,
    initial: &[u8],
    max_bytes: usize,
    path: &Path,
) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(max_bytes);
    buf.extend_from_slice(initial);
    let mut chunk = [0u8; 8192];
    while buf.len() < max_bytes {
        let remaining = max_bytes - buf.len();
        let to_read = remaining.min(chunk.len());
        match file.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Failed to read {}: {e}", path.display())),
        }
    }
    Ok(buf)
}

fn jpeg_reached_scan_or_eoi(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return true;
    }
    let mut pos = 2usize;
    while pos < bytes.len() {
        if bytes[pos] != 0xff {
            return true;
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return false;
        }
        let marker = bytes[pos];
        pos += 1;
        match marker {
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            0xd9 | 0xda => return true,
            _ => {}
        }
        if pos + 2 > bytes.len() {
            return false;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            return true;
        }
        let Some(next) = pos.checked_add(seg_len) else {
            return true;
        };
        if next > bytes.len() {
            return false;
        }
        pos = next;
    }
    false
}

fn needs_extended_probe(detected_format: Option<Format>, initial: &[u8], size_bytes: u64) -> bool {
    if size_bytes <= initial.len() as u64 {
        return false;
    }
    match detected_format {
        Some(
            Format::Png
            | Format::Gif
            | Format::Webp
            | Format::Bmp
            | Format::Qoi
            | Format::Psd
            | Format::Flac,
        ) => false,
        Some(Format::Ico) => {
            if initial.len() < 6 {
                return true;
            }
            let declared = u16::from_le_bytes([initial[4], initial[5]]) as usize;
            let available = (initial.len() - 6) / 16;
            declared > available
        }
        Some(Format::Jpg) => {
            probe_jpeg_dimensions(initial).is_none()
                || (probe_jpeg_exif(initial).is_none() && !jpeg_reached_scan_or_eoi(initial))
        }
        Some(Format::Tiff | Format::Avif | Format::Heic | Format::Svg | Format::Ppm) => {
            probe_image_dimensions(initial).is_none()
        }
        Some(Format::Wav) => match probe_wav_header(initial, size_bytes) {
            Some(info) => info.duration_secs.is_none(),
            None => true,
        },
        Some(Format::Mp3) => probe_mp3_header(initial, size_bytes).is_none(),
        Some(Format::Ogg | Format::Opus) => {
            size_bytes <= MAX_HEADER_PROBE_BYTES as u64 || probe_ogg_header(initial).is_none()
        }
        Some(Format::Pdf) => size_bytes <= MAX_HEADER_PROBE_BYTES as u64,
        Some(Format::Jsonl) => size_bytes > MAX_JSONL_STREAM_SCAN_BYTES,
        Some(_) => false,
        None => {
            if initial.len() >= 64 && &initial[0..2] == b"MZ" {
                let pe_off =
                    u32::from_le_bytes([initial[60], initial[61], initial[62], initial[63]])
                        as usize;
                if pe_off >= initial.len() && pe_off + 26 <= MAX_HEADER_PROBE_BYTES {
                    return true;
                }
            }
            matches!(
                initial.first(),
                Some(b'<' | b' ' | b'\t' | b'\r' | b'\n' | 0xef)
            ) || (initial.len() >= 2 && initial[0] == b'P' && matches!(initial[1], b'1'..=b'6'))
        }
    }
}

/// Inspect a file's size, extension vs magic-byte format, dimensions, EXIF, audio/PDF headers,
/// media metadata, valid conversion targets, and shrinkability.
pub fn inspect_file(path: &Path, backends: &Backends) -> Result<FileInfo, String> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot inspect directory: {}", path.display()));
    }

    let size_bytes = meta.len();
    let extension_format = format_from_path(path);

    let mut stack_buf = [0u8; INITIAL_HEADER_PROBE_BYTES];
    let mut initial_len = 0usize;
    let mut open_file = if size_bytes > 0 {
        let mut f =
            File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
        let to_read = (size_bytes as usize).min(INITIAL_HEADER_PROBE_BYTES);
        initial_len = read_exact_up_to(&mut f, &mut stack_buf[..to_read], path)?;
        Some(f)
    } else {
        None
    };

    let initial = &stack_buf[..initial_len];
    let sniffed_format = if initial.is_empty() {
        None
    } else {
        sniff_magic(initial)
    };
    let detected_format = detect_format_from_prefix(path, initial);
    let family = detected_format.map(Format::family);
    let misnamed = is_misnamed_pair(extension_format, sniffed_format);

    let extended: Option<Vec<u8>> = if needs_extended_probe(detected_format, initial, size_bytes) {
        if let Some(ref mut f) = open_file {
            let probe_limit = (size_bytes as usize).min(MAX_HEADER_PROBE_BYTES);
            Some(extend_prefix(f, initial, probe_limit, path)?)
        } else {
            None
        }
    } else {
        None
    };
    drop(open_file);
    let prefix: &[u8] = extended.as_deref().unwrap_or(initial);

    let (mut width, mut height) = if matches!(
        family,
        Some(Family::Audio | Family::Pdf | Family::Archive | Family::Data)
    ) {
        (None, None)
    } else {
        match probe_image_dimensions(prefix) {
            Some((w, h)) => (Some(w), Some(h)),
            None => (None, None),
        }
    };

    let (has_exif, exif_orientation) = if detected_format == Some(Format::Jpg) {
        match probe_jpeg_exif(prefix) {
            Some(exif) => (true, exif.orientation),
            None => (false, None),
        }
    } else {
        (false, None)
    };

    let mut sample_rate = None;
    let mut channels = None;
    let mut bits_per_sample = None;
    let mut duration_secs = None;
    let mut timescale = None;
    let mut bit_rate = None;
    let mut has_audio = None;

    if matches!(family, Some(Family::Audio)) {
        if let Some(audio) = probe_audio_header(prefix, size_bytes, detected_format) {
            sample_rate = audio.sample_rate;
            channels = audio.channels;
            bits_per_sample = audio.bits_per_sample;
            duration_secs = audio.duration_secs;
            bit_rate = audio.bit_rate;
            has_audio = Some(true);
        }
    }

    if matches!(
        detected_format,
        Some(Format::Mp4 | Format::Mov | Format::M4a | Format::ThreeGp)
    ) || matches!(
        sniffed_format,
        Some(Format::Mp4 | Format::Mov | Format::M4a | Format::ThreeGp)
    ) {
        if let Some(mp4) = probe_mp4_file(path, size_bytes, prefix) {
            timescale = mp4.timescale;
            if duration_secs.is_none() {
                duration_secs = mp4.duration_secs;
            }
            if width.is_none() {
                width = mp4.width;
            }
            if height.is_none() {
                height = mp4.height;
            }
        }
    }

    if matches!(family, Some(Family::Video | Family::Audio | Family::Gif))
        && backends.ffprobe.is_some()
    {
        if let Ok(media) = probe_media(path, backends) {
            duration_secs = Some(media.duration_secs);
            if media.bit_rate.is_some() {
                bit_rate = media.bit_rate;
            }
            has_audio = Some(media.has_audio);
            if width.is_none() {
                width = media.width;
            }
            if height.is_none() {
                height = media.height;
            }
        }
    }

    let (pdf_version, pdf_pages) = if detected_format == Some(Format::Pdf) {
        if size_bytes <= prefix.len() as u64 {
            match probe_pdf_info(prefix) {
                Some(pdf) => (Some(pdf.version), pdf.pages),
                None => (None, None),
            }
        } else {
            let ver = parse_pdf_version(prefix);
            let pages = if ver.is_some() && size_bytes <= MAX_PDF_STREAM_SCAN_BYTES {
                stream_count_pdf_pages(path)
            } else {
                None
            };
            (ver, pages)
        }
    } else {
        (None, None)
    };

    let (jsonl_records, jsonl_invalid_lines, jsonl_types, jsonl_keys) =
        if detected_format == Some(Format::Jsonl) {
            if size_bytes <= prefix.len() as u64 {
                match probe_jsonl_info(prefix) {
                    Some(j) => (
                        Some(j.record_count),
                        Some(j.invalid_lines),
                        Some(j.record_types),
                        Some(j.first_record_keys),
                    ),
                    None => (None, None, None, None),
                }
            } else if size_bytes <= MAX_JSONL_STREAM_SCAN_BYTES {
                match stream_probe_jsonl(path) {
                    Some(j) => (
                        Some(j.record_count),
                        Some(j.invalid_lines),
                        Some(j.record_types),
                        Some(j.first_record_keys),
                    ),
                    None => (None, None, None, None),
                }
            } else {
                match probe_jsonl_prefix_only(prefix) {
                    Some(j) => (None, None, Some(j.record_types), Some(j.first_record_keys)),
                    None => (None, None, None, None),
                }
            }
        } else {
            (None, None, None, None)
        };

    let (ini_sections, ini_keys, ini_section_names) = if detected_format == Some(Format::Ini) {
        let probed = if size_bytes <= prefix.len() as u64 {
            probe_ini_info(prefix)
        } else if size_bytes <= MAX_INI_SCAN_BYTES {
            fs::read(path).ok().and_then(|buf| probe_ini_info(&buf))
        } else {
            None
        };
        match probed {
            Some(i) => (
                Some(i.section_count),
                Some(i.key_count),
                Some(i.section_names),
            ),
            None => (None, None, None),
        }
    } else {
        (None, None, None)
    };

    let (env_keys_count, env_exports, env_keys) = if detected_format == Some(Format::Env) {
        let probed = if size_bytes <= prefix.len() as u64 {
            probe_env_info(prefix)
        } else if size_bytes <= MAX_ENV_SCAN_BYTES {
            fs::read(path).ok().and_then(|buf| probe_env_info(&buf))
        } else {
            None
        };
        match probed {
            Some(e) => (Some(e.key_count), Some(e.export_count), Some(e.keys)),
            None => (None, None, None),
        }
    } else {
        (None, None, None)
    };

    let (xml_root, xml_elements, xml_max_depth, xml_declaration) =
        if detected_format == Some(Format::Xml) {
            let probed = if size_bytes <= prefix.len() as u64 {
                probe_xml_info(prefix)
            } else if size_bytes <= MAX_XML_SCAN_BYTES {
                fs::read(path).ok().and_then(|buf| probe_xml_info(&buf))
            } else {
                None
            };
            match probed {
                Some(x) => (
                    Some(x.root_element),
                    Some(x.element_count),
                    Some(x.max_depth),
                    Some(x.has_declaration),
                ),
                None => (None, None, None, None),
            }
        } else {
            (None, None, None, None)
        };

    let (zip_entries, zip_compressed_bytes, zip_uncompressed_bytes, zip_compression_ratio) =
        if detected_format == Some(Format::Zip) || sniffed_format == Some(Format::Zip) {
            match probe_zip_file(path, size_bytes, prefix) {
                Some(z) => (
                    Some(z.entry_count),
                    Some(z.compressed_bytes),
                    Some(z.uncompressed_bytes),
                    z.compression_ratio,
                ),
                None => (None, None, None, None),
            }
        } else {
            (None, None, None, None)
        };

    let (gzip_flags, gzip_filename, gzip_mtime, gzip_uncompressed_size_mod32) =
        if prefix.len() >= 10 && &prefix[0..3] == b"\x1f\x8b\x08" {
            match probe_gzip_file(path, size_bytes, prefix) {
                Some(g) => (
                    Some(g.flags),
                    g.filename,
                    Some(g.mtime),
                    g.uncompressed_size_mod32,
                ),
                None => (None, None, None, None),
            }
        } else {
            (None, None, None, None)
        };

    let (font_format, font_tables) = if sniffed_format.is_none() {
        match probe_font_info(prefix) {
            Some(f) => (Some(f.format.to_string()), Some(f.table_count)),
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let (tar_entries, tar_files, tar_dirs, tar_symlinks, tar_payload_bytes) = if detected_format
        == Some(Format::Tar)
        || sniffed_format == Some(Format::Tar)
        || (prefix.len() >= 512 && is_ustar_magic(prefix))
    {
        match probe_tar_file(
            path,
            size_bytes,
            prefix,
            detected_format == Some(Format::Tar),
        ) {
            Some(t) => (
                Some(t.entry_count),
                Some(t.regular_files),
                Some(t.directories),
                Some(t.symlinks),
                Some(t.total_payload_bytes),
            ),
            None => (None, None, None, None, None),
        }
    } else {
        (None, None, None, None, None)
    };

    let (
        sqlite_page_size,
        sqlite_write_version,
        sqlite_read_version,
        sqlite_journal_mode,
        sqlite_page_count,
        sqlite_encoding,
        sqlite_schema_cookie,
        sqlite_user_version,
        sqlite_application_id,
    ) = if prefix.len() >= 100 && &prefix[0..16] == b"SQLite format 3\0" {
        match probe_sqlite_info(prefix) {
            Some(s) => {
                let page_count = if s.page_count > 0 {
                    s.page_count
                } else if size_bytes >= s.page_size as u64 && size_bytes % (s.page_size as u64) == 0
                {
                    (size_bytes / s.page_size as u64).min(u32::MAX as u64) as u32
                } else {
                    0
                };
                (
                    Some(s.page_size),
                    Some(s.write_version),
                    Some(s.read_version),
                    Some(s.journal_mode.to_string()),
                    Some(page_count),
                    Some(s.text_encoding.to_string()),
                    Some(s.schema_cookie),
                    Some(s.user_version),
                    Some(s.application_id),
                )
            }
            None => (None, None, None, None, None, None, None, None, None),
        }
    } else {
        (None, None, None, None, None, None, None, None, None)
    };

    let (exec_format, exec_arch, exec_endianness) = if sniffed_format.is_none() {
        match probe_binary_exec_info(prefix) {
            Some(e) => (Some(e.format), Some(e.arch), Some(e.endianness.to_string())),
            None => (None, None, None),
        }
    } else {
        (None, None, None)
    };

    let (wasm_version, wasm_sections, wasm_custom_sections) =
        if prefix.len() >= 8 && &prefix[0..4] == b"\0asm" {
            match probe_wasm_file(path, size_bytes, prefix) {
                Some(w) => (Some(w.version), Some(w.sections), Some(w.custom_sections)),
                None => (None, None, None),
            }
        } else {
            (None, None, None)
        };

    let (zstd_content_size, zstd_window_size, zstd_single_segment, zstd_checksum, zstd_dict_id) =
        if prefix.len() >= 5 && &prefix[0..4] == b"\x28\xb5\x2f\xfd" {
            match probe_zstd_info(prefix) {
                Some(z) => (
                    z.content_size,
                    z.window_size,
                    Some(z.single_segment),
                    Some(z.checksum),
                    z.dict_id,
                ),
                None => (None, None, None, None, None),
            }
        } else {
            (None, None, None, None, None)
        };

    let (xz_check, xz_footer_valid, xz_padding_bytes) =
        if prefix.len() >= 12 && &prefix[0..6] == b"\xfd7zXZ\x00" {
            match probe_xz_file(path, size_bytes, prefix) {
                Some(x) => (
                    Some(x.check_type.to_string()),
                    Some(x.footer_valid),
                    x.padding_bytes,
                ),
                None => (None, None, None),
            }
        } else {
            (None, None, None)
        };

    let (bzip2_level, bzip2_block_size_kb) =
        if prefix.len() >= 10 && &prefix[0..3] == b"BZh" && matches!(prefix[3], b'1'..=b'9') {
            match probe_bzip2_info(prefix) {
                Some(b) => (Some(b.level), Some(b.block_size_kb)),
                None => (None, None),
            }
        } else {
            (None, None)
        };

    let parquet_footer_bytes = if prefix.len() >= 4 && &prefix[0..4] == b"PAR1" {
        probe_parquet_file(path, size_bytes, prefix).map(|p| p.footer_bytes)
    } else {
        None
    };

    let valid_targets = match detected_format {
        Some(fmt) => fmt
            .valid_targets()
            .iter()
            .copied()
            .filter(|&t| t != fmt)
            .collect(),
        None => Vec::new(),
    };

    let shrinkable = match detected_format {
        Some(fmt) => {
            validate_shrink_pair(fmt, fmt).is_ok()
                || matches!(
                    fmt.family(),
                    Family::Image | Family::Gif | Family::Audio | Family::Video | Family::Pdf
                )
        }
        None => false,
    };

    Ok(FileInfo {
        path: path.to_path_buf(),
        size_bytes,
        extension_format,
        sniffed_format,
        detected_format,
        family,
        misnamed,
        width,
        height,
        has_exif,
        exif_orientation,
        sample_rate,
        channels,
        bits_per_sample,
        duration_secs,
        timescale,
        bit_rate,
        has_audio,
        pdf_version,
        pdf_pages,
        jsonl_records,
        jsonl_invalid_lines,
        jsonl_types,
        jsonl_keys,
        ini_sections,
        ini_keys,
        ini_section_names,
        env_keys_count,
        env_exports,
        env_keys,
        xml_root,
        xml_elements,
        xml_max_depth,
        xml_declaration,
        zip_entries,
        zip_compressed_bytes,
        zip_uncompressed_bytes,
        zip_compression_ratio,
        gzip_flags,
        gzip_filename,
        gzip_mtime,
        gzip_uncompressed_size_mod32,
        font_format,
        font_tables,
        tar_entries,
        tar_files,
        tar_dirs,
        tar_symlinks,
        tar_payload_bytes,
        sqlite_page_size,
        sqlite_write_version,
        sqlite_read_version,
        sqlite_journal_mode,
        sqlite_page_count,
        sqlite_encoding,
        sqlite_schema_cookie,
        sqlite_user_version,
        sqlite_application_id,
        exec_format,
        exec_arch,
        exec_endianness,
        wasm_version,
        wasm_sections,
        wasm_custom_sections,
        zstd_content_size,
        zstd_window_size,
        zstd_single_segment,
        zstd_checksum,
        zstd_dict_id,
        xz_check,
        xz_footer_valid,
        xz_padding_bytes,
        bzip2_level,
        bzip2_block_size_kb,
        parquet_footer_bytes,
        valid_targets,
        shrinkable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static INFO_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = INFO_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("convto-info-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn make_png_header(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        buf.extend_from_slice(&13u32.to_be_bytes());
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&h.to_be_bytes());
        buf.extend_from_slice(&[8, 6, 0, 0, 0]);
        buf
    }

    fn make_jpeg_header(sof_marker: u8, w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0xff, 0xd8];
        // APP0 segment with payload (length = 6, includes 2-byte length + 4 bytes).
        buf.extend_from_slice(&[0xff, 0xe0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // Extra 0xFF fill padding and a standalone RST0 marker before SOF.
        buf.extend_from_slice(&[0xff, 0xff, 0xd0]);
        // SOF segment: len=11, precision=8, height, width, 1 component.
        buf.extend_from_slice(&[0xff, 0xff, sof_marker, 0x00, 0x0b, 0x08]);
        buf.extend_from_slice(&h.to_be_bytes());
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        // SOS + EOI.
        buf.extend_from_slice(&[0xff, 0xda, 0x00, 0x02, 0xff, 0xd9]);
        buf
    }

    fn make_tiff_header(
        little: bool,
        w: u32,
        h: u32,
        short_dims: bool,
        orient: Option<u16>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        let push_u16 = |b: &mut Vec<u8>, v: u16| {
            if little {
                b.extend_from_slice(&v.to_le_bytes());
            } else {
                b.extend_from_slice(&v.to_be_bytes());
            }
        };
        let push_u32 = |b: &mut Vec<u8>, v: u32| {
            if little {
                b.extend_from_slice(&v.to_le_bytes());
            } else {
                b.extend_from_slice(&v.to_be_bytes());
            }
        };

        buf.extend_from_slice(if little { b"II*\0" } else { b"MM\0*" });
        push_u32(&mut buf, 8); // IFD0 offset = 8
        let count = 2u16 + u16::from(orient.is_some());
        push_u16(&mut buf, count);

        // Tag 0x0100 ImageWidth
        push_u16(&mut buf, 0x0100);
        if short_dims {
            push_u16(&mut buf, 3); // SHORT
            push_u32(&mut buf, 1);
            push_u16(&mut buf, w as u16);
            push_u16(&mut buf, 0);
        } else {
            push_u16(&mut buf, 4); // LONG
            push_u32(&mut buf, 1);
            push_u32(&mut buf, w);
        }

        // Tag 0x0101 ImageLength
        push_u16(&mut buf, 0x0101);
        if short_dims {
            push_u16(&mut buf, 3);
            push_u32(&mut buf, 1);
            push_u16(&mut buf, h as u16);
            push_u16(&mut buf, 0);
        } else {
            push_u16(&mut buf, 4);
            push_u32(&mut buf, 1);
            push_u32(&mut buf, h);
        }

        if let Some(o) = orient {
            push_u16(&mut buf, 0x0112);
            push_u16(&mut buf, 3); // SHORT
            push_u32(&mut buf, 1);
            push_u16(&mut buf, o);
            push_u16(&mut buf, 0);
        }

        push_u32(&mut buf, 0); // next IFD = 0
        buf
    }

    fn make_jpeg_with_exif(w: u16, h: u16, little: bool, orient: Option<u16>) -> Vec<u8> {
        let mut buf = vec![0xff, 0xd8];
        // Preceding non-EXIF APP1 (XMP) to make sure scanner skips past it cleanly.
        let xmp = b"http://ns.adobe.com/xap/1.0/\0<x/>";
        let xmp_len = (xmp.len() + 2) as u16;
        buf.extend_from_slice(&[0xff, 0xe1]);
        buf.extend_from_slice(&xmp_len.to_be_bytes());
        buf.extend_from_slice(xmp);

        // APP1 Exif\0\0 segment wrapping TIFF IFD0.
        let tiff = make_tiff_header(little, w as u32, h as u32, true, orient);
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend_from_slice(&tiff);
        let exif_len = (exif_payload.len() + 2) as u16;
        buf.extend_from_slice(&[0xff, 0xe1]);
        buf.extend_from_slice(&exif_len.to_be_bytes());
        buf.extend_from_slice(&exif_payload);

        // SOF0 + EOI.
        buf.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
        buf.extend_from_slice(&h.to_be_bytes());
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xff, 0xd9]);
        buf
    }

    fn make_gif_header(sig: &[u8; 6], w: u16, h: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(sig);
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&[0x80, 0x00, 0x00]);
        buf
    }

    fn make_bmp_v3_header(w: i32, h: i32) -> Vec<u8> {
        let mut buf = vec![0u8; 54];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&54u32.to_le_bytes());
        buf[10..14].copy_from_slice(&54u32.to_le_bytes());
        buf[14..18].copy_from_slice(&40u32.to_le_bytes());
        buf[18..22].copy_from_slice(&w.to_le_bytes());
        buf[22..26].copy_from_slice(&h.to_le_bytes());
        buf
    }

    fn make_bmp_core_header(w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 26];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&26u32.to_le_bytes());
        buf[10..14].copy_from_slice(&26u32.to_le_bytes());
        buf[14..18].copy_from_slice(&12u32.to_le_bytes());
        buf[18..20].copy_from_slice(&w.to_le_bytes());
        buf[20..22].copy_from_slice(&h.to_le_bytes());
        buf
    }

    fn make_webp_vp8(w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 30];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&22u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8 ");
        buf[16..20].copy_from_slice(&10u32.to_le_bytes());
        buf[20..23].copy_from_slice(&[0x10, 0x00, 0x00]); // keyframe bit 0 == 0
        buf[23..26].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        buf[26..28].copy_from_slice(&(w | 0x4000).to_le_bytes());
        buf[28..30].copy_from_slice(&(h | 0x8000).to_le_bytes());
        buf
    }

    fn make_webp_vp8l(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 25];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&17u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8L");
        buf[16..20].copy_from_slice(&5u32.to_le_bytes());
        buf[20] = 0x2f;
        let packed = ((w - 1) & 0x3fff) | (((h - 1) & 0x3fff) << 14);
        buf[21..25].copy_from_slice(&packed.to_le_bytes());
        buf
    }

    fn make_webp_vp8x(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 30];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&22u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8X");
        buf[16..20].copy_from_slice(&10u32.to_le_bytes());
        let wm1 = w - 1;
        let hm1 = h - 1;
        buf[24] = (wm1 & 0xff) as u8;
        buf[25] = ((wm1 >> 8) & 0xff) as u8;
        buf[26] = ((wm1 >> 16) & 0xff) as u8;
        buf[27] = (hm1 & 0xff) as u8;
        buf[28] = ((hm1 >> 8) & 0xff) as u8;
        buf[29] = ((hm1 >> 16) & 0xff) as u8;
        buf
    }

    fn make_ico_header(entries: &[(u8, u8)]) -> Vec<u8> {
        let mut buf = vec![0x00, 0x00, 0x01, 0x00];
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for &(w, h) in entries {
            let mut e = [0u8; 16];
            e[0] = w;
            e[1] = h;
            buf.extend_from_slice(&e);
        }
        buf
    }

    fn make_qoi_header(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(14);
        buf.extend_from_slice(b"qoif");
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&h.to_be_bytes());
        buf.push(4); // RGBA
        buf.push(0); // sRGB
        buf
    }

    fn make_psd_header(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(26);
        buf.extend_from_slice(b"8BPS");
        buf.extend_from_slice(&1u16.to_be_bytes()); // version 1
        buf.extend_from_slice(&[0u8; 6]); // reserved
        buf.extend_from_slice(&4u16.to_be_bytes()); // channels
        buf.extend_from_slice(&h.to_be_bytes()); // height before width
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&8u16.to_be_bytes()); // depth
        buf.extend_from_slice(&3u16.to_be_bytes()); // RGB mode
        buf
    }

    fn wrap_isobmff_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn make_avif_ispe(brand: &[u8; 4], dims: &[(u32, u32)]) -> Vec<u8> {
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(brand);
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(brand);
        let ftyp = wrap_isobmff_box(b"ftyp", &ftyp_payload);

        let mut ipco_payload = wrap_isobmff_box(b"colr", b"nclx\x00\x01\x00\x0d\x00\x01\x00");
        for &(w, h) in dims {
            let mut ispe_payload = vec![0u8; 4]; // FullBox version + flags
            ispe_payload.extend_from_slice(&w.to_be_bytes());
            ispe_payload.extend_from_slice(&h.to_be_bytes());
            ipco_payload.extend_from_slice(&wrap_isobmff_box(b"ispe", &ispe_payload));
        }
        let ipco = wrap_isobmff_box(b"ipco", &ipco_payload);
        let iprp = wrap_isobmff_box(b"iprp", &ipco);

        let mut meta_payload = vec![0u8; 4]; // FullBox version + flags
        meta_payload.extend_from_slice(&wrap_isobmff_box(b"hdlr", &[0u8; 16]));
        meta_payload.extend_from_slice(&iprp);
        let meta = wrap_isobmff_box(b"meta", &meta_payload);

        let mut out = ftyp;
        out.extend_from_slice(&meta);
        out
    }

    fn make_wav_fixture(sr: u32, ch: u16, bps: u16, data_len: u32) -> Vec<u8> {
        let byte_rate = sr * (ch as u32) * ((bps / 8) as u32);
        let block_align = ch * (bps / 8);
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36u32 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        // Include an odd-length JUNK chunk before `fmt ` to exercise word-alignment padding.
        buf.extend_from_slice(b"JUNK");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&[1, 2, 3, 0]);
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&ch.to_le_bytes());
        buf.extend_from_slice(&sr.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bps.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        buf
    }

    fn make_flac_fixture(sr: u32, ch: u16, bps: u16, total_samples: u64) -> Vec<u8> {
        let mut buf = Vec::with_capacity(42);
        buf.extend_from_slice(b"fLaC");
        buf.push(0x80); // last-metadata-block=1, type=0 (STREAMINFO)
        buf.extend_from_slice(&[0x00, 0x00, 34]); // length = 34
        let mut streaminfo = [0u8; 34];
        let packed = (((sr as u64) & 0x000f_ffff) << 44)
            | ((((ch - 1) as u64) & 0x07) << 41)
            | ((((bps - 1) as u64) & 0x1f) << 36)
            | (total_samples & 0x000f_ffff_ffff);
        streaminfo[10..18].copy_from_slice(&packed.to_be_bytes());
        buf.extend_from_slice(&streaminfo);
        buf
    }

    fn make_ogg_page(header_type: u8, granule: u64, payload: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 28 + payload.len()];
        buf[0..4].copy_from_slice(b"OggS");
        buf[4] = 0;
        buf[5] = header_type;
        buf[6..14].copy_from_slice(&granule.to_le_bytes());
        buf[26] = 1;
        buf[27] = payload.len() as u8;
        buf[28..].copy_from_slice(payload);
        buf
    }

    fn make_ogg_opus_fixture(channels: u8, pre_skip: u16, eos_granule: Option<u64>) -> Vec<u8> {
        let mut payload = vec![0u8; 19];
        payload[0..8].copy_from_slice(b"OpusHead");
        payload[8] = 1;
        payload[9] = channels;
        payload[10..12].copy_from_slice(&pre_skip.to_le_bytes());
        let mut out = make_ogg_page(0x02, 0, &payload);
        if let Some(g) = eos_granule {
            out.extend_from_slice(&make_ogg_page(0x04, g, b"pkt"));
        }
        out
    }

    fn make_ogg_vorbis_fixture(channels: u8, sr: u32, nominal_br: i32) -> Vec<u8> {
        let mut payload = vec![0u8; 30];
        payload[0..7].copy_from_slice(b"\x01vorbis");
        payload[7..11].copy_from_slice(&0u32.to_le_bytes());
        payload[11] = channels;
        payload[12..16].copy_from_slice(&sr.to_le_bytes());
        payload[20..24].copy_from_slice(&nominal_br.to_le_bytes());
        make_ogg_page(0x02, 0, &payload)
    }

    fn make_mp3_id3_fixture() -> Vec<u8> {
        // ID3v2.3 tag with synchsafe payload size = 12 bytes, followed by two valid MPEG-1 Layer III
        // 192 kbps, 44100 Hz, stereo frames (frame_len = 144 * 192000 / 44100 = 626 bytes).
        let mut buf = Vec::new();
        buf.extend_from_slice(b"ID3");
        buf.extend_from_slice(&[3, 0, 0]); // v2.3, flags=0
        buf.extend_from_slice(&[0, 0, 0, 12]); // synchsafe size = 12
        buf.extend_from_slice(&[0u8; 12]); // tag payload
                                           // Frame header: 0xFF 0xFB (sync + MPEG1 + Layer III + no CRC),
                                           // 0xB0 (bitrate idx 11 = 192 kbps, sr idx 0 = 44100 Hz, pad 0),
                                           // 0x00 (stereo).
        let hdr = [0xffu8, 0xfb, 0xb0, 0x00];
        let frame_len = (144 * 192_000) / 44_100; // 626
        for _ in 0..2 {
            buf.extend_from_slice(&hdr);
            buf.resize(buf.len() + frame_len - 4, 0);
        }
        buf
    }

    fn make_pdf_fixture() -> Vec<u8> {
        b"%PDF-1.7\n\
          1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
          2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >> endobj\n\
          3 0 obj << /Type /Page /Parent 2 0 R /Type1 /Font >> endobj\n\
          4 0 obj << /Type/Page /Parent 2 0 R >> endobj\n\
          5 0 obj << /Type\n /Page /Parent 2 0 R /PageLabel 1 >> endobj\n\
          %%EOF\n"
            .to_vec()
    }

    #[test]
    fn probes_png_jpeg_gif_webp_and_bmp_dimensions() {
        assert_eq!(
            probe_image_dimensions(&make_png_header(1920, 1080)),
            Some((1920, 1080))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc0, 800, 600)),
            Some((800, 600))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc1, 1024, 768)),
            Some((1024, 768))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc2, 4032, 3024)),
            Some((4032, 3024))
        );
        assert_eq!(
            probe_image_dimensions(&make_gif_header(b"GIF87a", 320, 240)),
            Some((320, 240))
        );
        assert_eq!(
            probe_image_dimensions(&make_gif_header(b"GIF89a", 640, 360)),
            Some((640, 360))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8(1280, 720)),
            Some((1280, 720))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8l(512, 256)),
            Some((512, 256))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8x(3840, 2160)),
            Some((3840, 2160))
        );
        assert_eq!(
            probe_image_dimensions(&make_bmp_core_header(128, 64)),
            Some((128, 64))
        );
        assert_eq!(
            probe_image_dimensions(&make_bmp_v3_header(640, 480)),
            Some((640, 480))
        );
        // Top-down BMP with negative signed height.
        assert_eq!(
            probe_image_dimensions(&make_bmp_v3_header(640, -480)),
            Some((640, 480))
        );
    }

    #[test]
    fn probes_extended_image_headers_tiff_ico_qoi_psd_ppm_svg_and_avif() {
        // TIFF little-endian (SHORT) and big-endian (LONG).
        assert_eq!(
            probe_image_dimensions(&make_tiff_header(true, 1600, 900, true, None)),
            Some((1600, 900))
        );
        assert_eq!(
            probe_image_dimensions(&make_tiff_header(false, 7680, 4320, false, Some(6))),
            Some((7680, 4320))
        );
        assert_eq!(
            probe_image_dimensions(&make_tiff_header(false, 640, 480, true, None)),
            Some((640, 480))
        );

        // ICO with multiple entries and 0 => 256 handling.
        assert_eq!(
            probe_image_dimensions(&make_ico_header(&[(16, 16), (48, 48), (0, 0)])),
            Some((256, 256))
        );
        assert_eq!(
            probe_image_dimensions(&make_ico_header(&[(32, 32), (64, 48)])),
            Some((64, 48))
        );

        // QOI and PSD.
        assert_eq!(
            probe_image_dimensions(&make_qoi_header(2048, 1024)),
            Some((2048, 1024))
        );
        assert_eq!(
            probe_image_dimensions(&make_psd_header(3000, 2000)),
            Some((3000, 2000))
        );

        // Netpbm P6/P5/P1 with comments.
        let ppm = b"P6\n# generated by test\n320 # width comment\n240\n255\n\x00\x00\x00";
        assert_eq!(probe_image_dimensions(ppm), Some((320, 240)));
        let pbm = b"P1\n# mono bitmap\n64 32\n0 1 0 1\n";
        assert_eq!(probe_image_dimensions(pbm), Some((64, 32)));

        // SVG with width/height, units, stroke-width decoy, and viewBox fallback.
        let svg_wh = b"<?xml version=\"1.0\"?><!-- comment --><svg xmlns=\"http://www.w3.org/2000/svg\" stroke-width=\"4\" width=\"300px\" height=\"150px\"></svg>";
        assert_eq!(probe_image_dimensions(svg_wh), Some((300, 150)));
        let svg_vb = b"\xef\xbb\xbf<svg width=\"100%\" height=\"100%\" viewBox=\"0, 0, 800, 600\"><rect/></svg>";
        assert_eq!(probe_image_dimensions(svg_vb), Some((800, 600)));
        let svg_partial = b"<svg width=\"400\" viewBox=\"0 0 800 600\"/>";
        assert_eq!(probe_image_dimensions(svg_partial), Some((400, 300)));
        // Embedded SVG inside HTML document must not falsely trigger.
        let html_with_svg =
            b"<!DOCTYPE html><html><body><svg width=\"16\" height=\"16\"/></body></html>";
        assert_eq!(probe_image_dimensions(html_with_svg), None);

        // AVIF and HEIC ISO BMFF meta -> iprp -> ipco -> ispe (picks largest over thumbnail).
        assert_eq!(
            probe_image_dimensions(&make_avif_ispe(b"avif", &[(160, 90), (1920, 1080)])),
            Some((1920, 1080))
        );
        assert_eq!(
            probe_image_dimensions(&make_avif_ispe(b"heic", &[(4032, 3024)])),
            Some((4032, 3024))
        );
    }

    #[test]
    fn probes_jpeg_exif_audio_headers_and_pdf_metadata() {
        // JPEG EXIF (LE and BE) with and without orientation.
        let jpg_le = make_jpeg_with_exif(1200, 800, true, Some(6));
        assert_eq!(probe_image_dimensions(&jpg_le), Some((1200, 800)));
        assert_eq!(
            probe_jpeg_exif(&jpg_le),
            Some(ExifInfo {
                orientation: Some(6)
            })
        );
        let jpg_be = make_jpeg_with_exif(1000, 500, false, Some(3));
        assert_eq!(
            probe_jpeg_exif(&jpg_be),
            Some(ExifInfo {
                orientation: Some(3)
            })
        );
        let jpg_no_orient = make_jpeg_with_exif(640, 480, true, None);
        assert_eq!(
            probe_jpeg_exif(&jpg_no_orient),
            Some(ExifInfo { orientation: None })
        );
        assert_eq!(probe_jpeg_exif(&make_jpeg_header(0xc0, 640, 480)), None);

        // WAV: 48 kHz, stereo, 16-bit, 1.5 seconds of PCM data (288,000 bytes).
        let wav = make_wav_fixture(48_000, 2, 16, 288_000);
        let wav_info = probe_audio_header(&wav, 288_056, Some(Format::Wav)).unwrap();
        assert_eq!(wav_info.sample_rate, Some(48_000));
        assert_eq!(wav_info.channels, Some(2));
        assert_eq!(wav_info.bits_per_sample, Some(16));
        assert_eq!(wav_info.bit_rate, Some(1_536_000));
        assert!((wav_info.duration_secs.unwrap() - 1.5).abs() < 1e-6);

        // FLAC: 44.1 kHz, stereo, 24-bit, 2.0 seconds (88,200 samples), file size 400,000 bytes.
        let flac = make_flac_fixture(44_100, 2, 24, 88_200);
        let flac_info = probe_audio_header(&flac, 400_000, Some(Format::Flac)).unwrap();
        assert_eq!(flac_info.sample_rate, Some(44_100));
        assert_eq!(flac_info.channels, Some(2));
        assert_eq!(flac_info.bits_per_sample, Some(24));
        assert!((flac_info.duration_secs.unwrap() - 2.0).abs() < 1e-6);
        assert_eq!(flac_info.bit_rate, Some(1_600_000));

        // Ogg Opus: 48 kHz, stereo, pre_skip=312, EOS granule=48312 => 1.0s.
        let opus = make_ogg_opus_fixture(2, 312, Some(48_312));
        let opus_info = probe_audio_header(&opus, opus.len() as u64, Some(Format::Opus)).unwrap();
        assert_eq!(opus_info.sample_rate, Some(48_000));
        assert_eq!(opus_info.channels, Some(2));
        assert!((opus_info.duration_secs.unwrap() - 1.0).abs() < 1e-6);

        // Ogg Vorbis: 44.1 kHz, mono, 112 kbps nominal.
        let vorbis = make_ogg_vorbis_fixture(1, 44_100, 112_000);
        let vorbis_info =
            probe_audio_header(&vorbis, vorbis.len() as u64, Some(Format::Ogg)).unwrap();
        assert_eq!(vorbis_info.sample_rate, Some(44_100));
        assert_eq!(vorbis_info.channels, Some(1));
        assert_eq!(vorbis_info.bit_rate, Some(112_000));

        // MP3 with leading ID3v2 tag: 44.1 kHz, stereo, 192 kbps.
        let mp3 = make_mp3_id3_fixture();
        let mp3_info = probe_audio_header(&mp3, mp3.len() as u64, Some(Format::Mp3)).unwrap();
        assert_eq!(mp3_info.sample_rate, Some(44_100));
        assert_eq!(mp3_info.channels, Some(2));
        assert_eq!(mp3_info.bit_rate, Some(192_000));
        assert!(mp3_info.duration_secs.is_some());

        // PDF version + page count (excluding /Type /Pages, /Type1, /PageLabel).
        let pdf = make_pdf_fixture();
        let pdf_info = probe_pdf_info(&pdf).unwrap();
        assert_eq!(pdf_info.version, "1.7");
        assert_eq!(pdf_info.pages, Some(3));

        // PDF compressed object stream fallback via `/Type /Pages ... /Count N`.
        let pdf_objstm = b"%PDF-1.5\n1 0 obj << /Type /Pages /Count 12 >> endobj\n%%EOF\n";
        let pdf_objstm_info = probe_pdf_info(pdf_objstm).unwrap();
        assert_eq!(pdf_objstm_info.version, "1.5");
        assert_eq!(pdf_objstm_info.pages, Some(12));
    }

    #[test]
    fn handles_truncated_and_malformed_headers_at_every_byte_offset_without_panicking() {
        let image_samples: Vec<Vec<u8>> = vec![
            make_png_header(100, 100),
            make_jpeg_header(0xc0, 100, 100),
            make_jpeg_with_exif(100, 100, true, Some(6)),
            make_jpeg_with_exif(100, 100, false, Some(8)),
            make_gif_header(b"GIF89a", 100, 100),
            make_webp_vp8(100, 100),
            make_webp_vp8l(100, 100),
            make_webp_vp8x(100, 100),
            make_bmp_v3_header(100, 100),
            make_bmp_core_header(100, 100),
            make_tiff_header(true, 100, 100, true, Some(1)),
            make_tiff_header(false, 100, 100, false, Some(6)),
            make_ico_header(&[(16, 16), (0, 0)]),
            make_qoi_header(100, 100),
            make_psd_header(100, 100),
            make_avif_ispe(b"avif", &[(320, 240)]),
            b"P6\n# c\n64 32\n255\n\x00".to_vec(),
            b"<?xml version=\"1.0\"?><svg width=\"100\" viewBox=\"0 0 200 100\"/>".to_vec(),
        ];

        let audio_samples: Vec<(Vec<u8>, Format)> = vec![
            (make_wav_fixture(48_000, 2, 16, 96_000), Format::Wav),
            (make_flac_fixture(44_100, 2, 16, 44_100), Format::Flac),
            (make_ogg_opus_fixture(2, 312, Some(48_312)), Format::Opus),
            (make_ogg_vorbis_fixture(2, 44_100, 128_000), Format::Ogg),
            (make_mp3_id3_fixture(), Format::Mp3),
        ];

        let pdf_samples: Vec<Vec<u8>> = vec![
            make_pdf_fixture(),
            b"%PDF-2.0\n1 0 obj << /Type /Pages /Count 7 >> endobj\n".to_vec(),
        ];

        // Truncate EVERY crafted fixture at EVERY byte offset 0..sample.len(): must never panic.
        for sample in &image_samples {
            for cut in 0..sample.len() {
                let slice = &sample[..cut];
                let _ = probe_image_dimensions(slice);
                let _ = probe_jpeg_exif(slice);
            }
        }
        for (sample, fmt) in &audio_samples {
            for cut in 0..sample.len() {
                let slice = &sample[..cut];
                let _ = probe_audio_header(slice, cut as u64, Some(*fmt));
            }
        }
        for sample in &pdf_samples {
            for cut in 0..sample.len() {
                let _ = probe_pdf_info(&sample[..cut]);
            }
        }

        // Explicitly malformed inputs must return None.
        assert_eq!(probe_image_dimensions(b""), None);
        assert_eq!(probe_image_dimensions(b"BM hello world plain text"), None);
        assert_eq!(probe_image_dimensions(&make_png_header(0, 100)), None);
        assert_eq!(probe_image_dimensions(&make_bmp_v3_header(-10, 10)), None);
        assert_eq!(probe_image_dimensions(&make_bmp_v3_header(10, 0)), None);
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x00]),
            None
        );
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01]),
            None
        );
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0x12, 0x34, 0xff, 0xc0]),
            None
        );
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff, 0x00]),
            None
        );
        // Malformed TIFF with IFD offset pointing inside header or past EOF.
        assert_eq!(
            probe_image_dimensions(b"II*\0\x04\x00\x00\x00\x01\x00"),
            None
        );
        assert_eq!(probe_image_dimensions(b"MM\0*\xff\xff\xff\xff"), None);
        // Malformed AVIF with invalid box size 4.
        assert_eq!(
            probe_image_dimensions(b"\x00\x00\x00\x10ftypavif\x00\x00\x00\x00\x00\x00\x00\x04meta"),
            None
        );
        // Malformed ID3v2 with non-synchsafe size byte (high bit set).
        assert_eq!(
            probe_audio_header(b"ID3\x03\x00\x00\x80\x00\x00\x00", 10, Some(Format::Mp3)),
            None
        );

        // Byte-by-byte truncation across ZIP, GZIP, MP4, and Font fixtures must never panic.
        let container_fixtures: Vec<Vec<u8>> = vec![
            make_zip_fixture(&[("a.txt", 100, 400), ("b.txt", 250, 600)], b"comment"),
            make_gzip_fixture(Some("payload.tar"), 1_700_000_000, 12_345, Some(b"EX"), 32),
            make_mp4_fixture(b"isom", 90_000, 225_000, Some((1920, 1080)), false, 0),
            make_mp4_fixture(b"qt  ", 600, 3_000, Some((1280, 720)), true, 0),
            make_sfnt_font_fixture(b"\x00\x01\x00\x00", 12),
            make_sfnt_font_fixture(b"OTTO", 9),
            make_woff_fixture(b"wOFF", 14),
            make_woff_fixture(b"wOF2", 18),
        ];
        for sample in &container_fixtures {
            for cut in 0..sample.len() {
                let slice = &sample[..cut];
                let _ = probe_zip_info(slice);
                let _ = probe_gzip_info(slice);
                let _ = probe_mp4_info(slice);
                let _ = probe_font_info(slice);
            }
        }
    }

    #[test]
    fn detects_misnamed_files_while_respecting_valid_container_pairs() {
        // Genuine mismatches.
        assert!(is_misnamed_pair(Some(Format::Jpg), Some(Format::Webp)));
        assert!(is_misnamed_pair(Some(Format::Png), Some(Format::Jpg)));
        assert!(is_misnamed_pair(Some(Format::Gif), Some(Format::Png)));
        assert!(is_misnamed_pair(Some(Format::TarGz), Some(Format::Zip)));

        // Valid matches and legitimate container overlaps.
        assert!(!is_misnamed_pair(Some(Format::Png), Some(Format::Png)));
        assert!(!is_misnamed_pair(Some(Format::Json), None));
        assert!(!is_misnamed_pair(None, Some(Format::Png)));
        assert!(!is_misnamed_pair(Some(Format::Docx), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Odt), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Epub), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Opus), Some(Format::Ogg)));
        assert!(!is_misnamed_pair(Some(Format::Ogg), Some(Format::Opus)));
        assert!(!is_misnamed_pair(Some(Format::M4a), Some(Format::Mp4)));
        assert!(!is_misnamed_pair(Some(Format::Mov), Some(Format::Mp4)));
        assert!(!is_misnamed_pair(Some(Format::Mkv), Some(Format::Webm)));

        // End-to-end inspect_file with empty Backends (zero external tools required!).
        let dir = TempDir::new("misnamed");
        let fake_jpg = dir.path.join("downloaded.jpg");
        fs::write(&fake_jpg, make_webp_vp8x(800, 450)).unwrap();

        let info = inspect_file(&fake_jpg, &Backends::default()).unwrap();
        assert_eq!(info.size_bytes, 30);
        assert_eq!(info.extension_format, Some(Format::Jpg));
        assert_eq!(info.sniffed_format, Some(Format::Webp));
        assert_eq!(info.detected_format, Some(Format::Webp));
        assert_eq!(info.family, Some(Family::Image));
        assert!(info.misnamed);
        assert_eq!(info.width, Some(800));
        assert_eq!(info.height, Some(450));
        assert!(!info.has_exif);
        assert_eq!(info.exif_orientation, None);
        assert!(info.shrinkable);
        assert!(info.valid_targets.contains(&Format::Png));
        assert!(!info.valid_targets.contains(&Format::Webp));

        // Inspect JPEG with EXIF, WAV audio, and PDF without ffprobe.
        let exif_jpg = dir.path.join("portrait.jpg");
        fs::write(&exif_jpg, make_jpeg_with_exif(1200, 900, true, Some(6))).unwrap();
        let exif_info = inspect_file(&exif_jpg, &Backends::default()).unwrap();
        assert_eq!((exif_info.width, exif_info.height), (Some(1200), Some(900)));
        assert!(exif_info.has_exif);
        assert_eq!(exif_info.exif_orientation, Some(6));

        let wav_path = dir.path.join("clip.wav");
        fs::write(&wav_path, make_wav_fixture(44_100, 2, 16, 176_400)).unwrap();
        let wav_info = inspect_file(&wav_path, &Backends::default()).unwrap();
        assert_eq!(wav_info.sample_rate, Some(44_100));
        assert_eq!(wav_info.channels, Some(2));
        assert_eq!(wav_info.bits_per_sample, Some(16));
        assert_eq!(wav_info.has_audio, Some(true));
        assert!((wav_info.duration_secs.unwrap() - 1.0).abs() < 1e-6);

        let pdf_path = dir.path.join("doc.pdf");
        fs::write(&pdf_path, make_pdf_fixture()).unwrap();
        let pdf_info = inspect_file(&pdf_path, &Backends::default()).unwrap();
        assert_eq!(pdf_info.pdf_version.as_deref(), Some("1.7"));
        assert_eq!(pdf_info.pdf_pages, Some(3));
    }

    #[test]
    fn two_stage_probe_handles_headers_beyond_initial_4kib_window() {
        let dir = TempDir::new("two_stage_probe");

        // 1. JPEG with a 6 KiB COM segment before APP1 EXIF and SOF0.
        let mut padded_jpg = vec![0xff, 0xd8, 0xff, 0xfe];
        let com_len: u16 = 6146; // 2-byte length + 6144 payload bytes (> 4096)
        padded_jpg.extend_from_slice(&com_len.to_be_bytes());
        padded_jpg.resize(padded_jpg.len() + 6144, b'x');
        let exif_jpg = make_jpeg_with_exif(1600, 1200, true, Some(6));
        padded_jpg.extend_from_slice(&exif_jpg[2..]); // append APP1 + SOF0 + EOI
        let jpg_path = dir.path.join("deep_exif.jpg");
        fs::write(&jpg_path, &padded_jpg).unwrap();
        let jpg_info = inspect_file(&jpg_path, &Backends::default()).unwrap();
        assert_eq!((jpg_info.width, jpg_info.height), (Some(1600), Some(1200)));
        assert!(jpg_info.has_exif);
        assert_eq!(jpg_info.exif_orientation, Some(6));

        // 2. WAV with a 6 KiB JUNK chunk before `fmt ` and `data`.
        let mut padded_wav = Vec::new();
        let junk_len: u32 = 6144;
        let data_len: u32 = 16_000;
        padded_wav.extend_from_slice(b"RIFF");
        padded_wav.extend_from_slice(&(44 + junk_len + data_len).to_le_bytes());
        padded_wav.extend_from_slice(b"WAVEJUNK");
        padded_wav.extend_from_slice(&junk_len.to_le_bytes());
        padded_wav.resize(padded_wav.len() + junk_len as usize, 0);
        padded_wav.extend_from_slice(b"fmt ");
        padded_wav.extend_from_slice(&16u32.to_le_bytes());
        padded_wav.extend_from_slice(&1u16.to_le_bytes());
        padded_wav.extend_from_slice(&1u16.to_le_bytes());
        padded_wav.extend_from_slice(&16_000u32.to_le_bytes());
        padded_wav.extend_from_slice(&32_000u32.to_le_bytes());
        padded_wav.extend_from_slice(&2u16.to_le_bytes());
        padded_wav.extend_from_slice(&16u16.to_le_bytes());
        padded_wav.extend_from_slice(b"data");
        padded_wav.extend_from_slice(&data_len.to_le_bytes());
        padded_wav.resize(padded_wav.len() + data_len as usize, 0);
        let wav_path = dir.path.join("deep_fmt.wav");
        fs::write(&wav_path, &padded_wav).unwrap();
        let wav_info = inspect_file(&wav_path, &Backends::default()).unwrap();
        assert_eq!(wav_info.sample_rate, Some(16_000));
        assert_eq!(wav_info.channels, Some(1));
        assert_eq!(wav_info.bits_per_sample, Some(16));
        assert!((wav_info.duration_secs.unwrap() - 0.5).abs() < 1e-6);

        // 3. SVG with a 6 KiB leading XML comment before `<svg width="320" height="180">`.
        let mut padded_svg = String::from("<!-- ");
        padded_svg.push_str(&"a".repeat(6144));
        padded_svg.push_str(
            " --><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"180\"/>",
        );
        let svg_path = dir.path.join("deep_root.svg");
        fs::write(&svg_path, &padded_svg).unwrap();
        let svg_info = inspect_file(&svg_path, &Backends::default()).unwrap();
        assert_eq!((svg_info.width, svg_info.height), (Some(320), Some(180)));

        // 4. Large 300 KB PNG completes via the 4 KiB fast-path without reading full file.
        let mut big_png = make_png_header(1920, 1080);
        big_png.resize(300 * 1024, 0);
        let png_path = dir.path.join("large.png");
        fs::write(&png_path, &big_png).unwrap();
        let png_info = inspect_file(&png_path, &Backends::default()).unwrap();
        assert_eq!((png_info.width, png_info.height), (Some(1920), Some(1080)));
    }

    #[test]
    fn probes_jsonl_and_ndjson_records_types_keys_and_invalid_lines() {
        let dir = TempDir::new("jsonl_probe");

        // 1. Small `.jsonl` file (<= 4 KiB fast path) with BOM, blank lines, and CRLF.
        let small_path = dir.path.join("events.jsonl");
        fs::write(
            &small_path,
            "\u{feff}{\"id\":1,\"user\":\"alice\",\"active\":true}\r\n\r\n{\"id\":2,\"user\":\"bob\"}\n",
        )
        .unwrap();
        let small_info = inspect_file(&small_path, &Backends::default()).unwrap();
        assert_eq!(small_info.detected_format, Some(Format::Jsonl));
        assert_eq!(small_info.family, Some(Family::Data));
        assert!(!small_info.misnamed);
        assert_eq!(small_info.jsonl_records, Some(2));
        assert_eq!(small_info.jsonl_invalid_lines, Some(0));
        assert_eq!(small_info.jsonl_types, Some(vec!["object".to_string()]));
        assert_eq!(
            small_info.jsonl_keys,
            Some(vec![
                "id".to_string(),
                "user".to_string(),
                "active".to_string()
            ])
        );
        assert!(!small_info.shrinkable);
        assert!(small_info.valid_targets.contains(&Format::Json));
        assert!(small_info.valid_targets.contains(&Format::Csv));
        assert!(!small_info.valid_targets.contains(&Format::Jsonl));

        // 2. `.ndjson` with mixed top-level types and 1 invalid line.
        let mixed_path = dir.path.join("mixed.ndjson");
        fs::write(
            &mixed_path,
            "[1,2]\n\"hello\"\n42\ntrue\nnull\n{broken\n{\"late\":1}\n",
        )
        .unwrap();
        let mixed_info = inspect_file(&mixed_path, &Backends::default()).unwrap();
        assert_eq!(mixed_info.detected_format, Some(Format::Jsonl));
        assert_eq!(mixed_info.jsonl_records, Some(6));
        assert_eq!(mixed_info.jsonl_invalid_lines, Some(1));
        assert_eq!(
            mixed_info.jsonl_types,
            Some(vec![
                "array".to_string(),
                "string".to_string(),
                "number".to_string(),
                "boolean".to_string(),
                "null".to_string(),
                "object".to_string(),
            ])
        );
        // First valid record is an array, so first-record object keys is empty.
        assert_eq!(mixed_info.jsonl_keys, Some(Vec::new()));

        // 3. Large `.jsonl` (> 4 KiB) exercising the streaming BufReader probe path.
        let mut big_jsonl = String::new();
        for i in 0..250 {
            big_jsonl.push_str(&format!(
                "{{\"seq\":{i},\"tag\":\"item-{i:03}\",\"payload\":\"padding-for-streaming-probe\"}}\n"
            ));
        }
        assert!(big_jsonl.len() > INITIAL_HEADER_PROBE_BYTES);
        let big_path = dir.path.join("stream.jsonl");
        fs::write(&big_path, &big_jsonl).unwrap();
        let big_info = inspect_file(&big_path, &Backends::default()).unwrap();
        assert_eq!(big_info.jsonl_records, Some(250));
        assert_eq!(big_info.jsonl_invalid_lines, Some(0));
        assert_eq!(big_info.jsonl_types, Some(vec!["object".to_string()]));
        assert_eq!(
            big_info.jsonl_keys,
            Some(vec![
                "seq".to_string(),
                "tag".to_string(),
                "payload".to_string()
            ])
        );

        // 4. Empty `.jsonl` file reports 0 records cleanly.
        let empty_path = dir.path.join("empty.jsonl");
        fs::write(&empty_path, "").unwrap();
        let empty_info = inspect_file(&empty_path, &Backends::default()).unwrap();
        assert_eq!(empty_info.detected_format, Some(Format::Jsonl));
        assert_eq!(empty_info.jsonl_records, Some(0));
        assert_eq!(empty_info.jsonl_invalid_lines, Some(0));
        assert_eq!(empty_info.jsonl_types, Some(Vec::new()));
        assert_eq!(empty_info.jsonl_keys, Some(Vec::new()));

        // 5. Invalid UTF-8 bytes with `.jsonl` extension return None without panicking.
        assert_eq!(probe_jsonl_info(&[0xff, 0xfe, 0x00, 0x80]), None);

        // 6. Misnamed PNG saved as `.jsonl` is flagged as PNG, not JSONL.
        let fake_jsonl = dir.path.join("actually_png.jsonl");
        fs::write(&fake_jsonl, make_png_header(64, 32)).unwrap();
        let fake_info = inspect_file(&fake_jsonl, &Backends::default()).unwrap();
        assert_eq!(fake_info.detected_format, Some(Format::Png));
        assert!(fake_info.misnamed);
        assert_eq!((fake_info.width, fake_info.height), (Some(64), Some(32)));
        assert_eq!(fake_info.jsonl_records, None);
    }

    fn make_zip_fixture(entries: &[(&str, u32, u32)], comment: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, comp, uncomp) in entries {
            let local_off = out.len() as u32;
            let name_bytes = name.as_bytes();
            // Minimal Local File Header + dummy compressed payload.
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&8u16.to_le_bytes()); // method deflate
            out.extend_from_slice(&0u32.to_le_bytes()); // mod time/date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32
            out.extend_from_slice(&comp.to_le_bytes());
            out.extend_from_slice(&uncomp.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.resize(out.len() + (comp as usize).min(16), 0xaa);

            // Central Directory File Header.
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&8u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&comp.to_le_bytes());
            cd.extend_from_slice(&uncomp.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        // End of Central Directory record.
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        out.extend_from_slice(comment);
        out
    }

    fn make_gzip_fixture(
        filename: Option<&str>,
        mtime: u32,
        isize: u32,
        extra: Option<&[u8]>,
        payload_len: usize,
    ) -> Vec<u8> {
        let mut flags = 0u8;
        if extra.is_some() {
            flags |= 0x04;
        }
        if filename.is_some() {
            flags |= 0x08;
        }
        let mut out = vec![0x1f, 0x8b, 0x08, flags];
        out.extend_from_slice(&mtime.to_le_bytes());
        out.push(0); // XFL
        out.push(3); // OS = Unix
        if let Some(ex) = extra {
            out.extend_from_slice(&(ex.len() as u16).to_le_bytes());
            out.extend_from_slice(ex);
        }
        if let Some(name) = filename {
            out.extend_from_slice(name.as_bytes());
            out.push(0);
        }
        out.resize(out.len() + payload_len.max(2), 0x03);
        out.extend_from_slice(&0x1234_5678u32.to_le_bytes()); // CRC32
        out.extend_from_slice(&isize.to_le_bytes());
        out
    }

    fn wrap_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(8 + payload.len());
        b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        b.extend_from_slice(kind);
        b.extend_from_slice(payload);
        b
    }

    fn make_mp4_fixture(
        brand: &[u8; 4],
        timescale: u32,
        duration: u64,
        dims: Option<(u32, u32)>,
        v1: bool,
        leading_mdat_bytes: usize,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(brand);
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(brand);
        out.extend_from_slice(&wrap_box(b"ftyp", &ftyp_payload));

        if leading_mdat_bytes > 0 {
            let mdat_payload = vec![0x55u8; leading_mdat_bytes];
            out.extend_from_slice(&wrap_box(b"mdat", &mdat_payload));
        }

        let mvhd_payload = if v1 {
            let mut p = vec![0u8; 32];
            p[0] = 1; // version 1
            p[20..24].copy_from_slice(&timescale.to_be_bytes());
            p[24..32].copy_from_slice(&duration.to_be_bytes());
            p
        } else {
            let mut p = vec![0u8; 20];
            p[0] = 0; // version 0
            p[12..16].copy_from_slice(&timescale.to_be_bytes());
            p[16..20].copy_from_slice(&(duration as u32).to_be_bytes());
            p
        };

        let mut moov_children = Vec::new();
        moov_children.extend_from_slice(&wrap_box(b"mvhd", &mvhd_payload));

        if let Some((w, h)) = dims {
            let tkhd_payload = if v1 {
                let mut p = vec![0u8; 96];
                p[0] = 1;
                p[88..92].copy_from_slice(&(w << 16).to_be_bytes());
                p[92..96].copy_from_slice(&(h << 16).to_be_bytes());
                p
            } else {
                let mut p = vec![0u8; 84];
                p[0] = 0;
                p[76..80].copy_from_slice(&(w << 16).to_be_bytes());
                p[80..84].copy_from_slice(&(h << 16).to_be_bytes());
                p
            };
            let trak = wrap_box(b"trak", &wrap_box(b"tkhd", &tkhd_payload));
            moov_children.extend_from_slice(&trak);
        }

        out.extend_from_slice(&wrap_box(b"moov", &moov_children));
        out
    }

    fn make_sfnt_font_fixture(magic: &[u8; 4], num_tables: u16) -> Vec<u8> {
        let max_pow2 = 1u32 << (15 - num_tables.leading_zeros());
        let search_range = (max_pow2 * 16) as u16;
        let entry_selector = max_pow2.trailing_zeros() as u16;
        let range_shift = (num_tables as u32 * 16 - search_range as u32) as u16;
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(magic);
        out.extend_from_slice(&num_tables.to_be_bytes());
        out.extend_from_slice(&search_range.to_be_bytes());
        out.extend_from_slice(&entry_selector.to_be_bytes());
        out.extend_from_slice(&range_shift.to_be_bytes());
        out
    }

    fn make_woff_fixture(magic: &[u8; 4], num_tables: u16) -> Vec<u8> {
        let len = if magic == b"wOF2" { 48 } else { 44 };
        let mut out = vec![0u8; len];
        out[0..4].copy_from_slice(magic);
        out[4..8].copy_from_slice(b"\x00\x01\x00\x00"); // flavor
        out[8..12].copy_from_slice(&(len as u32).to_be_bytes());
        out[12..14].copy_from_slice(&num_tables.to_be_bytes());
        out[14..16].copy_from_slice(&0u16.to_be_bytes()); // reserved = 0
        out
    }

    #[test]
    fn probes_zip_gzip_mp4_and_font_headers_including_tail_seeking() {
        let dir = TempDir::new("container_font_probes");

        // 1. ZIP (small + > 8 KiB tail-seek + empty ZIP + .whl/.epub).
        let zip_small =
            make_zip_fixture(&[("alpha.txt", 200, 1000), ("beta.txt", 300, 1000)], b"hi");
        let zp = probe_zip_info(&zip_small).unwrap();
        assert_eq!(zp.entry_count, 2);
        assert_eq!(zp.compressed_bytes, 500);
        assert_eq!(zp.uncompressed_bytes, 2000);
        assert!((zp.compression_ratio.unwrap() - 0.25).abs() < 1e-6);

        // Large ZIP (> 8 KiB) with big local payload so EOCD lies past initial 4 KiB prefix.
        let mut big_zip = Vec::new();
        let big_payload = vec![0x77u8; 10_000];
        let name = b"big.bin";
        big_zip.extend_from_slice(b"PK\x03\x04");
        big_zip.extend_from_slice(&[20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        big_zip.extend_from_slice(&10_000u32.to_le_bytes());
        big_zip.extend_from_slice(&40_000u32.to_le_bytes());
        big_zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        big_zip.extend_from_slice(&0u16.to_le_bytes());
        big_zip.extend_from_slice(name);
        big_zip.extend_from_slice(&big_payload);
        let cd_off = big_zip.len() as u32;
        let mut cd = Vec::new();
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        cd.extend_from_slice(&10_000u32.to_le_bytes());
        cd.extend_from_slice(&40_000u32.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&[0u8; 16]);
        cd.extend_from_slice(name);
        let cd_size = cd.len() as u32;
        big_zip.extend_from_slice(&cd);
        big_zip.extend_from_slice(b"PK\x05\x06");
        big_zip.extend_from_slice(&0u32.to_le_bytes());
        big_zip.extend_from_slice(&1u16.to_le_bytes());
        big_zip.extend_from_slice(&1u16.to_le_bytes());
        big_zip.extend_from_slice(&cd_size.to_le_bytes());
        big_zip.extend_from_slice(&cd_off.to_le_bytes());
        big_zip.extend_from_slice(&0u16.to_le_bytes());

        let whl_path = dir.path.join("pkg-1.0.whl");
        fs::write(&whl_path, &big_zip).unwrap();
        let whl_info = inspect_file(&whl_path, &Backends::default()).unwrap();
        assert_eq!(whl_info.detected_format, Some(Format::Zip));
        assert!(!whl_info.misnamed);
        assert_eq!(whl_info.zip_entries, Some(1));
        assert_eq!(whl_info.zip_compressed_bytes, Some(10_000));
        assert_eq!(whl_info.zip_uncompressed_bytes, Some(40_000));
        assert!((whl_info.zip_compression_ratio.unwrap() - 0.25).abs() < 1e-6);

        let empty_zip = make_zip_fixture(&[], b"");
        let empty_zp = probe_zip_info(&empty_zip).unwrap();
        assert_eq!(empty_zp.entry_count, 0);
        assert_eq!(empty_zp.compression_ratio, None);

        // 2. GZIP (small + > 8 KiB tail-seek for ISIZE).
        let gz_big = make_gzip_fixture(
            Some("backup.tar"),
            1_700_000_000,
            987_654,
            Some(b"AB"),
            8192,
        );
        let gz_path = dir.path.join("backup.tar.gz");
        fs::write(&gz_path, &gz_big).unwrap();
        let gz_info = inspect_file(&gz_path, &Backends::default()).unwrap();
        assert_eq!(gz_info.gzip_flags, Some(0x0c));
        assert_eq!(gz_info.gzip_filename.as_deref(), Some("backup.tar"));
        assert_eq!(gz_info.gzip_mtime, Some(1_700_000_000));
        assert_eq!(gz_info.gzip_uncompressed_size_mod32, Some(987_654));
        assert_eq!(decode_gzip_flag_names(0x0c), vec!["FEXTRA", "FNAME"]);
        // Reserved GZIP flags (bits 5..7) must be rejected.
        assert_eq!(
            probe_gzip_info(b"\x1f\x8b\x08\x80\x00\x00\x00\x00\x00\x03"),
            None
        );

        // 3. MP4/MOV/M4A (v0, v1, audio-only M4A, and tail-located moov after 12 KiB mdat).
        let mp4_tail =
            make_mp4_fixture(b"isom", 90_000, 225_000, Some((1920, 1080)), false, 12_000);
        let mp4_path = dir.path.join("tail_moov.mp4");
        fs::write(&mp4_path, &mp4_tail).unwrap();
        let mp4_info = inspect_file(&mp4_path, &Backends::default()).unwrap();
        assert_eq!(mp4_info.detected_format, Some(Format::Mp4));
        assert_eq!(mp4_info.timescale, Some(90_000));
        assert!((mp4_info.duration_secs.unwrap() - 2.5).abs() < 1e-6);
        assert_eq!((mp4_info.width, mp4_info.height), (Some(1920), Some(1080)));

        let mov_v1 = make_mp4_fixture(b"qt  ", 600, 3_600, Some((1280, 720)), true, 0);
        let mov_p = probe_mp4_info(&mov_v1).unwrap();
        assert_eq!(mov_p.timescale, Some(600));
        assert!((mov_p.duration_secs.unwrap() - 6.0).abs() < 1e-6);
        assert_eq!((mov_p.width, mov_p.height), (Some(1280), Some(720)));

        let m4a_buf = make_mp4_fixture(b"M4A ", 44_100, 88_200, None, false, 0);
        let m4a_p = probe_mp4_info(&m4a_buf).unwrap();
        assert_eq!(m4a_p.timescale, Some(44_100));
        assert!((m4a_p.duration_secs.unwrap() - 2.0).abs() < 1e-6);
        assert_eq!((m4a_p.width, m4a_p.height), (None, None));

        // Malformed cyclic/undersized MP4 box sizes return None without looping or panicking.
        let bad_mp4 = b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00\x00\x00\x00\x04moov";
        assert_eq!(probe_mp4_info(bad_mp4), None);
        let bad_mp4_64 =
            b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00\x00\x00\x00\x01moov\x00\x00\x00\x00\x00\x00\x00\x08";
        assert_eq!(probe_mp4_info(bad_mp4_64), None);

        // 4. Font containers (TrueType, OpenType, WOFF, WOFF2) + false-positive guard.
        let ttf = make_sfnt_font_fixture(b"\x00\x01\x00\x00", 12);
        let otf = make_sfnt_font_fixture(b"OTTO", 9);
        let woff = make_woff_fixture(b"wOFF", 14);
        let woff2 = make_woff_fixture(b"wOF2", 18);

        assert_eq!(
            probe_font_info(&ttf),
            Some(FontInfo {
                format: "truetype",
                table_count: 12
            })
        );
        assert_eq!(
            probe_font_info(&otf),
            Some(FontInfo {
                format: "opentype",
                table_count: 9
            })
        );
        assert_eq!(
            probe_font_info(&woff),
            Some(FontInfo {
                format: "woff",
                table_count: 14
            })
        );
        assert_eq!(
            probe_font_info(&woff2),
            Some(FontInfo {
                format: "woff2",
                table_count: 18
            })
        );
        // Zero-filled garbage starting with 00 01 00 00 fails SFNT searchRange check cleanly.
        assert_eq!(
            probe_font_info(&[0x00, 0x01, 0x00, 0x00, 0x00, 0x05, 0, 0, 0, 0, 0, 0]),
            None
        );

        let woff2_path = dir.path.join("sans.woff2");
        fs::write(&woff2_path, &woff2).unwrap();
        let font_info = inspect_file(&woff2_path, &Backends::default()).unwrap();
        assert_eq!(font_info.font_format.as_deref(), Some("woff2"));
        assert_eq!(font_info.font_tables, Some(18));
    }

    #[test]
    fn probes_ini_sections_keys_and_section_names() {
        let dir = TempDir::new("ini_probe");
        let ini_path = dir.path.join("settings.ini");
        fs::write(
            &ini_path,
            "app = convto\n\n[server]\nhost = 127.0.0.1\nport = 8080\n\n[server.tls]\nenabled = true\n\n[empty]\n",
        )
        .unwrap();

        let info = inspect_file(&ini_path, &Backends::default()).unwrap();
        assert_eq!(info.detected_format, Some(Format::Ini));
        assert_eq!(info.family, Some(Family::Data));
        assert_eq!(info.ini_sections, Some(3));
        assert_eq!(info.ini_keys, Some(4));
        assert_eq!(
            info.ini_section_names,
            Some(vec![
                "server".to_string(),
                "server.tls".to_string(),
                "empty".to_string(),
            ])
        );
        assert!(info.valid_targets.contains(&Format::Json));
        assert!(info.valid_targets.contains(&Format::Toml));
        assert!(!info.valid_targets.contains(&Format::Ini));

        // Large `.ini` (> 4 KiB) reads full file to count all sections and keys.
        let mut big_ini = String::new();
        for i in 0..120 {
            big_ini.push_str(&format!("[sec_{i:03}]\nkey_a = val_{i}\nkey_b = {i}\n\n"));
        }
        assert!(big_ini.len() > INITIAL_HEADER_PROBE_BYTES);
        let big_path = dir.path.join("big.ini");
        fs::write(&big_path, &big_ini).unwrap();
        let big_info = inspect_file(&big_path, &Backends::default()).unwrap();
        assert_eq!(big_info.ini_sections, Some(120));
        assert_eq!(big_info.ini_keys, Some(240));
        assert_eq!(
            big_info.ini_section_names.as_ref().map(Vec::len),
            Some(MAX_INI_SECTION_NAMES)
        );

        // Invalid UTF-8 or malformed INI returns None cleanly.
        assert_eq!(probe_ini_info(&[0xff, 0xfe]), None);
        assert_eq!(probe_ini_info(b"[broken\n"), None);
    }

    #[test]
    fn probes_env_and_xml_headers_and_rejects_malformed() {
        let dir = TempDir::new("env_xml_probe");

        let env_path = dir.path.join(".env.local");
        fs::write(
            &env_path,
            "# app settings\nexport DATABASE_URL=postgres://localhost/db\nAPP_ENV=dev\nexport PORT=8080\n",
        )
        .unwrap();
        let env_info = inspect_file(&env_path, &Backends::default()).unwrap();
        assert_eq!(env_info.detected_format, Some(Format::Env));
        assert_eq!(env_info.family, Some(Family::Data));
        assert_eq!(env_info.env_keys_count, Some(3));
        assert_eq!(env_info.env_exports, Some(2));
        assert_eq!(
            env_info.env_keys,
            Some(vec![
                "DATABASE_URL".to_string(),
                "APP_ENV".to_string(),
                "PORT".to_string(),
            ])
        );
        assert!(env_info.valid_targets.contains(&Format::Json));
        assert!(env_info.valid_targets.contains(&Format::Xml));
        assert!(!env_info.valid_targets.contains(&Format::Env));

        let xml_path = dir.path.join("catalog.xml");
        fs::write(
            &xml_path,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<catalog><book id=\"1\"><title>One</title></book><book id=\"2\"><title>Two</title></book></catalog>\n",
        )
        .unwrap();
        let xml_info = inspect_file(&xml_path, &Backends::default()).unwrap();
        assert_eq!(xml_info.detected_format, Some(Format::Xml));
        assert_eq!(xml_info.family, Some(Family::Data));
        assert_eq!(xml_info.xml_root.as_deref(), Some("catalog"));
        assert_eq!(xml_info.xml_elements, Some(5));
        assert_eq!(xml_info.xml_max_depth, Some(3));
        assert_eq!(xml_info.xml_declaration, Some(true));
        assert!(xml_info.valid_targets.contains(&Format::Json));
        assert!(xml_info.valid_targets.contains(&Format::Env));
        assert!(!xml_info.valid_targets.contains(&Format::Xml));

        assert_eq!(probe_env_info(&[0xff, 0xfe]), None);
        assert_eq!(probe_env_info(b"=bad\n"), None);
        assert_eq!(probe_xml_info(&[0xff, 0xfe]), None);
        assert_eq!(probe_xml_info(b"<a><b></a></b>"), None);
    }

    fn make_tar_header(name: &str, size: u64, typeflag: u8, gnu_base256: bool) -> [u8; 512] {
        let mut h = [0u8; 512];
        let nb = name.as_bytes();
        let nlen = nb.len().min(99);
        h[..nlen].copy_from_slice(&nb[..nlen]);
        h[100..108].copy_from_slice(b"0000644\0");
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        if gnu_base256 {
            h[124] = 0x80;
            h[128..136].copy_from_slice(&size.to_be_bytes());
        } else {
            let s = format!("{size:011o}\0");
            h[124..136].copy_from_slice(s.as_bytes());
        }
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].copy_from_slice(b"        ");
        h[156] = typeflag;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        let chk = format!("{sum:06o}\0 ");
        h[148..156].copy_from_slice(chk.as_bytes());
        h
    }

    fn make_sqlite_header(
        raw_page: u16,
        versions: (u8, u8),
        page_count: u32,
        encoding: u32,
        schema_cookie: u32,
        user_version: u32,
        app_id: u32,
    ) -> [u8; 100] {
        let mut h = [0u8; 100];
        h[0..16].copy_from_slice(b"SQLite format 3\0");
        h[16..18].copy_from_slice(&raw_page.to_be_bytes());
        h[18] = versions.0;
        h[19] = versions.1;
        h[28..32].copy_from_slice(&page_count.to_be_bytes());
        h[40..44].copy_from_slice(&schema_cookie.to_be_bytes());
        h[56..60].copy_from_slice(&encoding.to_be_bytes());
        h[60..64].copy_from_slice(&user_version.to_be_bytes());
        h[68..72].copy_from_slice(&app_id.to_be_bytes());
        h
    }

    #[test]
    fn probes_tar_streaming_ustar_gnu_truncated_and_misnamed() {
        let dir = TempDir::new("tar_probe");
        let mut tar = Vec::new();
        // 1. PAX metadata header (should not count as user entry)
        tar.extend_from_slice(&make_tar_header("PaxHeader", 12, b'x', false));
        let mut pax_blk = [0u8; 512];
        pax_blk[..12].copy_from_slice(b"12 a=b\n     ");
        tar.extend_from_slice(&pax_blk);
        // 2. Directory entry
        tar.extend_from_slice(&make_tar_header("src/", 0, b'5', false));
        // 3. Large regular file > 4 KiB to exercise seek-over-payload streaming
        let payload_len = 5000u64;
        tar.extend_from_slice(&make_tar_header("src/main.rs", payload_len, b'0', false));
        tar.resize(tar.len() + 5120, b'A');
        // 4. Symlink entry
        tar.extend_from_slice(&make_tar_header("latest", 0, b'2', false));
        // 5. GNU base-256 regular file
        tar.extend_from_slice(&make_tar_header("data.bin", 300, b'0', true));
        tar.resize(tar.len() + 512, b'B');
        // 6. Standard two 512-byte EOF zero blocks
        tar.resize(tar.len() + 1024, 0);

        let tar_path = dir.path.join("bundle.tar");
        fs::write(&tar_path, &tar).unwrap();
        let info = inspect_file(&tar_path, &Backends::default()).unwrap();
        assert_eq!(info.detected_format, Some(Format::Tar));
        assert!(!info.misnamed);
        assert_eq!(info.tar_entries, Some(4));
        assert_eq!(info.tar_files, Some(2));
        assert_eq!(info.tar_dirs, Some(1));
        assert_eq!(info.tar_symlinks, Some(1));
        assert_eq!(info.tar_payload_bytes, Some(5300));

        // Misnamed TAR saved as `.jpg` flags misnamed and still probes TAR headers.
        let misnamed = dir.path.join("disguised.jpg");
        fs::write(&misnamed, &tar).unwrap();
        let mis_info = inspect_file(&misnamed, &Backends::default()).unwrap();
        assert_eq!(mis_info.detected_format, Some(Format::Tar));
        assert!(mis_info.misnamed);
        assert_eq!(mis_info.tar_entries, Some(4));

        // Truncated TAR after first header stops cleanly without panicking.
        let truncated = &tar[..1024];
        assert!(probe_tar_info(truncated).is_some());
        assert_eq!(probe_tar_info(&[0u8; 1024]), None);
    }

    #[test]
    fn probes_sqlite3_headers_wal_65536_pages_and_encodings() {
        let dir = TempDir::new("sqlite_probe");

        // 1 -> 65536 page size, WAL (2/2), UTF-8, user_version=9, app_id=0x434f4e56
        let wal_hdr = make_sqlite_header(1, (2, 2), 18, 1, 7, 9, 0x434f_4e56);
        let wal = probe_sqlite_info(&wal_hdr).unwrap();
        assert_eq!(wal.page_size, 65_536);
        assert_eq!(wal.write_version, 2);
        assert_eq!(wal.read_version, 2);
        assert_eq!(wal.journal_mode, "wal");
        assert_eq!(wal.page_count, 18);
        assert_eq!(wal.text_encoding, "UTF-8");
        assert_eq!(wal.schema_cookie, 7);
        assert_eq!(wal.user_version, 9);
        assert_eq!(wal.application_id, 0x434f_4e56);

        // Rollback journal (1/1), UTF-16le, header page_count=0 falls back to file_size / page_size.
        let mut db_bytes = vec![0u8; 4096 * 3];
        db_bytes[..100].copy_from_slice(&make_sqlite_header(4096, (1, 1), 0, 2, 3, 1, 0));
        let db_path = dir.path.join("app.sqlite3");
        fs::write(&db_path, &db_bytes).unwrap();
        let info = inspect_file(&db_path, &Backends::default()).unwrap();
        assert_eq!(info.sqlite_page_size, Some(4096));
        assert_eq!(info.sqlite_journal_mode.as_deref(), Some("rollback"));
        assert_eq!(info.sqlite_page_count, Some(3));
        assert_eq!(info.sqlite_encoding.as_deref(), Some("UTF-16le"));
        assert_eq!(info.sqlite_schema_cookie, Some(3));
        assert_eq!(info.sqlite_user_version, Some(1));

        // UTF-16be and invalid page size rejection.
        let be_hdr = make_sqlite_header(8192, (1, 1), 5, 3, 0, 0, 0);
        assert_eq!(
            probe_sqlite_info(&be_hdr).unwrap().text_encoding,
            "UTF-16be"
        );
        let bad_page = make_sqlite_header(300, (1, 1), 1, 1, 0, 0, 0);
        assert_eq!(probe_sqlite_info(&bad_page), None);
    }

    #[test]
    fn probes_elf_macho_fat_and_pe_native_executables() {
        let dir = TempDir::new("exec_probe");

        // ELF64 LE x86_64 and ELF64 LE riscv64 and ELF32 BE ppc
        let mut elf64 = [0u8; 64];
        elf64[0..4].copy_from_slice(b"\x7fELF");
        elf64[4] = 2; // 64-bit
        elf64[5] = 1; // little-endian
        elf64[18..20].copy_from_slice(&0x003eu16.to_le_bytes());
        assert_eq!(
            probe_binary_exec_info(&elf64),
            Some(BinaryExecInfo {
                format: "ELF64".to_string(),
                arch: "x86_64".to_string(),
                endianness: "little",
            })
        );
        elf64[18..20].copy_from_slice(&0x00f3u16.to_le_bytes());
        assert_eq!(probe_binary_exec_info(&elf64).unwrap().arch, "riscv64");

        let mut elf32_be = [0u8; 32];
        elf32_be[0..4].copy_from_slice(b"\x7fELF");
        elf32_be[4] = 1;
        elf32_be[5] = 2;
        elf32_be[18..20].copy_from_slice(&0x0014u16.to_be_bytes());
        assert_eq!(
            probe_binary_exec_info(&elf32_be),
            Some(BinaryExecInfo {
                format: "ELF32".to_string(),
                arch: "ppc".to_string(),
                endianness: "big",
            })
        );

        // Mach-O 64-bit LE aarch64
        let mut macho64 = [0u8; 32];
        macho64[0..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        macho64[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
        assert_eq!(
            probe_binary_exec_info(&macho64),
            Some(BinaryExecInfo {
                format: "Mach-O 64-bit".to_string(),
                arch: "aarch64".to_string(),
                endianness: "little",
            })
        );

        // Mach-O Universal Fat (2 slices: x86_64 + aarch64)
        let mut fat = vec![0u8; 8 + 2 * 20];
        fat[0..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
        fat[4..8].copy_from_slice(&2u32.to_be_bytes());
        fat[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
        fat[28..32].copy_from_slice(&0x0100_000cu32.to_be_bytes());
        assert_eq!(
            probe_binary_exec_info(&fat),
            Some(BinaryExecInfo {
                format: "Mach-O Universal Fat (2 slices)".to_string(),
                arch: "x86_64, aarch64".to_string(),
                endianness: "little",
            })
        );

        // Java `.class` file (0xCAFEBABE + minor=0, major=61) MUST NOT match Mach-O Fat!
        let mut java_class = vec![0u8; 64];
        java_class[0..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
        java_class[4..8].copy_from_slice(&61u32.to_be_bytes());
        assert_eq!(probe_binary_exec_info(&java_class), None);

        // PE32+ x86_64 and PE32 x86, plus extended-offset (> 4 KiB) PE stub via inspect_file
        let mut pe64 = vec![0u8; 256];
        pe64[0..2].copy_from_slice(b"MZ");
        pe64[60..64].copy_from_slice(&128u32.to_le_bytes());
        pe64[128..132].copy_from_slice(b"PE\0\0");
        pe64[132..134].copy_from_slice(&0x8664u16.to_le_bytes());
        pe64[148..150].copy_from_slice(&0x00f0u16.to_le_bytes());
        pe64[152..154].copy_from_slice(&0x020bu16.to_le_bytes());
        assert_eq!(
            probe_binary_exec_info(&pe64),
            Some(BinaryExecInfo {
                format: "PE32+".to_string(),
                arch: "x86_64".to_string(),
                endianness: "little",
            })
        );

        let mut pe32_far = vec![0u8; 5000];
        pe32_far[0..2].copy_from_slice(b"MZ");
        pe32_far[60..64].copy_from_slice(&4500u32.to_le_bytes());
        pe32_far[4500..4504].copy_from_slice(b"PE\0\0");
        pe32_far[4504..4506].copy_from_slice(&0x014cu16.to_le_bytes());
        pe32_far[4520..4522].copy_from_slice(&0x00e0u16.to_le_bytes());
        pe32_far[4524..4526].copy_from_slice(&0x010bu16.to_le_bytes());
        let pe_path = dir.path.join("app.exe");
        fs::write(&pe_path, &pe32_far).unwrap();
        let pe_info = inspect_file(&pe_path, &Backends::default()).unwrap();
        assert_eq!(pe_info.exec_format.as_deref(), Some("PE32"));
        assert_eq!(pe_info.exec_arch.as_deref(), Some("x86"));
        assert_eq!(pe_info.exec_endianness.as_deref(), Some("little"));
    }

    fn encode_leb128_u32(mut v: u32, out: &mut Vec<u8>) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn push_wasm_section(buf: &mut Vec<u8>, id: u8, payload: &[u8]) {
        buf.push(id);
        encode_leb128_u32(payload.len() as u32, buf);
        buf.extend_from_slice(payload);
    }

    fn push_wasm_custom(buf: &mut Vec<u8>, name: &str, body: &[u8]) {
        let mut payload = Vec::new();
        encode_leb128_u32(name.len() as u32, &mut payload);
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(body);
        push_wasm_section(buf, 0, &payload);
    }

    fn make_xz_fixture(
        check_id: u8,
        middle_blocks: usize,
        trailing_padding_bytes: usize,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        // 12-byte Stream Header
        buf.extend_from_slice(b"\xfd7zXZ\x00");
        let flags = [0x00u8, check_id];
        buf.extend_from_slice(&flags);
        buf.extend_from_slice(&crc32_ieee(&flags).to_le_bytes());

        // Minimal valid-length Index area (8 bytes = (1+1)*4) + optional middle payload
        let middle_len = middle_blocks * 4;
        buf.resize(buf.len() + middle_len + 8, 0x00);

        // 12-byte Stream Footer (stored backward size = 1 -> real 8 bytes)
        let mut footer_body = [0u8; 6];
        footer_body[0..4].copy_from_slice(&1u32.to_le_bytes());
        footer_body[4..6].copy_from_slice(&flags);
        buf.extend_from_slice(&crc32_ieee(&footer_body).to_le_bytes());
        buf.extend_from_slice(&footer_body);
        buf.extend_from_slice(b"YZ");

        // Optional trailing 4-byte-aligned NUL stream padding
        buf.resize(buf.len() + trailing_padding_bytes, 0x00);
        buf
    }

    #[test]
    fn probes_wasm_streaming_sections_custom_names_and_rejects_malformed() {
        let dir = TempDir::new("wasm_probe");

        // Minimal empty valid Wasm module (8 bytes).
        let empty = b"\0asm\x01\x00\x00\x00";
        assert_eq!(
            probe_wasm_info(empty),
            Some(WasmInfo {
                version: 1,
                sections: Vec::new(),
                custom_sections: Vec::new(),
            })
        );

        // Large (> 4 KiB) Wasm module exercising seek-based streaming past a 6 KiB Code section
        // followed by trailing Custom sections (`name`, `producers`, `target_features`).
        let mut wasm = b"\0asm\x01\x00\x00\x00".to_vec();
        push_wasm_section(&mut wasm, 1, &[0x00]); // Type
        push_wasm_section(&mut wasm, 2, &[0x00]); // Import
        push_wasm_section(&mut wasm, 3, &[0x00]); // Function
        push_wasm_section(&mut wasm, 7, &[0x00]); // Export
        let big_code = vec![0x01u8; 6144];
        push_wasm_section(&mut wasm, 10, &big_code); // Code
        push_wasm_custom(&mut wasm, "name", b"\x01\x02hi");
        push_wasm_custom(&mut wasm, "producers", b"\x00");
        push_wasm_custom(&mut wasm, "target_features", b"\x01");

        let wasm_path = dir.path.join("app.wasm");
        fs::write(&wasm_path, &wasm).unwrap();
        let info = inspect_file(&wasm_path, &Backends::default()).unwrap();
        assert_eq!(info.wasm_version, Some(1));
        assert_eq!(
            info.wasm_sections.as_deref(),
            Some(
                &[
                    ("Type".to_string(), 1),
                    ("Import".to_string(), 1),
                    ("Function".to_string(), 1),
                    ("Export".to_string(), 1),
                    ("Code".to_string(), 1),
                    ("Custom".to_string(), 3),
                ][..]
            )
        );
        assert_eq!(
            info.wasm_custom_sections.as_deref(),
            Some(
                &[
                    "name".to_string(),
                    "producers".to_string(),
                    "target_features".to_string(),
                ][..]
            )
        );

        // Malformed cases: wrong version, invalid section ID, overflowing 5-byte LEB128,
        // truncated section payload, custom section name_len > section_size, invalid UTF-8 name.
        assert_eq!(probe_wasm_info(b"\0asm\x02\x00\x00\x00"), None);
        assert_eq!(probe_wasm_info(b"\0asm\x01\x00\x00\x00\x0d\x00"), None);
        assert_eq!(
            probe_wasm_info(b"\0asm\x01\x00\x00\x00\x01\x80\x80\x80\x80\x10"),
            None
        );
        assert_eq!(probe_wasm_info(b"\0asm\x01\x00\x00\x00\x0a\x7f\x00"), None);
        // Custom section declaring section_size=2, name_len=5 (exceeds section_size!).
        assert_eq!(probe_wasm_info(b"\0asm\x01\x00\x00\x00\x00\x02\x05a"), None);
        // Custom section with invalid UTF-8 name bytes.
        assert_eq!(
            probe_wasm_info(b"\0asm\x01\x00\x00\x00\x00\x03\x02\xff\xfe"),
            None
        );
    }

    #[test]
    fn probes_zstd_xz_bzip2_and_parquet_headers_and_rejects_malformed() {
        let dir = TempDir::new("bin_probes");

        // 1. Zstandard: non-single-segment with window descriptor, checksum, no content size.
        // FHD=0x04 (fcs=0, single=0, checksum=1, dict=0), WD=0x58 (exp=11, mant=0 -> 2 MiB).
        let zst1 = probe_zstd_info(&[0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x58]).unwrap();
        assert_eq!(zst1.content_size, None);
        assert_eq!(zst1.window_size, Some(2 * 1024 * 1024));
        assert!(!zst1.single_segment);
        assert!(zst1.checksum);
        assert_eq!(zst1.dict_id, None);

        // Zstandard: single-segment with 2-byte FCS (+256 offset = 300) and 4-byte dict_id.
        // FHD: fcs_flag=1 (0x40) | single_segment (0x20) | checksum=0 | dict_id_flag=3 (0x03) = 0x63.
        let mut zst2_bytes = vec![0x28, 0xb5, 0x2f, 0xfd, 0x63];
        zst2_bytes.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        zst2_bytes.extend_from_slice(&44u16.to_le_bytes()); // 44 + 256 = 300
        let zst2 = probe_zstd_info(&zst2_bytes).unwrap();
        assert_eq!(zst2.content_size, Some(300));
        assert_eq!(zst2.window_size, Some(300));
        assert!(zst2.single_segment);
        assert!(!zst2.checksum);
        assert_eq!(zst2.dict_id, Some(0x1234_5678));

        // Zstandard: 1-byte FCS (single_segment=1, fcs_flag=0) and 8-byte FCS (fcs_flag=3).
        let zst_1b = probe_zstd_info(&[0x28, 0xb5, 0x2f, 0xfd, 0x20, 42]).unwrap();
        assert_eq!(zst_1b.content_size, Some(42));
        let mut zst_8b = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe4]; // fcs=3, single=1, checksum=1
        zst_8b.extend_from_slice(&5_000_000_000u64.to_le_bytes());
        let zst_8b_info = probe_zstd_info(&zst_8b).unwrap();
        assert_eq!(zst_8b_info.content_size, Some(5_000_000_000));
        assert!(zst_8b_info.checksum);

        // Zstandard malformed: reserved bit set (0x08) or truncated FCS.
        assert_eq!(probe_zstd_info(&[0x28, 0xb5, 0x2f, 0xfd, 0x08, 0x58]), None);
        assert_eq!(probe_zstd_info(&[0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x01]), None);

        // 2. XZ: all 4 check types + streaming > 4 KiB file with 8-byte NUL padding + bad footer.
        for (check_id, expected_name) in [
            (0x00u8, "None"),
            (0x01u8, "CRC32"),
            (0x04u8, "CRC64"),
            (0x0au8, "SHA-256"),
        ] {
            let xz_buf = make_xz_fixture(check_id, 2, 0);
            let info = probe_xz_info(&xz_buf).unwrap();
            assert_eq!(info.check_type, expected_name);
            assert!(info.footer_valid);
            assert_eq!(info.padding_bytes, Some(0));
        }

        let big_xz = make_xz_fixture(0x04, 1500, 8); // > 6 KiB + 8 B aligned stream padding
        let big_xz_path = dir.path.join("archive.xz");
        fs::write(&big_xz_path, &big_xz).unwrap();
        let xz_file_info = inspect_file(&big_xz_path, &Backends::default()).unwrap();
        assert_eq!(xz_file_info.xz_check.as_deref(), Some("CRC64"));
        assert_eq!(xz_file_info.xz_footer_valid, Some(true));
        assert_eq!(xz_file_info.xz_padding_bytes, Some(8));

        // Corrupt XZ footer (non-4-byte aligned padding -> footer_valid = false).
        let mut unaligned_xz = make_xz_fixture(0x01, 2, 0);
        unaligned_xz.push(0x00);
        let unaligned_info = probe_xz_info(&unaligned_xz).unwrap();
        assert_eq!(unaligned_info.check_type, "CRC32");
        assert!(!unaligned_info.footer_valid);
        assert_eq!(unaligned_info.padding_bytes, None);

        // Corrupt XZ header CRC32 -> rejected completely (None).
        let mut bad_hdr_xz = make_xz_fixture(0x04, 1, 0);
        bad_hdr_xz[8] ^= 0xff;
        assert_eq!(probe_xz_info(&bad_hdr_xz), None);

        // 3. Bzip2: levels 1..=9 (100 KB..900 KB), data block + empty stream, false positives rejected.
        for lvl in 1u8..=9 {
            let mut b = b"BZh01AY&SYxxxx".to_vec();
            b[3] = b'0' + lvl;
            let info = probe_bzip2_info(&b).unwrap();
            assert_eq!(info.level, lvl);
            assert_eq!(info.block_size_kb, (lvl as u32) * 100);
        }
        let empty_bz2 = b"BZh9\x17\x72\x45\x38\x50\x90\x00\x00\x00\x00";
        assert_eq!(
            probe_bzip2_info(empty_bz2),
            Some(Bzip2Info {
                level: 9,
                block_size_kb: 900,
            })
        );
        assert_eq!(probe_bzip2_info(b"BZh01AY&SYxxxx"), None);
        assert_eq!(probe_bzip2_info(b"BZh9notbzip2!!"), None);
        assert_eq!(probe_bzip2_info(b"BZh9"), None);

        // 4. Parquet: in-memory + large (> 4 KiB) streaming file + invalid/overflowing footer.
        let mut pq = Vec::new();
        pq.extend_from_slice(b"PAR1");
        pq.resize(4 + 6000, 0xaa); // row group payload
        let footer_meta = vec![0x15u8; 48];
        pq.extend_from_slice(&footer_meta);
        pq.extend_from_slice(&(footer_meta.len() as u32).to_le_bytes());
        pq.extend_from_slice(b"PAR1");

        let pq_path = dir.path.join("events.parquet");
        fs::write(&pq_path, &pq).unwrap();
        let pq_info = inspect_file(&pq_path, &Backends::default()).unwrap();
        assert_eq!(pq_info.parquet_footer_bytes, Some(48));

        // Malformed Parquet: missing trailing PAR1, footer_len == 0, footer_len > file_size - 12.
        let mut bad_pq_tail = pq.clone();
        *bad_pq_tail.last_mut().unwrap() = b'2';
        assert_eq!(probe_parquet_info(&bad_pq_tail), None);
        assert_eq!(probe_parquet_info(b"PAR1\x00\x00\x00\x00PAR1"), None);
        assert_eq!(probe_parquet_info(b"PAR1\x01\x00\x00\x00PAR1"), None);
        assert_eq!(probe_parquet_info(b"PAR1abcd\x99\x00\x00\x00PAR1"), None);
    }
}
