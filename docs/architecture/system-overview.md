# System overview

## Four layers

| Layer | What it is | Role |
|---|---|---|
| Application | Project folders laid out as `<genre>/<project>` (games, tools; genre = project category) | What the wiki tracks. The wiki never runs project code. |
| AI agent | A coding agent session (main session + sub-agents), its instruction files, hand-off files | Writes, classifies and updates knowledge by following rules |
| Data | Markdown wiki, append-only log, local state, evaluation data | Source of truth for project knowledge |
| Infrastructure | One Rust binary, hook registrations per project folder, file locks, local disk | Validation, injection, enforcement, serialization |

## System context

```mermaid
flowchart LR
  U["Developer"] -->|"requests, approvals"| A["Coding agent session"]
  A -->|"conversation and file contents"| API["Model provider API"]
  A -->|"CLI calls, hook stdin JSON"| W["wiki CLI"]
  W -->|"read / write"| F["Wiki files"]
  W -->|"read / write"| S["State and eval data"]
  A -->|"direct edits"| F
  A -->|"code edits"| P["Project folders"]
  A -.->|"optional"| T["Optional MCP servers (unrelated to the wiki)"]
  L["Local LLM runtime"] -.-|"not connected"| W
```

## Components

```mermaid
flowchart TB
  subgraph BIN["wiki CLI (single binary)"]
    CLI["Commands: search new log hist archive ack lint tree usage eval init hooks selftest"]
    HK["Hook handlers: session prompt pre post stop"]
    LINT["Lint engine"]
    SRCH["Lexical search"]
    STORE["Atomic writes and flock"]
    SEAL["Log seal: length + SHA-256"]
  end
  CLI --> LINT
  CLI --> SRCH
  CLI --> STORE
  HK --> LINT
  HK --> SRCH
  HK --> STORE
  STORE --> SEAL
  RULES["Agent instruction files"] -.->|"agent follows"| CLI
```

| Command | Writes | Purpose |
|---|---|---|
| `search "<query>"` | no | Ranked page list (top 8) with summaries |
| `new <type> <name> --title --summary [--path] [--up]` | page, parent hub | Create page from template and link it from its parent |
| `hist <page> "<line>"` | page | Append a dated history line and bump `updated` |
| `log <kind> "<title>" [lines]` | log | Append a log entry and reseal |
| `archive <page>` | pages, log | Move old history lines to `<page>-history` |
| `ack "<reason>"` | state | Mark "nothing to record" for this session's stop check |
| `lint [--all]` | seal on success | Structure, link and format checks |
| `eval` | no | Re-run stored questions and report top-1 / top-3 hits |
| `usage [--days N]` | no | Summarize estimated injected text per source |
| `hooks` | settings files | Register the six hooks in every project folder (registration only; no other settings are touched) |
| `selftest` | temp dir only | End-to-end tests on a throwaway wiki |

## Data model

```mermaid
flowchart TB
  IDX["index.md"] --> HUB["hubs/"]
  HUB --> CAT["genres/"]
  CAT --> PRJ["projects/"]
  HUB --> LES["lessons/"]
  HUB --> SRC["sources/"]
  HUB --> OTH["decisions/ design/ tech/"]
  PRJ -.->|"history_of"| HIS["page-history"]
  LOG["log.md, append-only"] -.->|"sealed by hash"| ST["state file"]
  RAW["raw/ source files"] -.->|"must be cited"| SRC
```

- **Page types (9):** decision, design, genre (project category), hub, lesson, meta, project, source, tech.
- **Statuses (5):** active, done, draft, superseded, refuted.
- **Required front matter:** `title`, `type`, `status`, `updated` (YYYY-MM-DD), `summary`, and `up` (parent link) for everything except the index.
- **Optional:** `aliases`, `tags`, `path` (genre/project folder), `superseded_by` / `refuted_by`, `history_of`.
- **Identity:** file name in lowercase kebab-case, unique across the wiki. Links are `[[name]]`; links inside code blocks do not count.
- **Project page template:** Current state (first line `0.` = resume point), Goals (checkboxes), Next steps, Do not, Key decisions, Related, History.
- **No database and no search index.** Every command reads the Markdown files directly.

Example (fictional):

```markdown
---
title: Level editor prototype
type: project
up: "[[genre-platformer]]"
status: active
updated: 2026-01-15
summary: Tile-based level editor prototype. Save format done, tile editor next.
path: platformer/example-game
---
## Current state
0. Resume: tile editor, see Next steps
## Goals
- [x] Save format
- [ ] Tile editor
## History
- 2026-01-15 save format v2 → added version field
```
