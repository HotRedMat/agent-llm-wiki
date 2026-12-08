# Use cases

Generalized workflows the wiki tool supports. They describe technical flow only; no project, domain or measurement details are included. The tool does not verify that an agent actually follows these flows beyond what hooks and lint can check.

| Case | What the tool provides |
|---|---|
| 1. Resuming work in a new session | Hook injection of a one-line resume point |
| 2. Bug → lesson page → regression question | Lesson page convention, `wiki eval` |
| 3. Design switch with hand-off files | Decision pages, file-path references |
| 4. Recurring-mistake guard | Mistakes table, lint check for missing guards |

## 1. Resuming work in a new session
- **Flow:** Each project page keeps a one-line resume point. The session hook injects that line at start. The agent reads only that line and continues, instead of searching the wiki for where work stopped.
- **Tool part:** the session hook and the page front-line convention. A context-usage warning asks the agent to update the line before the session grows too large.

## 2. Bug → lesson page → regression question
- **Flow:** A fixed bug is recorded as a lesson page (what happened, cause, what to do next time) and a work-log entry. A question that should find the lesson is added to the stored search questions.
- **Tool part:** `wiki eval` checks that the question still finds the page.

## 3. Design switch with hand-off files
- **Flow:** When the design changes, a decision page records the decision and the reason. The design agent writes its result to a separate hand-off file; the implementation agent reads that file. The wiki keeps only the decision and the file path.
- **Tool part:** none beyond decision pages and link validation; the split between agents is a convention.

## 4. Recurring-mistake guard
- **Flow:** A mistake that repeats is added to a recurring-mistakes table, with a guard (a rule, a hook or a check).
- **Tool part:** lint warns when a mistake listed more than once has no guard.
