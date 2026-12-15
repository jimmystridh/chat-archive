# Chat Archive

A permanent, plain-folder archive of your conversations with Claude.ai and ChatGPT, meant to sync through a personal cloud drive. See [docs/FORMAT.md](docs/FORMAT.md) for the layout, [CONTEXT.md](CONTEXT.md) for the vocabulary, [docs/history.md](docs/history.md) for where the data came from and what's planned, and [AGENTS.md](AGENTS.md) for working on the code.

```sh
cargo build --release
export CHAT_ARCHIVE="$HOME/Documents/Chat Archive"          # or a folder in a personal cloud drive
target/release/ca import ~/Downloads/claude-export     # a folder of zips + manifest, a zip, or conversations.json
target/release/ca stats
target/release/ca render                               # regenerate every conversation.md
```

Importing is idempotent: the same Conversation is updated in place, never duplicated, and an older Export never overwrites newer data. Newer ChatGPT exports (numbered `conversations-NNN.json` files and `.dat` attachments) are read as well.

## Command line

Every command takes `--format json` (`-f json`) for scripts and agents. Conversations are named by the short id that starts each line of `ca list`, `ca search` and `ca themes` (or by full id or folder), and commands taking several accept `-` to read them from stdin.

```sh
ca list --source chatgpt --since 2025-01-01 --label work --starred   # most recently active first
ca show 9f2c41ab [--user-only]          # the Readable copy, or the user's messages
ca search vlan switch [--exact|--meaning] [--since …]
ca star 9f2c41ab   /  ca label trips 9f2c41ab   /  ca list --title gotland | ca label gotland -
ca stats --by month
ca semantic on                          # local embeddings; needed for the next two
ca similar 9f2c41ab
ca themes [--count 30] [--since 2026-01-01]   # groups Conversations by meaning
ca corpus --out /tmp/corpus --user-only        # batches sized for one agent each, plus index.json
```

`ca themes` and `ca corpus` exist for analysing a whole history with an agent: map it with themes, then hand corpus batches to one reader each. The agent skill in [skills/chat-archive](skills/chat-archive/SKILL.md) describes the workflow; link it into `~/.claude/skills` (or `~/.agents/skills`) to use it.

## Desktop app

`chat-archive-desktop` browses the Archive: a list grouped by date with Stars and Labels, the Conversation with its images inline, and ⌘K search by words (and by meaning, once semantic search is turned on in Settings). It never changes a Conversation, only its Star and Labels. See [docs/desktop-spec.md](docs/desktop-spec.md).

```sh
cargo run --release -p chat-archive-gui                 # opens $CHAT_ARCHIVE, or asks for the folder
cargo run --release -p chat-archive-gui -- --demo       # a generated demo Archive instead of yours
crates/chat-archive-gui/bundle.sh                       # builds "Chat Archive.app" (macOS)
```

The folder you choose is remembered in `~/.config/chat-archive/config.json`. Golden screenshots of the demo live in `crates/chat-archive-gui/tests/golden`; `RUNE_BLESS=1 cargo test -p chat-archive-gui --test goldens` rewrites them.
