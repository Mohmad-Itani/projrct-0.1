import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { api, sanitizeText } from "../api";
import type {
  AnomalyAlert,
  BusinessMode,
  ForecastRequest,
  InventoryBatchSummary,
  InventoryForecast,
  LoginSession,
  NewProductInput,
  ProductNature,
  ProductSummary,
  ScalePortInfo,
  ScaleStatus,
  StocktakeLine,
  UnitOfMeasure,
  WarehouseSummary,
} from "../types";

type InventoryTab = "stock" | "backbar" | "stocktake" | "forecast";

interface ParsedGs1 {
  gtin: string | null;
  expiry_epoch: number | null;
  lot_number: string | null;
}

const MICRO = 1_000_000n;
const MAX_SAFE = BigInt(Number.MAX_SAFE_INTEGER);

function messageOf(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "code" in error) {
    return String((error as { code: unknown }).code);
  }
  return "The inventory request could not be completed.";
}

function sanitizeBarcode(value: string): string {
  return value
    .replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001C\u001E-\u001F\u007F]/g, "")
    .slice(0, 512);
}

function parseMicros(value: string): number {
  const match = /^([+-]?)(\d+)(?:\.(\d{1,6}))?$/.exec(value.trim());
  if (!match) throw new Error("Enter a non-negative value with at most six decimals.");
  const fraction = (match[3] ?? "").padEnd(6, "0");
  const magnitude = BigInt(match[2]) * MICRO + BigInt(fraction || "0");
  const signed = match[1] === "-" ? -magnitude : magnitude;
  if (signed < 0n || signed > MAX_SAFE) {
    throw new Error("This value exceeds the exact range supported by the desktop UI.");
  }
  return Number(signed);
}

function formatMicros(value: number, precision = 3): string {
  if (!Number.isSafeInteger(value)) return "Outside exact UI range";
  const scaled = BigInt(value);
  const divisor = 10n ** BigInt(6 - precision);
  const rounded = (scaled + divisor / 2n) / divisor;
  const major = rounded / 10n ** BigInt(precision);
  if (precision === 0) return major.toString();
  const fraction = (rounded % 10n ** BigInt(precision))
    .toString()
    .padStart(precision, "0");
  return `${major}.${fraction}`;
}

function parseGs1Date(value: string): number {
  if (!/^\d{6}$/.test(value)) throw new Error("GS1 expiry AI (17) must contain YYMMDD.");
  const yy = Number(value.slice(0, 2));
  const year = yy >= 50 ? 1900 + yy : 2000 + yy;
  const month = Number(value.slice(2, 4));
  const day = Number(value.slice(4, 6));
  if (month < 1 || month > 12 || day > 31) throw new Error("GS1 expiry date is invalid.");
  const lastDay = new Date(Date.UTC(year, month, 0)).getUTCDate();
  const date = new Date(Date.UTC(year, month - 1, day === 0 ? lastDay : day, 23, 59, 59));
  if (day !== 0 && date.getUTCDate() !== day) throw new Error("GS1 expiry date is invalid.");
  return Math.floor(date.getTime() / 1000);
}

function validGtin(value: string): boolean {
  if (!/^\d{14}$/.test(value)) return false;
  const digits = [...value].map(Number);
  const checkDigit = digits.pop();
  const sum = digits.reduce((total, digit, index) => total + digit * (index % 2 === 0 ? 3 : 1), 0);
  return (10 - (sum % 10)) % 10 === checkDigit;
}

export function parseGs1Barcode(scan: string): ParsedGs1 {
  const value = scan.trim().replace(/^\](?:C1|d2|Q3)/i, "");
  if (!value) throw new Error("Scan a GS1-128 or DataMatrix barcode.");
  let fields: Record<string, string> = {};

  if (value.includes("(")) {
    const matches = [...value.matchAll(/\((\d{2})\)([^()]*)/g)];
    if (matches.length === 0) throw new Error("The GS1 application identifiers are malformed.");
    for (const match of matches) fields[match[1]] = match[2].trim();
  } else {
    let cursor = 0;
    while (cursor < value.length) {
      if (value[cursor] === "\x1d") {
        cursor += 1;
        continue;
      }
      const ai = value.slice(cursor, cursor + 2);
      cursor += 2;
      if (ai === "01" || ai === "17") {
        const length = ai === "01" ? 14 : 6;
        const field = value.slice(cursor, cursor + length);
        if (field.length !== length) throw new Error(`GS1 application identifier ${ai} is truncated.`);
        fields[ai] = field;
        cursor += length;
      } else if (ai === "10") {
        const separator = value.indexOf("\x1d", cursor);
        fields[ai] = value.slice(cursor, separator < 0 ? undefined : separator);
        cursor = separator < 0 ? value.length : separator + 1;
      } else {
        throw new Error(`Unsupported GS1 application identifier ${ai}.`);
      }
    }
  }

  const gtin = fields["01"] || null;
  if (gtin && !validGtin(gtin)) throw new Error("The GS1 GTIN check digit is invalid.");
  const expiry_epoch = fields["17"] ? parseGs1Date(fields["17"]) : null;
  const lot_number = fields["10"]?.trim() || null;
  if (lot_number && lot_number.length > 20) {
    throw new Error("GS1 lot / batch AI (10) must not exceed 20 characters.");
  }
  return { gtin, expiry_epoch, lot_number };
}

function expiryDays(batch: InventoryBatchSummary, nowSeconds: number): number | null {
  if (batch.expiry_epoch === null) return null;
  return Math.ceil((batch.expiry_epoch - nowSeconds) / 86_400);
}

function expiryColor(days: number | null): string {
  if (days === null) return "#94a3b8";
  if (days <= 30) return "#ef4444";
  if (days <= 60) return "#f97316";
  if (days <= 90) return "#eab308";
  return "#34a982";
}

export default function InventoryWorkspace({
  businessMode,
  onBackToClients,
  onOpenScheduling,
  session,
}: {
  businessMode: BusinessMode;
  onBackToClients: () => void;
  onOpenScheduling: () => void;
  session: LoginSession;
}) {
  const [tab, setTab] = useState<InventoryTab>("stock");
  const [products, setProducts] = useState<ProductSummary[]>([]);
  const [warehouses, setWarehouses] = useState<WarehouseSummary[]>([]);
  const [selectedProductId, setSelectedProductId] = useState("");
  const [batches, setBatches] = useState<InventoryBatchSummary[]>([]);
  const [alerts, setAlerts] = useState<AnomalyAlert[]>([]);
  const [toast, setToast] = useState("");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [barcode, setBarcode] = useState("");
  const [parsedBarcode, setParsedBarcode] = useState<ParsedGs1 | null>(null);
  const [showNewProduct, setShowNewProduct] = useState(false);
  const [showReceipt, setShowReceipt] = useState(false);
  const [stocktakeId, setStocktakeId] = useState("");
  const [stocktakeLines, setStocktakeLines] = useState<StocktakeLine[]>([]);
  const [selectedWarehouse, setSelectedWarehouse] = useState("");
  const [scalePorts, setScalePorts] = useState<ScalePortInfo[]>([]);
  const [scalePort, setScalePort] = useState("");
  const [scaleStatus, setScaleStatus] = useState<ScaleStatus>({
    connected: false,
    latest_reading: null,
    last_error: null,
  });
  const [tareMicros, setTareMicros] = useState<number | null>(null);
  const [appointmentId, setAppointmentId] = useState("");
  const [consumableProductId, setConsumableProductId] = useState("");
  const [manualUsage, setManualUsage] = useState("");
  const [forecastResult, setForecastResult] = useState<InventoryForecast | null>(null);
  const [demandSeries, setDemandSeries] = useState("");
  const [forecastInputs, setForecastInputs] = useState({
    meanLead: "7",
    leadStd: "1",
    annualDemand: "",
    orderCost: "",
    holdingCost: "",
    seasonLength: "7",
  });

  const selectedProduct = useMemo(
    () => products.find((product) => product.product_uuid === selectedProductId) ?? null,
    [products, selectedProductId],
  );

  const refreshProducts = useCallback(async () => {
    const [nextProducts, nextWarehouses] = await Promise.all([
      api.inventoryProducts(session.session_token),
      api.inventoryWarehouses(session.session_token),
    ]);
    setProducts(nextProducts);
    setWarehouses(nextWarehouses);
    setSelectedProductId((current) =>
      nextProducts.some((product) => product.product_uuid === current)
        ? current
        : (nextProducts[0]?.product_uuid ?? ""),
    );
    setSelectedWarehouse((current) =>
      nextWarehouses.some((warehouse) => warehouse.warehouse_uuid === current)
        ? current
        : (nextWarehouses[0]?.warehouse_uuid ?? ""),
    );
  }, [session.session_token]);

  const refreshBatches = useCallback(async () => {
    if (!selectedProductId) {
      setBatches([]);
      return;
    }
    setBatches(await api.inventoryBatches(session.session_token, selectedProductId));
  }, [selectedProductId, session.session_token]);

  useEffect(() => {
    let mounted = true;
    setLoading(true);
    Promise.all([
      api.inventoryProducts(session.session_token),
      api.inventoryWarehouses(session.session_token),
      api.inventoryAlerts(session.session_token, 50),
    ])
      .then(([nextProducts, nextWarehouses, nextAlerts]) => {
        if (!mounted) return;
        setProducts(nextProducts);
        setWarehouses(nextWarehouses);
        setAlerts(nextAlerts);
        setSelectedProductId(nextProducts[0]?.product_uuid ?? "");
        setSelectedWarehouse(nextWarehouses[0]?.warehouse_uuid ?? "");
      })
      .catch((reason: unknown) => setError(messageOf(reason)))
      .finally(() => {
        if (mounted) setLoading(false);
      });
    return () => {
      mounted = false;
    };
  }, [session.session_token]);

  useEffect(() => {
    void refreshBatches().catch((reason: unknown) => setError(messageOf(reason)));
  }, [refreshBatches]);

  useEffect(() => {
    if (!scaleStatus.connected) return;
    const timer = window.setInterval(() => {
      api
        .scaleStatus(session.session_token)
        .then(setScaleStatus)
        .catch((reason: unknown) => setError(messageOf(reason)));
    }, 350);
    return () => window.clearInterval(timer);
  }, [scaleStatus.connected, session.session_token]);

  async function handleBarcode(event: FormEvent) {
    event.preventDefault();
    try {
      const result = parseGs1Barcode(barcode);
      setParsedBarcode(result);
      if (result.gtin) {
        const matching = products.find((product) => product.gs1_gtin === result.gtin);
        if (matching) setSelectedProductId(matching.product_uuid);
      }
      setError("");
    } catch (reason) {
      setParsedBarcode(null);
      setError(messageOf(reason));
    }
  }

  async function startScale() {
    try {
      const ports = await api.scalePorts(session.session_token);
      setScalePorts(ports);
      if (!scalePort && ports[0]) setScalePort(ports[0].port_name);
      if (!scalePort && !ports[0]) throw new Error("No serial scale ports were found.");
      await api.startScale(session.session_token, scalePort || ports[0].port_name);
      setScaleStatus({ connected: true, latest_reading: null, last_error: null });
      setTareMicros(null);
      setError("");
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function stopScale() {
    try {
      await api.stopScale(session.session_token);
      setScaleStatus((current) => ({ ...current, connected: false }));
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function loadStocktake(id: string) {
    setStocktakeId(id);
    setStocktakeLines(await api.blindStocktakeLines(session.session_token, id));
  }

  async function beginStocktake() {
    if (!selectedWarehouse) {
      setError("Create or select a warehouse before starting a stocktake.");
      return;
    }
    try {
      const id = await api.startBlindStocktake(session.session_token, selectedWarehouse);
      await loadStocktake(id);
      setError("");
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function saveStocktakeCount(batchUuid: string, value: string) {
    try {
      await api.recordBlindStocktakeCount(
        session.session_token,
        stocktakeId,
        batchUuid,
        parseMicros(value),
      );
      setStocktakeLines(await api.blindStocktakeLines(session.session_token, stocktakeId));
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function finalizeStocktake() {
    try {
      const adjustments = await api.finalizeBlindStocktake(session.session_token, stocktakeId);
      setToast(`Stocktake finalized · ${adjustments} adjustment${adjustments === 1 ? "" : "s"} recorded`);
      setStocktakeId("");
      setStocktakeLines([]);
      await refreshProducts();
      await refreshBatches();
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function submitActualUsage(event: FormEvent) {
    event.preventDefault();
    try {
      const reading = scaleStatus.connected ? scaleStatus.latest_reading : null;
      const consumableProduct = products.find((product) => product.product_uuid === consumableProductId);
      if (reading && consumableProduct?.base_unit_of_measure !== reading.unit) {
        throw new Error("Scale reading unit does not match the selected product base unit.");
      }
      const quantity = reading
        ? Math.max(0, reading.quantity_micros - (tareMicros ?? 0))
        : parseMicros(manualUsage);
      if (!appointmentId || !consumableProductId || quantity <= 0) {
        throw new Error("Choose an appointment, a BOM product, and a positive measured amount.");
      }
      await api.recordAppointmentConsumableUsage(session.session_token, {
        appointment_uuid: appointmentId.trim(),
        product_uuid: consumableProductId,
        quantity_micros: quantity,
      });
      setToast("Actual service consumption was recorded in the stock ledger.");
      setManualUsage("");
      await refreshProducts();
      await refreshBatches();
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function runForecast(event: FormEvent) {
    event.preventDefault();
    if (!selectedProduct) return;
    try {
      const demand = demandSeries
        .split(",")
        .map((value) => parseMicros(value.trim()));
      const request: ForecastRequest = {
        product_uuid: selectedProduct.product_uuid,
        daily_demand_micros: demand,
        season_length: Number(forecastInputs.seasonLength),
        alpha: 0.3,
        beta: 0.1,
        gamma: 0.2,
        mean_lead_time_days: Number(forecastInputs.meanLead),
        lead_time_std_days: Number(forecastInputs.leadStd),
        annual_demand_micros: parseMicros(forecastInputs.annualDemand),
        order_cost_micros: parseMicros(forecastInputs.orderCost),
        annual_holding_cost_per_unit_micros: parseMicros(forecastInputs.holdingCost),
        supplier_uuid: null,
      };
      setForecastResult(await api.forecastInventory(session.session_token, request));
      setError("");
      await refreshProducts();
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  async function runAnomalyScan() {
    try {
      const count = await api.scanInventoryAnomalies(session.session_token);
      setAlerts(await api.inventoryAlerts(session.session_token, 50));
      setToast(`${count} new forensic alert${count === 1 ? "" : "s"} recorded.`);
    } catch (reason) {
      setError(messageOf(reason));
    }
  }

  const nowSeconds = Math.floor(Date.now() / 1000);
  const expiring = batches
    .map((batch) => ({ batch, days: expiryDays(batch, nowSeconds) }))
    .sort((left, right) => (left.days ?? Number.MAX_SAFE_INTEGER) - (right.days ?? Number.MAX_SAFE_INTEGER));
  const tabs: { id: InventoryTab; label: string }[] = [
    { id: "stock", label: "Stock & expiry" },
    { id: "backbar", label: "Backbar & scale" },
    { id: "stocktake", label: "Blind stocktake" },
    { id: "forecast", label: "Forecast & alerts" },
  ];

  return (
    <div className="workspace-grid">
      <aside className="sidebar">
        <div className="brand-lockup">
          <div className="brand-mark">w</div>
          <div>
            <p className="font-semibold tracking-tight">wabi</p>
            <p className="text-[10px] uppercase tracking-[0.2em] text-slate-400">{businessMode} workspace</p>
          </div>
        </div>
        <div className="mt-10 space-y-1">
          <p className="sidebar-label">Workspace</p>
          <button className="nav-item" onClick={onBackToClients} type="button"><span>◫</span> Clients</button>
          <button className="nav-item" onClick={onOpenScheduling} type="button"><span>◷</span> Appointments</button>
          <button className="nav-item nav-item-active" type="button"><span>▤</span> Inventory</button>
        </div>
        <div className="sidebar-bottom">
          <div className="secure-indicator"><span className="secure-dot" /><span>Append-only stock ledger</span></div>
          <p className="mt-4 text-xs text-slate-500">Signed in as {session.username}</p>
        </div>
      </aside>
      <main className="min-w-0">
      <header className="workspace-header">
        <div>
          <p className="eyebrow">SUPPLY & TRACEABILITY</p>
          <h1 className="mt-1 text-2xl font-semibold tracking-tight">Inventory control</h1>
          <p className="mt-1 text-sm text-slate-500">
            {businessMode} edition · fixed-point quantities · offline ledger
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <button className="button-secondary" onClick={() => setShowNewProduct(true)}>
            ＋ Product
          </button>
          <button className="button-primary" onClick={() => setShowReceipt(true)}>
            Receive batch
          </button>
        </div>
      </header>

      <section className="workspace-content">
        <section className="inventory-metrics">
          <article className="metric-card">
            <p className="metric-label">Active products</p>
            <p className="metric-value">{products.length.toLocaleString()}</p>
            <p className="metric-foot">SKU and consumable catalog</p>
          </article>
          <article className="metric-card">
            <p className="metric-label">Tracked batches</p>
            <p className="metric-value">{batches.length.toLocaleString()}</p>
            <p className="metric-foot">Selected product · all warehouses</p>
          </article>
          <article className="metric-card">
            <p className="metric-label">Encrypted anomaly alerts</p>
            <p className="metric-value">{alerts.length.toLocaleString()}</p>
            <p className="metric-foot">Modified Z-score above 3.5</p>
          </article>
        </section>

        <nav className="inventory-tabs" aria-label="Inventory sections">
          {tabs.map((item) => (
            <button
              aria-current={tab === item.id ? "page" : undefined}
              className={tab === item.id ? "inventory-tab inventory-tab-active" : "inventory-tab"}
              key={item.id}
              onClick={() => setTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </nav>

        {error && <div className="error-banner mb-4">{error}</div>}
        {loading && <div className="panel mb-4 p-4 text-sm text-slate-500">Loading inventory…</div>}

        {tab === "stock" && (
          <div className="grid gap-5 xl:grid-cols-[minmax(0,1.3fr)_minmax(320px,0.7fr)]">
            <section className="panel overflow-hidden">
              <div className="grid-toolbar">
                <div>
                  <p className="eyebrow">PRODUCT REGISTER</p>
                  <h2 className="mt-1 text-lg font-semibold">Catalog & on-hand</h2>
                </div>
                <select
                  aria-label="Selected product"
                  className="field-input max-w-sm"
                  onChange={(event) => setSelectedProductId(event.target.value)}
                  value={selectedProductId}
                >
                  {products.map((product) => (
                    <option key={product.product_uuid} value={product.product_uuid}>
                      {product.sku} · {product.name}
                    </option>
                  ))}
                </select>
              </div>
              <div className="inventory-product-table">
                <div className="inventory-table-head">
                  <span>SKU / product</span>
                  <span>Nature</span>
                  <span>On hand</span>
                  <span>MWAC / base unit</span>
                </div>
                {products.map((product) => (
                  <button
                    className={product.product_uuid === selectedProductId ? "inventory-row inventory-row-selected" : "inventory-row"}
                    key={product.product_uuid}
                    onClick={() => setSelectedProductId(product.product_uuid)}
                  >
                    <span className="min-w-0">
                      <strong className="block truncate">{product.name}</strong>
                      <small>{product.sku}{product.gs1_gtin ? ` · GTIN ${product.gs1_gtin}` : ""}</small>
                    </span>
                    <span className="capitalize">{product.item_nature.replaceAll("_", " ")}</span>
                    <span className="tabular-nums">{formatMicros(product.on_hand_qty_micros)} {product.base_unit_of_measure}</span>
                    <span className="tabular-nums">{formatMicros(product.moving_average_cost_micros, 2)}</span>
                  </button>
                ))}
                {!products.length && !loading && (
                  <div className="empty-state">Create a product to begin tracking inventory.</div>
                )}
              </div>
            </section>

            <section className="panel p-5">
              <div className="mb-4 flex items-start justify-between gap-4">
                <div>
                  <p className="eyebrow">BATCH EXPIRY HEATMAP</p>
                  <h2 className="mt-1 text-lg font-semibold">{selectedProduct?.name ?? "Select a product"}</h2>
                  <p className="mt-1 text-xs text-slate-500">FEFO issue order · expired batches are not eligible for deduction</p>
                </div>
                <span className="text-xs text-slate-500">{batches.length} lots</span>
              </div>
              <div className="mb-4 flex flex-wrap gap-3 text-xs text-slate-500">
                {[[30, "#ef4444"], [60, "#f97316"], [90, "#eab308"], [91, "#34a982"]].map(([days, color]) => (
                  <span className="inline-flex items-center gap-1.5" key={days}>
                    <i className="expiry-legend-dot" style={{ backgroundColor: color as string }} />
                    {days === 91 ? "90+ days" : `≤${days} days`}
                  </span>
                ))}
              </div>
              <div className="space-y-3">
                {expiring.map(({ batch, days }) => {
                  const color = expiryColor(days);
                  return (
                    <div className="expiry-batch-card" key={batch.batch_uuid}>
                      <div className="flex items-start justify-between gap-3">
                        <div>
                          <p className="font-medium">Lot {batch.lot_number}</p>
                          <p className="mt-1 text-xs text-slate-500">
                            {batch.remaining_qty_micros > 0
                              ? `${formatMicros(batch.remaining_qty_micros)} ${selectedProduct?.base_unit_of_measure ?? ""}`
                              : "Depleted"}
                          </p>
                        </div>
                        <span className="text-xs font-semibold" style={{ color }}>
                          {days === null ? "No expiry" : days < 0 ? "Expired" : `${days} days`}
                        </span>
                      </div>
                      <div className="expiry-track">
                        <span
                          className="expiry-fill"
                          style={{
                            backgroundColor: color,
                            width: `${days === null ? 0 : Math.max(3, Math.min(100, 100 - Math.max(0, days) / 1.8))}%`,
                          }}
                        />
                      </div>
                    </div>
                  );
                })}
                {!expiring.length && <p className="empty-state">No batch records for this product.</p>}
              </div>
            </section>

            <form className="panel p-5 xl:col-span-2" onSubmit={handleBarcode}>
              <p className="eyebrow">GS1-128 / DATAMATRIX SCAN</p>
              <div className="mt-3 flex flex-wrap gap-3">
                <input
                  aria-label="GS1 barcode contents"
                  autoComplete="off"
                  className="field-input min-w-[260px] flex-1 font-mono"
                  maxLength={512}
                  placeholder="Scan or paste GS1 barcode data"
                  value={barcode}
                  onChange={(event) => setBarcode(sanitizeBarcode(event.target.value))}
                />
                <button className="button-secondary" type="submit">Parse identifiers</button>
              </div>
              {parsedBarcode && (
                <div className="mt-3 flex flex-wrap gap-5 text-sm">
                  <span>GTIN: <strong>{parsedBarcode.gtin ?? "—"}</strong></span>
                  <span>Lot: <strong>{parsedBarcode.lot_number ?? "—"}</strong></span>
                  <span>Expiry: <strong>{parsedBarcode.expiry_epoch ? new Date(parsedBarcode.expiry_epoch * 1000).toLocaleDateString() : "—"}</strong></span>
                  {parsedBarcode.gtin && products.some((product) => product.gs1_gtin === parsedBarcode.gtin) && (
                    <button className="button-secondary" onClick={() => setShowReceipt(true)} type="button">
                      Receive scanned batch
                    </button>
                  )}
                  {parsedBarcode.gtin && !products.some((product) => product.gs1_gtin === parsedBarcode.gtin) && (
                    <span className="text-xs text-amber-700 dark:text-amber-300">
                      GTIN not registered. Create or select its product before receiving.
                    </span>
                  )}
                </div>
              )}
            </form>
          </div>
        )}

        {tab === "backbar" && (
          <div className="grid gap-5 xl:grid-cols-2">
            <section className="panel p-5">
              <p className="eyebrow">PRECISION BACKBAR & COMPOUNDING</p>
              <h2 className="mt-1 text-lg font-semibold">Live scale console</h2>
              <div className="mt-4 flex gap-2">
                <select
                  aria-label="Serial scale port"
                  className="field-input min-w-0 flex-1"
                  onFocus={() => {
                    void api.scalePorts(session.session_token).then(setScalePorts).catch((reason: unknown) => setError(messageOf(reason)));
                  }}
                  onChange={(event) => setScalePort(event.target.value)}
                  value={scalePort}
                >
                  <option value="">Select a serial port</option>
                  {scalePorts.map((port) => <option key={port.port_name} value={port.port_name}>{port.port_name} · {port.description}</option>)}
                </select>
                {scaleStatus.connected ? (
                  <button className="button-secondary" onClick={() => void stopScale()} type="button">Disconnect</button>
                ) : (
                  <button className="button-primary" onClick={() => void startScale()} type="button">Connect</button>
                )}
              </div>
              <div className="scale-display mt-5">
                <div className="flex items-end justify-between">
                  <div>
                    <p className="text-xs uppercase tracking-[0.16em] text-slate-400">{scaleStatus.connected ? "STABLE SERIAL READING" : "SCALE DISCONNECTED"}</p>
                    <p className="mt-2 font-mono text-4xl font-semibold tabular-nums">
                      {scaleStatus.latest_reading
                        ? formatMicros(Math.max(0, scaleStatus.latest_reading.quantity_micros - (tareMicros ?? 0)), 3)
                        : "0.000"}
                      <span className="ml-2 text-base text-slate-400">{scaleStatus.latest_reading?.unit ?? "g"}</span>
                    </p>
                  </div>
                  <button
                    className="scale-tare-button"
                    disabled={!scaleStatus.latest_reading}
                    onClick={() => setTareMicros(scaleStatus.latest_reading?.quantity_micros ?? null)}
                    type="button"
                  >
                    TARE
                  </button>
                </div>
                <div className="scale-gauge mt-5">
                  <span style={{ width: `${scaleStatus.latest_reading ? Math.min(100, Math.max(2, (scaleStatus.latest_reading.quantity_micros - (tareMicros ?? 0)) / 500_000)) : 0}%` }} />
                </div>
                {scaleStatus.last_error && <p className="mt-3 text-xs text-rose-400">{scaleStatus.last_error}</p>}
              </div>
              <p className="mt-3 text-xs text-slate-500">
                The reader accepts newline-terminated ASCII readings in g, kg, mg, mL, or L. Tare is applied locally; raw movement quantities remain integer micro-units.
              </p>
            </section>

            <form className="panel p-5" onSubmit={submitActualUsage}>
              <p className="eyebrow">MEASURED SERVICE CONSUMPTION</p>
              <h2 className="mt-1 text-lg font-semibold">Record a real dispensed amount</h2>
              <div className="mt-4 grid gap-3">
                <label className="field-label">
                  Appointment UUID
                  <input className="field-input" required value={appointmentId} onChange={(event) => setAppointmentId(sanitizeText(event.target.value, 36))} />
                </label>
                <label className="field-label">
                  BOM product
                  <select className="field-input" required value={consumableProductId} onChange={(event) => setConsumableProductId(event.target.value)}>
                    <option value="">Select consumable</option>
                    {products.filter((product) => product.item_nature !== "retail_good").map((product) => (
                      <option key={product.product_uuid} value={product.product_uuid}>{product.sku} · {product.name}</option>
                    ))}
                  </select>
                </label>
                <label className="field-label">
                  Manual amount (used when no scale reading is available)
                  <input className="field-input" inputMode="decimal" value={manualUsage} onChange={(event) => setManualUsage(sanitizeText(event.target.value, 32))} />
                </label>
                <button className="button-primary" type="submit">
                  Record {scaleStatus.latest_reading ? "tare-adjusted scale reading" : "measured quantity"}
                </button>
              </div>
              <p className="mt-3 text-xs text-slate-500">
                A measured entry is linked to the active appointment and replaces automatic standard-quantity backflush for that BOM product. Unentered mandatory BOM items are backflushed at completion.
              </p>
            </form>
          </div>
        )}

        {tab === "stocktake" && (
          <section className="panel p-5">
            <div className="flex flex-wrap items-end justify-between gap-4">
              <div>
                <p className="eyebrow">BLIND PHYSICAL STOCKTAKE</p>
                <h2 className="mt-1 text-lg font-semibold">Count without system quantity cues</h2>
                <p className="mt-1 text-sm text-slate-500">Expected quantities are never returned to the counting interface.</p>
              </div>
              <div className="flex flex-wrap gap-2">
                <select className="field-input min-w-[220px]" onChange={(event) => setSelectedWarehouse(event.target.value)} value={selectedWarehouse}>
                  <option value="">Select warehouse</option>
                  {warehouses.map((warehouse) => <option key={warehouse.warehouse_uuid} value={warehouse.warehouse_uuid}>{warehouse.name} · {warehouse.warehouse_code}</option>)}
                </select>
                <button className="button-primary" onClick={() => void beginStocktake()} type="button">Start blind count</button>
              </div>
            </div>
            {stocktakeId && (
              <>
                <p className="mt-4 rounded-lg bg-emerald-500/10 p-3 text-sm text-emerald-700 dark:text-emerald-300">
                  Counting session {stocktakeId}. Enter the observed quantity for each lot.
                </p>
                <div className="mt-4 divide-y divide-slate-200/70 dark:divide-slate-700/70">
                  {stocktakeLines.map((line) => (
                    <div className="grid items-center gap-3 py-3 md:grid-cols-[1fr_1fr_180px]" key={line.batch_uuid}>
                      <div>
                        <p className="font-medium">{line.product_name} <span className="text-xs text-slate-400">{line.sku}</span></p>
                        <p className="text-xs text-slate-500">Lot {line.lot_number} · {line.base_unit_of_measure}</p>
                      </div>
                      <span className="text-xs text-slate-500">{line.counted_qty_micros === null ? "Not counted" : "Count entered"}</span>
                      <input
                        aria-label={`Count for ${line.product_name}, lot ${line.lot_number}`}
                        className="field-input"
                        inputMode="decimal"
                        onBlur={(event) => {
                          if (event.target.value) void saveStocktakeCount(line.batch_uuid, event.target.value);
                        }}
                        placeholder="Observed quantity"
                      />
                    </div>
                  ))}
                  {!stocktakeLines.length && <p className="py-6 text-sm text-slate-500">No positive batch quantities were captured for this warehouse.</p>}
                </div>
                <button className="button-primary mt-5" disabled={!stocktakeLines.length || stocktakeLines.some((line) => line.counted_qty_micros === null)} onClick={() => void finalizeStocktake()} type="button">
                  Finalize and append adjustments
                </button>
              </>
            )}
          </section>
        )}

        {tab === "forecast" && (
          <div className="grid gap-5 xl:grid-cols-[minmax(0,1fr)_minmax(320px,0.8fr)]">
            <form className="panel p-5" onSubmit={runForecast}>
              <p className="eyebrow">OFFLINE HOLT-WINTERS + STOCHASTIC REORDER</p>
              <h2 className="mt-1 text-lg font-semibold">Demand and supplier uncertainty</h2>
              <div className="mt-4 grid gap-3 sm:grid-cols-2">
                <label className="field-label sm:col-span-2">
                  Product
                  <select className="field-input" value={selectedProductId} onChange={(event) => setSelectedProductId(event.target.value)}>
                    {products.map((product) => <option key={product.product_uuid} value={product.product_uuid}>{product.sku} · {product.name}</option>)}
                  </select>
                </label>
                <label className="field-label sm:col-span-2">
                  Historical daily demand, comma-separated in base units
                  <textarea className="field-input min-h-24" placeholder="2, 3, 4, 2, 5, 6, 3, 4, 2, 3, 5, 7, 4, 3" value={demandSeries} onChange={(event) => setDemandSeries(sanitizeText(event.target.value, 4000))} />
                </label>
                <label className="field-label">Season length (days)<input className="field-input" min="2" type="number" value={forecastInputs.seasonLength} onChange={(event) => setForecastInputs((current) => ({ ...current, seasonLength: event.target.value }))} /></label>
                <label className="field-label">Mean lead time (days)<input className="field-input" min="0.01" step="0.1" type="number" value={forecastInputs.meanLead} onChange={(event) => setForecastInputs((current) => ({ ...current, meanLead: event.target.value }))} /></label>
                <label className="field-label">Lead-time standard deviation<input className="field-input" min="0" step="0.1" type="number" value={forecastInputs.leadStd} onChange={(event) => setForecastInputs((current) => ({ ...current, leadStd: event.target.value }))} /></label>
                <label className="field-label">Annual demand (base units)<input className="field-input" inputMode="decimal" value={forecastInputs.annualDemand} onChange={(event) => setForecastInputs((current) => ({ ...current, annualDemand: event.target.value }))} /></label>
                <label className="field-label">Order cost (currency)<input className="field-input" inputMode="decimal" value={forecastInputs.orderCost} onChange={(event) => setForecastInputs((current) => ({ ...current, orderCost: event.target.value }))} /></label>
                <label className="field-label">Annual holding cost / base unit<input className="field-input" inputMode="decimal" value={forecastInputs.holdingCost} onChange={(event) => setForecastInputs((current) => ({ ...current, holdingCost: event.target.value }))} /></label>
              </div>
              <button className="button-primary mt-5" type="submit">Calculate at 99% service level</button>
            </form>

            <section className="panel p-5">
              <p className="eyebrow">OWNER FORENSIC SIGNALS</p>
              <div className="flex items-center justify-between gap-3">
                <h2 className="mt-1 text-lg font-semibold">Consumption anomalies</h2>
                <button className="button-secondary" onClick={() => void runAnomalyScan()} type="button">Scan history</button>
              </div>
              {forecastResult && (
                <div className="forecast-result mt-4">
                  <div><span>Next-day forecast</span><strong>{formatMicros(forecastResult.forecast_next_day_micros)}</strong></div>
                  <div><span>Safety stock</span><strong>{formatMicros(forecastResult.safety_stock_micros)}</strong></div>
                  <div><span>Reorder point</span><strong>{formatMicros(forecastResult.reorder_point_micros)}</strong></div>
                  <div><span>Economic order quantity</span><strong>{formatMicros(forecastResult.economic_order_qty_micros)}</strong></div>
                  <div className="sm:col-span-2">
                    <span>Draft purchase order</span>
                    <strong>{forecastResult.purchase_order_uuid ?? "Not required at current stock level"}</strong>
                  </div>
                </div>
              )}
              <div className="mt-4 space-y-3">
                {alerts.map((alert) => (
                  <article className="anomaly-card" key={alert.alert_uuid}>
                    <p className="font-medium">Dispense outlier · Z {alert.modified_z_score.toFixed(2)}</p>
                    <p className="mt-1 text-xs text-slate-500">
                      Service {alert.service_uuid.slice(0, 8)} · staff {alert.staff_user_uuid.slice(0, 8)} · product {alert.product_uuid.slice(0, 8)}
                    </p>
                    <p className="mt-1 text-xs text-slate-500">
                      Observed {formatMicros(alert.actual_qty_micros)} · median {formatMicros(alert.median_qty_micros)}
                    </p>
                  </article>
                ))}
                {!alerts.length && <p className="text-sm text-slate-500">No encrypted anomaly alerts have been generated.</p>}
              </div>
            </section>
          </div>
        )}
      </section>

      {showNewProduct && (
        <ProductDialog
          onClose={() => setShowNewProduct(false)}
          onCreated={async () => {
            setShowNewProduct(false);
            await refreshProducts();
          }}
          session={session}
        />
      )}
      {showReceipt && (
        <ReceiptDialog
          initialBarcode={parsedBarcode}
          initialProductId={parsedBarcode?.gtin
            ? products.find((product) => product.gs1_gtin === parsedBarcode.gtin)?.product_uuid
            : undefined}
          onClose={() => setShowReceipt(false)}
          onReceived={async (productId) => {
            setShowReceipt(false);
            await refreshProducts();
            setSelectedProductId(productId);
            await api.inventoryBatches(session.session_token, productId).then(setBatches);
          }}
          products={products}
          session={session}
          warehouses={warehouses}
        />
      )}
      {toast && (
        <div className="toast" role="status">
          <span>{toast}</span>
          <button aria-label="Dismiss" onClick={() => setToast("")}>×</button>
        </div>
      )}
      </main>
    </div>
  );
}

function ProductDialog({
  session,
  onClose,
  onCreated,
}: {
  session: LoginSession;
  onClose: () => void;
  onCreated: () => Promise<void>;
}) {
  const [values, setValues] = useState({
    sku: "",
    name: "",
    gtin: "",
    nature: "retail_good" as ProductNature,
    unit: "piece" as UnitOfMeasure,
  });
  const [error, setError] = useState("");
  async function submit(event: FormEvent) {
    event.preventDefault();
    try {
      const input: NewProductInput = {
        sku: sanitizeText(values.sku.trim(), 80),
        name: sanitizeText(values.name.trim(), 200),
        gs1_gtin: values.gtin ? values.gtin.trim() : null,
        category_uuid: null,
        item_nature: values.nature,
        base_unit_of_measure: values.unit,
        conversion_matrix: [],
        tax_rate_micros: 0,
        minimum_margin_micros: 0,
      };
      if (input.gs1_gtin && !validGtin(input.gs1_gtin)) {
        throw new Error("Enter a valid GTIN-14 including its GS1 check digit.");
      }
      await api.createInventoryProduct(session.session_token, input);
      await onCreated();
    } catch (reason) {
      setError(messageOf(reason));
    }
  }
  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-slate-950/60 p-4 backdrop-blur-sm">
      <form className="panel w-full max-w-xl p-6" onSubmit={submit}>
        <p className="eyebrow">PRODUCT MASTER</p>
        <h2 className="mt-1 text-xl font-semibold">Create a fixed-point item</h2>
        <div className="mt-5 grid gap-3 sm:grid-cols-2">
          <label className="field-label">SKU<input className="field-input" maxLength={80} required value={values.sku} onChange={(event) => setValues((current) => ({ ...current, sku: sanitizeText(event.target.value, 80) }))} /></label>
          <label className="field-label">Name<input className="field-input" maxLength={200} required value={values.name} onChange={(event) => setValues((current) => ({ ...current, name: sanitizeText(event.target.value, 200) }))} /></label>
          <label className="field-label">GS1 GTIN-14<input className="field-input font-mono" inputMode="numeric" maxLength={14} value={values.gtin} onChange={(event) => setValues((current) => ({ ...current, gtin: event.target.value.replace(/\D/g, "").slice(0, 14) }))} /></label>
          <label className="field-label">Item nature<select className="field-input" value={values.nature} onChange={(event) => setValues((current) => ({ ...current, nature: event.target.value as ProductNature }))}>
            <option value="retail_good">Retail good · FIFO</option>
            <option value="service_consumable">Service consumable · FEFO</option>
            <option value="dual_use">Dual use · FEFO</option>
            <option value="medical_controlled">Medical controlled · FEFO</option>
            <option value="kit_bundle">Kit / bundle · FEFO</option>
          </select></label>
          <label className="field-label">Base unit<select className="field-input" value={values.unit} onChange={(event) => setValues((current) => ({ ...current, unit: event.target.value as UnitOfMeasure }))}>
            <option value="piece">Piece</option><option value="gram">Gram</option><option value="milliliter">Milliliter</option><option value="milligram">Milligram</option><option value="international_unit">International unit</option>
          </select></label>
        </div>
        {error && <p className="error-banner mt-4">{error}</p>}
        <div className="mt-6 flex justify-end gap-2">
          <button className="button-secondary" onClick={onClose} type="button">Cancel</button>
          <button className="button-primary" type="submit">Create product</button>
        </div>
      </form>
    </div>
  );
}

function ReceiptDialog({
  session,
  products,
  warehouses,
  initialBarcode,
  initialProductId,
  onClose,
  onReceived,
}: {
  session: LoginSession;
  products: ProductSummary[];
  warehouses: WarehouseSummary[];
  initialBarcode: ParsedGs1 | null;
  initialProductId?: string;
  onClose: () => void;
  onReceived: (productId: string) => Promise<void>;
}) {
  const [productId, setProductId] = useState(
    initialProductId ?? (initialBarcode?.gtin ? "" : products[0]?.product_uuid ?? ""),
  );
  const [warehouseId, setWarehouseId] = useState(warehouses[0]?.warehouse_uuid ?? "");
  const [lot, setLot] = useState(initialBarcode?.lot_number ?? "");
  const [expiry, setExpiry] = useState(initialBarcode?.expiry_epoch
    ? new Date(initialBarcode.expiry_epoch * 1000).toISOString().slice(0, 10)
    : "");
  const [quantity, setQuantity] = useState("");
  const [unitCost, setUnitCost] = useState("");
  const [landed, setLanded] = useState("0");
  const [error, setError] = useState("");
  async function submit(event: FormEvent) {
    event.preventDefault();
    try {
      if (!warehouseId) throw new Error("Create a warehouse before receiving a batch.");
      const product = products.find((item) => item.product_uuid === productId);
      const expiryEpoch = expiry ? Math.floor(new Date(`${expiry}T23:59:59Z`).getTime() / 1000) : null;
      if (product && ["service_consumable", "medical_controlled"].includes(product.item_nature) && expiryEpoch === null) {
        throw new Error("Regulated and service-consumable batches require an expiry date.");
      }
      await api.receiveInventoryStock(session.session_token, {
        product_uuid: productId,
        warehouse_uuid: warehouseId,
        supplier_uuid: null,
        lot_number: sanitizeText(lot.trim(), 120),
        manufacture_epoch: null,
        expiry_epoch: expiryEpoch,
        quantity_micros: parseMicros(quantity),
        unit_invoice_cost_micros: parseMicros(unitCost),
        landed_cost_allocation_micros: parseMicros(landed),
        reference_document_uuid: null,
      });
      await onReceived(productId);
    } catch (reason) {
      setError(messageOf(reason));
    }
  }
  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-slate-950/60 p-4 backdrop-blur-sm">
      <form className="panel w-full max-w-xl p-6" onSubmit={submit}>
        <p className="eyebrow">PURCHASE RECEIPT</p>
        <h2 className="mt-1 text-xl font-semibold">Receive a traceable batch</h2>
        <div className="mt-5 grid gap-3 sm:grid-cols-2">
          <label className="field-label sm:col-span-2">Product<select className="field-input" required value={productId} onChange={(event) => setProductId(event.target.value)}><option value="">Select product</option>{products.map((product) => <option key={product.product_uuid} value={product.product_uuid}>{product.sku} · {product.name}</option>)}</select></label>
          <label className="field-label sm:col-span-2">Warehouse<select className="field-input" value={warehouseId} onChange={(event) => setWarehouseId(event.target.value)}>{warehouses.map((warehouse) => <option key={warehouse.warehouse_uuid} value={warehouse.warehouse_uuid}>{warehouse.name}</option>)}</select></label>
          <label className="field-label">Lot / batch number<input className="field-input" maxLength={120} required value={lot} onChange={(event) => setLot(sanitizeText(event.target.value, 120))} /></label>
          <label className="field-label">Expiry date<input className="field-input" type="date" value={expiry} onChange={(event) => setExpiry(event.target.value)} /></label>
          <label className="field-label">Received quantity<input className="field-input" inputMode="decimal" required value={quantity} onChange={(event) => setQuantity(event.target.value)} /></label>
          <label className="field-label">Invoice cost / base unit<input className="field-input" inputMode="decimal" required value={unitCost} onChange={(event) => setUnitCost(event.target.value)} /></label>
          <label className="field-label sm:col-span-2">Landed cost allocation (total)<input className="field-input" inputMode="decimal" required value={landed} onChange={(event) => setLanded(event.target.value)} /></label>
        </div>
        {error && <p className="error-banner mt-4">{error}</p>}
        <div className="mt-6 flex justify-end gap-2">
          <button className="button-secondary" onClick={onClose} type="button">Cancel</button>
          <button className="button-primary" disabled={!products.length || !productId} type="submit">Commit receipt</button>
        </div>
      </form>
    </div>
  );
}
