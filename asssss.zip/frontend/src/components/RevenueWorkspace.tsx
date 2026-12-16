import { useEffect, useMemo, useState } from "react";
import { QRCodeSVG } from "qrcode.react";
import { api } from "../api";
import type {
  AssociationRule,
  BusinessMode,
  IssueRevenueVoucherInput,
  IssuedRevenueVoucher,
  LoginSession,
  PackageBlueprintInput,
  PackageBlueprintSummary,
  PackageDomainType,
  PackageRedemptionInput,
  PackageWalletSummary,
  PromotionCandidate,
  PromotionCartLine,
  PromotionSolution,
  RevenueVoucherType,
  LoyaltyWalletSummary,
  RevenuePromotionNature,
} from "../types";

const blankItem = () => ({ target: "", units: "1", ssp: "" });
const moneyMicros = (value: string): number => {
  const match = /^(\d+)(?:\.(\d{0,6}))?$/.exec(value.trim());
  if (!match) {
    throw new Error("Enter a valid non-negative amount with at most six decimal places.");
  }
  const micros = BigInt(match[1]) * 1_000_000n + BigInt((match[2] ?? "").padEnd(6, "0") || "0");
  if (micros > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error("Amount exceeds the safe fixed-point range supported by this interface.");
  }
  return Number(micros);
};
const dollars = (micros: number) => new Intl.NumberFormat(undefined, {
  style: "currency", currency: "USD", maximumFractionDigits: 2,
}).format(micros / 1_000_000);

function largestRemainder(total: bigint, weights: bigint[]) {
  const sum = weights.reduce((acc, weight) => acc + weight, 0n);
  if (sum <= 0n) return weights.map(() => 0n);
  const shares = weights.map((weight) => ({
    value: (total * weight) / sum,
    remainder: (total * weight) % sum,
  }));
  let residual = total - shares.reduce((acc, share) => acc + share.value, 0n);
  const ranked = shares.map((share, index) => ({ ...share, index }))
    .sort((a, b) => a.remainder === b.remainder ? a.index - b.index : (a.remainder > b.remainder ? -1 : 1));
  for (let index = 0; residual > 0n; index += 1, residual -= 1n) shares[ranked[index].index].value += 1n;
  return shares.map((share) => share.value);
}

function ErrorText({ children }: { children: string }) {
  return <p className="error-banner mt-4" role="alert">{children}</p>;
}

export default function RevenueWorkspace({
  session,
  businessMode,
  onBackToClients,
}: {
  session: LoginSession;
  businessMode: BusinessMode;
  onBackToClients: () => void;
}) {
  const [tab, setTab] = useState<"packages" | "wallets" | "vouchers" | "promotions">("packages");
  const [packages, setPackages] = useState<PackageBlueprintSummary[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [domain, setDomain] = useState<PackageDomainType>(businessMode === "clinic"
    ? "clinic_treatment_course" : businessMode === "salon" ? "salon_bridal_bundle" : "store_subscription_box");
  const [bundlePrice, setBundlePrice] = useState("");
  const [validity, setValidity] = useState("365");
  const [allowRefund, setAllowRefund] = useState(false);
  const [items, setItems] = useState([blankItem()]);
  const [clientUuid, setClientUuid] = useState("");
  const [wallets, setWallets] = useState<PackageWalletSummary[]>([]);
  const [loyalty, setLoyalty] = useState<LoyaltyWalletSummary | null>(null);
  const [loyaltyDelta, setLoyaltyDelta] = useState("");
  const [loyaltyValue, setLoyaltyValue] = useState("");
  const [appointmentUuid, setAppointmentUuid] = useState("");
  const [posInvoiceUuid, setPosInvoiceUuid] = useState("");
  const [proof, setProof] = useState("");
  const [voucherType, setVoucherType] = useState<RevenueVoucherType>("gift_card");
  const [voucherAmount, setVoucherAmount] = useState("");
  const [voucherInvoice, setVoucherInvoice] = useState("");
  const [voucherExpiryDays, setVoucherExpiryDays] = useState("");
  const [issuedVoucher, setIssuedVoucher] = useState<IssuedRevenueVoucher | null>(null);
  const [cartPrice, setCartPrice] = useState("");
  const [cartCost, setCartCost] = useState("");
  const [cartMargin, setCartMargin] = useState("");
  const [discountOne, setDiscountOne] = useState("");
  const [discountTwo, setDiscountTwo] = useState("");
  const [selectedCondition, setSelectedCondition] = useState("minimum_quantity");
  const [promotionName, setPromotionName] = useState("");
  const [promotionNature, setPromotionNature] = useState<RevenuePromotionNature>("tiered_volume_bracket");
  const [savedPromotionRules, setSavedPromotionRules] = useState<{ promo_uuid: string; name: string; promo_nature: RevenuePromotionNature; conditions_ast: Record<string, unknown>; reward_formula: Record<string, unknown>; priority_weight: number; exclusivity_group_id: string | null; enforce_margin_floor: boolean }[]>([]);
  const [antecedents, setAntecedents] = useState("");
  const [rules, setRules] = useState<AssociationRule[]>([]);
  const [promotionResult, setPromotionResult] = useState<PromotionSolution | null>(null);
  const [solverError, setSolverError] = useState("");
  const [yieldBase, setYieldBase] = useState("");
  const [yieldOccupancy, setYieldOccupancy] = useState("0.40");
  const [yieldTarget, setYieldTarget] = useState("0.75");
  const [yieldGamma, setYieldGamma] = useState("0.25");
  const [yieldMinimum, setYieldMinimum] = useState("0.70");
  const [yieldMaximum, setYieldMaximum] = useState("1.40");
  const [yieldPrice, setYieldPrice] = useState<number | null>(null);

  const bundleMicros = useMemo(() => {
    try { return moneyMicros(bundlePrice); } catch { return 0; }
  }, [bundlePrice]);
  const allocation = useMemo(() => {
    try {
      const target = BigInt(bundleMicros);
      const weights = items.map((item) => BigInt(Math.max(0, Number(item.units) || 0))
        * BigInt(moneyMicros(item.ssp || "0")));
      const allocated = largestRemainder(target, weights);
      const standalone = weights.reduce((acc, value) => acc + value, 0n);
      return { values: allocated.map(String), standalone: standalone.toString(), valid: standalone > 0n && target <= standalone };
    } catch { return { values: items.map(() => "0"), standalone: "0", valid: false }; }
  }, [bundleMicros, items]);

  async function loadPackages() {
    try {
      setPackages(await api.revenuePackages(session.session_token));
      setError("");
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
  }
  useEffect(() => { void loadPackages(); }, [session.session_token]);

  async function createPackage(event: React.FormEvent) {
    event.preventDefault();
    setBusy(true); setError(""); setNotice("");
    try {
      const input: PackageBlueprintInput = {
        code: code.trim(), name: name.trim(), domain_type: domain,
        bundle_selling_price_micros: moneyMicros(bundlePrice),
        validity_duration_days: Number(validity), allow_partial_refund: allowRefund,
        forfeiture_breakage_account_uuid: null,
        items: items.map((item) => ({
          target_service_or_product_uuid: item.target.trim(),
          total_units: Number(item.units),
          standalone_unit_price_micros: moneyMicros(item.ssp),
        })),
      };
      if (!allocation.valid) throw new Error("Bundle price must not exceed the sum of standalone selling prices.");
      const created = await api.createRevenuePackage(session.session_token, input);
      setPackages((current) => [created, ...current]);
      setCode(""); setName(""); setBundlePrice(""); setItems([blankItem()]);
      setNotice(`Package ${created.code} created; its proceeds are deferred until service redemption.`);
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  async function loadWallets(event: React.FormEvent) {
    event.preventDefault(); setBusy(true); setError("");
    setWallets([]);
    setLoyalty(null);
    try {
      setWallets(await api.clientPackageWallets(session.session_token, clientUuid.trim()));
      try { setLoyalty(await api.revenueLoyaltyWallet(session.session_token, clientUuid.trim())); }
      catch (reason) {
        setError(`Loyalty balance unavailable: ${reason instanceof Error ? reason.message : String(reason)}`);
      }
    }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  async function postLoyaltyEvent(event: React.FormEvent) {
    event.preventDefault(); setBusy(true); setError(""); setNotice("");
    try {
      const result = await api.applyRevenueLoyaltyEvent(session.session_token, {
        client_uuid: clientUuid.trim(),
        points_delta: Number(loyaltyDelta),
        value_micros: moneyMicros(loyaltyValue || "0"),
        invoice_uuid: null,
      });
      setLoyalty({ client_uuid: result.client_uuid, points_balance: result.points_balance,
        state_ratchet_counter: (loyalty?.state_ratchet_counter ?? 0) + 1 });
      setNotice(`Loyalty balance updated to ${result.points_balance.toLocaleString()} points.`);
      setLoyaltyDelta(""); setLoyaltyValue("");
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  async function redeem(wallet: PackageWalletSummary, target: string, units: number) {
    setBusy(true); setError(""); setNotice("");
    try {
      const packageDomain = packages.find((item) => item.package_uuid === wallet.package_uuid)?.domain_type;
      const retailPackage = packageDomain === "store_subscription_box";
      const input: PackageRedemptionInput = {
        wallet_uuid: wallet.wallet_uuid, target_service_or_product_uuid: target, units,
        appointment_uuid: retailPackage ? null : appointmentUuid.trim() || null,
        pos_invoice_uuid: retailPackage ? posInvoiceUuid.trim() || null : null,
        client_totp_or_signature_proof: proof.trim(),
      };
      const result = await api.redeemRevenuePackage(session.session_token, input);
      setNotice(`Redeemed ${units} unit(s). ${dollars(result.recognized_revenue_micros)} recognized; journal ${result.posted_gl_journal_uuid ?? "pending"}.`);
      setWallets(await api.clientPackageWallets(session.session_token, clientUuid.trim()));
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  async function issueVoucher(event: React.FormEvent) {
    event.preventDefault(); setBusy(true); setError(""); setNotice(""); setIssuedVoucher(null);
    try {
      const input: IssueRevenueVoucherInput = {
        voucher_type: voucherType,
        initial_value_micros: moneyMicros(voucherAmount),
        expiry_epoch_ms: voucherExpiryDays ? Date.now() + Number(voucherExpiryDays) * 86_400_000 : null,
        issued_by_invoice_uuid: voucherInvoice.trim() || null,
      };
      const issued = await api.issueRevenueVoucher(session.session_token, input);
      setIssuedVoucher(issued);
      setNotice("Voucher issued. Copy or print its code now; the server stores only an encrypted serial and a keyed blind index.");
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  const promotionCandidates = useMemo(() => {
    const candidates: PromotionCandidate[] = [];
    const price = (() => { try { return moneyMicros(cartPrice); } catch { return 0; } })();
    [discountOne, discountTwo].forEach((raw, index) => {
      try {
        const savings = moneyMicros(raw);
        if (savings > 0) candidates.push({
          promo_uuid: `preview-rule-${index + 1}`, total_savings_micros: savings,
          quantities_by_cart_line: [1], discounts_by_cart_line_micros: [savings],
          exclusivity_group_id: "preview-exclusive-promotions",
        });
      } catch { /* Invalid drafts are intentionally excluded from the preview. */ }
    });
    return { candidates, price };
  }, [cartPrice, discountOne, discountTwo]);
  const promotionAst = useMemo(() => ({
    node: "all",
    children: [{ node: "comparison", field: selectedCondition, operator: "gte", value: 1 }],
  }), [selectedCondition]);

  async function runPromotionSolver() {
    setSolverError(""); setPromotionResult(null);
    try {
      const price = moneyMicros(cartPrice);
      const line: PromotionCartLine = {
        item_uuid: "preview-cart-line", quantity: 1, unit_price_micros: price,
        moving_average_cost_micros: moneyMicros(cartCost), bom_cost_micros: 0,
        minimum_margin_micros: moneyMicros(cartMargin),
      };
      setPromotionResult(await api.solveRevenuePromotions(session.session_token, [line], promotionCandidates.candidates));
    } catch (reason) { setSolverError(reason instanceof Error ? reason.message : String(reason)); }
  }

  async function savePromotionRule() {
    setError(""); setNotice("");
    try {
      const rule = await api.createRevenuePromotionRule(session.session_token, {
        name: promotionName.trim(), promo_nature: promotionNature,
        conditions_ast: promotionAst,
        reward_formula: { kind: "fixed_discount", value_micros: moneyMicros(discountOne) },
        priority_weight: 0, exclusivity_group_id: "POS_DISCOUNT",
        enforce_margin_floor: true,
      });
      setSavedPromotionRules((current) => [rule, ...current]);
      setNotice(`Promotion rule “${rule.name}” saved with enforced margin floor.`);
      setPromotionName("");
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
  }

  async function refreshRecommendations() {
    setBusy(true); setError("");
    try {
      await api.refreshRevenueAssociationRules(session.session_token, 0.02, 0.2);
      const ids = antecedents.split(/[\s,]+/).map((value) => value.trim()).filter(Boolean);
      setRules(ids.length ? await api.recommendRevenueItems(session.session_token, ids) : []);
      setNotice(ids.length ? "Recommendations refreshed from locally mined transaction patterns." : "FP-Growth model refreshed. Enter service or product UUIDs to see recommendations.");
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  }

  async function calculateYieldPrice() {
    setError(""); setYieldPrice(null);
    try {
      const price = await api.revenueYieldPrice(
        session.session_token,
        moneyMicros(yieldBase),
        moneyMicros(yieldOccupancy),
        moneyMicros(yieldTarget),
        moneyMicros(yieldGamma),
        moneyMicros(yieldMinimum),
        moneyMicros(yieldMaximum),
      );
      setYieldPrice(price);
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
  }

  const tabs = [
    ["packages", "Package builder"], ["wallets", "Client wallets"],
    ["vouchers", "Gift cards & credit"], ["promotions", "Promotions & insights"],
  ] as const;

  return (
    <div className="workspace-grid">
      <aside className="sidebar">
        <div className="brand-lockup"><div className="brand-mark">w</div><div><p className="font-semibold tracking-tight">wabi</p><p className="text-[10px] uppercase tracking-[0.2em] text-slate-400">{businessMode} workspace</p></div></div>
        <div className="mt-10 space-y-1"><p className="sidebar-label">Revenue suite</p>
          {tabs.map(([key, label]) => <button key={key} className={`nav-item ${tab === key ? "nav-item-active" : ""}`} onClick={() => setTab(key)} type="button"><span>{key === "packages" ? "▦" : key === "wallets" ? "◉" : key === "vouchers" ? "◇" : "⌁"}</span>{label}</button>)}
          <button className="nav-item mt-4" onClick={onBackToClients} type="button"><span>←</span>Back to clients</button>
        </div>
        <div className="sidebar-bottom"><div className="secure-indicator"><span className="secure-dot"/><span>Encrypted local vault</span></div><p className="mt-4 text-xs text-slate-500">Signed in as {session.username}</p></div>
      </aside>
      <main className="min-w-0">
        <header className="workspace-header"><div><p className="eyebrow">DEFERRED REVENUE · LOYALTY · YIELD</p><h1 className="mt-1 text-2xl font-semibold tracking-tight">Packages & Treasury</h1></div><span className="rounded-full border border-emerald-200 bg-emerald-50 px-3 py-1.5 text-xs font-medium text-emerald-800">Offline · SQLCipher</span></header>
        <nav className="revenue-tabbar" aria-label="Revenue sections">{tabs.map(([key, label]) => <button key={key} className={tab === key ? "revenue-tab revenue-tab-active" : "revenue-tab"} onClick={() => setTab(key)} type="button">{label}</button>)}</nav>
        <section className="workspace-content space-y-6">
          <div className="grid gap-3 sm:grid-cols-3">
            <article className="metric-card"><p className="metric-label">Package blueprints</p><p className="metric-value">{packages.length}</p><p className="metric-foot">SSP allocated with largest remainders</p></article>
            <article className="metric-card"><p className="metric-label">Revenue recognition</p><p className="metric-value">ASC 606</p><p className="metric-foot">Revenue earned only on redemption</p></article>
            <article className="metric-card"><p className="metric-label">Integrity</p><p className="metric-value">BLAKE3</p><p className="metric-foot">Wallet state ratchets checked at redemption</p></article>
          </div>
          {notice && <p className="rounded-xl border border-emerald-200 bg-emerald-50 p-4 text-sm text-emerald-800">{notice}</p>}
          {error && <ErrorText>{error}</ErrorText>}

          {tab === "packages" && <div className="grid gap-6 xl:grid-cols-[minmax(0,1.1fr)_minmax(340px,0.9fr)]">
            <form className="panel p-6" onSubmit={createPackage}>
              <div className="mb-5"><p className="eyebrow">PERFORMANCE OBLIGATIONS</p><h2 className="mt-1 text-xl font-semibold">Build a prepaid package</h2><p className="mt-1 text-sm text-slate-500">Enter catalog UUIDs, quantity, and standalone unit price. Each row is allocated proportionally.</p></div>
              <div className="grid gap-4 sm:grid-cols-2">
                <label className="field-label">Package code<input required maxLength={32} className="field-input" value={code} onChange={(event) => setCode(event.target.value)} placeholder="LASER-08" /></label>
                <label className="field-label">Package name<input required maxLength={160} className="field-input" value={name} onChange={(event) => setName(event.target.value)} placeholder="Laser course + aftercare" /></label>
                <label className="field-label">Business type<select className="field-input" value={domain} onChange={(event) => setDomain(event.target.value as PackageDomainType)}><option value="clinic_treatment_course">Clinic treatment course</option><option value="salon_bridal_bundle">Salon bridal bundle</option><option value="store_subscription_box">Store subscription box</option></select></label>
                <label className="field-label">Bundle price (USD)<input required type="number" min="0.01" step="0.000001" className="field-input" value={bundlePrice} onChange={(event) => setBundlePrice(event.target.value)} /></label>
                <label className="field-label">Validity (days)<input required type="number" min="1" max="36500" className="field-input" value={validity} onChange={(event) => setValidity(event.target.value)} /></label>
                <label className="flex items-center gap-2 self-end pb-3 text-sm"><input type="checkbox" checked={allowRefund} onChange={(event) => setAllowRefund(event.target.checked)} /> Permit partial cancellation refunds</label>
              </div>
              <div className="mt-6 space-y-3">
                {items.map((item, index) => <div key={index} className="grid gap-3 rounded-xl border border-slate-200 p-4 md:grid-cols-[minmax(180px,1.5fr)_90px_130px_40px]">
                  <label className="field-label">Service / product UUID<input required className="field-input font-mono text-xs" value={item.target} onChange={(event) => setItems((current) => current.map((row, i) => i === index ? { ...row, target: event.target.value } : row))} placeholder="xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx" /></label>
                  <label className="field-label">Units<input required type="number" min="1" max="1000000" className="field-input" value={item.units} onChange={(event) => setItems((current) => current.map((row, i) => i === index ? { ...row, units: event.target.value } : row))} /></label>
                  <label className="field-label">SSP per unit<input required type="number" min="0" step="0.000001" className="field-input" value={item.ssp} onChange={(event) => setItems((current) => current.map((row, i) => i === index ? { ...row, ssp: event.target.value } : row))} /></label>
                  <button className="icon-button mt-5" type="button" aria-label="Remove obligation" disabled={items.length === 1} onClick={() => setItems((current) => current.filter((_, i) => i !== index))}>×</button>
                  <p className="text-xs text-slate-500 md:col-span-4">Allocated obligation value: {dollars(Number(allocation.values[index] ?? 0))}</p>
                </div>)}
              </div>
              <button type="button" className="button-secondary mt-4" onClick={() => setItems((current) => [...current, blankItem()])}>＋ Add obligation</button>
              <div className="mt-5 flex flex-wrap items-center justify-between gap-3 rounded-xl bg-slate-50 p-4 text-sm"><span>Standalone total <strong>{dollars(Number(allocation.standalone))}</strong></span><span>Allocated total <strong>{dollars(bundleMicros)}</strong></span><span className={allocation.valid ? "text-emerald-700" : "text-amber-700"}>{allocation.valid ? "Balanced · exact micros" : "Check totals and inputs"}</span></div>
              <button className="button-primary mt-5" disabled={busy || !allocation.valid} type="submit">{busy ? "Saving…" : "Create deferred-revenue package"}</button>
            </form>
            <div className="space-y-4">
              <div className="panel p-6"><p className="eyebrow">HARE–NIEMEYER PREVIEW</p><h3 className="mt-1 text-lg font-semibold">Proportional SSP allocation</h3><p className="mt-2 text-sm leading-6 text-slate-500">A BigInt largest-remainder preview distributes every micro-unit and deterministically resolves ties by row order. The Rust backend independently verifies the allocation before persistence.</p><div className="mt-5 h-2 overflow-hidden rounded-full bg-slate-100"><div className="h-full rounded-full bg-emerald-500" style={{ width: `${allocation.valid ? Math.min(100, Math.round(bundleMicros / Math.max(1, Number(allocation.standalone)) * 100)) : 0}%` }} /></div><p className="mt-3 text-xs text-slate-500">{allocation.valid ? `${Math.round(bundleMicros / Number(allocation.standalone) * 100)}% of standalone gross value` : "Enter valid components and a discounted bundle price."}</p></div>
              <div className="panel p-6"><div className="flex items-center justify-between"><div><p className="eyebrow">ACTIVE CATALOG</p><h3 className="mt-1 text-lg font-semibold">Saved packages</h3></div><button className="button-secondary" onClick={() => void loadPackages()} type="button">Refresh</button></div><div className="mt-4 space-y-3">{packages.length ? packages.map((pkg) => <article key={pkg.package_uuid} className="rounded-xl border border-slate-200 p-4"><div className="flex items-start justify-between gap-3"><div><p className="font-medium">{pkg.name}</p><p className="mt-1 text-xs uppercase tracking-wide text-slate-500">{pkg.code} · {pkg.domain_type.replaceAll("_", " ")}</p></div><p className="font-semibold tabular-nums">{dollars(pkg.bundle_selling_price_micros)}</p></div><p className="mt-3 text-xs text-slate-500">{pkg.items.length} obligations · standalone {dollars(pkg.standalone_gross_total_micros)} · valid {pkg.validity_duration_days} days</p></article>) : <p className="py-8 text-center text-sm text-slate-500">No package blueprints yet.</p>}</div></div>
            </div>
          </div>}

          {tab === "wallets" && <div className="space-y-5">
            <form onSubmit={loadWallets} className="panel flex flex-wrap items-end gap-3 p-5"><label className="field-label min-w-[240px] flex-1">Client UUID<input required className="field-input font-mono text-sm" value={clientUuid} onChange={(event) => setClientUuid(event.target.value)} placeholder="Paste client record UUID" /></label><label className="field-label min-w-[200px] flex-1">Appointment UUID (treatments)<input className="field-input font-mono text-sm" value={appointmentUuid} onChange={(event) => setAppointmentUuid(event.target.value)} /></label><label className="field-label min-w-[200px] flex-1">POS invoice UUID (retail)<input className="field-input font-mono text-sm" value={posInvoiceUuid} onChange={(event) => setPosInvoiceUuid(event.target.value)} /></label><label className="field-label min-w-[220px] flex-1">Client verification proof<input required className="field-input" value={proof} onChange={(event) => setProof(event.target.value)} placeholder="Client-supplied TOTP or signature proof" /></label><button className="button-primary" disabled={busy} type="submit">Load wallets</button></form>
            {loyalty && <form onSubmit={postLoyaltyEvent} className="panel flex flex-wrap items-end gap-3 p-5"><div className="mr-auto"><p className="eyebrow">LOYALTY · RATCHET {loyalty.state_ratchet_counter}</p><p className="mt-1 text-xl font-semibold">{loyalty.points_balance.toLocaleString()} points</p></div><label className="field-label w-36">Points adjustment<input required type="number" step="1" className="field-input" value={loyaltyDelta} onChange={(event) => setLoyaltyDelta(event.target.value)} placeholder="e.g. 25 or -10" /></label><label className="field-label w-44">Economic value (USD)<input required type="number" min="0" step="0.000001" className="field-input" value={loyaltyValue} onChange={(event) => setLoyaltyValue(event.target.value)} /></label><button className="button-secondary" disabled={busy} type="submit">Post auditable points event</button></form>}
            {wallets.map((wallet) => <article key={wallet.wallet_uuid} className="panel overflow-hidden"><div className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-200 p-5"><div><p className="eyebrow">{wallet.status.toUpperCase()} · RATCΗET {wallet.state_ratchet_counter}</p><h3 className="mt-1 font-mono text-sm">{wallet.wallet_uuid}</h3><p className="mt-1 text-xs text-slate-500">Expires {new Date(wallet.expiry_epoch_ms).toLocaleDateString()} · chain verified on each redemption</p></div><div className="text-right"><p className="text-xs text-slate-500">Deferred liability remaining</p><p className="text-xl font-semibold">{dollars(wallet.remaining_deferred_liability_micros)}</p></div></div><div className="grid gap-3 p-5 md:grid-cols-2">{wallet.balances.map((balance) => <div className="rounded-xl border border-slate-200 p-4" key={balance.balance_uuid}><div className="flex items-start justify-between gap-3"><div><p className="font-mono text-xs">{balance.target_service_or_product_uuid}</p><p className="mt-1 text-sm text-slate-500">{balance.consumed_units} burned · {balance.remaining_units} remaining</p></div><p className="text-sm font-medium">{dollars(balance.allocated_total_value_micros)}</p></div><div className="mt-3 flex flex-wrap gap-1" aria-label={`${balance.consumed_units} consumed of ${balance.initial_units} units`}>{Array.from({ length: Math.min(balance.initial_units, 30) }, (_, index) => <span key={index} title={index < balance.consumed_units ? "Redeemed" : "Available"} className={`h-3 w-3 rounded-full ${index < balance.consumed_units ? "bg-slate-400" : "bg-emerald-400"}`} />)}</div>{balance.remaining_units > 0 && <button className="button-secondary mt-4" disabled={busy || !proof.trim()} onClick={() => void redeem(wallet, balance.target_service_or_product_uuid, 1)} type="button">Redeem one · recognize {dollars(balance.allocated_recognition_per_unit_micros)}</button>}</div>)}</div></article>)}
            {!wallets.length && <div className="panel p-10 text-center text-sm text-slate-500">Look up a client UUID to review package balances and the redemption audit state.</div>}
          </div>}

          {tab === "vouchers" && <div className="grid gap-6 xl:grid-cols-[minmax(0,0.9fr)_minmax(360px,1.1fr)]">
            <form className="panel p-6" onSubmit={issueVoucher}><p className="eyebrow">CRYPTOGRAPHIC TREASURY</p><h2 className="mt-1 text-xl font-semibold">Issue a voucher</h2><p className="mt-2 text-sm text-slate-500">Codes are generated from cryptographically secure randomness and stored with authenticated encryption and keyed blind indexes.</p><div className="mt-5 space-y-4"><label className="field-label">Voucher type<select className="field-input" value={voucherType} onChange={(event) => setVoucherType(event.target.value as RevenueVoucherType)}><option value="gift_card">Gift card</option><option value="store_credit_note">Store credit note</option><option value="promotional_coupon">Promotional coupon</option></select></label><label className="field-label">Value (USD)<input required min="0.01" step="0.000001" type="number" className="field-input" value={voucherAmount} onChange={(event) => setVoucherAmount(event.target.value)} /></label><label className="field-label">Issue invoice UUID{voucherType === "gift_card" && <span className="ml-1 text-rose-600">required</span>}<input required={voucherType === "gift_card"} className="field-input font-mono text-sm" value={voucherInvoice} onChange={(event) => setVoucherInvoice(event.target.value)} placeholder="Invoice UUID" /></label><label className="field-label">Expiry in days (optional)<input min="1" type="number" className="field-input" value={voucherExpiryDays} onChange={(event) => setVoucherExpiryDays(event.target.value)} placeholder="No expiry" /></label></div><button className="button-primary mt-6" disabled={busy} type="submit">{busy ? "Issuing…" : "Issue and secure voucher"}</button></form>
            <div className="panel p-6"><p className="eyebrow">PRINT STUDIO</p><h2 className="mt-1 text-xl font-semibold">Gift card & QR</h2>{issuedVoucher ? <div className="voucher-print-card mt-5 rounded-2xl bg-slate-950 p-7 text-white"><div className="flex items-start justify-between"><div><p className="text-xs uppercase tracking-[0.24em] text-emerald-300">WABI · A THOUGHTFUL GIFT</p><p className="mt-4 text-3xl font-semibold">{dollars(issuedVoucher.initial_value_micros)}</p></div><div className="rounded-lg bg-white p-2"><QRCodeSVG value={issuedVoucher.serial} size={132} level="H" includeMargin /></div></div><p className="mt-7 font-mono text-xl tracking-widest">{issuedVoucher.serial}</p><p className="mt-2 text-xs text-slate-300">Present this code at checkout. Keep it private; it is a bearer instrument.</p><button className="button-primary mt-6 print:hidden" onClick={() => window.print()} type="button">Print gift card</button></div> : <div className="grid min-h-[330px] place-items-center rounded-2xl border border-dashed border-slate-300 p-8 text-center"><div><div className="mx-auto grid h-20 w-20 place-items-center rounded-2xl bg-slate-100 text-3xl">◇</div><h3 className="mt-4 font-medium">A secure gift, ready to print</h3><p className="mt-2 max-w-sm text-sm text-slate-500">The QR encodes the voucher bearer code. The serial is shown only in this issue response; copy or print it before navigating away.</p></div></div>}</div>
          </div>}

          {tab === "promotions" && <div className="grid gap-6 xl:grid-cols-2">
            <div className="panel p-6"><p className="eyebrow">PROMOTION RULE COMPOSER</p><h2 className="mt-1 text-xl font-semibold">AST rule & safe discount solver</h2><p className="mt-2 text-sm text-slate-500">Compose a typed condition and compare mutually exclusive offers. The optimizer enforces stock capacity and the cost-plus-margin floor.</p><label className="field-label mt-5">Condition field<select className="field-input" value={selectedCondition} onChange={(event) => setSelectedCondition(event.target.value)}><option value="minimum_quantity">Minimum quantity</option><option value="client_rfm_tier">Client RFM tier</option><option value="weekday_local">Local weekday</option><option value="occupancy_ratio">Appointment occupancy</option></select></label><pre className="mt-3 overflow-x-auto rounded-xl bg-slate-950 p-4 text-xs text-emerald-200">{JSON.stringify(promotionAst, null, 2)}</pre><div className="mt-5 grid gap-3 sm:grid-cols-2"><label className="field-label">Cart unit price<input className="field-input" type="number" min="0.01" step="0.000001" value={cartPrice} onChange={(event) => setCartPrice(event.target.value)} /></label><label className="field-label">MWAC / BOM cost<input className="field-input" type="number" min="0" step="0.000001" value={cartCost} onChange={(event) => setCartCost(event.target.value)} /></label><label className="field-label">Minimum margin<input className="field-input" type="number" min="0" step="0.000001" value={cartMargin} onChange={(event) => setCartMargin(event.target.value)} /></label><label className="field-label">Offer A savings<input className="field-input" type="number" min="0" step="0.000001" value={discountOne} onChange={(event) => setDiscountOne(event.target.value)} /></label><label className="field-label">Offer B savings<input className="field-input" type="number" min="0" step="0.000001" value={discountTwo} onChange={(event) => setDiscountTwo(event.target.value)} /></label></div><button className="button-primary mt-5" onClick={() => void runPromotionSolver()} type="button">Optimize eligible discounts</button>{solverError && <ErrorText>{solverError}</ErrorText>}{promotionResult && <div className="mt-4 rounded-xl border border-emerald-200 bg-emerald-50 p-4 text-sm"><p>Chosen promotion savings: <strong>{dollars(promotionResult.total_savings_micros)}</strong></p><p className="mt-1">Net line total: <strong>{dollars(promotionResult.resulting_line_totals_micros[0] ?? 0)}</strong></p></div>}</div>
            <div className="space-y-6"><div className="panel p-6"><p className="eyebrow">OFFLINE FP-GROWTH</p><h2 className="mt-1 text-xl font-semibold">Smart aftercare recommendations</h2><p className="mt-2 text-sm text-slate-500">Mine local completed transactions without candidate generation, then query exact service/product UUID antecedents.</p><label className="field-label mt-5">Current service or product UUIDs<textarea rows={3} className="field-input font-mono text-xs" value={antecedents} onChange={(event) => setAntecedents(event.target.value)} placeholder="One or more UUIDs, separated by spaces or commas" /></label><button className="button-primary mt-4" disabled={busy} onClick={() => void refreshRecommendations()} type="button">Refresh patterns & recommend</button>{rules.map((rule, index) => <div key={`${rule.antecedent_uuids.join(":")}-${index}`} className="mt-4 rounded-xl border border-slate-200 p-4"><p className="font-mono text-xs">{rule.antecedent_uuids.join(" + ")} <span className="text-emerald-600">→</span> {rule.consequent_uuids.join(" + ")}</p><div className="mt-3 flex flex-wrap gap-2 text-xs text-slate-500"><span className="rounded-full bg-slate-100 px-2 py-1">support {(rule.support_ratio * 100).toFixed(1)}%</span><span className="rounded-full bg-slate-100 px-2 py-1">confidence {(rule.confidence_ratio * 100).toFixed(1)}%</span><span className="rounded-full bg-slate-100 px-2 py-1">lift {rule.lift_score.toFixed(2)}</span><span className="rounded-full bg-slate-100 px-2 py-1">conviction {Number.isFinite(rule.conviction_score) ? rule.conviction_score.toFixed(2) : "∞"}</span></div></div>)}{!rules.length && <p className="mt-4 text-xs text-slate-500">Recommendations require locally recorded completed sales and a matching antecedent.</p>}</div><div className="panel p-6"><p className="eyebrow">YIELD PRICING</p><h3 className="mt-1 text-lg font-semibold">Demand-aware booking price</h3><p className="mt-2 text-sm text-slate-500">Set occupancy and elasticity bounds; Rust calculates the price in fixed-point micros.</p><div className="mt-4 grid gap-3 sm:grid-cols-2">{[["Base price", yieldBase, setYieldBase], ["Current occupancy (0–1)", yieldOccupancy, setYieldOccupancy], ["Target occupancy (0–1)", yieldTarget, setYieldTarget], ["Elasticity γ", yieldGamma, setYieldGamma], ["Minimum multiplier", yieldMinimum, setYieldMinimum], ["Maximum multiplier", yieldMaximum, setYieldMaximum]].map(([label, value, setter]) => <label className="field-label" key={label as string}>{label as string}<input className="field-input" type="number" min="0" step="0.000001" value={value as string} onChange={(event) => (setter as (value: string) => void)(event.target.value)} /></label>)}</div><button className="button-secondary mt-4" onClick={() => void calculateYieldPrice()} type="button">Calculate time-based price</button>{yieldPrice !== null && <p className="mt-3 rounded-xl bg-emerald-50 p-3 text-sm text-emerald-800">Suggested price: <strong>{dollars(yieldPrice)}</strong></p>}</div></div>
          </div>}
        </section>
      </main>
    </div>
  );
}
