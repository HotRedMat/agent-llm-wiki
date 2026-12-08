# Data flow

## End to end

```mermaid
flowchart LR
  A["Session start"] --> B["session hook: resume point, open goals, last 3 log titles"]
  B --> C["Prompt"]
  C --> D["prompt hook: up to 3 page pointers by name match"]
  D --> E["Agent runs search, reads only needed lines"]
  E --> F["Agent edits project code"]
  F --> G["post-tool hook: record changed files, lint edited wiki pages"]
  G --> H["Agent updates pages, history, log"]
  H --> I["stop hook: lint errors or unrecorded changes?"]
  I -->|"no"| J["Seal log"]
  I -->|"yes, first time"| H
```

## Development sequence

```mermaid
sequenceDiagram
  participant D as Developer
  participant A as Coding agent
  participant H as wiki hooks
  participant W as Wiki files
  D->>A: start session
  A->>H: SessionStart JSON
  H->>W: read project page and log
  H-->>A: resume pointer on stdout
  D->>A: task
  A->>H: UserPromptSubmit JSON
  H-->>A: up to 3 page pointers
  A->>A: edit code
  A->>H: PostToolUse JSON
  H-->>A: additionalContext notes
  A->>H: wiki hist / wiki log
  H->>W: locked atomic write
  A->>H: Stop JSON
  alt lint errors or unrecorded changes
    H-->>A: exit 2 with reason, once per session
  else clean
    H->>W: seal log
  end
```

## Flows

| Flow | Trigger | Processor | Storage | Status |
|---|---|---|---|---|
| A. Work start | SessionStart, UserPromptSubmit | session / prompt hooks | per-session state | Implemented |
| B. Knowledge creation | Agent rules, hook reminders | The agent, using `new` / `hist` / `log` or direct edits | wiki pages, log | Agent-driven; write commands implemented |
| C. Local LLM processing | — | — | — | **Does not exist** |
| D. Persist and update | `new` `hist` `log` `archive` | CLI | pages (temp file + rename), log (append), seal (hash) | Implemented |
| E. Search and reuse | `search`, prompt hook | lexical scorer | none (no index) | Implemented, lexical only |
| F. Cross-session continuity | Agent rules, context-usage warning, `/clear` | Agent writes resume point; session hook injects it | project page | Implemented |
| G. Errors and consistency | Edit of a wiki page, Stop, `lint` | lint, post / stop hooks | per-session state, seal | Structure checks implemented; no fact checking |

### A. Work start
The session hook maps the current folder to its project page and prints one line: page path, resume point (first `0.` line, truncated), open goals `n/m`, and days since last update if the project looks stalled. From a top-level folder it lists up to 5 stalled projects. The prompt hook scores page names against the prompt and prints up to 3 pointers it has not shown before in this session. Whole page bodies are never injected, only selected lines (resume point, open goals, recent log titles, page summaries).

### B. Knowledge creation
The tool does not write content. It creates a page skeleton from a template and inserts a link line into the parent hub. Everything else (what to record, summaries, classification) is the agent following its instruction files.

### C. Local LLM processing
Not present. The CLI has no HTTP client, no process spawning, and no model calls.

### D. Persist and update
- Write commands take an exclusive `flock` on a lock file (retried without blocking for at most 30 seconds, then an error).
- Pages are written to a temp file and renamed (atomic on the same filesystem).
- `hist` refuses if the page changed between read and write.
- The log is append-only. Its length and SHA-256 are stored; `lint` fails if earlier bytes change. `reseal` records a reason and accepts the new state.
- `archive` moves history beyond a threshold into a `-history` page.

### E. Search and reuse
Query → lowercase tokens (2+ chars) → per page: +6 per name (title, file name, alias, tag) contained in the query, +4 per token found in a name, +2 per token occurrence in the summary, up to +3 from the body; superseded / refuted / history pages are divided by 3 → sort by score, then most recently updated. Top results also show recent "old → new" history lines. If no page matches, the log and raw source files are searched as a fallback.

### F. Cross-session continuity
Each project page keeps a one-line resume point and a "first item for next session" line. When context usage passes a threshold (default 30%), hooks remind the agent to update these lines and ask the developer to clear the session. After a clear, the session hook tells the agent to read only that line.

### G. Errors and consistency

| Risk | Current handling | Gap |
|---|---|---|
| Broken format or links | lint errors, immediate notes after edits, stop block | — |
| Log tampering | hash seal | no VCS history of page bodies |
| Concurrent writes | CLI writes are locked; `hist` detects changes | direct edits are outside the lock |
| Ending without recording | stop hook blocks | only once per session |
| Stale knowledge | stalled-project notice (7 days), stale warning (180 days), superseded pages ranked lower, warnings for links to superseded pages, periodic content-review reminder | no command to mark superseded; no automatic contradiction detection |
| Usage log | records source, size estimates, command kind and command/pattern length only (no command line or pattern text); mode 0600 in a 0700 folder | local state folder only; keep it out of version control |
| Hook failures | errors are swallowed (exit 0) so sessions are never broken | hooks can silently do nothing |
