# Analysing a chat history

The archive is large: about 9,000 conversations over four years. Reading it
all costs millions of tokens, so work from the outside in: map first, then
read only the parts the question needs.

Agree on the question with the user before reading at scale. "Themes and
ideas" is a good default; narrower questions ("what did I build at home in
2025?", "which ideas did I keep coming back to?") need far less reading.

## 1. Orient (seconds, no reading)

```bash
ca stats                     # sources and date ranges
ca stats --by month          # when the user was active
ca labels                    # their own categories
ca semantic                  # is semantic search on? `themes` needs it
```

## 2. Map with themes (one command)

```bash
ca themes                    # ~1 theme per 100 conversations, largest first
ca themes --count 20         # coarser; --count 80 for finer
ca themes --since 2026-01-01 # one period; compare periods to see what changed
ca themes --source chatgpt --label work   # any list filter works
ca -f json themes --examples 0 > "$WORK/themes.json"   # every member, for later steps
```

Each theme lists its size, date span, sources and the conversations closest
to its centre. Name each theme yourself from those titles; open a few with
`ca show <id> --user-only` when the titles are ambiguous. That naming is
often the whole answer to "what are my themes".

Themes are computed from embeddings, not read text: they group by topic, not
by intent, and a big theme can mix things. Treat them as a map, not a
verdict.

Theme numbers depend on which conversations are embedded, and change after
an import. When a later step needs a theme's members, save them once
(`ca themes --theme 7 > "$WORK/theme-7.txt"` or the JSON above) and use that
file, rather than asking for `--theme 7` again.

## 3. Read with a corpus

`ca corpus` writes conversations, oldest first, as Markdown batches sized
for one reader each, plus `index.json` listing which conversations are in
which batch. Write it to a scratch folder, never into the archive.

```bash
WORK=<scratch dir>/chat-analysis
ca corpus --out "$WORK/all" --user-only --message-chars 500     # whole history, user's side
ca corpus --out "$WORK/2026" --user-only --since 2026-01-01
ca corpus - --out "$WORK/theme-7" < "$WORK/theme-7.txt"          # one theme, both sides
ca corpus --out "$WORK/starred" --starred
```

Sizes on this archive (4 characters ≈ 1 token):

| Corpus | Batches | Tokens |
|---|---|---|
| Everything, both sides | ~280 | ~10 M |
| Everything, `--user-only` | ~55 | ~1.9 M |
| Everything, `--user-only --message-chars 500` | ~35 | ~1.2 M |
| One year, `--user-only --message-chars 500` | ~5 | ~180 k |
| One theme (~250 conversations), `--user-only` | ~3 | ~80 k |

`--user-only` keeps what the user asked, wrote and thought: the right input
for themes, interests and ideas. Keep both sides when the question is about
answers or outcomes. `--message-chars` cuts long pastes (logs, code), which
are most of the volume. `--batch-chars` (default 150,000) sets batch size.

Tell the user the batch count and rough token cost before a sweep of more
than ~10 batches, and offer a cheaper scope first (a year, a theme,
`--message-chars 500`).

## 4. Map-reduce over batches

One subagent per batch, run in parallel, each given the same instructions
and the path of its batch file. Ask each for notes, not prose, for example:

> Read `<batch file>`: an excerpt of the user's chat history with Claude.ai
> and ChatGPT, one `##` section per conversation, each headed by its title
> and short id. Return, as Markdown bullets:
> - **Themes**: recurring topics, each with the short ids that show it.
> - **Ideas**: product, project or creative ideas the user floated, with
>   short ids and how far they got.
> - **Open loops**: things started and not visibly finished.
> - **Shifts**: interests that appear or fade within the batch, with dates.
> Quote sparingly. Don't invent: every point cites at least one short id.
> This is private; keep it in your answer.

Then merge the notes yourself (or with one more agent if they are long):
join duplicate themes across batches, rank by how many conversations and how
long a span support them, and keep the short ids as evidence.

## 5. Report

- Lead with the answer: the themes or ideas, ranked, each with a sentence of
  substance, its time span and 2–3 example conversations (short id, date,
  title) the user can open with `ca show`.
- Say what was read: which corpus, how many conversations, and what was
  left out (other side of conversations, cut messages, unembedded ones).
- Offer to label what you found (`ca label idea-<name> <ids…>`) so the user
  can browse it in the Chat Archive app; label only once they agree.
- Ask where to save a written report; don't write into the archive folder.
