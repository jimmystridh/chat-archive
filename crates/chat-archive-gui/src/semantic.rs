//! Semantic search in the desktop app: the offer on first start, its
//! Settings section, and "Find similar conversations". Without the
//! `semantic` feature the app says it isn't available in this build.

use chat_archive_lib::SearchHit;
use rune::TextEdit;
use serde_json::{Map, Value, json};

use crate::catalog::ConversationKey;
use crate::state::{App, Palette, PaletteHit};
use crate::workers::SearchRequest;

/// Desktop setting: the first-start offer was answered or dismissed.
pub const PROMPT_DISMISSED: &str = "semantic_prompt_dismissed";

#[derive(Debug, Clone, PartialEq)]
pub enum SemanticView {
    /// This build can't run the model.
    Unavailable,
    Off,
    Downloading {
        done: u64,
        total: u64,
    },
    /// On; new and changed Conversations are being embedded. A `total` of 0
    /// means it is still checking which.
    Embedding {
        done: usize,
        total: usize,
    },
    Ready {
        conversations: usize,
    },
    Failed(String),
}

impl SemanticView {
    #[cfg(semantic)]
    pub fn initial(search: &chat_archive_lib::semantic::SemanticSearch) -> Self {
        if search.is_on() {
            Self::Embedding { done: 0, total: 0 }
        } else {
            Self::Off
        }
    }

    /// Whether searches use meaning, at least for what is embedded so far.
    pub fn is_on(&self) -> bool {
        matches!(self, Self::Embedding { .. } | Self::Ready { .. })
    }

    /// One line for Settings and the search palette.
    pub fn describe(&self) -> String {
        match self {
            Self::Unavailable => "Not available in this build".into(),
            Self::Off => format!(
                "Off · the model is a {} download",
                megabytes(download_bytes())
            ),
            Self::Downloading { done, total } => format!(
                "Downloading the model: {} of {}",
                megabytes(*done),
                megabytes(*total)
            ),
            Self::Embedding { total: 0, .. } => "On · checking for new conversations".into(),
            Self::Embedding { done, total } => {
                format!("On · embedding conversations: {done} of {total}")
            }
            Self::Ready { conversations } => {
                format!("On · {conversations} conversations embedded")
            }
            Self::Failed(error) => format!("Failed: {error}"),
        }
    }

    /// How far a download or embedding run has come, from 0 to 1.
    pub fn progress(&self) -> Option<f32> {
        match self {
            Self::Downloading { done, total } if *total > 0 => Some(*done as f32 / *total as f32),
            Self::Embedding { done, total } if *total > 0 => Some(*done as f32 / *total as f32),
            _ => None,
        }
    }
}

pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

/// Bytes the model download takes.
pub fn download_bytes() -> u64 {
    #[cfg(semantic)]
    return chat_archive_lib::semantic::SemanticSearch::download_bytes();
    #[cfg(not(semantic))]
    0
}

impl App {
    #[cfg(semantic)]
    pub fn apply_semantic_event(
        &mut self,
        event: chat_archive_lib::semantic::SemanticEvent,
    ) -> bool {
        use chat_archive_lib::semantic::SemanticEvent;
        self.semantic = match event {
            SemanticEvent::Downloading(progress) => SemanticView::Downloading {
                done: progress.done,
                total: progress.total,
            },
            SemanticEvent::Embedding(progress) => SemanticView::Embedding {
                done: progress.done,
                total: progress.total,
            },
            SemanticEvent::Ready(stats) => {
                if std::mem::take(&mut self.semantic_announce) {
                    self.toast(
                        "Semantic search is on",
                        Some(format!(
                            "{} conversations embedded. Search now also finds conversations \
                             by meaning.",
                            stats.conversations
                        )),
                        false,
                    );
                }
                SemanticView::Ready {
                    conversations: stats.conversations,
                }
            }
            SemanticEvent::Off => {
                if std::mem::take(&mut self.semantic_announce) {
                    self.toast(
                        "Semantic search is off",
                        Some("The model and its index are deleted.".into()),
                        false,
                    );
                }
                SemanticView::Off
            }
            SemanticEvent::Failed(error) => {
                self.semantic_announce = false;
                self.toast("Semantic search failed", Some(error.clone()), true);
                SemanticView::Failed(error)
            }
        };
        true
    }

    /// Downloads the model and embeds every Conversation in the background.
    pub fn turn_on_semantic(&mut self) {
        self.dismiss_semantic_prompt();
        #[cfg(semantic)]
        {
            self.semantic = SemanticView::Downloading {
                done: 0,
                total: download_bytes(),
            };
            self.semantic_announce = true;
            self.workers
                .semantic(chat_archive_lib::semantic::SemanticRequest::TurnOn);
        }
    }

    /// Hides the first-start offer for good; Settings still has the switch.
    pub fn dismiss_semantic_prompt(&mut self) {
        self.semantic_prompt = false;
        let result = self.settings.update_section(
            crate::state::SETTINGS_SECTION,
            |section: &mut Map<String, Value>| {
                section.insert(PROMPT_DISMISSED.into(), json!(true));
            },
        );
        if let Err(error) = result {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    /// The first click asks for confirmation; the second deletes the model
    /// and index. A download in progress is cancelled at once.
    pub fn remove_semantic(&mut self) {
        let downloading = matches!(self.semantic, SemanticView::Downloading { .. });
        if !downloading && !self.semantic_confirm_remove {
            self.semantic_confirm_remove = true;
            return;
        }
        self.semantic_confirm_remove = false;
        self.semantic_announce = !downloading;
        #[cfg(semantic)]
        self.workers
            .semantic(chat_archive_lib::semantic::SemanticRequest::TurnOff);
    }

    pub fn rebuild_semantic(&mut self) {
        self.semantic_confirm_remove = false;
        self.semantic = SemanticView::Embedding { done: 0, total: 0 };
        #[cfg(semantic)]
        self.workers
            .semantic(chat_archive_lib::semantic::SemanticRequest::Rebuild);
    }

    /// The model and index on disk, while on.
    pub fn semantic_disk_bytes(&self) -> u64 {
        #[cfg(semantic)]
        return self
            .semantic_search
            .as_ref()
            .map_or(0, |search| search.disk_bytes());
        #[cfg(not(semantic))]
        0
    }

    /// Opens the search palette listing the Conversations closest in
    /// meaning to `key`.
    pub fn find_similar(&mut self, key: &ConversationKey) {
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.palette = Some(Palette {
            edit,
            hits: Vec::new(),
            selected: 0,
            suggestions: Vec::new(),
            answered: String::new(),
            similar_to: Some(key.clone()),
        });
        self.workers.search(SearchRequest {
            query: String::new(),
            similar_to: Some(key.clone()),
        });
    }

    pub fn apply_similar_results(&mut self, key: ConversationKey, hits: Vec<SearchHit>) -> bool {
        let Some(palette) = &self.palette else {
            return false;
        };
        if palette.similar_to.as_ref() != Some(&key) {
            return false;
        }
        let hits: Vec<PaletteHit> = hits
            .into_iter()
            .filter_map(|hit| {
                let entry = self.catalog.find_id(hit.source, &hit.id)?;
                (entry.key() != key).then(|| PaletteHit {
                    key: entry.key(),
                    snippet: Some((hit.snippet, Vec::new())),
                    by_meaning: true,
                })
            })
            .collect();
        let palette = self.palette.as_mut().expect("checked above");
        palette.hits = hits;
        palette.selected = 0;
        palette.answered = String::new();
        true
    }
}
