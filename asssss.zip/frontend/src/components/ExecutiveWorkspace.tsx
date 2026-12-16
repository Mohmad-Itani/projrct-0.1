import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import type {
  CashFlowSimulationInput,
  CashFlowSimulationResult,
  ExecutiveAnalyticsSnapshot,
  LoginSession,
  PersistedThreeWayMatch,
  ThreeWayMatchInput,
  ThreeWayMatchResult,
} from "../types";

const microsPerDollar = 1_000_000;

function money(micros: number): string {
  if (!Number.isSafeInteger(micros)) return "Outside safe display range";
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 0,
  }).format(micros / microsPerDollar);
}

function dollarsToMicros(value: string): number {
  const amount = Number(value);
  const micros = Math.round(amount * microsPerDollar);
  if (!Number.isFinite(amount) || amount < 0 || !Number.isSafeInteger(micros)) {
    throw new RangeError("Enter a non-negative amount within the supported precision range.");
  }
  return micros;
}

function displayError(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "The request could not be completed.";
}

function FanChart({ result }: { result: CashFlowSimulationResult }) {
  const points = result.fan_band;
  const bounds = useMemo(() => {
    const values = points.flatMap((point) => [point.p05_micros, point.p95_micros]);
    const low = Math.min(0, ...values);
    const high = Math.max(1, ...values);
    return { low, high: high === low ? low + 1 : high };
  }, [points]);
  const x = (index: number) => 36 + (index / Math.max(1, points.length - 1)) * 684;
  const y = (value: number) => 18 + ((bounds.high - value) / (bounds.high - bounds.low)) * 214;
  const upper = points.map((point, index) => `${x(index)},${y(point.p95_micros)}`).join(" ");
  const lower = [...points].reverse().map((point, reverseIndex) => {
    const index = points.length - 1 - reverseIndex;
    return `${x(index)},${y(point.p05_micros)}`;
  }).join(" ");
  const median = points.map((point, index) => `${x(index)},${y(point.p50_micros)}`).join(" ");
  return (
    <div className="mt-5 rounded-2xl border border-slate-200 bg-slate-50 p-4">
      <svg aria-label="Cash flow simulation 5th to 95th percentile fan chart" className="h-64 w-full" role="img" viewBox="0 0 760 250">
        <line x1="36" x2="720" y1={y(0)} y2={y(0)} stroke="#cbd5e1" strokeDasharray="5 5" />
        <polygon points={`${upper} ${lower}`} fill="#7dd3c7" opacity="0.34" />
        <polyline points={median} fill="none" stroke="#0f766e" strokeWidth="3" strokeLinejoin="round" strokeLinecap="round" />
        <text fill="#64748b" fontSize="11" x="36" y="245">Day 1</text>
        <text fill="#64748b" fontSize="11" textAnchor="end" x="720" y="245">Day {points.length}</text>
      </svg>
      <div className="flex justify-between text-xs text-slate-500"><span>Shaded area: 5th–95th percentile</span><span>Median: solid line</span></div>
    </div>
  );
}

function ThreeWayMatchWorkbench({ session }: { session: LoginSession }) {
  const [values, setValues] = useState({ poPrice: "25", invoicePrice: "25", ordered: "10", received: "10", billed: "10" });
  const [result, setResult] = useState<ThreeWayMatchResult | null>(null);
  const [persistedMatchId, setPersistedMatchId] = useState("");
  const [sourceIds, setSourceIds] = useState({ po: "", product: "", receipt: "", invoice: "" });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  function update(key: keyof typeof values, value: string) {
    setValues((current) => ({ ...current, [key]: value }));
  }
  function updateSource(key: keyof typeof sourceIds, value: string) {
    setSourceIds((current) => ({ ...current, [key]: value.trim() }));
  }
  async function evaluate() {
    setBusy(true);
    setError("");
    try {
      const input: ThreeWayMatchInput = {
        po_unit_price_micros: dollarsToMicros(values.poPrice),
        invoice_unit_price_micros: dollarsToMicros(values.invoicePrice),
        ordered_quantity_micros: dollarsToMicros(values.ordered),
        received_quantity_micros: dollarsToMicros(values.received),
        invoiced_quantity_micros: dollarsToMicros(values.billed),
        price_tolerance: 0.02,
        quantity_tolerance: 0.01,
      };
      const hasSources = Object.values(sourceIds).every((value) => value.length > 0);
      if (hasSources) {
        const saved: PersistedThreeWayMatch = await api.createThreeWayMatch(session.session_token, {
          po_uuid: sourceIds.po,
          product_uuid: sourceIds.product,
          goods_receipt_movement_uuid: sourceIds.receipt,
          vendor_bill_expense_uuid: sourceIds.invoice,
          billed_unit_price_micros: input.invoice_unit_price_micros,
          billed_quantity_micros: input.invoiced_quantity_micros,
          price_tolerance: input.price_tolerance,
          quantity_tolerance: input.quantity_tolerance,
        });
        setResult(saved.result);
        setPersistedMatchId(saved.match_uuid);
      } else {
        setResult(await api.evaluateThreeWayMatch(session.session_token, input));
        setPersistedMatchId("");
      }
    } catch (reason) {
      setError(displayError(reason));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="panel p-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div><p className="eyebrow">ACCOUNTS PAYABLE CONTROL</p><h2 className="mt-1 text-xl font-semibold">Three-way match workbench</h2></div>
        <span className="rounded-full bg-amber-50 px-3 py-1 text-xs font-semibold text-amber-800">2% price · 1% quantity tolerance</span>
      </div>
      <div className="mt-5 grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
        {([['poPrice', 'PO unit price ($)'], ['invoicePrice', 'Invoice unit price ($)'], ['ordered', 'Ordered qty'], ['received', 'Received qty'], ['billed', 'Billed qty']] as const).map(([key, label]) => (
          <label className="field-label" key={key}>{label}<input className="field-input" min="0" step="0.01" type="number" value={values[key]} onChange={(event) => update(key, event.target.value)} /></label>
        ))}
      </div>
      <details className="mt-4 rounded-xl border border-slate-200 p-4">
        <summary className="cursor-pointer text-sm font-medium text-slate-700">Link source records to persist a match</summary>
        <div className="mt-4 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
          {([['po', 'Purchase order UUID'], ['product', 'Product UUID'], ['receipt', 'Goods receipt movement UUID'], ['invoice', 'Vendor bill expense UUID']] as const).map(([key, label]) => <label className="field-label" key={key}>{label}<input className="field-input" value={sourceIds[key]} onChange={(event) => updateSource(key, event.target.value)} /></label>)}
        </div>
        <p className="mt-2 text-xs text-slate-500">When all four UUIDs are provided, the backend validates the linked database records, persists the match transactionally, and holds the purchase order on exceptions.</p>
      </details>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <button className="button-primary" disabled={busy} onClick={() => void evaluate()} type="button">{busy ? "Evaluating…" : Object.values(sourceIds).every(Boolean) ? "Validate & save match" : "Evaluate values"}</button>
        {result && <span className={`rounded-full px-3 py-2 text-sm font-semibold ${result.payable_quarantined ? "bg-rose-100 text-rose-800" : "bg-emerald-100 text-emerald-800"}`}>
          {result.payable_quarantined ? "Quarantined — do not pay" : result.status.replaceAll("_", " ")}
        </span>}
        {error && <span className="text-sm text-rose-700" role="alert">{error}</span>}
      </div>
      {result && <p className="mt-3 text-sm text-slate-600">Price variance {money(result.price_variance_micros)} ({(result.price_divergence * 100).toFixed(2)}%) · Quantity variance {result.quantity_variance_micros / microsPerDollar} ({(result.quantity_divergence * 100).toFixed(2)}%).</p>}
      {persistedMatchId && <p className="mt-2 break-all text-xs text-slate-500">Saved match {persistedMatchId}</p>}
      <p className="mt-3 text-xs text-slate-500">An exception blocks linked expense disbursement until resolved. This does not release a payable; approval remains a separate authorization control.</p>
    </section>
  );
}

function SupplierRankingWorkbench({ session }: { session: LoginSession }) {
  const [comparisons, setComparisons] = useState({ costLead: "1", costFresh: "1", costQuality: "1", leadFresh: "1", leadQuality: "1", freshQuality: "1" });
  const [suppliers, setSuppliers] = useState([{ supplier_uuid: "", cost: "", leadVariance: "", freshness: "", quality: "" }]);
  const [result, setResult] = useState<Awaited<ReturnType<typeof api.rankProcurementSuppliers>> | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const comparisonsFields = [
    ["costLead", "Cost vs lead-time variance"], ["costFresh", "Cost vs freshness"],
    ["costQuality", "Cost vs quality"], ["leadFresh", "Lead-time vs freshness"],
    ["leadQuality", "Lead-time vs quality"], ["freshQuality", "Freshness vs quality"],
  ] as const;
  function updateSupplier(index: number, field: keyof typeof suppliers[number], value: string) {
    setSuppliers((current) => current.map((supplier, row) => row === index ? { ...supplier, [field]: value } : supplier));
  }
  async function rank() {
    setBusy(true);
    setError("");
    try {
      const get = (key: keyof typeof comparisons) => Number(comparisons[key]);
      const [a, b, c, d, e, f] = [get("costLead"), get("costFresh"), get("costQuality"), get("leadFresh"), get("leadQuality"), get("freshQuality")];
      const matrix = [[1, a, b, c], [1 / a, 1, d, e], [1 / b, 1 / d, 1, f], [1 / c, 1 / e, 1 / f, 1]];
      const alternatives = suppliers.map((supplier) => ({
        supplier_uuid: supplier.supplier_uuid.trim(),
        cost_micros: dollarsToMicros(supplier.cost),
        lead_time_variance_days_micros: Math.round(Number(supplier.leadVariance) * microsPerDollar),
        freshness_score_micros: Math.round(Number(supplier.freshness) * 10_000),
        quality_score_micros: Math.round(Number(supplier.quality) * 10_000),
      }));
      setResult(await api.rankProcurementSuppliers(session.session_token, matrix, alternatives));
    } catch (reason) {
      setError(displayError(reason));
      setResult(null);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="panel p-6">
      <p className="eyebrow">SUPPLIER OPTIMIZATION · AHP</p>
      <h2 className="mt-1 text-xl font-semibold">Rationality-checked ranking</h2>
      <p className="mt-2 text-sm text-slate-600">Enter Saaty judgments from 1/9 to 9. Lower cost and lead-time variance are preferred; freshness and defect-free quality scores are higher-is-better percentages.</p>
      <div className="mt-4 grid gap-3 sm:grid-cols-2">
        {comparisonsFields.map(([key, label]) => <label className="field-label" key={key}>{label}<input className="field-input" max="9" min="0.111111" step="0.01" type="number" value={comparisons[key]} onChange={(event) => setComparisons((current) => ({ ...current, [key]: event.target.value }))} /></label>)}
      </div>
      <div className="mt-5 space-y-3">
        {suppliers.map((supplier, index) => <div className="grid gap-2 rounded-xl bg-slate-50 p-3 sm:grid-cols-2" key={index}>
          <label className="field-label sm:col-span-2">Supplier UUID<input className="field-input" value={supplier.supplier_uuid} onChange={(event) => updateSupplier(index, "supplier_uuid", event.target.value)} /></label>
          <label className="field-label">Unit cost ($)<input className="field-input" min="0" step="0.01" type="number" value={supplier.cost} onChange={(event) => updateSupplier(index, "cost", event.target.value)} /></label>
          <label className="field-label">Lead-time variance (days)<input className="field-input" min="0" step="0.1" type="number" value={supplier.leadVariance} onChange={(event) => updateSupplier(index, "leadVariance", event.target.value)} /></label>
          <label className="field-label">Freshness (%)<input className="field-input" max="100" min="0" step="0.1" type="number" value={supplier.freshness} onChange={(event) => updateSupplier(index, "freshness", event.target.value)} /></label>
          <label className="field-label">Defect-free quality (%)<input className="field-input" max="100" min="0" step="0.1" type="number" value={supplier.quality} onChange={(event) => updateSupplier(index, "quality", event.target.value)} /></label>
          {suppliers.length > 1 && <button className="text-left text-xs text-rose-700 sm:col-span-2" onClick={() => setSuppliers((current) => current.filter((_, row) => row !== index))} type="button">Remove supplier</button>}
        </div>)}
      </div>
      <div className="mt-4 flex flex-wrap gap-2"><button className="button-secondary" onClick={() => setSuppliers((current) => [...current, { supplier_uuid: "", cost: "", leadVariance: "", freshness: "", quality: "" }])} type="button">Add supplier</button><button className="button-primary" disabled={busy} onClick={() => void rank()} type="button">{busy ? "Ranking…" : "Rank suppliers"}</button></div>
      {error && <p className="mt-3 text-sm text-rose-700" role="alert">{error}</p>}
      {result && <div className="mt-4 rounded-xl border border-emerald-200 bg-emerald-50 p-4"><p className="text-sm font-semibold text-emerald-900">Consistency ratio: {result.consistency_ratio.toFixed(4)} · accepted (&lt; 0.10)</p><ol className="mt-2 space-y-1 text-sm">{result.supplier_scores.map(([supplierId, score], index) => <li className="flex justify-between gap-3" key={supplierId}><span>{index + 1}. {supplierId}</span><strong>{(score * 100).toFixed(2)}%</strong></li>)}</ol><p className="mt-2 text-xs text-slate-600">Criterion weights: {result.criterion_weights.map((weight) => `${(weight * 100).toFixed(1)}%`).join(" · ")}</p></div>}
    </section>
  );
}

export default function ExecutiveWorkspace({ session, onBackToClients }: { session: LoginSession; onBackToClients: () => void }) {
  const [snapshot, setSnapshot] = useState<ExecutiveAnalyticsSnapshot | null>(null);
  const [simulation, setSimulation] = useState<CashFlowSimulationResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState("");
  const [cash, setCash] = useState("25000");
  const [outflow, setOutflow] = useState("1200");
  const [days, setDays] = useState(90);

  useEffect(() => {
    let active = true;
    api.executiveAnalytics(session.session_token)
      .then((data) => { if (active) setSnapshot(data); })
      .catch((reason: unknown) => { if (active) setError(displayError(reason)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [session.session_token]);

  async function runSimulation() {
    setBusy(true);
    setError("");
    try {
      const latest = snapshot?.daily_rollups[0];
      const input: CashFlowSimulationInput = {
        initial_cash_micros: dollarsToMicros(cash),
        base_daily_revenue_micros: latest ? Math.max(0, latest.revenue_net_micros) : dollarsToMicros("2500"),
        base_daily_product_cost_micros: latest ? Math.max(0, latest.cogs_product_micros + latest.cogs_backbar_bom_micros) : dollarsToMicros("800"),
        deterministic_outflows_micros: Array.from({ length: days }, () => dollarsToMicros(outflow)),
        horizon_days: days,
        trajectory_count: 10_000,
        driver: {
          mean_shock: [0, 0, 0, 0],
          covariance: [
            [0.0025, 0.0007, 0, 0],
            [0.0007, 0.0016, 0, 0],
            [0, 0, 0.0004, 0],
            [0, 0, 0, 0.0025],
          ],
        },
      };
      setSimulation(await api.simulateCashFlow(session.session_token, input));
    } catch (reason) {
      setError(displayError(reason));
    } finally {
      setBusy(false);
    }
  }

  async function refreshRollup() {
    setRefreshing(true);
    setError("");
    try {
      const dateInt = Number(new Date().toISOString().slice(0, 10).replaceAll("-", ""));
      await api.refreshExecutiveRollup(session.session_token, dateInt);
      setSnapshot(await api.executiveAnalytics(session.session_token));
    } catch (reason) {
      setError(displayError(reason));
    } finally {
      setRefreshing(false);
    }
  }

  const latest = snapshot?.daily_rollups[0];
  const empty = !loading && snapshot?.daily_rollups.length === 0;
  return (
    <main className="executive-workspace min-h-screen bg-slate-50 px-4 py-6 md:px-8">
      <div className="mx-auto max-w-7xl">
        <header className="mb-7 flex flex-wrap items-center justify-between gap-4">
          <div><button className="mb-3 text-sm text-teal-800 hover:underline" onClick={onBackToClients} type="button">← Back to workspace</button><p className="eyebrow">WABI · EXECUTIVE INTELLIGENCE</p><h1 className="mt-1 text-3xl font-semibold tracking-tight text-slate-900">Business command center</h1><p className="mt-2 text-sm text-slate-500">Local analytics over signed, encrypted business records. Amounts are represented in USD micros.</p></div>
          <div className="rounded-xl border border-emerald-200 bg-emerald-50 px-4 py-2 text-sm text-emerald-800">● Encrypted local vault</div>
        </header>

        {error && <div className="mb-5 rounded-xl border border-rose-200 bg-rose-50 p-4 text-sm text-rose-800" role="alert">{error}</div>}
        {empty && <div className="mb-5 rounded-xl border border-slate-200 bg-white p-4 text-sm text-slate-600">No verified daily rollups are available yet. The dashboard does not substitute sample values for missing business data.</div>}

        <section className="mb-6 grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
          {[
            { label: "Net operating income", value: latest ? money(latest.net_operating_income_micros) : "—", hint: latest ? String(latest.rollup_date_int) : "No rollup" },
            { label: "Net revenue", value: latest ? money(latest.revenue_net_micros) : "—", hint: latest?.business_dimension.replaceAll("_", " ") ?? "No rollup" },
            { label: "Match exceptions", value: snapshot ? String(snapshot.quarantined_match_count) : "—", hint: "Quarantined AP records" },
            { label: "DLP alerts · 30 days", value: snapshot ? String(snapshot.security_event_count_30d) : "—", hint: "Tamper-evident audit events" },
          ].map((metric) => <article className="panel p-5" key={metric.label}><p className="text-sm text-slate-500">{metric.label}</p><p className="mt-2 text-2xl font-semibold tabular-nums text-slate-900">{metric.value}</p><p className="mt-1 text-xs text-slate-400">{metric.hint}</p></article>)}
        </section>

        <div className="grid gap-6 xl:grid-cols-[1.4fr_0.8fr]">
          <section className="panel p-6">
            <div className="flex flex-wrap items-start justify-between gap-4"><div><p className="eyebrow">LIQUIDITY RISK · MONTE CARLO</p><h2 className="mt-1 text-xl font-semibold">Cash-flow fan chart</h2><p className="mt-1 text-sm text-slate-500">10,000 seeded, parallel trajectories · correlated daily operational shocks</p></div>
              <div className="flex items-end gap-2"><label className="field-label">Opening cash ($)<input className="field-input w-32" min="0" type="number" value={cash} onChange={(event) => setCash(event.target.value)} /></label><label className="field-label">Fixed outflow/day ($)<input className="field-input w-32" min="0" type="number" value={outflow} onChange={(event) => setOutflow(event.target.value)} /></label></div>
            </div>
            <div className="mt-4 flex items-center gap-3"><label className="text-sm text-slate-600">Horizon <select className="field-input ml-2 w-24" value={days} onChange={(event) => setDays(Number(event.target.value))}><option value={30}>30 days</option><option value={60}>60 days</option><option value={90}>90 days</option></select></label><button className="button-primary" disabled={busy} onClick={() => void runSimulation()} type="button">{busy ? "Simulating…" : "Run 10,000 paths"}</button></div>
            {simulation ? <><FanChart result={simulation} /><div className="mt-5 grid gap-3 sm:grid-cols-3"><div className="rounded-xl bg-rose-50 p-4"><p className="text-xs text-rose-700">95% cash VaR</p><strong className="mt-1 block text-lg">{money(simulation.cash_var_95_micros)}</strong></div><div className="rounded-xl bg-orange-50 p-4"><p className="text-xs text-orange-800">99% cash VaR</p><strong className="mt-1 block text-lg">{money(simulation.cash_var_99_micros)}</strong></div><div className="rounded-xl bg-slate-100 p-4"><p className="text-xs text-slate-600">Liquidity crunch chance</p><strong className="mt-1 block text-lg">{(simulation.liquidity_crunch_probability_micros / 10_000).toFixed(2)}%</strong></div></div><p className="mt-3 text-xs text-slate-500">CVaR 95%: {money(simulation.cash_cvar_95_micros)} · CVaR 99%: {money(simulation.cash_cvar_99_micros)}. Model results are scenario estimates, not financial advice or a forecast guarantee.</p></> : <div className="mt-5 grid h-64 place-items-center rounded-2xl border border-dashed border-slate-300 text-center text-sm text-slate-500">Run the simulator to calculate percentile bands and tail risk.</div>}
          </section>
          <div className="space-y-6">
            <ThreeWayMatchWorkbench session={session} />
            <SupplierRankingWorkbench session={session} />
          </div>
        </div>

        <section className="mt-6 grid gap-6 lg:grid-cols-3">
          <article className="panel p-6"><p className="eyebrow">COHORT RETENTION</p><h2 className="mt-1 text-xl font-semibold">Kaplan–Meier survival</h2><p className="mt-2 text-sm text-slate-600">The backend computes right-censored survival, Greenwood standard errors, and 95% pointwise confidence bands.</p><div className="mt-4 rounded-xl border border-dashed border-slate-300 p-4 text-sm text-slate-500">No cohort observation series is available to plot. Submit acquisition durations and censoring events through the analytics API to calculate the survival curve.</div></article>
          <article className="panel p-6"><p className="eyebrow">INVENTORY & SERVICES</p><h2 className="mt-1 text-xl font-semibold">ABC–XYZ portfolio</h2><div className="mt-4 grid grid-cols-3 gap-2">{["X", "Y", "Z"].flatMap((xyz) => ["A", "B", "C"].map((abc) => <div className="rounded-xl border border-slate-200 bg-slate-50 p-3 text-center" key={`${abc}${xyz}`}><strong className="text-lg">{abc}{xyz}</strong><p className="text-[10px] text-slate-500">Awaiting demand data</p></div>))}</div><p className="mt-3 text-xs text-slate-400">Pareto revenue classes and demand coefficient-of-variation bands are calculated by the backend analytics library.</p></article>
          <article className="panel p-6"><p className="eyebrow">DATA LOSS PREVENTION</p><h2 className="mt-1 text-xl font-semibold">Forensic security console</h2><div className="mt-4 space-y-3 text-sm"><div className="flex justify-between rounded-lg bg-slate-50 p-3"><span>Security events · 30d</span><strong>{snapshot?.security_event_count_30d ?? "—"}</strong></div><div className="flex justify-between rounded-lg bg-slate-50 p-3"><span>Quarantined matches</span><strong>{snapshot?.quarantined_match_count ?? "—"}</strong></div></div><p className="mt-3 text-xs text-slate-500">DLP event signing, canary access checks, distinct-phone rate limiting, and report-manifest verification are available in the backend library. No covert watermarking is used.</p></article>
        </section>

        <section className="panel mt-6 p-6"><div className="flex flex-wrap items-center justify-between gap-4"><div><p className="eyebrow">OLAP · DAILY CONTRIBUTION</p><h2 className="mt-1 text-xl font-semibold">Verified rollups</h2></div><div className="flex items-center gap-3"><span className="text-xs text-slate-500">Latest {snapshot?.daily_rollups.length ?? 0} of up to 90</span><button className="button-secondary" disabled={refreshing} onClick={() => void refreshRollup()} type="button">{refreshing ? "Rebuilding…" : "Refresh today"}</button></div></div>
          <div className="mt-4 overflow-x-auto"><table className="w-full min-w-[760px] text-left text-sm"><thead className="border-b border-slate-200 text-xs uppercase text-slate-500"><tr><th className="py-3">Date</th><th>Business</th><th>Gross revenue</th><th>Net revenue</th><th>Product + BOM COGS</th><th>Operating income</th></tr></thead><tbody>{snapshot?.daily_rollups.map((row) => <tr className="border-b border-slate-100" key={`${row.rollup_date_int}-${row.business_dimension}`}><td className="py-3">{String(row.rollup_date_int)}</td><td>{row.business_dimension.replaceAll("_", " ")}</td><td>{money(row.revenue_gross_micros)}</td><td>{money(row.revenue_net_micros)}</td><td>{money(row.cogs_product_micros + row.cogs_backbar_bom_micros)}</td><td className="font-semibold">{money(row.net_operating_income_micros)}</td></tr>)}</tbody></table>{!snapshot?.daily_rollups.length && <p className="py-8 text-center text-sm text-slate-500">No rollup rows are available.</p>}</div>
        </section>
      </div>
    </main>
  );
}
