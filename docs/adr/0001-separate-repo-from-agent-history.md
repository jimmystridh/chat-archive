# The chat archive is its own repository, sharing only a design with agent-history

agent-history browses coding-agent sessions that other programs own and keep on local disk; the chat archive owns its data, imports it from web exports, and stores it in Google Drive. They also use the same words differently (a "project" is a git repository there and a Claude project here; a harness can be resumed, a web chat cannot). We therefore keep the archive in its own repository. The desktop app starts from a copy of agent-history's Rune UI and its concepts (Stars, Labels, word and meaning search), and the two codebases evolve separately; if they keep converging, a shared UI crate can be extracted later.

## Considered options

- **A crate inside agent-history** — rejected: it would bend agent-history's glossary and drag a browser extension, importers and Drive concerns into a coding-agent tool.
- **A shared UI crate from day one** — rejected for now: a cross-repo dependency before either app has stabilised would slow both down.
