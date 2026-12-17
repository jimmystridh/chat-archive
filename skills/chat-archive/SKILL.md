---
name: chat-archive
description: Find, read, tag and analyse the user's archived Claude.ai, ChatGPT and Gemini web conversations with the `ca` CLI. Use when the user asks about their chat history or past chats ("what did I ask ChatGPT about X", "find the chat where…", "the conversation about…"), wants chats starred or labelled, wants a new Claude.ai, ChatGPT or Gemini (Google Takeout) export imported, or wants their chat history analysed: themes, recurring ideas, interests over time, unfinished projects, a "what have I been thinking about" review. Not for coding-agent sessions (Claude Code, Codex…): those are the agent-history skill.
---

# Chat archive (`ca`)

The user keeps every Claude.ai, ChatGPT and Gemini conversation in a plain-folder
archive, read and changed with `ca`. The archive location is configured;
never pass `--archive` unless the user names another one.

## Ground rules

- **It is private.** The archive holds years of personal and work
  conversations; the `work` label marks ones from an employer account. Keep
  what you read on this machine: don't paste it into web searches, issues,
  shared docs or other services unless the user asks for exactly that.
- **Read through `ca`, write through `ca`.** Never edit files inside the
  archive folder. Stars and labels go through `ca star` and `ca label`.
- **Use `--format json` (`-f json`) when you will process the output**; the
  default text is for showing the user.
- Conversations are named by **short id**: the 8 characters that start every
  line of `ca list`, `ca search` and `ca themes`. Full ids and folder paths
  work too.

## Finding and reading

```bash
ca stats                          # what's there, per source, with date ranges
ca stats --by month               # activity over time (or --by year)
ca list                           # 50 most recently active; --limit 0 for all
ca list --source chatgpt --since 2025-01-01 --until 2025-06-30
ca list --label work --starred --title kubernetes --by created
ca search vlan switch             # words, plus meaning if semantic search is on
ca search --meaning "planning a family trip"   # by meaning only
ca search '"exact phrase"'        # quoted: exact words only
ca search ferry --source claude --since 2024-01-01 --limit 10
ca similar 9f2c41ab               # conversations about the same thing
ca show 9f2c41ab                  # the whole conversation as Markdown
ca show 9f2c41ab --user-only      # only what the user wrote
ca -f json show 9f2c41ab          # messages as JSON: role, at, model, text
```

Search finds Swedish and English alike. Show the user the short id, date and
title of what you found, so they can open it themselves.

## Starring and labelling

```bash
ca star 9f2c41ab c0ffee12         # ca unstar … to remove
ca label trip-ideas 9f2c41ab      # creates the label if needed
ca unlabel trip-ideas 9f2c41ab
ca labels                         # every label with its count
ca list --title gotland | ca label gotland -    # `-` reads short ids from stdin
```

Label names are lower case with hyphens; `ca` normalises them. Labelling
many conversations is a visible change to the user's archive: say what you
will label, and how many, before doing it in bulk.

## Semantic search

`ca semantic` shows whether it's on. `ca similar`, `ca themes` and
`ca search --meaning` need it. Turning it on (`ca semantic on`) installs a
local model and embeds every conversation on this machine; it takes a while,
so ask the user first. The first command after a large import embeds the new
conversations before answering.

## Importing a new export

```bash
ca import ~/Downloads/<export>.zip          # a zip, a folder of zips, conversations.json, or a Google Takeout
ca import <export> --label work             # tag every conversation in it
```

Re-importing is safe: conversations are matched by id and only updated when
newer. The original export is kept inside the archive, so the download can be
deleted afterwards (ask first).

## Analysing the whole history

For themes, ideas, interests over time or any "go through all my chats"
request, follow [references/analysis.md](references/analysis.md). In short:
map it cheaply with `ca themes`, then read only what you need through
`ca corpus` batches, one subagent per batch.
