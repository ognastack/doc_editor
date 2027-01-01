# Stage Index & Schedule (`America/Bogota`)

Running natively on **Antigravity scheduled tasks** across both **day and night** (Full cadence, no CTO/planner stage). Same-stage slots share a single multi-hour cron trigger with `skip_if_still_running: true` so no stage can collide with itself.

Every PR merged by Developer or Code Review must pass independent **adversarial review** (`stages/reviewer.md`) and **adversarial testing** (`stages/adversary.md`) subagents on the final head commit.

| Stage | Prompt | Trigger / Cadence (`America/Bogota`) | Downstream handoff / Subagents |
|---|---|---|---|
| Research | `stages/research.md` | Mon, Wed, Fri 7:43 pm (`43 19 * * 1,3,5`) | Fires **Triage** (`one_off` +2m) |
| UI/UX Designer | `stages/ux.md` | Tue, Sat 7:43 pm (`43 19 * * 2,6`) | Fires **Triage** (`one_off` +2m) |
| Triage (midday) | `stages/triage.md` | Daily 12:17 pm (`17 12 * * *`) | Fires **Product Manager** (`one_off` +2m) |
| Triage (Thu & Sun eve) | `stages/triage.md` | Thu, Sun 7:43 pm (`43 19 * * 4,0`) | Fires **Product Manager** (`one_off` +2m) |
| Product Manager | `stages/product.md` | Fired twice daily by Triage (~12:30 pm & ~8:00 pm; Sunday evening runs weekly deep pass) | — |
| Developer (6×/day) | `stages/developer.md` | Daily 12:37 am, 7:37 am, 10:37 am, 1:37 pm, 5:37 pm, 9:37 pm (`37 0,7,10,13,17,21 * * *`) | Spawns adversarial `stages/reviewer.md` + `stages/adversary.md` subagents |
| Code Review & Deps (2×/day) | `stages/code-review.md` | Daily 2:47 am, 3:47 pm (`47 2,15 * * *`) | Spawns adversarial `stages/reviewer.md` + `stages/adversary.md` subagents |
| Release (2×/day) | `stages/release.md` | Daily 4:13 am, 5:13 pm (`13 4,17 * * *`) | Fires **QA** (`one_off` +2m) on new prerelease (`.2` suffix for afternoon) |
| QA | `stages/qa.md` | Fired by Release after each new prerelease | — |
| Security | `stages/security.md` | Daily 6:41 am (`41 6 * * *`) | Private alert in Antigravity reply if real finding |
| Retro | `stages/retro.md` | Sundays 6:17 pm (`17 18 * * 0`) | Updates `"Retro findings"` before Sun evening Triage/Product |
