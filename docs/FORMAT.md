# Archive format (version 1)

The Archive is a folder. Everything in it is plain JSON or Markdown, readable without this app. Paths use `/`; dates are UTC.

```
<Archive>/
  archive.json                         {"format": 1}
  labels.json                          Labels and which Conversations have them
  stars.json                           starred Conversations
  claude/
    conversations/2025/03/2025-03-14 Planera Gotlandsresan · 9f2c41ab/
      conversation.json                the Source's raw data for this Conversation, unchanged
      meta.json                        see below
      conversation.md                  Readable copy (regenerated; never edit)
    design-chats/…                     same shape as conversations
    projects/<name> · <id8>/
      project.json                     raw
      meta.json                        where it was imported from (see Provenance)
      instructions.md                  the Claude project's prompt template, when set
      docs/<filename>                  the Claude project's documents
    memories/
      memories-<account id8>.json      raw, one per Claude account
      memories-<account id8>.meta.json Provenance
      memories-<account id8>.md        Readable copy
  chatgpt/
    conversations/…                    same shape as claude/conversations, plus
      files/<asset id>/<name>          images and DALL·E generations the Conversation shows
  gemini/
    conversations/…                    same shape, plus
      files/<file name>/<file name>    uploads and generated images, named as in the Takeout
  _exports/
    claude/2026-12-10/                 original export data files (JSON, zip, manifest), byte for byte,
    chatgpt/2023-12-26/                in the folder layout they arrived in
    gemini/2026-12-10/
```

## Directory names

`<YYYY-MM-DD> <title> · <id8>`

- The date is the Conversation's creation date in UTC.
- The title is the Source's title with `/ \ : * ? " < > |` and control characters replaced by spaces, whitespace collapsed, Unicode normalised to NFC, cut to 80 characters. An empty title becomes `Untitled`.
- `id8` is the last 8 hex digits of the Source's id with dashes removed.

When a Conversation's title changes, its directory is renamed. Tools must find Conversations by `meta.json`, never by directory name.

## meta.json

```json
{
  "format": 1,
  "source": "claude",
  "kind": "conversation",
  "id": "8b0f…-9f2c41ab",
  "title": "Planera Gotlandsresan",
  "created_at": "2025-03-14T08:12:03Z",
  "updated_at": "2025-03-14T09:40:51Z",
  "message_count": 12,
  "account": "the Source account's id, when the Export says",
  "content_hash": "sha256 of conversation.json as stored",
  "exported_at": "2026-12-10T21:28:43Z",
  "imported_at": "2026-12-10T22:10:00Z",
  "imported_from": "_exports/claude/2026-12-10"
}
```

## Updating

An Import compares each incoming Conversation with the archived one by id:

- same `content_hash` → unchanged;
- otherwise the copy with the later (`updated_at`, `exported_at`) wins: a later change beats an earlier one, and on equal `updated_at` the later Export wins, because Sources add detail to their export format over time. An older Export therefore never overwrites newer data, whatever order Exports are imported in;
- when the incoming copy wins, the raw data is replaced, `meta.json` updated, the Readable copy regenerated and the directory renamed if the title changed.

Claude projects and memories follow the same rule, using their own `updated_at` and the `exported_at` in their Provenance file.

`exported_at` comes from the Export's manifest; an Export without one is dated by its newest Conversation.

No Conversation is ever deleted by an Import.

## Labels and Stars

`labels.json` and `stars.json` are the user's own markers. They refer to Conversations by Source and id, so they survive renames and re-imports:

```json
{"labels": [{"name": "work", "color": "orange"}],
 "conversations": [{"source": "claude", "id": "…", "labels": ["work"]}]}
```

```json
{"stars": [{"source": "chatgpt", "id": "…", "starred_at_ms": 1765400000000}]}
```

## ChatGPT specifics

- A Conversation's id is its `conversation_id`, else its `id`.
- `create_time` and `update_time` are seconds since 1970; values above 10^11 are read as milliseconds, which some browser extensions wrote.
- The Readable copy follows `current_node` back to the root. Images are linked as `files/<asset id>/<name>` when the Export held them, and noted as not saved when it did not.

## Gemini specifics

Gemini's Export is a Google Takeout of "Gemini Apps" activity: `Takeout/My Activity/Gemini Apps/My Activity.html`, a page of activity entries, newest first, with uploaded and generated files beside it. It holds no conversation data as such, so the Archive builds it:

- Each entry links to its chat (`https://gemini.google.com/app/<id>`); entries are grouped by that id, which is the Conversation's id.
- A Canvas is logged without a link, so each Canvas is a Conversation of its own, with the id `canvas-<16 hex digits of sha256("<time, RFC 3339>\n<title>")>`.
- Entries that link nowhere (feedback, settings) are not imported; they stay in the kept Export.
- `conversation.json` is `{"id", "url", "activity": [...]}`: each entry's HTML exactly as the page had it, oldest first. There is no title; the first prompt's first line, cut to 80 characters, is used.
- Times are read with the zone abbreviation the page writes (`3 Mar 2026, 14:05:09 CET`), taken literally: Takeout writes `CET` even for summer dates.
- Takeout names an entry's files `<name>-<16 hex digits>.<ext>`, the digits being the same for all of one entry's files. Uploads are linked from the entry; files Gemini generated are found through those digits. When an entry uploaded nothing, Takeout does not say which file it generated, so the Readable copy notes the image as not found.
- Google deletes Gemini activity after a while, so a newer Export may hold less than an older one. Gemini Conversations are therefore **joined** rather than replaced: an Import keeps every entry either copy has (matched by time, action and prompt), the later Export's copy winning where both hold one.
- Exports are dated by the Takeout's name (`takeout-20260301T120000Z-…`). A zip is kept whole. From a loose folder, the page and every file not placed in a Conversation are kept.
