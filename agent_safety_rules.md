# Standing rules for every doc_editor agent (read first)

Repo: ognastack/doc_editor, a Rust workspace. Leave /home/user/core, /home/user/doc_cloud, /home/user/ognastack and /home/user/doc_editor_readme alone.

## Layered architecture (must respect)
storage (doc_storage) → markdown (doc_markdown, pure, NO I/O) → kernel (doc_kernel) → plugin_host → ui (doc_ui) → app (doc_app).
- Lower layers never depend on higher ones.
- doc_app goes through doc_ui.
- Leaf crates stay leaves: doc_api, doc_agent and doc_terminal depend on no other workspace crate.
- Pure logic (diffing, policy decisions) goes in the lowest layer that fits, usually doc_kernel. UI state goes in doc_ui/src/state, views in doc_ui/src/views.

## Build (shared target dir, limited disk)
- The shell cwd resets after every command: always `cd <your worktree> && ...`.
- Before EVERY build or test run: `find crates examples -name '*.rs' -exec touch {} +`. Other worktrees share the target dir and crate hashes collide.
- Prefix: `CARGO_TARGET_DIR=/home/user/doc_editor_files/target CARGO_INCREMENTAL=0 cargo +1.99.1 <cmd> --locked -j 3`.
- Checks before you call the work done, all must pass:
  - `cargo +1.99.1 fmt --all --check`
  - `test --workspace`
  - `check -p doc_app`
  - `clippy --workspace --all-targets -- -D warnings`, if CI runs clippy (look at .github/workflows)
  - the wasm example build as in CI
- New dependencies: add them to the right crate's Cargo.toml, then let cargo update Cargo.lock with a build without `--locked`, once.
- If disk fills: delete only test executables in /home/user/doc_editor_files/target/debug/deps with no extension, named doc_editor-*, doc_ui-* or bundled_fonts-*, older than about 2 hours. Never delete rune rlibs or anything in target/release.

## Git
- NEVER use `git stash`: it is shared across worktrees.
- Commit on your branch with messages that end with:

  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: https://claude.ai/code/session_011dApqtjvdJPbm9zpPFcJjR

- No model names in code, comments or commits.
- Do NOT push or open PRs; the coordinator does that.

## Testing (the user insists)
- Unit tests for each layer.
- AND end-to-end through the real UI: doc_app has a scenes system (crates/doc_app/src/scenes) that drives AppState and renders screenshots. Add scenes for every new screen and state. Render them and LOOK at the PNGs (Read tool) to confirm they look right.
- For agent flows there is a fake ACP agent: crates/doc_agent/src/bin/doc-agent-fake.rs.
- For the API there is a real client: doc_api::Client and the doc CLI (crates/doc_cli), and tests in crates/doc_ui/src/state/api.rs show how to drive it.

## Style
- Match the surrounding code: doc comments on public items, small focused functions, user-facing strings in plain words.

## Never publish secrets or personal data
The repo is public. Anything pushed, or written to an issue, PR, comment, review or release, is public at once and stays in history.
- Never put a secret in a commit, a branch, the log, or any GitHub text: no API keys or tokens of any provider (Claude/Anthropic, Gemini/Google, OpenAI, AWS or any S3-compatible service, GitHub, ...), passwords, private keys, session cookies, `.env` contents, or URLs with a password in them.
- No personal data either: no email addresses (other than noreply ones), names, or home or machine paths beyond `/home/user/...`.
- Tests and docs use placeholders that are obviously fake, such as `sk-test-PLACEHOLDER` or `<your-key>`. Never paste a real value to "show the format".
- Before quoting command output, a log, an environment dump or a config file into an issue or PR, check it for secrets and redact them.
- Every cycle clone has a gitleaks pre-push hook. If it blocks a push, remove the secret from the commits themselves (amend or rebase your own unpushed commits); a fix commit on top still publishes it. Never bypass the hook (`--no-verify`) and never edit it.
- If you think a secret has already been published, stop and report it to the coordinating task. Don't try to clean it up yourself.
