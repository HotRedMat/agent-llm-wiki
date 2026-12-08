# Security and trust boundary

```mermaid
flowchart LR
  subgraph LOCAL["Local machine"]
    W["wiki CLI: no network, no subprocess"]
    F["Wiki, state, eval data"]
    A["Coding agent process"]
    W --- F
    A --- W
  end
  A ==>|"conversation, injected text, files the agent reads"| P["Model provider API"]
  A ==>|"only when used"| X["Other MCP or external services"]
```

## What the tool does and does not do

- Dependencies: `serde_json`, `regex`, `sha2`. Two libc calls: `flock`, `localtime_r`.
- No network code, no process spawning, no model calls.
- Reads: the wiki folder, its own state folder, evaluation data, per-folder agent settings files (for hook install), the agent instruction file (to measure its size), and the session transcript (context usage only; regular files only, the last 3 MB at most).
- Writes: wiki pages and log, its state folder, and the `hooks` entries in per-folder agent settings files (`hooks`, and `new` for project pages). The `hooks` command only registers hooks; it changes no other setting.
- Wiki, log, raw, state and settings paths go through one check: a target that is itself a symbolic link is refused, and the target (or its nearest existing parent) must resolve under the project root. On Unix, files are also opened with `O_NOFOLLOW`, so a final path component swapped for a link after the check is refused by the operating system; atomic-write temp files are created with `create_new` after any leftover is removed. `O_NOFOLLOW` covers only the last path component: a parent folder swapped for a link between the check and the use is not prevented, and on a platform where the flag value is not known to the tool (anything other than macOS and Linux on x86, arm, aarch64, riscv64) only the check remains.
- File permissions (Unix): files the tool creates in its state folder (state, usage log, locks, `ack` file, hook-line marks) are created with mode 0600 and the state folder with 0700; an older state file with wider permissions is narrowed to 0600 when opened. Wiki pages, `log.md` and agent settings files keep the default permissions of your umask. The `ack` reason is stored on purpose (it is the record of why nothing was written), so it is protected by those permissions only.
- Resource limits: a wiki page larger than 4 MB is skipped with a warning (lint reports it as a warning), at most 20,000 pages are loaded, directory walks stop at depth 16 and 100,000 entries, other files the tool reads are capped at 64 MB, and lock waits give up after 30 seconds with an error.
- Error messages show paths relative to the project root; a path outside the root is reduced to its file name. The one absolute path the tool still prints is its own executable, in hook hints that tell the agent how to run `lint`; it can contain your user name, and it reaches the model provider as part of the conversation.
- Session ids are sanitized before being used in file names; hook input size is capped; hook errors never break the session.
- Hook commands quote the binary path with single quotes, so spaces and `$()` in the project path are not interpreted by the shell. If the environment variable `WIKI_HOOK_BIN` (an absolute path) is set when `hooks` runs, that path is written instead of the in-project one, and the project root is passed as `WIKI_GAME_ROOT`.

## What leaves the machine

The tool sends nothing. But the agent sends its conversation to its model provider, and that includes:
- lines injected by hooks: the tool never injects whole page bodies, but it does inject selected lines such as the resume point, open goals, recent log titles and page summaries,
- any wiki page or file the agent reads,
- stop-hook reasons.

So the wiki is not a safe place for secrets. Treat it like source code that a cloud model will read.

## Recommendations for adopters

- Keep API keys and personal data out of the wiki and the log; scan before committing.
- Keep the state folder out of version control. It holds per-session data and a usage log. The usage log records only the source, size estimates and a short fixed reason; for shell commands it keeps the sub-command kind and the command length, and for searches the pattern length, never the command line or pattern text. Logs written by older versions may still contain command lines, so delete the old state folder before publishing a project.
- Hook commands run with your user's permissions. Install the executable in a user-owned path that the agent cannot write to (for example `<TRUSTED_BIN_DIR>/wiki-game`), not inside the project, and point the hooks at it with `WIKI_HOOK_BIN`. If it sits in a folder the agent can edit, the agent (or injected text) could replace it and run arbitrary code at the next hook.
- Do not enable the hooks on an untrusted wiki (someone else's repository or a pull request). Wiki text is injected into the agent's context, so a hostile page can carry a prompt injection.
- If your agent runs in a permissive mode, rely on its deny lists or guard hooks; this tool is not a sandbox.

## Known limitations

- The "was it recorded" check (`ack`, log seal) relies on command strings and output wording, so a determined agent can bypass it.
- Edits made outside the tool race with the tool's own writes; a concurrent direct edit can be overwritten.
- The symbolic-link check has a check-then-use window for parent folders (see above); only the final path component is protected by `O_NOFOLLOW`.
- File permissions and `O_NOFOLLOW` apply on Unix only (the tool is Unix-only today). On a shared machine, 0600/0700 does not protect against the same user or root.
- Old usage-log lines written before this change are not rewritten.
- Reporting a vulnerability: see [SECURITY.md](../../SECURITY.md).
