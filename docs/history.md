# How the chat archive got here

Background for anyone picking this up later: where the data came from, what the user decided along the way, and what is planned. The format is in [`FORMAT.md`](FORMAT.md) and decisions are in [`adr/`](adr/). This file connects them.

## Origin (10 December 2026)

The user's web-chat history was scattered across several sources:

- **An older hand-kept archive** of ChatGPT conversations as JSON, with images, maintained with ad-hoc scripts.
- **Old exports** from ChatGPT and Claude.
- **A fresh Claude export**: a manifest of download links (conversations, projects, memories, design chats, metadata) that expire after a few days. Command-line downloads are blocked by Cloudflare's browser check, so the parts have to be fetched through a browser.
- **Strays** that no importer reads (an old Poe chat, a chat saved as a PDF), kept aside.

The user wanted "something like that [old archive] going forward. Like a clear directory structure with the chats in", eventually in a cloud drive, kept current by a browser extension, and possibly holding coding-agent sessions too.

When asked whether it belonged inside agent-history, they said "maybe this should be a separate thing altogether". So it became its own repo, reusing agent-history's UI: "I love the design of this app so we'll start from the same ui and concepts, like labels and starred as well, and searching using freetext AND semantic" (ADR 0001).

## Decisions

- **Plain folders, one per Conversation, raw Source JSON kept unchanged**, with a regenerated Markdown copy beside it. Readable without the app for decades and safe to sync (ADR 0002).
- **Re-import instead of clean up**: imports match by id, so the old duplicate-cleaning scripts aren't needed. A bug found during the first import (a thinner old export overwriting richer data when timestamps tied, 1,118 conversations) was fixed: on a tie, the later export wins regardless of import order.
- **Work chats**: some exports came from a work account. Decision: "import work but label it work". Every Conversation records its account, and those carry the `work` Label.
- **Location**: the Archive lives in `~/Documents/Chat Archive` for now, in personal locations only. **A personal cloud destination is still open**: a personal Google Drive (recommended, and what the extension plan assumes) or iCloud Drive.
- **Semantic search** reuses agent-history's local model, opt-in and local only (ADR 0003).
- **CLI and agent use** (14 December): "do we have clis for accessing this archive?" led to `ca list/show/star/label/similar/themes/corpus` with JSON output and short ids, and the `chat-archive` skill. The user's goal: "have my agent go through all my chat history and find themes, or ideas, or just analyze". That's the `themes` → `corpus` → one-reader-per-batch workflow in `skills/chat-archive/references/analysis.md`.

- **Gemini** (17 December): "add support for gemini export", from a Google Takeout of *My Activity → Gemini Apps*.
  - Takeout has no conversation data, only an HTML activity log. Entries are grouped by the chat link each one carries; Canvases carry none, so each is its own Conversation.
  - Google deletes old Gemini activity, so re-imports join entries instead of replacing the Conversation.
  - Takeout does not say which entry made a generated image unless that entry also uploaded a file. In the first Takeout, about 300 generated images could not be placed. They stay in the kept zip, and the Readable copy notes them.

## Imports so far

| Source | What | Notes |
|---|---|---|
| Claude.ai | 3,245 conversations, 7 design chats (2023-07 – 2026-08), projects, memories | Several exports; some labelled `work` |
| ChatGPT | 6,001 conversations (2022-12 – 2026-12-10) | The old archive, the 2023 export, and a fresh export on 14 December |
| Gemini | 524 conversations, 30 of them Canvases (2025-08 – 2026-12-09) | A Google Takeout from 10 December, imported on 17 December, unlabelled; the zip is kept whole in `_exports/gemini/2026-12-10/` |

**The 14 December ChatGPT export uses a newer layout**: `conversations-000.json` … `-038.json`, attachments as `<asset id>.dat`, and `conversation_asset_file_names.json` mapping them to names.
- Attachments without a name get their extension sniffed from the file's contents.
- About 850 referenced images aren't in ChatGPT's export at all; they show as missing.
- The export also holds group chats, Codex cloud tasks, a list of library files, shared links and memory summaries. These aren't imported, but the zip is kept whole in `_exports/chatgpt/2026-12-10/`.

The old archive folder, its scripts and the old exports were removed after checking that the Archive holds identical copies. The downloaded ChatGPT zip duplicates the copy in `_exports` and can be deleted.

## Installed

- `/Applications/Chat Archive.app` and `~/.local/bin/ca`, both built at `5367157` (Gemini support).
- The skill is linked into `~/.claude/skills/chat-archive` and `~/.agents/skills/chat-archive`.

## Plan going forward

In the order proposed to the user:

1. **Cloud copy**: move the Archive to the chosen personal drive (mirror mode, not streaming, so indexing doesn't wait on online-only files).
2. **Browser extension for continuous sync** (Chrome):
   - It runs in the logged-in claude.ai and chatgpt.com tabs, checks the chat list every few minutes, and fetches only chats that changed, through the endpoints the web apps themselves use.
   - It hands them to a native-messaging host (`ca`), which imports them like an export.
   - Those endpoints are undocumented, so the extension must fail loudly rather than stop syncing quietly.
3. **Official exports as a backstop** every month or two. Imports are idempotent, so they fill gaps without duplicates.
4. **ChatGPT's own stars and archive flags** could be imported as Stars (offered, not done).
5. **Coding-agent sessions** ("Maybe"):
   - monthly zstd snapshots of the raw Harness files (about 16 GB raw, about 3 GB compressed);
   - opt-in per Harness;
   - a secret scan (e.g. gitleaks) before anything is uploaded.
   - agent-history stays the way to browse them.
6. **Management scripts**: the user asked about Cargo's unstable `-Zscript` single-file packages for archive management. Nothing uses them yet. `ca` covers the needs so far.

## Open items

- Choose the personal cloud destination (above).
- Theme numbers from `ca themes` change after every import or embedding run. Save a theme's members to a file before acting on them.
