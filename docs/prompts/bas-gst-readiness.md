# Prompt: is the GST in this BAS period ready to prepare?

Use with the [`close-review` skill](../../packages/monthly-close-control-plane/skills/close-review/SKILL.md)
installed and `close-control` on your PATH. It asks one question before a BAS
is prepared: does the GST recorded this period sit where the period's sales and
purchases say it should, after the settlements you declare?

## You supply

- 2 trial balances in the canonical CSV `xero-trial-balance-export` writes: one
  at the last day of the BAS period (current) and one at the last day of the
  period before it (prior), for the same tenant.
- A GST mapping (`AccountID,GSTClass`) classing each account that moves, and a
  settlements declaration listing each BAS payment, refund and clearing journal
  posted to the GST accounts in the period, or a header alone if there were
  none. [GST reasonableness](../../packages/monthly-close-control-plane/README.md#gst-reasonableness)
  gives both formats.
- A new, empty output folder outside any Git checkout.

## Prompt

```text
Use the close-review skill. Run close-control review on these files:
current trial balance <current.csv>, prior trial balance <prior.csv>,
--gst-mapping <gst_mapping.csv>, --gst-settlements <gst_settlements.csv>,
--require-control gst_reasonableness, output folder <new folder>.
Use the tool's default tolerances.

From the verified pack only, tell me:
1. overall_status, the exit code and the count of BLOCKED and REVIEW exceptions;
2. every gst_reasonableness exception with its reason and reviewer_action,
   copied exactly;
3. any trial_balance_integrity or period_comparison exception, since either
   means the GST figure rests on an incomplete ledger;
4. every control in controls_not_run and the state of each required control.
Then list, as open items for me, what must be explained before the BAS is
prepared. Do not compute BAS labels, judge GST treatment or suggest a journal.
```

## What comes back

An answer drawn only from `close-review-pack.json` and `exceptions.csv`. A
`gst_reasonableness` exception is a lead, not an error: the control compares
net GST movement with 1/10 of taxable sales less 1/10 of creditable purchases,
and it relies on your mapping and declaration, which it cannot verify. A clean
result says the recorded GST is consistent with those inputs, not that the BAS
is right. Drafting the labels is a separate step:
[`close-control bas`](../../packages/monthly-close-control-plane/docs/bas-workpaper.md).

## Before handing the draft to a reviewer

Keep the trial balance check above separate. For a BAS handover, supply the
original line export directly from the source system, the working ledger,
the tax code map and the actual draft statement. Run this second check
outside the checkout with the same tenant, dates, currency and basis.

```text
Record the export origin and reconcile its row count and control totals
to the source report. Stop if the independent export or the period start
is missing. A second copy of the working ledger cannot establish origin.

Run close-control bas --ledger <working.csv> --source-ledger <original.csv>
--tax-codes <map.csv> --currency <currency> --period-start <YYYY-MM-DD>
--period-end <YYYY-MM-DD> --basis <cash or accruals> as one command.

Keep the exit code, output, input digests and period together. Confirm
source_sha256.source_ledger matches the retained original. If the command
fails, the digest is missing or wrong, or the result is REVIEW or BLOCKED,
return the work to the preparer. List every affected LineID and reason.
Keep an unmatched or unplaced line open even if net GST balances.

Check the actual statement stage and accounting basis against the
declarations. Include period_start and period_end in self_review.json
for the BAS profile. Require each skipped control in scope. If evidence
is missing or inconsistent, say what is missing and stop the handover.
Do not infer lodgement or approval from PASS or READY.
```

For example, swapping the treatment of 2 purchases of $1,375 can move
$125 of GST each way. A net $425 still reconciles. Both line differences
require review. After a correction, repeat the affected comparisons
against the retained original and regenerate the readiness evidence.
