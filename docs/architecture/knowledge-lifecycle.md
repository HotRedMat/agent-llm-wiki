# Knowledge lifecycle

Legend: **Implemented** = the tool's code performs the stage. **Partial** = some of it is code, the rest is the agent following rules. **Agent only** = no code in the tool.

```mermaid
stateDiagram-v2
  [*] --> Generation: agent writes
  Generation --> Classification: agent sets type and status
  Classification --> Validation: lint
  Validation --> Persistence: atomic write
  Persistence --> Indexing: hub link tree
  Indexing --> Retrieval: lexical search
  Retrieval --> ContextAssembly: pointer injection
  ContextAssembly --> Reuse: agent cites
  Reuse --> Update: history line
  Update --> Validation
  Update --> Deprecation: manual superseded
  Deprecation --> [*]
```

| Stage | Status | Tool | Agent |
|---|---|---|---|
| Generation | Agent only | Page skeleton template | Writes all content |
| Extraction | Agent only | Checks that every raw file is cited by a page | Summarizes sources into pages |
| Classification | Partial | Validates allowed `type` / `status` / `path`, chooses folder from type | Decides type and status |
| Validation | Implemented (structure only) | Format, links, reachability, parent links, folder registration, log seal | Reviews content truth when reminded |
| Persistence | Implemented | Locked atomic writes, append-only sealed log | — |
| Indexing | Partial | No search index; `new` links pages into the hub tree, lint rejects orphans | Keeps hubs tidy |
| Retrieval | Implemented (lexical) | Scored search, fallback to log and raw files | Chooses queries |
| Context Assembly | Partial | One-line pointers at session start and per prompt, no repeats | Reads only needed lines |
| Reuse | Partial | Avoids repeat pointers, shows similar past fixes for `log fix`, checks recurring-mistake guards | Actually applies knowledge (not measured) |
| Update | Implemented | `hist`, `archive`, reminders when history is hand-edited or `updated` is stale, stop block | Keeps bodies current |
| Deprecation | Partial | Validates superseded links, ranks superseded pages lower, warns on links to them, stale warnings | Changes status by hand (no command) |

## What this means

The tool does not create knowledge. It enforces **where** knowledge goes, **that** it is recorded, and **how** it is shaped, and it points the agent at the right page. That makes it a knowledge-management layer for an agent, not a RAG system and not an autonomous memory.

These paths have limited real-world validation.
