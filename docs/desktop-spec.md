# Desktop app spec

`chat-archive-desktop` browses an Archive. It starts from agent-history's desktop app (Rune, the OpenCode theme, rune-kit) and keeps its look, layout and behaviour wherever the domain allows (ADR 0001). Everything here reads the Archive; the only things the app writes are Stars and Labels (`stars.json`, `labels.json` in the Archive) and its own settings.

## Window

```
┌──────────────┬──────────────────────────────────────────────┐
│ ⌘K Search    │  Title                            ★  ⋯       │
│ All·Claude·  │  Claude.ai · 2025-03-14 · 12 messages · #work │
│   ChatGPT    ├──────────────────────────────────────────────┤
│ Sort: Updated│                                              │
│ ★ Starred    │   Thread, centered, ~760 px max width        │
│ Today        │                                              │
│  Gotland…    │                                              │
│ This month   │                                              │
│ 2024         │                                              │
│ Labels       │                                              │
│  ● work 756  │                                              │
│ Settings     │                                              │
└──────────────┴──────────────────────────────────────────────┘
```

### Sidebar
- **Source filter**: All · Claude · ChatGPT · Gemini (segmented control, remembered).
- **List**: one row per Conversation and design chat: title, source glyph, relative time, up to three label dots, filled star when starred. Grouped by date: Today, Yesterday, This week, This month, then each earlier month of this year, then each year. **Sort by Updated / Created** (remembered) changes order, grouping and the row times.
- **Starred** section on top when any shown Conversation is starred.
- **Hover actions** on a row: star toggle (replaces the time, no reflow).
- **Labels** section at the bottom with counts; clicking filters (Any of / All of, chips under the sort line, Clear), exactly as in agent-history.
- **Settings** entry at the bottom.
- Keyboard: ↑/↓ and j/k move the selection; Enter opens.

### Conversation view
- **Header**: title, Source badge, started date, last activity, message count, label chips, star toggle, `⋯` menu.
- **Thread** (from `chat_archive_lib::load_thread`): one block per Message with "You" / "Claude" / "ChatGPT" / "Gemini" and time; Markdown text; **Thinking**, **tool calls** (name; input and output inside) and **attachments** fold away, collapsed by default; **images** shown inline from the Conversation's folder (`files/…`), with the DALL·E prompt as caption, or a muted "image not saved" line. A note at the top when edited or regenerated Messages on other Branches are hidden. The Source's summary, when present, as a muted quote at the top.
- **Footer**: model name(s) when known.
- `⋯` menu (and right-click on a row): Star / Remove star, Labels…, Open in Claude.ai / ChatGPT / Gemini (`https://claude.ai/chat/<id>`, `https://chatgpt.com/c/<id>`, `https://gemini.google.com/app/<id>`; may no longer exist there; a Gemini Canvas opens Gemini itself), Open readable copy (`conversation.md`), Reveal in Finder, Copy id, Find similar conversations (when semantic search is on).

### Search
- **⌘K palette**: word search (FTS5) merged with meaning search when semantic search is on; hits show title, source, date and a highlighted snippet; meaning-only hits get a "Similar" tag; a quoted query means words only; `label:` narrows by Label, as in agent-history.
- **⌘F**: find in the open Conversation.

### Settings (⌘,)
- **Archive folder** (shows the path; "Choose…" to change, remembered).
- **Theme**: System / Light / Dark.
- **Labels**: rename, recolour, delete (as agent-history).
- **Semantic search**: as agent-history: off until turned on (135 MB download), offer card on first start, progress, Rebuild, Remove.
- **Search index**: status and Rebuild.

### Behaviour
- The Archive is watched; new or changed Conversations (an import in a terminal, Drive syncing from another computer) appear without a restart, without flicker, idle-gated re-sorting as in agent-history.
- `--demo` opens a generated demo Archive (Claude, ChatGPT and Gemini conversations in Swedish and English, images, a hidden branch, tool calls, a Gemini Canvas, Labels, Stars) at a fixed clock, for screenshots and goldens.
- Golden screenshots (light and dark) for: empty archive, list, a Claude conversation with tools and thinking, a ChatGPT conversation with images, a Gemini conversation with a table and an attached file, ⌘K search, the actions menu, Settings, the label filter.

### Not in v1
Importing from the app (use `ca import`), editing or deleting Conversations, live sync from the browser (later: a browser extension).
