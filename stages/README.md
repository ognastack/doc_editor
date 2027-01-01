# Stage Index & Schedule (`America/Bogota`)

Running natively on **Antigravity scheduled tasks** at Full cadence (no CTO/planner stage).

| Stage | Prompt | Trigger / Cadence (`America/Bogota`) | Downstream handoff |
|---|---|---|---|
| Research | `stages/research.md` | Mon, Wed, Fri 7:43 pm (`43 19 * * 1,3,5`) | Fires **Triage** (`one_off` +2m) |
| UI/UX Designer | `stages/ux.md` | Tue, Sat 7:43 pm (`43 19 * * 2,6`) | Fires **Triage** (`one_off` +2m) |
| Triage | `stages/triage.md` | Fired by Research & UX + Thu, Sun 7:43 pm (`43 19 * * 4,0`) | Fires **Product Manager** (`one_off` +2m) |
| Product Manager | `stages/product.md` | Fired nightly by Triage (includes Sunday deep pass) | — |
| Developer (early) | `stages/developer.md` | Daily 9:37 pm (`37 21 * * *`) | Uses `stages/reviewer.md` via `invoke_subagent` |
| Developer (late) | `stages/developer.md` | Daily 12:37 am (`37 0 * * *`) | Uses `stages/reviewer.md` via `invoke_subagent` |
| Code Review & Deps | `stages/code-review.md` | Daily 2:47 am (`47 2 * * *`) | Uses `stages/reviewer.md` via `invoke_subagent` |
| Release | `stages/release.md` | Daily 4:13 am (`13 4 * * *`) | Fires **QA** (`one_off` +2m) on new prerelease |
| QA | `stages/qa.md` | Fired by Release | — |
| Security | `stages/security.md` | Daily 6:41 am (`41 6 * * *`) | Private alert in Antigravity reply if real finding |
| Retro | `stages/retro.md` | Sundays 6:17 pm (`17 18 * * 0`) | Updates `"Retro findings"` before Sun Triage/Product |
