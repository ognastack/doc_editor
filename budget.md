# Cycle budget plan (written by the CTO task)

## 2026-12-31 (Bogotá), read 2027-01-01T00:13Z
- Weekly usage: 0.92 used, 0.08 remaining; resets 2027-01-04 07:00 Bogotá. 5-hour window: 0.03.
- Nights left until the reset: 4 (Thu–Sun). Tonight's allowance: 0.08 / 4 = 0.02.
- Measured: last night's Full cycle, plus the day's requested work (the UX stage's first run, the PM run and interactive changes), went from 0.74 to 0.91, about 0.17. Stage-by-stage split not measurable (too few rate-limit events).
- **Level: Minimal.** The allowance is below even Minimal (0.06 + 0.01 security), but the development cycle always runs while more than 0.02 remains. Expect Hold on Saturday or Sunday once the budget reaches 0.02.
- Triggers changed: research off (so triage and the PM don't run), code review off, QA off, UI/UX off, developer once (9:37 pm). Release and security stay on. Retro untouched (not Saturday).

## 2026-12-30 (Bogotá), read 2026-12-31T00:13Z
- Weekly usage: 0.74 used, 0.26 remaining; resets 2027-01-04 07:00 Bogotá. 5-hour window: 0.01.
- Nights left until the reset: 5 (Wed–Sun). No reserve, as the user asked.
- Tonight's allowance: 0.26 / 5 = 0.052.
- Estimated costs (placeholders, nothing measured yet): Full 0.21, Lean 0.09, Minimal 0.06.
- **Level: Minimal.** The allowance is below even Minimal, but the development cycle always runs while more than 0.02 remains.
- Triggers changed: research off (so triage and the PM don't run), code review off, QA off, developer once (9:37 pm). Release stays on. Retro untouched (not Saturday).

## 2026-12-30 override by the user, 2026-12-31T00:23Z
- The user asked for a **Full** cycle tonight, even if later nights get nothing. Research, code review and QA were turned back on, and the developer runs twice again (9:37 pm and 12:37 am).
- Estimated cost: about 0.21, which leaves about 0.05 for Thu–Sun. Expect Minimal or Hold on those nights. Measure tonight's real cost per stage in the next run.

## Cost table (fraction of the weekly budget)
| Stage | Measured | Estimate used |
|---|---|---|
| whole Full night (incl. daytime work) | ~0.17 (2026-12-30) | 0.21 |
| research + triage + PM | — | 0.04 |
| developer run | — | 0.05 |
| code review | — | 0.03 |
| release | — | 0.01 |
| QA | — | 0.03 |
| retro | — | 0.03 |
| UI/UX (Tue, Sat; + triage and PM when it files) | — | 0.04 |

No stage has run under this schedule yet, so nothing could be measured. Tomorrow's run measures tonight's developer run and release.

## Security stage (added 2026-12-30 at the user's request)
- `trig_018h5fVGupdD9bYBN3U7pPcn`, daily at 6:41 am Bogotá: secrets and personal-data leak scan. Placeholder cost: 0.01 a night.
- **Always on, at every level including Hold.** The CTO never disables it; count its 0.01 before planning the other stages.

## UI/UX stage (added 2026-12-31 at the user's request)
- `trig_013pnBPdZvdBfYUamj6zGDDZ`, Tuesdays and Saturdays at 7:43 pm Bogotá: designs the user experience (themes, flows, buttons, wording, accessibility) and files `ux` issues. It fires triage, and so the PM, only when it files issues. Placeholder cost: 0.04 a run, including that triage and PM.
- The CTO may toggle its `enabled` flag like the other optional stages: off at Minimal and Hold, on at Lean and Full.
