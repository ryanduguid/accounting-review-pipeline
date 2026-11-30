# Disclaimer

xero-trial-balance-export pulls a read-only trial balance from the Xero
Accounting API and writes it to CSV. It does not provide professional advice.

An export can be wrong, incomplete, stale, or unsuitable for a given set of
facts. Xero report shapes, OAuth scopes and API behaviour change, and a run
reflects only the ledger at the moment it was fetched. Reconcile every export
against the source ledger before relying on it, and keep professional
judgement with a qualified practitioner.

The tool requests the read-only `accounting.reports.trialbalance.read` and
`accounting.settings.read` scopes, so it cannot write to any ledger. It does not post journals, lodge a BAS or a
tax return, lock a period, make a payment, or send client correspondence.
Those remain authorised human actions.

`accounting.settings.read` reaches more than the tool uses. Xero's scope list,
checked on 30 November 2026, gives it read-only access to the organisation's
accounts, branding themes, currencies, items, invoice reminders, organisation
details, tax rates, tracking categories and users, including each Xero user's
name, email address and role. The tool calls only `GET /Organisation`, whose
reply carries the organisation's legal name, tax and registration numbers,
addresses and phones, and keeps 3 fields from it: base currency, GST basis and
country code. Anyone holding the
stored token has the scope's full reach, so the token cache needs at least the
care it needed before.

The local environment file and the token cache both hold credentials. Treat
them like passwords, keep the clone inside your own user profile, and never
commit them. Do not publish client trial balances, private tax records, TFNs,
Medicare numbers, bank details, identity documents, or other sensitive
personal information in issues, pull requests, examples, tests, or repository
content. The sample output in this repository is fabricated.

See [LICENSE](LICENSE) for copyright and [SECURITY.md](SECURITY.md) for
vulnerability reporting.
