# The archive is a plain folder with one directory per Conversation, named by its id

Each Conversation lives in `<source>/conversations/<YYYY>/<MM>/<date> <title> · <id8>/` holding the Source's raw JSON for it, unchanged, plus a small `meta.json` and a regenerated `conversation.md`. `id8` is the last eight hex digits of the Source's id: those are random even in time-ordered (v7) UUIDs, whose first digits are a timestamp that two Conversations started in the same minute would share. Dates are UTC.

The folder, not a database, is the source of truth, because it has to survive in Google Drive for decades, be readable without our app, and be safe to sync: a SQLite file synced by Drive gets corrupted, so the search index lives outside the Archive and is rebuilt from it.

## Consequences

- Re-importing finds a Conversation by id (via `meta.json`), so newer exports update in place and a renamed Conversation has its directory renamed. The old archive's duplicate-cleaning scripts are no longer needed.
- Conversations deleted in their Source stay in the Archive.
- Original exports are kept untouched under `_exports/` so any Conversation can be re-imported with a better importer later.
