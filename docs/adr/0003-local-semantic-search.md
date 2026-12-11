# Semantic search runs a small local model, off until the user installs it

Word search misses Conversations that are about what you're looking for but don't use your words, and it can't cross languages (a Swedish question about an English Conversation). Semantic search embeds each Conversation's title and the text of its prompts and replies with `multilingual-e5-small`, the same model agent-history uses (its ADR 0006): int8 ONNX, pinned to one Hugging Face revision, every file checked by SHA-256, run in-process through ONNX Runtime. Nothing leaves the machine. The only network use is the one-time ~135 MB model download, so semantic search stays off until the user turns it on, and when agent-history has already installed the model, its files are copied (and checked) instead of downloaded. "On" means "the model is installed": the desktop app and `ca semantic` read the same files, so they agree without a setting. Turning it off deletes the model and the index.

The model lives once per computer in `~/.local/share/chat-archive/models/`. The vectors live per Archive in `semantic.sqlite` in the Archive's local data folder, beside the word index and never in the Archive itself (ADR 0002). They are stored as int8 with one f32 scale per vector and searched by brute force in memory. A Conversation is represented by its best Passage and re-embedded only when its `content_hash` changes. Results from both indexes are merged by reciprocal rank fusion (k = 60). A quoted query means exact words only.

## Considered Options

- **A cloud embedding API**: rejected, because it sends Conversations off the machine.
- **sqlite-vec or an ANN index**: rejected for now. A personal Archive fits in memory and a scan takes milliseconds.
- **Embedding thinking, tool calls and attachments**: rejected, because they drown what the Conversation was about. Word search still covers most of them.
- **A model of our own choosing**: rejected. Sharing agent-history's model means one download serves both apps.

## Consequences

- ONNX Runtime ships prebuilt only for macOS on Apple silicon and glibc Linux on x86-64 and arm64. Only those builds enable the lib's `semantic` feature, through target-specific dependency entries in the dependent crates. Elsewhere `ca semantic` reports semantic search as unavailable and word search is unchanged.
- The first index build is slow background CPU work. After that it is incremental, it keeps finished work when cancelled, and only one frontend embeds at a time (a lock file next to the index).
- Changing the model changes `MODEL_ID`, which clears every vector and rebuilds.
