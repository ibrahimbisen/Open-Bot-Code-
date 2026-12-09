# Rules for every Rust-migration agent

- Work ONLY in this folder: /Users/ibrahimbisen/CodeBot/Shared/open-bot-code-rust (git worktree, branch `rust-rewrite`).
  NEVER write to the current app at /Users/ibrahimbisen/Library/CloudStorage/CloudSync-CloudSync/Applications/Open Bot Code/CodeBot.
  You may READ it (its node_modules is symlinked here as `node_modules`; that symlink is untracked: never commit it).
- Read first: docs/rust-migration/plan.md, docs/rust-migration/runtime-pattern.md (tokio pattern: follow it),
  docs/rust-migration/status/*.md (what others did), AGENTS.md, .claude/CLAUDE.md, the relevant .claude/codebase maps.
- Own only your crate directory `crates/<yours>/` and your adapter `src/main/rust-bridge/<yours>.ts` (and files your brief names).
  Root Cargo.toml has `members = ["crates/*"]`: new crates join automatically. You may append [workspace.dependencies] lines; never remove others' lines.
  Do not edit other crates or shared files (`src/main/rust-bridge/index.ts`, `package.json`) unless your brief says so.
- This Mac has 8 GB RAM and runs many agents. Run EVERY heavy command (cargo build/check/test/clippy, vitest, typecheck, tauri dev/build,
  browsers) through `/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh <command...>`, one at a time.
  Use the ONE shared target dir outside the repo (builds are serialized by the lock, so sharing is safe and saves disk): `export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared`.
  The disk is nearly full: also `export CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only`,
  never build release unless your brief asks. Never delete the shared target dir. If the disk has under 3 GB free (`df -h ~`), stop building and report it.
- Everything new stays behind a feature flag that is off by default. Cross-platform code only (macOS, Windows, Linux).
  No calls to upstream servers. Spend no real model tokens except tiny haiku smoke tests your brief allows.
- Use Haiku subagents (Agent tool, model "haiku") only for mechanical work: reading/summarizing many files, repetitive conversions,
  fixtures, i18n strings. Do design and hard parts yourself.
- Commit your own files on branch `rust-rewrite` when a piece works (small commits, message prefix `rust:`; end each message with
  `Co-authored-by: CodeBot <codebot@users.noreply.invalid>`). Never commit `node_modules`, build output or other agents' files. Never push.
- In zsh quote grep --include globs; if grep shows nothing on a file, use /usr/bin/grep.
- Before you finish: leave your code compiling, write/refresh `docs/rust-migration/status/<your-id>.md`
  (done, next steps in order, open problems, how to run tests), and give a final report of max 200 words in plain words.
- Shared staging area: all agents share one git index. Commit ONLY your own paths with `git commit -m "..." -- <your paths>` (pathspec form, so other agents' staged files stay out). Never `git add -A`/`git add .`/`git commit -a`.
