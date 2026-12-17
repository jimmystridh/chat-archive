# Chat Archive

Keep every conversation you've had with **Claude.ai**, **ChatGPT** and **Gemini** in one permanent, plain-folder archive that you own. Browse, search and analyse it with a native macOS app, a command-line tool, or your coding agent.

![Chat Archive showing a Claude conversation with thinking and a tool call. The sidebar lists starred and labelled conversations from Claude, ChatGPT and Gemini, with a filter for each](crates/chat-archive-gui/tests/golden/claude-light.png)

<p>
  <img src="crates/chat-archive-gui/tests/golden/chatgpt-light.png" width="49%" alt="A ChatGPT conversation with a generated image shown inline">
  <img src="crates/chat-archive-gui/tests/golden/gemini-dark.png" width="49%" alt="A Gemini conversation in the dark theme, with a table and an attached PDF">
</p>

The screenshots show the generated demo archive (`--demo`), not real conversations.

## Why

These services let you export your data, but an export is a zip that's out of date the moment you download it, in a format neither service reads back. Chat Archive turns exports into something that lasts:

- **Plain folders, readable without this app.** There's one folder per conversation. It holds the service's raw JSON, unchanged, beside a Markdown copy you can open anywhere. No database stands between you and your data.
- **Import as often as you like.**
  - Conversations are matched by id. A newer export updates them in place, so nothing is duplicated.
  - An older export never overwrites newer data.
  - Conversations you deleted at the source stay in the archive.
  - The original exports are kept under `_exports/`, so a better importer can re-read them later.
- **Safe to sync.** The archive can live in a cloud-drive folder. Search indexes are kept outside it, on each computer.
- **Private by default.** Everything runs locally. The only network access is an optional, one-time model download for semantic search.

## Features

- **Imports**:
  - Claude.ai exports: conversations, projects, memories and design chats.
  - ChatGPT exports, including the newer layout with numbered `conversations-NNN.json` files and `.dat` attachments.
  - Gemini's Google Takeout. Its activity page is grouped into chats, with uploads, generated images and Canvases. Google deletes old Gemini activity, so imports add to what the archive has rather than replace it.
  - Images and attachments are kept and shown inline.
- **Desktop app** (macOS):
  - a sidebar grouped by date, with Stars, Labels and a Claude/ChatGPT/Gemini filter;
  - each conversation with its attachments, noting replies on other branches;
  - ⌘K search, ⌘F find in conversation, and light and dark themes.
- **Search** by words (SQLite FTS5) and, once you turn it on, by meaning, using a small multilingual model that runs on your machine. Searching for *bread* finds a conversation about *sourdough*, even across languages.
- **Stars and Labels**, stored in the archive itself, so they sync with it.
- **`ca`, the command line**: list, show, search, star, label, find similar conversations, and export JSON for scripts.
- **History analysis with an agent**:
  - `ca themes` groups your conversations by meaning.
  - `ca corpus` splits them into batches sized for one agent each.
  - An included agent skill walks Claude Code (or any agent that reads skills) through finding themes, recurring ideas and unfinished projects in your history.

## Install

You need a recent stable Rust toolchain. The desktop app is macOS-only; `ca` also builds on Linux. Semantic search works on macOS (Apple silicon) and on glibc Linux (x86-64 and arm64).

```sh
git clone https://github.com/jimmystridh/chat-archive && cd chat-archive
cargo install --path crates/chat-archive-cli          # installs `ca`
crates/chat-archive-gui/bundle.sh                     # builds target/release/bundle/Chat Archive.app
cp -R "target/release/bundle/Chat Archive.app" /Applications/
```

## Quick start

1. **Request your exports.**
   - Claude.ai: *Settings → Privacy → Export data*. You get an email with download links. Download every part into one folder.
   - ChatGPT: *Settings → Data controls → Export data*. You get an email with a zip.
   - Gemini: [Google Takeout](https://takeout.google.com/), with only *My Activity* selected and, under its options, only *Gemini Apps*, in HTML format. You get an email with one or more zips.
2. **Choose a folder for the archive** and import:

   ```sh
   export CHAT_ARCHIVE="$HOME/Documents/Chat Archive"   # or a folder in your cloud drive
   ca import ~/Downloads/claude-export                   # a folder of zips, a zip, or conversations.json
   ca import ~/Downloads/chatgpt-export.zip
   ca import ~/Downloads/takeout-20260301T120000Z-1-001.zip
   ca stats
   ```

3. **Open the app** and pick the same folder, or let it read `$CHAT_ARCHIVE`. To try it on generated data first, run `cargo run -p chat-archive-gui -- --demo`.

Import new exports whenever you like; only what changed is written.

## The archive

```
Chat Archive/
  archive.json             {"format": 1}
  stars.json  labels.json
  claude/
    conversations/2025/03/2025-03-14 Plan a weekend in Lisbon · 9f2c41ab/
      conversation.json    the service's raw data, unchanged
      conversation.md      a readable copy, regenerated by `ca render`
      meta.json            ids, dates, account, and which export it came from
    design-chats/  projects/  memories/
  chatgpt/  gemini/
    conversations/…        the same, plus files/ with images and attachments
  _exports/                every original export, kept as it arrived
```

The full specification is in [docs/FORMAT.md](docs/FORMAT.md).

## Command line

- **Output:** every command takes `--format json` (`-f json`), for scripts and agents.
- **Naming conversations:** use the short id at the start of each line of `ca list`, `ca search` and `ca themes`, or a full id or folder.
- **Several at once:** commands that take several conversations accept `-` to read them from stdin.

```sh
ca list --source chatgpt --since 2025-01-01 --label work --starred   # most recently active first
ca show 9f2c41ab [--user-only]                # the readable copy, or only your messages
ca search sourdough starter [--exact|--meaning] [--since …]
ca star 9f2c41ab
ca label trips 9f2c41ab
ca list --title lisbon | ca label trips -     # label everything a listing finds
ca stats --by month
ca semantic on                                # download the local model; needed for the next two
ca similar 9f2c41ab
ca themes [--count 30] [--since 2026-01-01]   # group conversations by meaning
ca corpus --out /tmp/corpus --user-only       # batches sized for one agent each, plus index.json
```

`ca` finds the archive through `--archive`, then `$CHAT_ARCHIVE`, then the folder chosen in the desktop app.

## Using it with an agent

[`skills/chat-archive`](skills/chat-archive/SKILL.md) teaches an agent to find, read, tag and analyse your conversations with `ca`. That includes a map-then-read workflow for questions about your whole history, such as "what have I been thinking about this year?". Link it into `~/.claude/skills` (or `~/.agents/skills`):

```sh
ln -s "$PWD/skills/chat-archive" ~/.claude/skills/chat-archive
```

## Privacy

Your conversations never leave your machine through this software.

- **The one download:** semantic search fetches a ~135 MB embedding model once, and only after you turn it on. The model is `multilingual-e5-small`, pinned to one revision and checked by SHA-256.
- **Undoing it:** turning semantic search off deletes the model and its index.
- **Where things live:** indexes in `~/.local/share/chat-archive/`, settings in `~/.config/chat-archive/`.

## Development

```sh
cargo test --all                                             # unit, CLI end-to-end and screenshot tests
cargo clippy --all-targets --all-features -- -D warnings
RUNE_BLESS=1 cargo test -p chat-archive-gui --test goldens   # update the golden screenshots
```

Start with [AGENTS.md](AGENTS.md). From there:

- terms are defined in [CONTEXT.md](CONTEXT.md);
- decisions are in [docs/adr/](docs/adr/);
- the app's behaviour is in [docs/desktop-spec.md](docs/desktop-spec.md);
- background and plans are in [docs/history.md](docs/history.md).

The desktop app is built with [Rune](https://github.com/anomalyco/rune). It shares its design with [agent-history](https://github.com/jimmystridh/agent-history), a browser for coding-agent sessions.

## License

[MIT](LICENSE)
