#![forbid(unsafe_code)]

//! Zero-dependency file format detection, structured data conversion,
//! file conversion, and size-budget shrinking library backing the `convto` CLI.
//!
//! # Examples
//!
//! Parse format extensions (including aliases and compound tar extensions):
//!
//! ```
//! use convto::format::Format;
//!
//! assert_eq!(Format::parse("JPEG"), Some(Format::Jpg));
//! assert_eq!(Format::parse("tar.zst"), Some(Format::TarZst));
//! assert_eq!(Format::parse("tgz"), Some(Format::TarGz));
//! ```
//!
//! Convert structured data with zero external dependencies:
//!
//! ```
//! use convto::data::{convert_data, parse_json};
//! use convto::format::Format;
//!
//! let yaml = convert_data(r#"{"name":"convto","ok":true}"#, Format::Json, Format::Yaml).unwrap();
//! let json = convert_data(&yaml, Format::Yaml, Format::Json).unwrap();
//! assert_eq!(
//!     parse_json(&json).unwrap(),
//!     parse_json(r#"{"name":"convto","ok":true}"#).unwrap()
//! );
//! ```
//!
//! Parse human-readable target byte sizes for shrinking:
//!
//! ```
//! use convto::shrink::parse_size_bytes;
//!
//! assert_eq!(parse_size_bytes("10MB").unwrap(), 10_000_000);
//! assert_eq!(parse_size_bytes("2.5MiB").unwrap(), 2_621_440);
//! ```

pub mod batch;
pub mod completions;
pub mod convert;
pub mod data;
pub mod desktop;
pub mod detect;
pub mod diff;
pub mod flatten;
pub mod fmt_cmd;
pub mod format;
pub mod gui;
pub mod info;
pub mod manpage;
pub mod merge;
pub mod patch;
pub mod query;
pub mod redact;
pub mod schema;
pub mod shrink;
pub mod stats;
pub mod validate;
pub mod walk;
