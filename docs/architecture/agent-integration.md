# Agent integration

Current host agent: Claude Code. All six hooks call the same binary.

## Hook events

| Event | Handler | What it does | Output |
|---|---|---|---|
| SessionStart | `hook-session` | Cleans old temp state; prints resume point, open goals, stall days (or stalled projects from a top-level folder), last 3 log titles, lint error count, post-`/clear` hint | stdout |
| UserPromptSubmit | `hook-prompt` | Up to 3 page pointers by name match; context-usage warning; hand-off hint when the prompt signals a task switch | stdout |
| PreToolUse (shell) | `hook-pre` | Records a timestamp so files changed by shell commands can be detected | none |
| PostToolUse | `hook-post` | Records changed project files; lints an edited wiki page and reports its errors; reminds to use `hist`; lists pages that link to an edited decision / tech / design page; context-usage warning | `hookSpecificOutput.additionalContext` |
| PostToolUseFailure (shell) | `hook-post` | Same as above | `additionalContext` |
| Stop | `hook-stop` | Scans shell-changed files, lints, checks that changed files were recorded (`log`) or acknowledged (`ack`); blocks once per session, otherwise seals the log | exit 2 + stderr, or `systemMessage` |

- Hooks are active only when the working directory is inside the workspace root and the wiki index exists.
- If the binary is missing or not executable, the hook command exits quietly.
- Hooks are registered per project folder because parent-folder hooks did not run in sub-folder sessions in this setup; `wiki hooks` installs them everywhere.

## Rules vs enforcement

| Obligation | Written rule (agent follows) | Hook support | Strength |
|---|---|---|---|
| Search before work | yes | automatic pointers on each prompt | assist |
| Record after work | yes | stop block | enforced, once per session |
| Valid format and links | yes | lint after edit, stop block | enforced |
| History only via `hist` | yes | reminder | reminder |
| New pages only via `new` | yes | none | rule only |
| Sub-agents do not edit the wiki | yes | none | rule only |

Rule following by a model is probabilistic. The only hard gate is the stop hook, and it fires once per session to avoid trapping the agent.

## Context management

- **Pointers, not bodies.** The session and prompt hooks print one line per page. The agent decides what to open, and its rules tell it to read only the needed lines.
- **Context-usage warning.** The hook reads the session transcript to estimate context usage (window size inferred from the model name). Above a threshold (default 30%, configurable by environment variable) it asks the agent to update the resume point and request a fresh session; it repeats in 5% steps.
- **Usage log.** Every injected text is logged with a character-based token estimate per source (`wiki usage`). These are estimates, not billed tokens.

## Retrieval strategy

- Lexical scoring over all pages on every call; no index, no embeddings (see [Data flow](data-flow.md#e-search-and-reuse)).
- The prompt hook uses names only (title, file name, aliases, tags) with a minimum score, to keep injected pointers precise.
- Quality check: `wiki eval` runs stored question → expected page pairs. In the original workspace: 12 author-written questions, 11 ranked first and 11 in the top 3. This is a regression check, not a general benchmark.

## Sub-agents and hand-off

Work may be split across agents; the wiki tool neither knows nor enforces this.

## Local LLM

Not integrated. The tool makes no model calls of any kind. See the [roadmap](../roadmap/grok-integration.md) for a proposed, unimplemented role.

## Model-specific parts

| Part | Tied to the host agent? |
|---|---|
| Wiki files and front matter | no |
| CLI commands | no |
| Hook input fields (session id, cwd, transcript path, tool name, stop flag) | yes |
| Hook output (`additionalContext`, `systemMessage`, exit 2) | yes |
| Transcript parsing and model window table | yes |
