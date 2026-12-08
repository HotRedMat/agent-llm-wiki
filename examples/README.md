# Examples

- `claude-settings.hooks.json`: hook settings sample. Replace `<WIKI_ROOT>` with your project root and `<TRUSTED_BIN_DIR>` with a directory you own that the coding agent cannot write to (install the `wiki-game` executable there, not inside the project). Both paths sit inside single quotes; a path that itself contains a single quote must be written as `'\''`. Instead of editing by hand you can run `WIKI_HOOK_BIN=<TRUSTED_BIN_DIR>/wiki-game WIKI_GAME_ROOT=<WIKI_ROOT> wiki-game hooks`, which writes the same commands and quotes them for you.
- `wiki-seed/`: template copied by `wiki-game init` (expects the binary at `<dir>/bin/wiki-game` and the seed at `<dir>/wiki-seed`).
- `sample-wiki/`: fictional wiki created by `init`; use it with `WIKI_GAME_ROOT=$PWD/examples/sample-wiki`.
