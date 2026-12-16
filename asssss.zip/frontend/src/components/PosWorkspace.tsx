import { useEffect, useMemo, useState, type FormEvent } from "react";
import { api } from "../api";
import { parseGs1Barcode } from "./InventoryWorkspace";
import type {
  BusinessMode,
  CreatePosInvoiceRequest,
  DenominationCount,
  LoginSession,
  ParkedCartSummary,
  PosInvoiceCreated,
  PosInvoiceLineInput,
  PosPaymentInput,
  PosProductSummary,
  PosPrinterTransport,
  PosRegisterSummary,
  PosSessionSummary,
  PosWarehouseSummary,
} from "../types";

type CartSnapshot = {
  lines: PosInvoiceLineInput[];
  payments: PosPaymentInput[];
  client_uuid: string | null;
  header_discount_micros: number;
};

const SCALE = 1_000_000;

function messageOf(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "code" in error) {
    return String((error as { code: unknown }).code);
  }
  return "The POS operation could not be completed.";
}

function parseMicros(value: string): number | null {
  const clean = value.trim();
  if (!/^\d+(?:\.\d{1,6})?$/.test(clean)) return null;
  const [whole, fraction = ""] = clean.split(".");
  const micros = BigInt(whole) * BigInt(SCALE) + BigInt(fraction.padEnd(6, "0"));
  if (micros > BigInt(Number.MAX_SAFE_INTEGER)) return null;
  return Number(micros);
}

function lineNetMicros(line: PosInvoiceLineInput): bigint {
  return (
    (BigInt(line.quantity_micros) * BigInt(line.unit_price_micros)) /
      BigInt(SCALE) -
    BigInt(line.line_discount_micros)
  );
}

function showAmount(micros: number, currency = "USD"): string {
  const currencyCode = /^[A-Z]{3}$/.test(currency) ? currency : "USD";
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency: currencyCode,
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  }).format(micros / SCALE);
}

function isCartSnapshot(value: Record<string, unknown>): value is CartSnapshot {
  return (
    Array.isArray(value.lines) &&
    Array.isArray(value.payments) &&
    (value.client_uuid === null || typeof value.client_uuid === "string") &&
    typeof value.header_discount_micros === "number"
  );
}

export default function PosWorkspace({
  businessMode,
  onBackToClients,
  session,
}: {
  businessMode: BusinessMode;
  onBackToClients: () => void;
  session: LoginSession;
}) {
  const [registers, setRegisters] = useState<PosRegisterSummary[]>([]);
  const [sessions, setSessions] = useState<PosSessionSummary[]>([]);
  const [products, setProducts] = useState<PosProductSummary[]>([]);
  const [warehouses, setWarehouses] = useState<PosWarehouseSummary[]>([]);
  const [parkedCarts, setParkedCarts] = useState<ParkedCartSummary[]>([]);
  const [activeSession, setActiveSession] = useState("");
  const [selectedRegister, setSelectedRegister] = useState("");
  const [selectedWarehouse, setSelectedWarehouse] = useState("");
  const [selectedProduct, setSelectedProduct] = useState("");
  const [lineNature, setLineNature] = useState<PosInvoiceLineInput["item_nature"]>("retail_product");
  const [description, setDescription] = useState("");
  const [quantity, setQuantity] = useState("1");
  const [unitPrice, setUnitPrice] = useState("");
  const [taxRate, setTaxRate] = useState("0");
  const [lineDiscount, setLineDiscount] = useState("0");
  const [staffId, setStaffId] = useState("");
  const [assistantId, setAssistantId] = useState("");
  const [staffSplit, setStaffSplit] = useState("50");
  const [insuranceEnabled, setInsuranceEnabled] = useState(false);
  const [insuranceDeductible, setInsuranceDeductible] = useState("0");
  const [coinsuranceRate, setCoinsuranceRate] = useState("0.2");
  const [coverageCeiling, setCoverageCeiling] = useState("100000");
  const [cart, setCart] = useState<CartSnapshot>({
    lines: [],
    payments: [],
    client_uuid: null,
    header_discount_micros: 0,
  });
  const [tenderType, setTenderType] = useState<PosPaymentInput["tender_type"]>("cash");
  const [tenderAmount, setTenderAmount] = useState("");
  const [invoiceType, setInvoiceType] = useState<CreatePosInvoiceRequest["invoice_type"]>(
    "standard_tax",
  );
  const [installmentPeriods, setInstallmentPeriods] = useState("3");
  const [installmentRate, setInstallmentRate] = useState("0");
  const [useInstallments, setUseInstallments] = useState(false);
  const [headerDiscountInput, setHeaderDiscountInput] = useState("0");
  const [openingFloat, setOpeningFloat] = useState("0");
  const [registerName, setRegisterName] = useState("Main register");
  const [sellerName, setSellerName] = useState("");
  const [taxNumber, setTaxNumber] = useState("");
  const [currency, setCurrency] = useState("USD");
  const [denominationRows, setDenominationRows] = useState([{ value: "1", count: "0" }]);
  const [tcpAddress, setTcpAddress] = useState("127.0.0.1:9100");
  const [lastInvoice, setLastInvoice] = useState<PosInvoiceCreated | null>(null);
  const [copayResult, setCopayResult] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const active = sessions.find((item) => item.session_uuid === activeSession) ?? null;

  async function refresh() {
    const [registerRows, openSessions, productRows, warehouseRows] = await Promise.all([
      api.posRegisters(session.session_token),
      api.openPosSessions(session.session_token),
      api.posProducts(session.session_token),
      api.posWarehouses(session.session_token),
    ]);
    setRegisters(registerRows);
    setSessions(openSessions);
    setProducts(productRows);
    setWarehouses(warehouseRows);
    setSelectedRegister((current) => current || registerRows[0]?.register_id || "");
    setSelectedWarehouse((current) => current || warehouseRows[0]?.warehouse_uuid || "");
    setActiveSession((current) =>
      openSessions.some((item) => item.session_uuid === current)
        ? current
        : openSessions[0]?.session_uuid ?? "",
    );
  }

  useEffect(() => {
    let mounted = true;
    Promise.all([
      api.posRegisters(session.session_token),
      api.openPosSessions(session.session_token),
      api.posProducts(session.session_token),
      api.posWarehouses(session.session_token),
    ])
      .then(([registerRows, openSessions, productRows, warehouseRows]) => {
        if (!mounted) return;
        setRegisters(registerRows);
        setSessions(openSessions);
        setProducts(productRows);
        setWarehouses(warehouseRows);
        setSelectedRegister(registerRows[0]?.register_id ?? "");
        setSelectedWarehouse(warehouseRows[0]?.warehouse_uuid ?? "");
        setActiveSession(openSessions[0]?.session_uuid ?? "");
      })
      .catch((reason: unknown) => setError(messageOf(reason)));
    return () => {
      mounted = false;
    };
  }, [session.session_token]);

  useEffect(() => {
    if (!activeSession) {
      setParkedCarts([]);
      return;
    }
    api
      .parkedPosCarts(session.session_token, activeSession)
      .then(setParkedCarts)
      .catch((reason: unknown) => setError(messageOf(reason)));
  }, [activeSession, session.session_token]);

  const product = products.find((item) => item.product_uuid === selectedProduct) ?? null;
  const subtotal = useMemo(
    () => cart.lines.reduce((sum, line) => sum + lineNetMicros(line), 0n),
    [cart.lines],
  );
  const tendered = cart.payments.reduce(
    (sum, payment) => sum + BigInt(payment.amount_in_base_currency_micros),
    0n,
  );
  const dueBeforeCheckout = subtotal - BigInt(cart.header_discount_micros) - tendered;

  useEffect(() => {
    const chars: string[] = [];
    const times: number[] = [];
    const onKey = (event: KeyboardEvent) => {
      if (event.key.startsWith("F") && /^F([1-9]|1[0-2])$/.test(event.key)) {
        if (event.key === "F2" && activeSession) {
          event.preventDefault();
          void parkCurrentCart();
        } else if (event.key === "F1") {
          event.preventDefault();
          document.getElementById("pos-item-type")?.focus();
        } else if (event.key === "F3") {
          event.preventDefault();
          document.getElementById("pos-tender")?.focus();
        } else if (event.key === "F4") {
          event.preventDefault();
          document.getElementById("pos-product-scan")?.focus();
        } else if (event.key === "F5") {
          event.preventDefault();
          document.getElementById("pos-checkout")?.click();
        } else if (event.key === "F12") {
          event.preventDefault();
          void verifyFiscalChain();
        }
        return;
      }
      if (event.key === "Enter") {
        if (chars.length < 6) {
          chars.length = 0;
          times.length = 0;
          return;
        }
        const intervals = times.slice(1).map((time, index) => time - times[index]);
        const average = intervals.reduce((sum, time) => sum + time, 0) / intervals.length;
        const variance =
          intervals.reduce((sum, time) => sum + (time - average) ** 2, 0) /
          intervals.length;
        const value = chars.join("");
        if (average < 18 && Math.sqrt(variance) < 5 && /^[\w()-]{6,100}$/.test(value)) {
          let lookup = value;
          if (value.includes("(01)") || value.startsWith("01") && value.length >= 16) {
            try {
              lookup = parseGs1Barcode(value).gtin ?? value;
            } catch {
              lookup = value;
            }
          }
          const found = products.find(
            (item) => item.sku === lookup || item.gs1_gtin === lookup,
          );
          if (found) {
            setSelectedProduct(found.product_uuid);
            setLineNature("retail_product");
            setDescription(found.name);
            setNotice(`Scanner selected ${found.name}`);
          }
        }
        chars.length = 0;
        times.length = 0;
        return;
      }
      if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
        chars.push(event.key);
        times.push(performance.now());
        if (chars.length > 80) {
          chars.shift();
          times.shift();
        }
      } else if (event.key === "Escape") {
        chars.length = 0;
        times.length = 0;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [activeSession, cart, products]);

  async function run<T>(operation: () => Promise<T>, success?: (value: T) => void) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const result = await operation();
      success?.(result);
    } catch (reason) {
      setError(messageOf(reason));
    } finally {
      setBusy(false);
    }
  }

  async function createRegister(event: FormEvent) {
    event.preventDefault();
    await run(
      async () => {
        await api.createPosRegister(session.session_token, registerName.trim());
        await refresh();
      },
      () => setNotice("Register created."),
    );
  }

  async function saveSeller(event: FormEvent) {
    event.preventDefault();
    await run(
      () =>
        api.configurePosSeller(session.session_token, {
          seller_name: sellerName.trim(),
          tax_registration_number: taxNumber.trim(),
          currency_code: currency.toUpperCase(),
        }),
      () => setNotice("Fiscal seller settings saved."),
    );
  }

  async function openSession(event: FormEvent) {
    event.preventDefault();
    const float = parseMicros(openingFloat);
    if (!selectedRegister || float === null) {
      setError("Select a register and enter a valid opening float.");
      return;
    }
    await run(
      async () => {
        const opened = await api.openPosSession(session.session_token, {
          register_id: selectedRegister,
          opening_float_micros: float,
        });
        await refresh();
        setActiveSession(opened.session_uuid);
      },
      () => setNotice("Cash session opened."),
    );
  }

  function addLine(event: FormEvent) {
    event.preventDefault();
    const qty = parseMicros(quantity);
    const price = parseMicros(unitPrice);
    const tax = parseMicros(taxRate);
    const discount = parseMicros(lineDiscount);
    const deductible = parseMicros(insuranceDeductible);
    const coinsurance = parseMicros(coinsuranceRate);
    const ceiling = parseMicros(coverageCeiling);
    const split = Number(staffSplit);
    if (
      qty === null ||
      qty <= 0 ||
      price === null ||
      tax === null ||
      tax > SCALE ||
      discount === null ||
      (insuranceEnabled &&
        (deductible === null ||
          coinsurance === null ||
          coinsurance > SCALE ||
          ceiling === null)) ||
      split < 0 ||
      split > 100
    ) {
      setError("Check quantity, price, discount, tax rate, and staff split (0–100%).");
      return;
    }
    if (lineNature === "retail_product" && (!product || !selectedWarehouse)) {
      setError("Select an inventory item and warehouse for retail products.");
      return;
    }
    const gross = (BigInt(qty) * BigInt(price)) / BigInt(SCALE);
    const currentSubtotal = cart.lines.reduce((sum, line) => sum + lineNetMicros(line), 0n);
    if (
      gross > BigInt(Number.MAX_SAFE_INTEGER) ||
      BigInt(discount) > gross ||
      currentSubtotal + gross - BigInt(discount) > BigInt(Number.MAX_SAFE_INTEGER)
    ) {
      setError("Line or cart amount exceeds the safe fixed-point range supported by this UI.");
      return;
    }
    const insurance =
      insuranceEnabled &&
      deductible !== null &&
      coinsurance !== null &&
      ceiling !== null
        ? {
            deductible_remaining_micros: deductible,
            coinsurance_rate_micros: coinsurance,
            coverage_ceiling_micros: ceiling,
          }
        : null;
    setCart((current) => ({
      ...current,
      lines: [
        ...current.lines,
        {
          item_nature: lineNature,
          reference_item_uuid: lineNature === "retail_product" ? product?.product_uuid ?? null : null,
          warehouse_uuid: lineNature === "retail_product" ? selectedWarehouse : null,
          description: (description.trim() || product?.name || "Service").slice(0, 256),
          primary_staff_uuid: staffId.trim() || null,
          assistant_staff_uuid: assistantId.trim() || null,
          staff_split_ratio_micros: Math.round(split * 10_000),
          quantity_micros: qty,
          unit_price_micros: price,
          line_discount_micros: discount,
          tax_rate_micros: tax,
          insurance,
        },
      ],
    }));
    setError("");
    setDescription("");
    setUnitPrice("");
    setLineDiscount("0");
  }

  function addTender(event: FormEvent) {
    event.preventDefault();
    const amount = parseMicros(tenderAmount);
    if (amount === null || amount <= 0) {
      setError("Enter a positive payment amount with up to six decimal places.");
      return;
    }
    setCart((current) => ({
      ...current,
      payments: [
        ...current.payments,
        {
          tender_type: tenderType,
          amount_in_base_currency_micros: amount,
          cash_change_micros: 0,
          foreign_currency_code: null,
          foreign_amount_micros: null,
          exchange_rate_micros: null,
          external_terminal_rrn: null,
        },
      ],
    }));
    setTenderAmount("");
    setError("");
  }

  async function checkout(event?: FormEvent) {
    event?.preventDefault();
    if (!activeSession || cart.lines.length === 0) {
      setError("Open a cash session and add at least one line.");
      return;
    }
    const headerDiscount = parseMicros(headerDiscountInput);
    if (headerDiscount === null) {
      setError("Enter a valid header discount with up to six decimal places.");
      return;
    }
    const count = Number(installmentPeriods);
    const rate = parseMicros(installmentRate);
    const request: CreatePosInvoiceRequest = {
      session_uuid: activeSession,
      invoice_type: invoiceType,
      client_uuid: cart.client_uuid,
      appointment_uuid: null,
      header_discount_micros: headerDiscount,
      lines: cart.lines,
      payments: cart.payments,
      installment_plan: useInstallments
        ? {
            period_count: count,
            periodic_rate_micros: rate ?? -1,
            first_due_epoch_ms: Date.now(),
            interval_days: 30,
          }
        : null,
    };
    await run(
      () => api.createPosInvoice(session.session_token, request),
      (invoice) => {
        setLastInvoice(invoice);
        setCart({
          lines: [],
          payments: [],
          client_uuid: null,
          header_discount_micros: 0,
        });
        setHeaderDiscountInput("0");
        setNotice(`Invoice ${invoice.invoice_number_formatted} recorded.`);
      },
    );
  }

  async function parkCurrentCart() {
    if (!activeSession || cart.lines.length === 0) return;
    await run(
      async () => {
        await api.parkPosCart(session.session_token, activeSession, cart);
        setCart({ lines: [], payments: [], client_uuid: null, header_discount_micros: 0 });
        setHeaderDiscountInput("0");
        setParkedCarts(await api.parkedPosCarts(session.session_token, activeSession));
      },
      () => setNotice("Cart parked for later."),
    );
  }

  async function recallCart(cartUuid: string) {
    if (!activeSession) return;
    await run(
      async () => {
        const payload = await api.recallPosCart(session.session_token, activeSession, cartUuid);
        if (!isCartSnapshot(payload)) throw new Error("Parked cart data is invalid.");
        setCart(payload);
        setHeaderDiscountInput(String(payload.header_discount_micros / SCALE));
        await api.discardParkedPosCart(session.session_token, activeSession, cartUuid);
        setParkedCarts(await api.parkedPosCarts(session.session_token, activeSession));
      },
      () => setNotice("Parked cart recalled."),
    );
  }

  async function closeSession(event: FormEvent) {
    event.preventDefault();
    if (!activeSession) return;
    const denominations: DenominationCount[] = [];
    for (const row of denominationRows) {
      const value = parseMicros(row.value);
      const count = Number(row.count);
      if (value === null || value <= 0 || !Number.isInteger(count) || count < 0) {
        setError("Enter valid denomination values and non-negative whole-number counts.");
        return;
      }
      denominations.push({ denomination_micros: value, quantity: count });
    }
    await run(
      async () => {
        const result = await api.closePosSession(
          session.session_token,
          activeSession,
          denominations,
        );
        setActiveSession("");
        await refresh();
        setNotice(
          `Blind close recorded. Variance: ${showAmount(result.variance_micros, currency)}.`,
        );
      },
    );
  }

  async function verifyFiscalChain() {
    await run(
      () => api.verifyPosInvoiceChain(session.session_token),
      () => setNotice("Fiscal invoice chain verified."),
    );
  }

  async function printInvoice() {
    if (!lastInvoice) return;
    const transport: PosPrinterTransport = { kind: "tcp", address: tcpAddress.trim() };
    await run(
      () =>
        api.printPosInvoice(session.session_token, lastInvoice.invoice_uuid, transport),
      (result) =>
        setNotice(
          result.cash_drawer_pulse_dispatched
            ? "Receipt sent; one-time cash-drawer pulse dispatched."
            : "Receipt sent to printer.",
        ),
    );
  }

  async function calculateCopay(event: FormEvent) {
    event.preventDefault();
    const first = cart.lines[0];
    if (!first) {
      setError("Add a service line before calculating a co-pay.");
      return;
    }
    const gross = Number(
      (BigInt(first.quantity_micros) * BigInt(first.unit_price_micros)) /
        BigInt(SCALE),
    );
    const insurance = first.insurance;
    if (!insurance) {
      setError("Mark a clinical line as insurance eligible and add it to the cart first.");
      return;
    }
    await run(
      () =>
        api.calculatePosInsuranceCopay(
          session.session_token,
          gross,
          insurance.deductible_remaining_micros,
          insurance.coinsurance_rate_micros,
          insurance.coverage_ceiling_micros,
        ),
      (result) =>
        setCopayResult(
          `Patient ${showAmount(result.patient_copay_micros, currency)} · insurer ${showAmount(result.insurer_receivable_micros, currency)}`,
        ),
    );
  }

  return (
    <div className="pos-workspace min-h-screen bg-slate-50 text-slate-900">
      <header className="workspace-header">
        <div>
          <p className="eyebrow">OFFLINE POINT OF SALE · {businessMode.toUpperCase()}</p>
          <h1 className="mt-1 text-2xl font-semibold tracking-tight">Cashier workspace</h1>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button className="button-secondary" onClick={onBackToClients} type="button">
            Clients
          </button>
          <span className="rounded-full bg-emerald-50 px-3 py-2 text-xs font-medium text-emerald-700">
            Local fiscal ledger
          </span>
        </div>
      </header>

      <main className="workspace-content space-y-5">
        {error && <div className="error-banner" role="alert">{error}</div>}
        {notice && <div className="rounded-xl border border-emerald-200 bg-emerald-50 p-3 text-sm text-emerald-800" role="status">{notice}</div>}

        <section className="grid gap-4 xl:grid-cols-3">
          <article className="panel p-5 xl:col-span-2">
            <div className="mb-4 flex flex-wrap items-start justify-between gap-3">
              <div>
                <p className="eyebrow">REGISTER SESSION</p>
                <h2 className="text-lg font-semibold">Cash drawer</h2>
              </div>
              <span className={`rounded-full px-3 py-1 text-xs ${active ? "bg-emerald-100 text-emerald-800" : "bg-amber-100 text-amber-800"}`}>
                {active ? "Session open" : "No active session"}
              </span>
            </div>
            {!active ? (
              <div className="grid gap-4 md:grid-cols-2">
                <form className="space-y-3" onSubmit={createRegister}>
                  <label className="field-label">New register name
                    <input className="field-input" value={registerName} onChange={(event) => setRegisterName(event.target.value)} />
                  </label>
                  <button className="button-secondary" disabled={busy || !registerName.trim()} type="submit">Create register</button>
                </form>
                <form className="space-y-3" onSubmit={openSession}>
                  <label className="field-label">Register
                    <select className="field-input" value={selectedRegister} onChange={(event) => setSelectedRegister(event.target.value)}>
                      <option value="">Choose register</option>
                      {registers.map((item) => <option key={item.register_id} value={item.register_id}>{item.register_name}</option>)}
                    </select>
                  </label>
                  <label className="field-label">Opening float
                    <input className="field-input" inputMode="decimal" value={openingFloat} onChange={(event) => setOpeningFloat(event.target.value)} />
                  </label>
                  <button className="button-primary" disabled={busy || !selectedRegister} type="submit">Open shift</button>
                </form>
              </div>
            ) : (
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <p className="text-sm text-slate-500">{registers.find((row) => row.register_id === active.register_id)?.register_name ?? "Register"}</p>
                  <p className="font-mono text-xs text-slate-500">{active.session_uuid}</p>
                </div>
                <p className="text-sm text-slate-500">Expected drawer balance is hidden during blind reconciliation.</p>
              </div>
            )}
          </article>

          <form className="panel space-y-3 p-5" onSubmit={saveSeller}>
            <div>
              <p className="eyebrow">FISCAL IDENTITY</p>
              <h2 className="text-lg font-semibold">Receipt seller settings</h2>
            </div>
            <label className="field-label">Seller name
              <input className="field-input" required value={sellerName} onChange={(event) => setSellerName(event.target.value)} />
            </label>
            <label className="field-label">Tax registration number
              <input className="field-input" required value={taxNumber} onChange={(event) => setTaxNumber(event.target.value)} />
            </label>
            <label className="field-label">ISO currency code
              <input className="field-input" maxLength={3} minLength={3} required value={currency} onChange={(event) => setCurrency(event.target.value.toUpperCase())} />
            </label>
            <button className="button-secondary" disabled={busy} type="submit">Save fiscal settings</button>
          </form>
        </section>

        <section className="grid items-start gap-5 xl:grid-cols-[minmax(0,1.35fr)_minmax(360px,0.8fr)]">
          <div className="space-y-5">
            <form className="panel space-y-4 p-5" onSubmit={addLine}>
              <div className="flex flex-wrap items-end justify-between gap-3">
                <div>
                  <p className="eyebrow">F1 · SCAN OR ADD LINE</p>
                  <h2 className="text-lg font-semibold">Sale details</h2>
                </div>
                <span className="text-xs text-slate-500">F2 park · F4 scan focus · F12 verify chain</span>
              </div>
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                <label className="field-label">Item type
                  <select className="field-input" id="pos-item-type" value={lineNature} onChange={(event) => setLineNature(event.target.value as PosInvoiceLineInput["item_nature"])}>
                    <option value="retail_product">Retail product</option>
                    <option value="clinical_procedure">Clinical procedure</option>
                    <option value="salon_service">Salon service</option>
                    <option value="prepaid_package">Prepaid package</option>
                    <option value="gift_card_issue">Gift card</option>
                  </select>
                </label>
                {lineNature === "retail_product" && <>
                  <label className="field-label">Product
                    <select className="field-input" id="pos-product-scan" value={selectedProduct} onChange={(event) => {
                      const next = products.find((item) => item.product_uuid === event.target.value);
                      setSelectedProduct(event.target.value);
                      if (next) {
                        setDescription(next.name);
                        setTaxRate(String(next.tax_rate_micros / SCALE));
                      }
                    }}>
                      <option value="">Choose product / scan SKU</option>
                      {products.map((item) => <option key={item.product_uuid} value={item.product_uuid}>{item.sku} · {item.name}</option>)}
                    </select>
                  </label>
                  <label className="field-label">Warehouse
                    <select className="field-input" value={selectedWarehouse} onChange={(event) => setSelectedWarehouse(event.target.value)}>
                      <option value="">Choose warehouse</option>
                      {warehouses.map((item) => <option key={item.warehouse_uuid} value={item.warehouse_uuid}>{item.name}</option>)}
                    </select>
                  </label>
                </>}
                <label className="field-label">{lineNature === "retail_product" ? "Description" : "Service / item name"}
                  <input className="field-input" value={description} onChange={(event) => setDescription(event.target.value)} />
                </label>
                <label className="field-label">Quantity
                  <input className="field-input" inputMode="decimal" value={quantity} onChange={(event) => setQuantity(event.target.value)} />
                </label>
                <label className="field-label">Unit price
                  <input className="field-input" inputMode="decimal" placeholder="0.00" value={unitPrice} onChange={(event) => setUnitPrice(event.target.value)} />
                </label>
                <label className="field-label">Tax rate (fraction; 0.10 = 10%)
                  <input className="field-input" inputMode="decimal" value={taxRate} onChange={(event) => setTaxRate(event.target.value)} />
                </label>
                <label className="field-label">Line discount
                  <input className="field-input" inputMode="decimal" value={lineDiscount} onChange={(event) => setLineDiscount(event.target.value)} />
                </label>
                <label className="field-label">Primary staff UUID (optional)
                  <input className="field-input" value={staffId} onChange={(event) => setStaffId(event.target.value)} />
                </label>
                <label className="field-label">Assistant UUID (optional)
                  <input className="field-input" value={assistantId} onChange={(event) => setAssistantId(event.target.value)} />
                </label>
                <label className="field-label">Primary staff split %
                  <input className="field-input" inputMode="decimal" value={staffSplit} onChange={(event) => setStaffSplit(event.target.value)} />
                </label>
              </div>
              {lineNature === "clinical_procedure" && <>
                <label className="flex items-center gap-2 text-sm"><input checked={insuranceEnabled} onChange={(event) => setInsuranceEnabled(event.target.checked)} type="checkbox" /> Adjudicate this line against insurance</label>
                {insuranceEnabled && <div className="grid gap-3 sm:grid-cols-3">
                  <label className="field-label">Remaining deductible<input className="field-input" inputMode="decimal" value={insuranceDeductible} onChange={(event) => setInsuranceDeductible(event.target.value)} /></label>
                  <label className="field-label">Coinsurance fraction<input className="field-input" inputMode="decimal" value={coinsuranceRate} onChange={(event) => setCoinsuranceRate(event.target.value)} /></label>
                  <label className="field-label">Coverage ceiling<input className="field-input" inputMode="decimal" value={coverageCeiling} onChange={(event) => setCoverageCeiling(event.target.value)} /></label>
                </div>}
              </>}
              <button className="button-primary" disabled={!active || busy} type="submit">Add to cart</button>
            </form>

            <section className="panel overflow-hidden">
              <div className="grid-toolbar">
                <div>
                  <p className="eyebrow">CURRENT CART</p>
                  <h2 className="text-lg font-semibold">Invoice lines</h2>
                </div>
                <button className="button-secondary" disabled={!active || cart.lines.length === 0 || busy} onClick={() => void parkCurrentCart()} type="button">F2 · Park cart</button>
              </div>
              {cart.lines.length === 0 ? (
                <p className="p-6 text-sm text-slate-500">Scan a barcode or add a service to begin.</p>
              ) : (
                <div className="divide-y divide-slate-100">
                  {cart.lines.map((line, index) => {
                    const lineTotal = Number(lineNetMicros(line));
                    return (
                      <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-3" key={`${index}-${line.description}`}>
                        <div className="min-w-0">
                          <p className="truncate font-medium">{line.description}</p>
                          <p className="text-xs text-slate-500">{line.item_nature.replaceAll("_", " ")} · qty {line.quantity_micros / SCALE} · staff split {line.staff_split_ratio_micros / 10_000}%</p>
                        </div>
                        <div className="flex items-center gap-3">
                          <strong className="tabular-nums">{showAmount(lineTotal, currency)}</strong>
                          <button aria-label={`Remove ${line.description}`} className="icon-button" onClick={() => setCart((current) => ({ ...current, lines: current.lines.filter((_, lineIndex) => lineIndex !== index) }))} type="button">×</button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>

            <section className="panel p-5">
              <div className="mb-3">
                <p className="eyebrow">PARKED SALES</p>
                <h2 className="text-lg font-semibold">Suspended carts</h2>
              </div>
              {parkedCarts.length === 0 ? <p className="text-sm text-slate-500">No parked carts in this session.</p> : (
                <div className="space-y-2">
                  {parkedCarts.map((item) => <div className="flex items-center justify-between gap-3 rounded-xl bg-slate-50 p-3" key={item.cart_uuid}>
                    <span className="font-mono text-xs">{new Date(item.updated_at_epoch_ms).toLocaleString()}</span>
                    <button className="button-secondary" onClick={() => void recallCart(item.cart_uuid)} type="button">Recall</button>
                  </div>)}
                </div>
              )}
            </section>
          </div>

          <aside className="space-y-5">
            <section className="panel space-y-4 p-5">
              <div>
                <p className="eyebrow">F3 · TENDERS</p>
                <h2 className="text-lg font-semibold">Split payment</h2>
              </div>
              <form className="grid gap-3 sm:grid-cols-[1fr_1fr_auto]" onSubmit={addTender}>
                <label className="field-label">Tender
                  <select className="field-input" id="pos-tender" value={tenderType} onChange={(event) => setTenderType(event.target.value as PosPaymentInput["tender_type"])}>
                    <option value="cash">Cash</option><option value="emv_card">Card</option><option value="instant_transfer">Transfer</option><option value="loyalty_redemption">Loyalty</option><option value="store_credit">Store credit</option><option value="insurance_claim">Insurance</option><option value="split_installment">Installment</option>
                  </select>
                </label>
                <label className="field-label">Amount
                  <input className="field-input" inputMode="decimal" value={tenderAmount} onChange={(event) => setTenderAmount(event.target.value)} />
                </label>
                <button className="button-secondary self-end" disabled={!active} type="submit">Add</button>
              </form>
              {cart.payments.map((payment, index) => <div className="flex justify-between text-sm" key={`${payment.tender_type}-${index}`}><span className="capitalize">{payment.tender_type.replaceAll("_", " ")}</span><span>{showAmount(payment.amount_in_base_currency_micros, currency)} <button aria-label="Remove tender" className="ml-1 text-rose-600" onClick={() => setCart((current) => ({ ...current, payments: current.payments.filter((_, itemIndex) => itemIndex !== index) }))} type="button">×</button></span></div>)}
              <label className="field-label">Invoice header discount
                <input className="field-input" inputMode="decimal" value={headerDiscountInput} onChange={(event) => {
                  setHeaderDiscountInput(event.target.value);
                  const discount = parseMicros(event.target.value);
                  if (discount !== null) setCart((current) => ({ ...current, header_discount_micros: discount }));
                }} />
              </label>
              <div className="border-t border-slate-200 pt-3 text-sm">
                <div className="flex justify-between"><span>Subtotal before tax</span><span>{subtotal >= 0n && subtotal <= BigInt(Number.MAX_SAFE_INTEGER) ? showAmount(Number(subtotal), currency) : "Amount too large"}</span></div>
                <div className="mt-1 flex justify-between"><span>Paid / tendered</span><span>{tendered <= BigInt(Number.MAX_SAFE_INTEGER) ? showAmount(Number(tendered), currency) : "Amount too large"}</span></div>
                <div className="mt-2 flex justify-between text-base font-semibold"><span>Remaining before tax</span><span>{dueBeforeCheckout >= 0n && dueBeforeCheckout <= BigInt(Number.MAX_SAFE_INTEGER) ? showAmount(Number(dueBeforeCheckout), currency) : "Amount too large"}</span></div>
              </div>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="field-label">Invoice type
                  <select className="field-input" value={invoiceType} onChange={(event) => setInvoiceType(event.target.value as CreatePosInvoiceRequest["invoice_type"])}>
                    <option value="standard_tax">Standard tax invoice</option><option value="simplified_receipt">Simplified receipt</option><option value="credit_note_return">Credit note / return</option><option value="debit_note">Debit note</option><option value="proforma_treatment_plan">Proforma treatment plan</option>
                  </select>
                </label>
                <label className="field-label">Client UUID (optional)
                  <input className="field-input" value={cart.client_uuid ?? ""} onChange={(event) => setCart((current) => ({ ...current, client_uuid: event.target.value.trim() || null }))} />
                </label>
              </div>
              <label className="flex items-center gap-2 text-sm"><input checked={useInstallments} onChange={(event) => setUseInstallments(event.target.checked)} type="checkbox" /> Create installment schedule for remaining balance</label>
              {useInstallments && <div className="grid gap-3 sm:grid-cols-2">
                <label className="field-label">Periods<input className="field-input" min="1" max="120" type="number" value={installmentPeriods} onChange={(event) => setInstallmentPeriods(event.target.value)} /></label>
                <label className="field-label">Periodic rate (decimal)<input className="field-input" inputMode="decimal" value={installmentRate} onChange={(event) => setInstallmentRate(event.target.value)} /></label>
              </div>}
              <button className="button-primary w-full" disabled={!active || !cart.lines.length || busy} id="pos-checkout" onClick={() => void checkout()} type="button">F5 · Record invoice</button>
            </section>

            <form className="panel space-y-3 p-5" onSubmit={calculateCopay}>
              <div><p className="eyebrow">CLINIC CO-PAY</p><h2 className="text-lg font-semibold">Insurance estimate</h2></div>
              <p className="text-sm text-slate-500">Uses the deductible, coinsurance, and ceiling stored on the first eligible clinical line.</p>
              <button className="button-secondary" disabled={!cart.lines.length || busy} type="submit">Estimate first line</button>
              {copayResult && <p className="text-sm font-medium text-slate-700">{copayResult}</p>}
            </form>

            {active && <form className="panel space-y-3 p-5" onSubmit={closeSession}>
              <div><p className="eyebrow">BLIND RECONCILIATION</p><h2 className="text-lg font-semibold">Count the drawer</h2></div>
              {denominationRows.map((row, index) => <div className="grid grid-cols-[1fr_1fr_auto] gap-2" key={index}>
                <label className="field-label">Denomination<input className="field-input" inputMode="decimal" value={row.value} onChange={(event) => setDenominationRows((items) => items.map((item, rowIndex) => rowIndex === index ? { ...item, value: event.target.value } : item))} /></label>
                <label className="field-label">Count<input className="field-input" min="0" type="number" value={row.count} onChange={(event) => setDenominationRows((items) => items.map((item, rowIndex) => rowIndex === index ? { ...item, count: event.target.value } : item))} /></label>
                <button aria-label="Remove denomination" className="icon-button self-end" disabled={denominationRows.length === 1} onClick={() => setDenominationRows((items) => items.filter((_, rowIndex) => rowIndex !== index))} type="button">×</button>
              </div>)}
              <button className="button-secondary" onClick={() => setDenominationRows((items) => [...items, { value: "1", count: "0" }])} type="button">Add denomination</button>
              <button className="button-primary w-full" disabled={busy} type="submit">Close session and record variance</button>
              <p className="text-xs text-slate-500">Expected cash is never shown in this entry flow.</p>
            </form>}

            {lastInvoice && <section className="panel space-y-3 p-5">
              <div><p className="eyebrow">RECEIPT PREVIEW</p><h2 className="text-lg font-semibold">{lastInvoice.invoice_number_formatted}</h2></div>
              <div className="mx-auto max-w-sm border border-dashed border-slate-300 bg-white p-4 font-mono text-xs shadow-sm">
                <p className="text-center font-bold">{sellerName || "Wabi merchant"}</p>
                <p className="mt-1 text-center">{lastInvoice.invoice_number_formatted}</p>
                <div className="my-3 border-t border-dashed" />
                {lastInvoice.line_items.map((line) => <div className="flex justify-between gap-2" key={line.line_uuid}><span className="truncate">{line.description}</span><span>{showAmount(line.line_net_total_micros, currency)}</span></div>)}
                <div className="my-3 border-t border-dashed" />
                <div className="flex justify-between font-bold"><span>Total</span><span>{showAmount(lastInvoice.grand_total_micros, currency)}</span></div>
                <p className="mt-3 break-all text-[9px] text-slate-500">Fiscal QR payload: {lastInvoice.tlv_qr_base64}</p>
              </div>
              <label className="field-label">Network printer (numeric host:9100)
                <input className="field-input font-mono" value={tcpAddress} onChange={(event) => setTcpAddress(event.target.value)} />
              </label>
              <div className="flex flex-wrap gap-2">
                <button className="button-secondary" disabled={busy} onClick={() => void printInvoice()} type="button">Print / cash drawer</button>
                <button className="button-secondary" disabled={busy} onClick={() => void verifyFiscalChain()} type="button">F12 · Verify chain</button>
              </div>
            </section>}
          </aside>
        </section>
      </main>
    </div>
  );
}
