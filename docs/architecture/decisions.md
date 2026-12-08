# Architecture decision records

## ADR-1 One Rust binary for CLI and hooks
- **Context:** Hooks run on every prompt and tool call. A single Rust binary was chosen because hooks run on every prompt and tool call.
- **Decision:** A single Rust binary handles both commands and hook events. Three dependencies.
- **Consequences:** Fast and self-contained. Unix-only today because of `flock`.

## ADR-2 No model inside the tool
- **Context:** The coding agent is already in the session and writes the content. No separate rationale was recorded; keeping the tool model-free also avoids extra cost and data exposure.
- **Decision:** The agent writes all content. The tool only validates, stores, searches and reminds.
- **Consequences:** Deterministic, testable tool. Knowledge quality depends on the agent following rules.

## ADR-3 Lexical search without an index
- **Context:** A few dozen pages; names and summaries are written to be searchable.
- **Decision:** Score names, summaries and bodies on every call. Use aliases instead of embeddings.
- **Consequences:** Zero setup, explainable ranking. Misses paraphrases; needs a regression question set (`eval`).

## ADR-4 Append-only log with a hash seal
- **Context:** The log is the audit trail of what changed and why, and agents sometimes rewrite files wholesale.
- **Decision:** Only appends are allowed; lint compares the stored length and SHA-256 of the previous content.
- **Consequences:** Accidental rewrites are caught. Intentional fixes need an explicit `reseal` with a reason.

## ADR-5 Block stop once per session
- **Context:** Agents forget to record work, but an infinite block would trap the session.
- **Decision:** The stop hook blocks the first stop when lint fails or changed files were not recorded; later stops only show a message. `ack` records "nothing to record".
- **Consequences:** Strong nudge, not a guarantee.

## ADR-6 Inject pointers, not page bodies
- **Context:** Always-loaded instruction files grow and cost context on every turn.
- **Decision:** Hooks inject one-line pointers (resume point, goals, relevant page names). The agent opens what it needs.
- **Consequences:** Small, predictable injection. Relies on summaries being good.

## ADR-7 Hooks installed per project folder
- **Context:** In this setup, hooks registered in a parent folder did not run in sessions opened from sub-folders.
- **Decision:** `wiki hooks` merges the six hook entries into every project folder's settings file.
- **Consequences:** Works from any folder; settings are duplicated and must be kept in sync by the tool.
