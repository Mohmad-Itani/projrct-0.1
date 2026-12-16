# Wabi core - projrct-0.1

This repository contains the Rust and React foundation for Wabi's offline,
SQLCipher-backed licensing, authentication, customer, scheduling, inventory,
POS, and accounting workflows.

## License integration

`LicenseVerifier` accepts a PEM-encoded RSA-4096 public key from the
application composition layer. The corresponding private signing key must be
generated and retained by the license issuer; it must never ship with the
application. The `.wabi_lic` JSON has a `payload` object (`hwid`, RFC 3339
`created_at`, and lowercase `edition`) and a base64-encoded RSA-PSS/SHA-512
`signature` over the compact JSON serialization of that payload. The verifier
rejects invalid signatures and device mismatches without terminating the
process.

Native platform adapters must obtain hardware identifiers using supported OS
APIs and pass them to `HardwareIdentifiers`. Keep the collection transparent
and document it for users; these identifiers are sensitive device data, not
secrets. The `Wabi` suffix is domain separation, not a cryptographic secret.
No platform collector or issuer private key is included in this library.

Construct `AppState` with a valid license before starting the Tauri runtime.
The IPC login handler rechecks the license on each invocation; other IPC
commands added by the host application must follow the same gate.

## Database setup

Create a cryptographically random 16-byte `database_salt` once per installation
and persist it securely outside the encrypted database. Pass it, the user's
master password, and the HWID to `AppState::initialize`. The key derivation
uses Argon2id (64 MiB, four iterations, four lanes, 32 bytes). The master
password and HWID are combined as Argon2 input; the persistent random salt
prevents using the public HWID as the sole salt. Losing the salt makes the
database unrecoverable.

The initialization DDL is in `sql/init.sql`. SQLCipher PRAGMAs are applied
immediately after the derived raw key is set. `kdf_iter` and
`cipher_kdf_algorithm` are retained for SQLCipher compatibility; the database
key itself is already derived by Argon2id.

## Authentication

User password hashes use Argon2id with the same cost parameters. Failed login
state is persisted in the encrypted database. Lockout begins on the third
failure with `60 * 2^(n-3)` seconds, capped at 24 hours to avoid effectively
permanent account lockout. Permission masks are held as SQLite signed 64-bit
integers and interpreted as raw two's-complement `u64` bits in Rust, preserving
all 64 permission bits.

This crate is a backend core, not a complete desktop executable. The host app
must provide the issuer's real public key, OS hardware adapters, salt storage,
master-password UX, Tauri runtime setup, and authorization checks for each
business command.

## CRM, profiles, and local intelligence

The CRM schema and seed data are in `sql/init.sql`; database initialization
loads this script after SQLCipher has been keyed. The polymorphic profiles are
JSON text validated with SQLite's JSON functions, not a native JSONB type.
Rust's tagged `ClientProfileInput` enum rejects unknown fields and encrypts
sensitive profile values before persistence. SQL indexes support exact
phone, national-ID, and email lookups through keyed HMAC-SHA-256 blind indexes.
Those indexes intentionally reveal equality and frequency patterns; they do
not support prefix or range search.
The signed license edition selects the business mode at startup; startup
rejects a mode change that would strand profiles from another edition.

HKDF-SHA-256 derives separate field-encryption and blind-index keys from the
database key. ChaCha20-Poly1305 uses a fresh OS-random 96-bit nonce and binds
each ciphertext to both its client UUID and field name as associated data.
Attachment bytes are compressed with Zstandard level 9, split into 1 MiB
chunks, and authenticated/encrypted independently. The current attachment
limit is 128 MiB per file. Encryption protects stored data, but cannot prevent
plaintext exposure while authorized data is in application memory or shown
on screen. No software-only design can guarantee protection from a privileged
process-memory dump.

The in-memory trigram/Jaro-Winkler search normalizes the specified Arabic
letter variants and rejects thresholds below 0.82. The 500,000-record,
under-10-ms target has not been benchmarked and is not guaranteed. RFM uses
completed visit/invoice activity, counts frequency over 365 days, and totals
completed invoice value across all available history. It assumes one currency
per local database; there is no exchange-rate conversion. Segment thresholds
and the 30-day default inter-visit interval are initial product defaults, not
validated business rules.

## Desktop frontend and command registration

The React 18/TypeScript workspace is under `frontend/`. Run `npm run dev` for
local frontend development, `npm run typecheck` for type validation, and
`npm run build` for a production bundle. The crate exports
`register_commands(builder)` to register its Tauri IPC handlers; the host must
manage an initialized `AppState` before invoking them. This repository does
not yet contain the host executable, OS-specific hardware collectors, secure
salt storage, or license issuer key, so it is not independently launchable as
a complete Tauri desktop application.

The clinic profile and access controls are privacy-oriented implementation
features, not a claim of HIPAA compliance. Compliance also depends on
deployment, operational safeguards, audit and retention policies, contracts,
and applicable legal review.

## Scheduling and walk-in queue

The scheduling engine persists resource, service-DAG, appointment-segment,
receipt, state-transition, reschedule-history, ledger, and walk-in records in
`sql/init.sql`. Service stages can run in parallel or sequentially with
minimum and maximum inter-stage gaps. Resource occupancy includes each
segment's cleanup buffer and is checked both in the in-memory augmented AVL
interval tree and again inside a SQLite `BEGIN IMMEDIATE` transaction. The
tree is AVL-balanced rather than red-black; the booking API currently selects
the first available candidate resource for each stage and does not backtrack
across all resource combinations.

Working-hours JSON uses UTC weekdays and minute-of-day boundaries. Suggested
starts are evaluated in five-minute increments. Slot rankings penalize
unusable short gaps and reward contiguous packing; these are heuristic
recommendations, not a globally optimal scheduling guarantee. The no-show
model uses Beta(1, 9) smoothing and default logistic coefficients. Its
weather/weekend feature currently reflects weekends only because no weather
provider is integrated. Risk above 0.35 requires at least a 20% service
deposit; the full required deposit must be recorded before confirmation.

Walk-in estimates use the M/M/c model and active-service progress, with
Little's Law also exposed as a utility. The backend exposes deterministic
state transitions and signed, append-only receipt, transition, and ledger
records. The host must create and securely persist the Ed25519 signing key,
manage `AppointmentEngine` in Tauri state alongside `AppState`, and register
the exported scheduling commands. Reusing the same signing key is necessary
to verify persisted ledger entries after restart. Key generation, secure key
storage, multi-window policy, and secondary-monitor placement remain host
responsibilities.

The scheduling workspace supports calendar views, booking suggestions,
rescheduling, queue actions, and a privacy-masked waiting-room window. Its
visual slot and calendar behavior is a client of the Rust engine; it does not
perform an independent conflict check.

## Inventory, lot traceability, and forecasting

Inventory schema and append-only stock movements are in `sql/init.sql`.
Physical quantities and costs are stored as signed 64-bit integers scaled by
1,000,000 (micro-units / micro-currency); Rust calculations use checked integer
or `i128` intermediates for receipts, weighted-average cost, depletion, and
ledger reconciliation. The TypeScript entry forms parse at most six decimal
places and reject values beyond JavaScript's safe-integer range rather than
silently rounding the fixed-point amount. The frontend currently returns at
most 500 products per request; the Rust list endpoint supports pagination.

Retail goods deplete FIFO by receipt time. Other item natures deplete FEFO by
expiry and then receipt time, excluding expired and unreleased batches.
`service_consumable` and `medical_controlled` lots require an expiry. Receipt,
deduction, return, transfer, stocktake adjustments, and appointment BOM
backflush use exclusive database transactions and append signed movements.
The inventory integrity worker checks the keyed BLAKE3 chain, batch balances,
and product on-hand balances every 30 seconds; a detected mismatch locks
inventory operations. The ledger key is derived from the SQLCipher key using
HKDF domain separation. This does not protect against an attacker who can
replace the running binary, database, and key source together.

The inventory workspace includes GS1-128/DataMatrix AI parsing for GTIN (01),
expiry (17), and lot (10), an optional generic newline-delimited serial scale
reader, measured appointment consumption, blind counts, and offline forecasts.
Scale serial formats vary by manufacturer and must be confirmed against each
device before operational use. The blind stocktake interface omits expected
quantities; finalized count and movement records remain auditable.

Holt-Winters forecasts are multiplicative and require at least two seasonal
cycles. Safety stock uses the supplied demand and lead-time standard deviations,
an Acklam inverse-normal approximation at the configured 99% service level,
and an EOQ calculation using the submitted fixed-point costs. Forecasting is
an explicit offline request; it does not fit supplier-specific lead-time
distributions from history. Low-stock draft orders are generated only when
stock is at or below reorder point. Modified-Z anomaly scanning is explicitly
invoked from the UI and stores encrypted alerts; it is not a continuous
surveillance process. These are operational decision aids, not validated
medical dosing or regulatory compliance controls.

## POS, fiscal records, and receipt hardware

The POS schema, fiscal invoice chain, split tender records, blind cash-session
close, and drawer dispatch ledger are in `sql/init.sql`. Amounts exchanged with
the POS are fixed-point micro-currency integers. Largest-remainder allocation
uses checked `i128` intermediates; insurance adjudication and installment
schedule generation are available as Rust functions and Tauri commands.

`AppState::configure_pos_fiscal_signer` must be called by the host before
register, session, invoice, or printing commands are available. The host must
implement `FiscalSigner` using an operating-system protected key store. Its
`sign_digest` method must sign the supplied SHA-256 digest as an ECDSA
prehash; the backend verifies the same prehash with P-256. No private fiscal
key is embedded in this crate. This composition and key lifecycle have not
been implemented by the library-only repository.

Invoice payloads are serialized in stable struct-field order, chained to the
previous SHA-256 hash, and signed before the immutable invoice and its lines,
payments, payer responsibilities, and batch allocations are committed in an
exclusive transaction. The Rust verifier validates the genesis link, sequence,
hashes, and signatures. SQLite triggers prevent routine invoice/payment
updates and deletes, but they are not protection against an administrator who
can replace the application, alter the encrypted database, or obtain its key.
Use signed backups and external fiscal compliance review for regulated
deployments.

Payment amounts represent the amount applied to the invoice; `cash_change`
records change returned separately. Blind close returns the declared count and
variance, not the expected drawer amount. A credit note is a financial record;
physical inventory return/restocking is a separate inventory operation and
must be recorded explicitly when goods are actually returned.

ESC/POS output supports TCP on port 9100, serial, and USB bulk endpoints. The
receipt renderer shapes and rasterizes text using Rustybuzz and Fontdue, so a
supported system font must be installed. The thermal printer emits a native
QR symbol from the fiscal TLV payload. The current cashier interface exposes
TCP printing and a text receipt preview; serial/USB setup and a graphical
on-screen QR/template editor remain host/UI work. Its keyboard scanner
detector uses event timing and matches registered SKUs/GTINs locally; it does
not capture input outside the active Wabi window.

The POS cashier workspace includes register/session setup, fixed-point cart
lines, split tenders, service staff splits, insurance parameters, installment
plans, parked carts, blind denomination counts, and fiscal-chain verification.
Its catalog IPC returns SKU, name, tax, and stock-location labels without
exposing acquisition costs, so sales roles do not need broad inventory
permissions.
It intentionally does not collect card data or communicate with payment
terminals; card authorization and terminal integration must be provided by a
certified offline-capable payment provider.

## Accounting, immutable journals, and audit

The accounting DDL seeds a nested-set chart of accounts with cash, clearing,
receivables, inventory, tax, fixed-asset, payable, revenue, COGS, and expense
control accounts. Journal lines are staged and then committed with an
immutable header in one transaction. Rust validates the debit/credit totals
using `i128`; SQLite also checks nonnegative one-sided lines, an open
accounting period, and a zero-sum journal before accepting its header.
Corrections use reversing journals rather than edits or deletes. The engine
updates account balance caches in the same transaction and its integrity
worker compares those caches against the journal ledger.

Each journal leaf is SHA3-256 over canonical journal metadata and ordered
lines. Period roots use a binary Merkle tree; a closed period is sealed with
the host-provided P-256 fiscal signer. Verification checks journal leaves,
prefix snapshots, the signed root, expense approval signatures, and keyed
expense-event MACs. The same signer used by POS must be configured before
accounting IPC commands are enabled. The keyed event and receipt-encryption
keys are HKDF-derived from the SQLCipher key. As with other local integrity
controls, a privileged attacker who can replace the app and recover the
database key can bypass SQLite triggers; signed, externally retained backups
are still required for durable forensic evidence.

Expense vouchers include encrypted image receipts, SHA3-256 digests, a
64-bit DCT perceptual hash, vendor/invoice normalization, a fuzzy duplicate
check, approval signatures, and append-only MACed workflow events. The
backend exposes approval, posting, and payment operations. The initial
frontend includes expense submission and approval/post actions, but vendor
master data, vendor-bill OCR, withholding-tax rules, payment initiation, and
automated recurring-voucher scheduling are not included. Expense records
currently accept a vendor UUID supplied by an integrated local workflow.

Fixed assets support straight-line, double-declining-balance,
sum-of-years-digits, and units-of-production depreciation. Acquisition and
monthly depreciation are journaled atomically. Reciprocal service-cost
allocation uses Gaussian elimination with partial pivoting and fixed-point
input proportions. Bank deposit reconciliation uses a bounded branch-and-
bound search (at most 40 candidate ledger lines per search); the user must
load an appropriate candidate window and confirm the matched statement
subset. This does not yet ingest bank files or automatically classify bank
fees. Benford analysis is a review signal only; it is not evidence of fraud,
and its minimum-sample behavior and configurable approval-threshold inputs
should be assessed for each business before operational use.

The accounting workspace presents the expandable nested-set chart of
accounts, period financial summary, expense queue, journals, fixed-asset
register, period sealing and verification, Benford indicators, and
bank-subset reconciliation. Financial inputs are parsed as decimal strings
and converted to micro-currency before IPC. The UI rejects values beyond
JavaScript's safe integer range; the backend itself uses checked `i64`
storage and `i128` intermediates. Cost-center profitability is reported by
assigned journal dimensions.

The cash-flow statement supports direct cash receipts/payments by operating,
investing, financing, and unclassified activity, plus an indirect operating
reconciliation using net income, depreciation add-backs, and operating
working-capital movements. The chart of accounts stores each account's
cash-flow classification; standard control accounts are initialized with
default mappings, and newly created accounts default to unclassified. The
report retains unclassified movement explicitly and reports the difference
between classified activity and ledger cash balances rather than silently
plugging it. Its Sankey displays period opening cash and classified inflows
and outflows through to closing cash or an overdraft. Additional indirect
adjustments (for example non-cash provisions) need corresponding account and
posting classifications before the indirect figure is considered complete
for statutory reporting. The overview also separates revenue from other
income and displays a balanced earnings Sankey through costs and the period
net-income contribution; that contribution is not the closing retained-
earnings account balance.
