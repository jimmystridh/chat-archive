//! A plain-folder archive of AI chat conversations (see docs/FORMAT.md).

mod archive;
mod chatgpt;
mod claude;
mod error;
mod export;
mod files;
mod fsutil;
mod gemini;
mod import;
mod json_store;
mod labels;
mod markdown;
mod meta;
mod naming;
mod search;
#[cfg(feature = "semantic")]
pub mod semantic;
mod stars;
mod thread;

pub use archive::{Archive, Outcome, Stored};
pub use error::{Error, Result};
pub use import::{Counts, ImportReport, import, load_thread, rerender};
pub use labels::{Label, LabelBook, LabelColor, Labels, label_name};
pub use meta::{Kind, Meta, Source};
pub use naming::short_id;
pub use search::{FoundBy, IndexProgress, SearchHit, SearchIndex, SyncStats};
#[cfg(feature = "semantic")]
pub use semantic::{
    DownloadProgress, Installed, Meaning, SearchMode, SemanticEvent, SemanticHit, SemanticIndex,
    SemanticRequest, SemanticSearch, SemanticStats, SemanticStatus, SemanticWorker,
};
pub use stars::Stars;
pub use thread::{Message, Part, Role, Thread, ToolUse};
