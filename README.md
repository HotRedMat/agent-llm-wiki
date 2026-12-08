# agent-llm-wiki — a hook-enforced project wiki for coding agents

This is an **LLM Wiki** (the pattern popularized by Andrej Karpathy) operated locally as a knowledge-management layer for coding agents (currently Claude Code). The wiki itself is written and maintained by the coding agent; the tool in this repository calls no LLM and no network.

A small, local-only knowledge layer that sits next to a coding agent. The agent writes and reads a Markdown wiki; a single Rust CLI validates the wiki, injects short pointers into the agent's context through hooks, and refuses (once per session) to let the agent stop while the wiki is broken or out of date.

## Problem

Coding agents forget everything between sessions. In a multi-project game workspace this showed up as:

- New sessions spending several lookups just to find "where did we stop". One measured case: 4 lookups, about 8k tokens, before any real work.
- Decisions, bug causes, and "don't do this again" lessons living only in chat transcripts.
- A single always-loaded instruction file growing without structure, and no signal when notes went stale.

## Solution

- **Wiki as files.** Plain Markdown pages with a fixed front matter (`title`, `type`, `status`, `updated`, `summary`, `up`), organized as a link tree: index → hubs → genre (category) → project. An append-only work log records every change.
- **The agent is the author.** Knowledge is written by the coding agent following written rules. The tool never generates text.
- **The tool is the discipline.** One CLI (`wiki`) provides lint, lexical search, atomic writes, history lines, and hook handlers for six agent lifecycle events.
- **Pointers, not dumps.** Whole page bodies are never injected, but at session start and on each prompt hooks inject selected lines (resume point, open goals, recent log titles, up to 3 relevant page summaries). The agent reads only the lines it needs.

## Real-world context

Developed and used in a private game-development workspace by one developer working with a coding agent. It is small; large-scale behaviour is untested.

## Architecture

```mermaid
flowchart LR
  U["Developer"] --> A["Coding agent session"]
  A -->|"runs CLI / hook stdin JSON"| W["wiki CLI (Rust, single binary)"]
  W -->|"read / write"| F["Markdown wiki + log"]
  W -->|"read / write"| S["local state files"]
  A -->|"direct edits"| F
  A -->|"conversation incl. injected text"| M["Model provider API"]
```

- The CLI has three dependencies (`serde_json`, `regex`, `sha2`) and makes **no network calls, no LLM calls, and spawns no processes**.
- Details: [System overview](docs/architecture/system-overview.md), [Decisions](docs/architecture/decisions.md).

## Data Flow

Session start → pointer injection → agent works → post-tool hook records changed files and lints edited wiki pages → agent updates pages / history / log → stop hook checks lint and "changed files were recorded"; blocks once if not → log is sealed (length + SHA-256).
See [Data flow](docs/architecture/data-flow.md).

## Local LLM

**Not implemented (roadmap).** The wiki tool does not call any local or remote model; wiki authoring is done by the coding agent (Claude Code). A possible future role for a local model (draft classification or summaries for material that must not leave the machine) is described only as a proposal in the [roadmap](docs/roadmap/grok-integration.md).

## Agent Integration

Six hook events, all handled by the same binary: SessionStart, UserPromptSubmit, PreToolUse (shell), PostToolUse, PostToolUseFailure (shell), Stop. Writing rules live in the agent's instruction files; hooks only inject selected lines, warn, and block once. The `hooks` command only registers these hooks. Do not enable them on an untrusted wiki (prompt injection), and install the executable in a user-owned path the agent cannot write to (for example `<TRUSTED_BIN_DIR>/wiki-game`; set `WIKI_HOOK_BIN` to that absolute path before running `wiki-game hooks`, and `WIKI_GAME_ROOT` to the project root). See [Agent integration](docs/architecture/agent-integration.md).

## Lifecycle

Of 11 knowledge-lifecycle stages, the tool itself implements Persistence, Validation (format and links only), Retrieval (lexical only) and Update; Classification, Indexing, Context Assembly, Reuse and Deprecation are partial; Generation and Extraction are done by the agent, not the tool. See [Knowledge lifecycle](docs/architecture/knowledge-lifecycle.md).

## Use Cases

Session resume, bug → lesson → search regression test, recurring-mistake guard, design switch with hand-off files. See [Use cases](docs/use-cases/README.md).

## Security & Privacy

- Wiki, state, and logs are local files. The tool has no network code.
- Anything the agent reads (including injected pointers) is sent to the agent's model provider as part of the conversation. Do not put secrets in the wiki.
- See [Security](docs/architecture/security.md).

## Current Limitations

- Lexical search only (no stemming, synonyms, or embeddings); aliases compensate.
- Writing depends on the agent following rules; the stop hook blocks only once per session.
- Direct file edits by the agent bypass the CLI's write lock. Lock waits time out after 30 seconds.
- Unix only (`flock`); no Windows build.
- Category names, section names and messages are currently hard-coded (game-workspace oriented, Korean UI text).
- Search quality was measured on 12 author-written questions only (11 of 12 in top 3). Token numbers from the usage log are character-based estimates, not billed tokens.
- No measured cost or productivity savings.

Full list: [Limitations](docs/architecture/limitations.md).

## Future Grok Integration

Not implemented. Grok Build (xAI's coding CLI) reads Claude-style hook files and `AGENTS.md`, but its prompt-submit and session-start hooks cannot inject context; only tool-use hooks can. An adapter layer and an evaluation plan are proposed in the [roadmap](docs/roadmap/grok-integration.md).

## License

MIT, see [LICENSE](LICENSE). Dependency licenses: [THIRD_PARTY.md](THIRD_PARTY.md).
