# Roadmap: Grok integration (proposal, not implemented)

**Status:** Not implemented. The wiki currently works only with Claude Code hooks. Nothing here has been built or tested.

Facts below come from xAI's public documentation as checked in December 2026 and may change.

## What Grok Build supports (from docs)
- A coding-agent CLI (`grok`) with headless mode and editor protocol support.
- Loads `AGENTS.md`, `CLAUDE.md` and similar rule files from the repository.
- Reads Claude Code style hook files as well as its own.
- MCP servers over stdio and HTTP.
- Hook context injection: `PreToolUse` / `PostToolUse` (and per the user guide `PostToolUseFailure`, `Stop`) can return `additionalContext`. `UserPromptSubmit` can only block; its stdout is discarded. `SessionStart` is passive.

## Model dependency today

| Part | Agent-specific? |
|---|---|
| Wiki files, front matter, links | no |
| CLI commands | no |
| Hook input JSON and transcript parsing | yes |
| Hook output (`additionalContext`, `systemMessage`, exit 2) | yes |
| Context-window table (model names) | yes |

## Current structure
```
Claude Code --(Claude hook JSON, 6 events)--> wiki binary (core + hooks) --> wiki files
```

## Proposed structure
```
Claude Code --+                          +--> core: CLI, lint, search, writes (unchanged)
              +--> adapter (per agent) --+
Grok Build  --+                          +--> wiki files
Grok Build  --(AGENTS.md, always loaded)--> short wiki rules + where to look
```

Adapter scope:
1. Normalize hook input (session id, cwd, tool name, event).
2. Map outputs: since prompt and session-start injection is unavailable, deliver the resume pointer on the first tool-use hook or via `AGENTS.md`.
3. Disable transcript-dependent features (context usage) where the transcript format differs.
4. Move the model-window table to configuration.

## Role separation (proposal)

| Role | Proposed owner |
|---|---|
| Code work and wiki updates | Current agent; a second agent only after evaluation |
| Structure checks, storage, search | The wiki core (no model) |
| Drafts for material that must not leave the machine | Optional local model, not implemented |

## Evaluation plan
All runs on a copy of a sample wiki, never on a live one.

| # | Measure | Method |
|---|---|---|
| 1 | Hook compatibility | Run each event, record whether the hook ran and whether output reached the model |
| 2 | Resume accuracy | Same resume questions in N fresh sessions per agent |
| 3 | Rule compliance | Same small coding task; did the agent record `log` / `hist`; lint error count |
| 4 | Extraction quality | Ingest 5 fictional source documents; human scoring of omissions and errors |
| 5 | Search use | Does the agent call `search` before working |
| 6 | Latency and cost | Provider-reported token usage and wall time only; no estimates |

## Data policy (proposal)
- No real wiki content is sent to a new provider before explicit approval.
- Use API options that disable response storage; check zero-data-retention availability.
- Read the provider's terms for any credit program before applying, in case it involves training on submitted data.
- Scan for secrets and replace local paths before sending anything.
- Wiki compatibility: data is plain Markdown and needs no migration.
