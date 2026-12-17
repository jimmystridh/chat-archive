# Chat Archive

A personal, permanent archive of conversations with AI chat services, kept as plain files in a folder (normally in Google Drive) and browsed with a desktop app.

## Language

**Archive**:
The folder that holds every archived conversation, project and memory, plus the original exports they came from. It is the only source of truth; everything else (search index, app state) can be rebuilt from it.
_Avoid_: backup, vault, library

**Source**:
The service a conversation was held in: **ChatGPT**, **Claude.ai** or **Gemini**. Coding agents (Claude Code, Codex, …) are not sources; they belong to agent-history.
_Avoid_: provider, harness, platform

**Conversation**:
One chat thread in a **Source**, identified by the id the Source gave it. A Conversation stays in the Archive even after it is deleted in its Source.
_Avoid_: chat log, session, thread

**Message**:
One turn in a **Conversation**, written by the user or the assistant. A Message may contain thinking, tool calls, attachments and files.

**Branch**:
One path through a Conversation whose Messages were edited or regenerated. The **Current branch** is the one the Source showed last; it is what the readable copy shows.

**Export**:
A bundle of data a Source hands out on request (zip files, a manifest of download links; for Gemini, a Google Takeout of its activity). Exports are kept unchanged in the Archive as evidence.
_Avoid_: dump, takeout (except for Google Takeout itself)

**Import**:
Reading an Export (or a synced Conversation) into the Archive. Importing the same Conversation again updates it in place; it never creates a duplicate.

**Readable copy**:
The Markdown rendering of a Conversation, regenerated from its raw data whenever the renderer changes. Never edited by hand.
_Avoid_: transcript (agent-history's term), export

**Canvas**:
A document or app Gemini wrote in its Canvas. Google's Export does not say which chat a Canvas came from, so each one is a Conversation of its own.

**Claude project**:
A Claude.ai workspace with instructions and documents that Conversations can belong to. Not a code repository.
_Avoid_: project (alone), workspace

**Memory**:
What a Source remembers about the user across Conversations (Claude.ai's memory files and summaries).

**Star**:
The user's own marker for a Conversation worth finding again. Kept by the app, not written into the Source.
_Avoid_: favourite, pin

**Label**:
A user-defined, coloured tag on a Conversation, used to filter the list. Kept by the app, not written into the Source.
_Avoid_: tag, folder, category

**Semantic search**:
Finding Conversations by meaning rather than exact words, using a local embedding model.

## Relationships

- An **Archive** holds **Conversations** from one or more **Sources**, and the **Exports** they were imported from.
- A **Conversation** has one or more **Branches**; its **Readable copy** shows the **Current branch**.
- A **Claude project** has instructions and documents; its Conversations are not linked to it in Claude.ai's Export.
- **Stars** and **Labels** belong to the app's own data, keyed by Source and Conversation id.

## Flagged ambiguities

- "project" means a git repository in agent-history and a **Claude project** here — always say **Claude project**.
- "session" is agent-history's word for a coding-agent run; here the unit is a **Conversation**.
