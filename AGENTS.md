# AGENTS.md

Guidance for AI agents (and people) working on `chat-archive`: a permanent, plain-folder archive of the user's Claude.ai, ChatGPT and Gemini web conversations, with the `ca` CLI and the `Chat Archive.app` desktop browser.

Read these first:

| File | What it holds |
|---|---|
| [`CONTEXT.md`](CONTEXT.md) | The glossary (Archive, Source, Conversation, Export, Import, Readable copy, Star, Label…). |
| [`docs/history.md`](docs/history.md) | Where the data came from, what the user decided and why, and the plan going forward. |
| [`docs/FORMAT.md`](docs/FORMAT.md) | The Archive's folder format (version 1). The format is the product: change it only with a new version. |
| [`docs/desktop-spec.md`](docs/desktop-spec.md) | The desktop app's behaviour. |
| [`docs/adr/`](docs/adr/) | Why it's a separate repo, why plain folders, why local semantic search. |
| [`skills/chat-archive/`](skills/chat-archive/SKILL.md) | How an agent should use `ca`, including the whole-history analysis workflow. |

This repo was started from a copy of agent-history's desktop app (branch `feat/desktop-session-browser`), and keeps its look and concepts. Improvements to shared ideas (Stars, Labels, search, the Rune UI) may be worth porting in either direction, but the code is deliberately not shared yet (ADR 0001).

## Layout

```
crates/chat-archive-lib/src/
  archive.rs      Opening an Archive; its local data dir (~/.local/share/chat-archive/<hash of path>/)
  export.rs       Reading an Export: zips, folders, manifests, old and new ChatGPT layouts, Google Takeout
  claude.rs chatgpt.rs gemini.rs   Source formats → Thread (messages, branches, attachments)
  import.rs       Idempotent import: match by id, newer wins, keep originals in _exports/
  files.rs        Attachments: ChatGPT's by asset id (.dat assets named from the export or by sniffing), Gemini's by file name
  naming.rs meta.rs markdown.rs thread.rs   Folder names, meta.json, the Readable copy
  search.rs       FTS5 word index, kept outside the Archive
  semantic/       Opt-in local embeddings, hybrid ranking, themes (k-means over conversation vectors)
  stars.rs labels.rs json_store.rs   Stars and Labels, stored inside the Archive
crates/chat-archive-cli/src/
  main.rs         `ca`: import, list, show, search, similar, themes, corpus, star/label, stats, render, semantic
  select.rs       Filters and resolving short ids / folders / `-` from stdin
  corpus.rs       Batches of conversations sized for one agent each
  output.rs       Text and JSON output
crates/chat-archive-gui/src/     the Rune app (state, workers, catalog, view/, scenes for goldens, demo.rs)
skills/chat-archive/             the agent skill, symlinked into ~/.claude/skills and ~/.agents/skills
```

## Commands

```bash
cargo build
cargo test --all                                   # includes CLI end-to-end tests and the goldens (macOS)
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all
RUNE_BLESS=1 cargo test -p chat-archive-gui --test goldens   # re-bless screenshots, then look at them

cargo run -p chat-archive-gui -- --demo            # the app on a generated demo Archive
crates/chat-archive-gui/bundle.sh                  # → target/release/bundle/Chat Archive.app
ditto "target/release/bundle/Chat Archive.app" "/Applications/Chat Archive.app"
install -m 755 target/release/ca ~/.local/bin/ca
```

`ca` finds the Archive through `--archive`, then `$CHAT_ARCHIVE`, then the folder chosen in the desktop app (`~/.config/chat-archive/config.json`). The user's real Archive is `~/Documents/Chat Archive`.

Before every commit, all three must be clean: fmt, clippy with `-D warnings`, and the full test suite. Use a debug build for `--snap` screenshots; release builds of Rune ignore the snapshot flags.

## Rules that matter here

- **The Archive is the user's private data.**
  - Read it and change it only through `ca` or the library.
  - Never send its content to an outside service.
  - Keep it in the user's personal locations only.
  - Chats from a work account carry the Label `work`.
- **The folder is the source of truth** (ADR 0002). Indexes live in `~/.local/share/chat-archive/<hash>/`, never in the Archive, because the Archive is meant to sync through a cloud drive and SQLite files get corrupted by syncing.
- **Imports must be idempotent and never lose data:**
  - match by id;
  - a newer export updates in place;
  - when timestamps tie, the later export wins whatever the import order;
  - Conversations deleted at the Source stay;
  - original exports are kept unchanged under `_exports/<source>/<date>/`.
- **Tests never touch the real Archive.** They use temp dirs and `--demo`.
- **Exported files are untrusted input.** Extract them into a fresh directory, and read them with `python3 -I` when inspecting them by hand.

## Code style and git

- Rust 2021; the library has its own `Error`, the binaries use `anyhow`. Self-documenting names over comments. Tests sit in each file's `tests` module; the CLI tests run the built `ca` with `CHAT_ARCHIVE` and `HOME` pointed at temp dirs.
- Conventional commits (subject of 50 characters or fewer, imperative). Commit only when the user asks.
- `main` tracks `github.com/jimmystridh/chat-archive`, a **private** repo. Push only when the user asks, and check diffs for personal data first: no real conversation ids, titles or content in examples, tests or docs (use the demo data).
