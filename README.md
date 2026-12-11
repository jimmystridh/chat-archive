# Chat Archive

A permanent, plain-folder archive of your conversations with Claude.ai and ChatGPT, meant to live in Google Drive. See [docs/FORMAT.md](docs/FORMAT.md) for the layout and [CONTEXT.md](CONTEXT.md) for the vocabulary.

```sh
cargo build --release
export CHAT_ARCHIVE="$HOME/Library/CloudStorage/GoogleDrive-<account>/My Drive/Chat Archive"
target/release/ca import ~/Downloads/claude-export     # a folder of zips + manifest, a zip, or conversations.json
target/release/ca stats
target/release/ca render                               # regenerate every conversation.md
```

Importing is idempotent: the same Conversation is updated in place, never duplicated, and an older Export never overwrites newer data.

## Desktop app

`chat-archive-desktop` browses the Archive: a list grouped by date with Stars and Labels, the Conversation with its images inline, and ⌘K search by words (and by meaning, once semantic search is turned on in Settings). It never changes a Conversation, only its Star and Labels. See [docs/desktop-spec.md](docs/desktop-spec.md).

```sh
cargo run --release -p chat-archive-gui                 # opens $CHAT_ARCHIVE, or asks for the folder
cargo run --release -p chat-archive-gui -- --demo       # a generated demo Archive instead of yours
crates/chat-archive-gui/bundle.sh                       # builds "Chat Archive.app" (macOS)
```

The folder you choose is remembered in `~/.config/chat-archive/config.json`. Golden screenshots of the demo live in `crates/chat-archive-gui/tests/golden`; `RUNE_BLESS=1 cargo test -p chat-archive-gui --test goldens` rewrites them.
