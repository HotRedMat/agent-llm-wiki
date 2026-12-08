# Technical limitations

| Limitation | Impact |
|---|---|
| Content is written by the agent following rules | If the agent skips recording, the wiki drifts; the stop hook blocks only once per session |
| Lexical search only | Paraphrases, inflected forms and synonyms can be missed; aliases help |
| Search quality measured on 12 author-written questions | Not a general benchmark |
| Token numbers are character-based estimates | Not comparable to billed tokens |
| No measured cost or productivity savings | Only one anecdotal measurement (4 lookups, about 8k tokens to find the resume point before the resume line existed); no controlled comparison |
| Direct edits bypass the write lock | Two concurrent sessions editing the same page can conflict |
| `flock` waits at most 30 seconds | A stuck writer makes other writers fail with an error after 30 seconds |
| No version control of page bodies | Old values survive only as history lines and log entries |
| Unix only | No Windows build |
| Hard-coded taxonomy and UI text | Page types, section names and messages assume a game workspace and Korean text; reuse needs code changes |
| Hook commands use absolute paths | Moving the workspace requires reinstalling hooks |
| Host-agent specific hook protocol | Other agents need an adapter |
| `ack` / seal checks rely on command strings and output wording | Can be bypassed by a determined agent |
| Direct edits outside the tool race with tool writes | A concurrent edit can be overwritten |
| Hook binary location | If the agent can edit the folder holding the binary, it can replace it; install in a trusted path |
| No command to deprecate a page | Superseding is a manual front-matter edit |
| No automatic fact or contradiction checks | Periodic content review is a reminder, not a check |
| Small scale | Tested only at small scale; behaviour at hundreds of pages is unknown |

## How some of these could be measured without touching a live wiki

Copy the wiki to a temp folder and point the tool at it with an environment variable, then:
- add questions written by someone else and run `eval`;
- run the same resume question in fresh sessions with hooks on and off and compare correct answers and provider-reported input tokens;
- run parallel `hist` writes plus direct edits and check for corruption;
- build for Linux and Windows targets.
