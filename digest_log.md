# doc_editor digest log (scheduled tasks append here; the morning digest reads it)

## 2026-12-30T07:55Z triage
- The first run classified all 18 open issues: no P0, 5 P1, 8 P2, 5 P3. The list is in #85.
- Top: #77, #69, #81, #70, #73. Nothing to close.

## 2026-12-30T09:18Z developer
- Picked #77 as the top P1 and the smallest. PR #87 merged as 775f8cc and #77 is closed.
- The review found 8 real issues (1 high), all fixed. Follow-up: #86 (the agent's shell and fetch reads aren't counted).
- Next: #69.

## 2026-12-30T13:19Z release check
- PR #88 merged (bbe55e8): the Linux ARM64 release build fixed. Dry run 52745713024: all 4 platform builds pass (macOS on its re-run, after no runner the first time).

## 2026-12-30T14:32Z release (manual)
- v0.10.0-nightly.20261230 not published: macOS ARM64 got no GitHub runner twice (capacity). Linux and Windows built. The user chose to wait for the 4:13 am nightly.

## 2026-12-30T15:20Z setup
- The cycle state moved to the claude/cycle-state branch (this log, the agent rules, bootstrap.sh and log.sh), so the stages survive a fresh container.

## 2026-12-31T00:14Z cto
- Usage: weekly 0.74 (resets Mon 2027-01-04 07:00 Bogotá), 5-hour 0.01. 5 nights left, allowance 0.052 a night.
- Level: Minimal (developer once at 9:37 pm, release). Research, code review and QA turned off; developer set to one run. Nothing measured yet.

## 2026-12-31T00:23Z cto
- User override: a Full cycle tonight (research, triage, PM, developer twice, code review, release, QA), even if later nights get nothing. Estimated cost ~0.21 of the 0.26 left.

## 2026-12-31T00:32Z setup
- Usage optimizations: research now runs Mon, Wed and Fri only, with its agent on Sonnet; on other Full nights the CTO fires triage. The developer sizes its review (one reviewer for small, low-risk changes; builds small changes itself) and uses one fallback check-in. Code review skips agents for dev-nightly PRs already reviewed, and its agents run on Sonnet except for security work.
- Not applied: fresh sessions per stage. A test fresh session had no repo access and no scheduling tools, so stages stay in the shared session. The test task trig_01NG2UHx8Das3mVMirf8xeJJ is disabled; deleting it was blocked by auto mode.

## 2026-12-31T00:47Z research
- Filed #90 (standard Markdown links between notes are missing from backlinks, the graph and link checks, and break on rename; a data-integrity problem), #91 (an API for agents to cite a paragraph with a block link) and #92 (rename or merge a tag). Research agent ran on Sonnet.
- Not filed: comments for agents (overlaps #72), unlinked mentions (after aliases in #73), image sizing (low). No product research requests yet, because there's no vision issue. Nothing urgent. Triage fired.

## 2026-12-31T00:48Z triage
- Top: #69, #90 (new: Markdown links missing from backlinks and broken on rename), #81, #89, #70, #73. No P0.
- New issues ranked: #90 P1, #86 P2, #91 P2, #92 P2; #89 kept at P1. #77 closed by #87. Nothing to close. PM fired.

## 2026-12-31T00:49Z product
- First run: created the vision issue #93 (5 themes, market signals, Not doing, decisions, research requests). Audited theme 1 (reviewing agent edits): gaps are #62, #66, #91, plus agent-actionable comments (noted, not filed).
- Priority call: #91 P2 → P1 (pm-set; small, pairs with #89). Product fit posted on #90, #91 and #92. Acceptance criteria written for #69 and #90, the next two the developer picks.
- Closed: #24 (local AI runtime) and #25 (semantic memory), both on the Not doing list. No retro findings yet; no gap issues filed.

## 2026-12-31T02:09Z setup
- Added the security stage (daily at 6:41 am): a gitleaks scan of all branches and of new GitHub text, for any kind of secret (AI providers, AWS and S3-compatible, GitHub, passwords, private keys) and for personal data. Real findings go only to the user, never to a public issue.
- Added a guard: bootstrap installs gitleaks v8.30.1 and a pre-push hook in every cycle clone, with a "never publish secrets" section in agent_safety_rules.md. Baseline: 5 false positives (test fixtures). First full scan: clean.

## 2026-12-31T04:17Z developer
- Picked #69 (P1 security, top of triage, acceptance criteria written): agent changes to agent instruction files (CLAUDE.md, AGENTS.md, GEMINI.md, SKILL.md…) always wait for the user. PR #95.
- Review (2 reviewers): fixed a symlink bypass, Unicode case folding, the missing AGENT.md, log marks, wording, rename lists, the doc guide/MCP text and test gaps. Skipped the double rename planning (minor). Follow-up #94 (trust for nested files).
- Merged 33e5606; #69 closed; main green at 33e5606.

## 2026-12-31T08:12Z developer
- Second run: picked #90 (P1, next in triage, acceptance written): Markdown links between notes now count everywhere and follow renames and moves; the tree rename now rewrites both link styles. PR #97.
- Review (2 reviewers): fixed parsing in code and comments, unsafe rewrites in tables, missed links, escapes, O(n²) folder renames (31 s → 3.4 s for 2000 notes), unsafe names and failure reporting. Two Windows-only test fixes. Follow-up #96.
- Merged 0d55cc5; #90 closed; main green at 0d55cc5.

## 2026-12-31T09:14Z code review
- Scope: #95 (security, reviewed in full on the default model) and #97 (file storage and rename paths, reviewed in full); nothing else unreviewed. Architecture and layering held in both; no high-severity findings.
- Fixed in review-fix PR #99, merged (73c31f8):
  - From #95: agent config files outside hidden folders (opencode.json) and every file of a skill now always ask; the skills symlink check is case-insensitive; `vault.info` returns `always_asks`, the single source for `doc info` and `doc guide`; the `@path` import limit is documented.
  - From #97: relative Markdown links in embed cards resolve from the embedded note; Cmd/Ctrl+click on a Markdown note link opens a window; outgoing-link dedup includes the link kind.
- Filed and commented: #96 also covers folder renames that break links to non-note files; #94 should consider `@path` import targets; #100 is a flaky Windows timing test in doc_agent (failed once, green on re-run).
- Dependencies: cargo audit found no vulnerabilities; chrono and ttf-parser are unmaintained with no fix, filed as #98. No routine updates (not Saturday).
- main green at 73c31f8.

## 2026-12-31T09:58Z release
- Published prerelease v0.10.0-nightly.20261231 from main 73c31f8, with every platform's assets: https://github.com/ognastack/doc_editor/releases/tag/v0.10.0-nightly.20261231. The macOS runner was available this time.
- Release edits are blocked for this session type (403), so the body stays auto-generated; the written notes are in releases/v0.10.0-nightly.20261231.md on this branch. QA was fired.

## 2026-12-31T10:17Z qa
- Tested v0.10.0-nightly.20261231 (Linux x86_64 tar.gz, checksum OK): issues found, safe to install with care. 5 journeys and #69/#90 "Done when" checks passed; nothing reopened.
- Filed: #101 (urgent: panel approval card hides part of a change), #102 (preview sync on long notes), #103 (cut-off panel text), docs #104, ideas #105 and #106.
- Not tested: macOS, Windows, ARM64, .deb install, real Claude/Gemini agents (fake agent only), plugin themes, Ctrl+click opening a window (synthetic clicks here may not carry modifiers).

## 2026-12-31T11:43Z security
- Scanned 496 commits across all branches and 110 GitHub text items since 2026-12-24: 0 real findings. One email match was a made-up address in a link test; no baseline changes.
- Guard OK: the pre-push hook is in both clones, gitleaks runs, and no `--no-verify` was used. Filed #107 to add a gitleaks job to CI.

## 2026-12-31T19:51Z ux
- First UI/UX run, started by the user: area 1, themes and visual design. Rendered 9 scenes (Classic dark and light, the teal accent, Modern, Prism, the Agent panel and the Appearance window) and measured text contrast.
- Filed #108 (missing-note links measure 2.6:1 and faint text 3.5:1 in light themes) and #109 (the disabled Start looks like the main action in the Agent panel), and commented on #76. Wrote the guide's principles and design system (ux/README.md).
- Snap rendering used the local build of the release commit, because the release binary's `--snap` hangs under Xvfb. Triage was fired.

## 2026-12-31T19:52Z triage
- Run started by the UI/UX stage. New P0: #101 (the approval card hides part of a change while Apply stays enabled; QA reproduced it).
- Top: #101, #103, #89, #91, #107. Ranked the 13 new issues (#94–#109); #108 and #109 moved from `area:ui` to `area:themes` and `area:agent`.
- Nothing to close. The product manager was fired.

## 2026-12-31T19:55Z product
- Roadmap created for the user's topic, Store vaults in an S3 bucket: #110, with 6 steps (#111–#116). Step 1 (#111, connect an account, key in the OS keyring) is at P2 as the user asked; the rest wait at P3. Plugin hosting is next.
- First plugin idea: #117 (Sources block for research notes), plus its plugin API gap #118 (read the vault index).
- Acceptance criteria written on #101 (the P0) and #103. No priority calls needed beyond triage's; nothing closed. No new research or retro findings.
- Audited theme 2 (agents working safely): #69, #95 and #99 shipped. Still missing: #94, #81, #70, #86, #78 and `@path` imports.

## 2027-01-01T00:14Z cto
- Weekly usage 0.92 (resets 2027-01-04 07:00 Bogotá, 4 nights left), 5-hour 0.03. Allowance 0.02 a night: **Minimal**.
- Research, code review, QA and UI/UX off; developer once (9:37 pm); release and security on.

## 2027-01-01T03:57Z developer
- Picked #101, the P0 (type:security): the approval card could hide part of a long word while Apply stayed enabled. PR #120 merged; #101 closed; main green at d01061e.
- Diff rows wrap inside long words, and "no newline at end" has its own row. Two reviewers (code and safety, UI and docs) found the same clipping on the rename paths, the review title and the permission card; fixed in the PR. The permission card's 40-row limit, pre-existing, is filed as #119.
- CI exposed a date-dependent digest on the `file-*` scenes, which followed the fixture files' modified time and broke on 2027-01-01. Fixed with a fixed time in those scenes, which unblocks the release.

## 2027-01-01T09:41Z release
- Published https://github.com/ognastack/doc_editor/releases/tag/v0.10.0-nightly.20270101 (all 4 platforms): the approval card shows every change in full (#101, #120).
- Editing the release page is blocked for this session type, so the notes are in releases/v0.10.0-nightly.20270101.md on the state branch. QA was not run (turned off in tonight's Minimal plan).

## 2027-01-01T11:42Z security
- Clean: 514 commits on every branch and 43 GitHub items changed since the last scan; 0 secrets, 0 personal data, no new false positives.
- Guard OK: the pre-push hook is in both clones, gitleaks runs, and no bypass was used. The CI job is still open as #107.

## 2027-01-02T03:30Z developer
- #140 (P1 security: the review window offered Apply with pages past 400 rows unseen), picked as the top P1 with nothing active. Moved it to `active` with the new rule.
- PR #147: tracks the rows drawn per proposal revision; Apply and `press_apply` require every row drawn and every long line opened. The README states both 400 limits.
- Review: 2 reviewers, 11 comments, all answered and resolved. Fixed a High they found (Agent-panel cards read the window's page of another change), plus page clamping, cleanup and wording. 3 were not changed, with reasons.
- Merged at af3170f; main green; #140 closed and no longer active.
