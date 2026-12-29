//! DetForge part engine (PC.1): provider trait, safe curl network layer, local part
//! library, official KiCad library provider, symbol/footprint consistency check.
//!
//! Nothing is invented: data the source does not carry stays empty and is reported as
//! "kaynakta yok". Network access is explicit (search/preview/install calls), https-only,
//! limited to a fixed host list; the local library works offline.

pub mod check;
pub mod consent;
pub mod doc_body;
pub mod easyeda;
pub mod easyeda_conv;
pub mod error;
pub mod graphics;
pub mod jlcsearch;
pub mod keyed;
pub mod kicad;
pub mod local;
pub mod manual;
pub mod net;
pub mod provider;
pub mod sample;
pub mod schema_hint;
pub mod sexpr;
pub mod symbol;

pub use error::{PartsError, Result};
pub use provider::{
    analyze, preview_json, Analysis, ComponentProvider, FetchedPart, Kind, SearchHit,
    SearchOutcome, SearchQuery, NOT_IN_SOURCE,
};
