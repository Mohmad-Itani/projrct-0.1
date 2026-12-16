import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import { api } from "../api";
import type {
  AccountSummary,
  BankCandidate,
  BenfordReport,
  CashFlowReport,
  CostCenterProfitabilitySummary,
  ExpenseVoucherInput,
  ExpenseVoucherSummary,
  FinancialSummary,
  FixedAssetSummary,
  JournalSummary,
  LoginSession,
  MerkleSeal,
} from "../types";

type AccountingTab = "overview" | "cashflow" | "expenses" | "audit" | "assets" | "reconciliation";

const MICRO_SCALE = 1_000_000n;
const CENT_MICROS = 10_000n;

function microsFromInput(value: string): number {
  const normalized = value.trim();
  if (!/^\d{1,12}(?:\.\d{0,6})?$/.test(normalized)) {
    throw new Error("Enter a non-negative amount with up to six decimal places.");
  }
  const [whole, fraction = ""] = normalized.split(".");
  const micros = BigInt(whole) * MICRO_SCALE + BigInt(fraction.padEnd(6, "0"));
  if (micros > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error("Amount is too large for the desktop interface.");
  }
  return Number(micros);
}

function money(micros: number): string {
  const value = BigInt(Math.trunc(micros));
  const sign = value < 0n ? "-" : "";
  const absolute = value < 0n ? -value : value;
  const whole = absolute / MICRO_SCALE;
  const cents = (absolute % MICRO_SCALE) / CENT_MICROS;
  return `${sign}$${whole.toLocaleString()}.${cents.toString().padStart(2, "0")}`;
}

function epochSecondsStartOfMonth(): number {
  const now = new Date();
  return Math.floor(new Date(now.getFullYear(), now.getMonth(), 1).getTime() / 1000);
}

function localDateValue(date: Date): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function epochForLocalDate(value: string, endOfDay: boolean): number {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) throw new Error("Choose a valid cash-flow date range.");
  const [, year, month, day] = match;
  const date = new Date(
    Number(year),
    Number(month) - 1,
    Number(day),
    endOfDay ? 23 : 0,
    endOfDay ? 59 : 0,
    endOfDay ? 59 : 0,
  );
  if (
    date.getFullYear() !== Number(year) ||
    date.getMonth() !== Number(month) - 1 ||
    date.getDate() !== Number(day)
  ) {
    throw new Error("Choose a valid cash-flow date range.");
  }
  return Math.floor(date.getTime() / 1000);
}

function currentPeriod(): string {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}`;
}

function describeError(reason: unknown): string {
  if (typeof reason === "string") return reason;
  if (reason instanceof Error) return reason.message;
  if (reason && typeof reason === "object" && "code" in reason) {
    return String((reason as { code: unknown }).code);
  }
  return "The accounting request could not be completed.";
}

function Panel({
  title,
  eyebrow,
  children,
}: {
  title: string;
  eyebrow?: string;
  children: ReactNode;
}) {
  return (
    <section className="panel overflow-hidden">
      <div className="border-b border-slate-200 px-5 py-4">
        {eyebrow && <p className="eyebrow">{eyebrow}</p>}
        <h2 className="mt-1 text-lg font-semibold text-slate-900">{title}</h2>
      </div>
      <div className="p-5">{children}</div>
    </section>
  );
}

function CashFlowSankey({ report }: { report: CashFlowReport }) {
  const categoryLabel: Record<string, string> = {
    operating: "Operating",
    investing: "Investing",
    financing: "Financing",
    unclassified: "Unclassified",
  };
  const colors: Record<string, string> = {
    operating: "#4f46e5",
    investing: "#0f766e",
    financing: "#d97706",
    unclassified: "#64748b",
    opening: "#94a3b8",
    closing: "#16a34a",
    deficit: "#e11d48",
  };
  const sources = [
    ...(report.opening_cash_micros > 0
      ? [{ label: "Opening cash", value: report.opening_cash_micros, color: colors.opening }]
      : []),
    ...report.direct_categories
      .filter((category) => category.inflows_micros > 0)
      .map((category) => ({
        label: `${categoryLabel[category.category]} inflows`,
        value: category.inflows_micros,
        color: colors[category.category],
      })),
    ...(report.closing_cash_micros < 0
      ? [{ label: "Ending overdraft", value: -report.closing_cash_micros, color: colors.deficit }]
      : []),
  ];
  const sinks = [
    ...report.direct_categories
      .filter((category) => category.outflows_micros > 0)
      .map((category) => ({
        label: `${categoryLabel[category.category]} outflows`,
        value: category.outflows_micros,
        color: colors[category.category],
      })),
    ...(report.opening_cash_micros < 0
      ? [{ label: "Opening overdraft", value: -report.opening_cash_micros, color: colors.deficit }]
      : []),
    ...(report.closing_cash_micros > 0
      ? [{ label: "Closing cash", value: report.closing_cash_micros, color: colors.closing }]
      : []),
  ];
  const sourceTotal = sources.reduce((sum, item) => sum + item.value, 0);
  const sinkTotal = sinks.reduce((sum, item) => sum + item.value, 0);
  const total = Math.max(sourceTotal, sinkTotal);
  if (!total) {
    return <p className="py-8 text-center text-sm text-slate-500">No categorized cash movement in this range.</p>;
  }

  const top = 36;
  const height = 270;
  const scale = height / total;
  const nodeWidth = 12;
  const sourcePositions: { y: number; height: number }[] = [];
  const sinkPositions: { y: number; height: number }[] = [];
  let sourceY = top;
  for (const item of sources) {
    const itemHeight = item.value * scale;
    sourcePositions.push({ y: sourceY, height: itemHeight });
    sourceY += itemHeight;
  }
  let sinkY = top;
  for (const item of sinks) {
    const itemHeight = item.value * scale;
    sinkPositions.push({ y: sinkY, height: itemHeight });
    sinkY += itemHeight;
  }

  let sourceOffset = top;
  let sinkOffset = top;
  const paths = [
    ...sources.map((item, index) => {
      const position = sourcePositions[index];
      const middleY = sourceOffset;
      sourceOffset += position.height;
      return {
        d: `M 178 ${position.y} C 270 ${position.y}, 285 ${middleY}, 370 ${middleY} L 370 ${middleY + position.height} C 285 ${middleY + position.height}, 270 ${position.y + position.height}, 178 ${position.y + position.height} Z`,
        color: item.color,
      };
    }),
    ...sinks.map((item, index) => {
      const position = sinkPositions[index];
      const middleY = sinkOffset;
      sinkOffset += position.height;
      return {
        d: `M 510 ${middleY} C 600 ${middleY}, 615 ${position.y}, 702 ${position.y} L 702 ${position.y + position.height} C 615 ${position.y + position.height}, 600 ${middleY + position.height}, 510 ${middleY + position.height} Z`,
        color: item.color,
      };
    }),
  ];

  return (
    <div className="overflow-x-auto">
      <svg aria-label="Cash flow Sankey diagram" className="h-auto min-w-[760px] w-full" role="img" viewBox="0 0 880 350">
        <rect fill="#f1f5f9" height={height} rx="10" width={140} x="370" y={top} />
        {paths.map((path, index) => (
          <path d={path.d} fill={path.color} fillOpacity="0.24" key={index} />
        ))}
        {sources.map((item, index) => {
          const position = sourcePositions[index];
          return (
            <g key={`source-${item.label}`}>
              <rect fill={item.color} height={position.height} rx="3" width={nodeWidth} x="166" y={position.y} />
              <text fill="#334155" fontSize="12" textAnchor="end" x="155" y={position.y + Math.max(12, position.height / 2)}>{item.label}</text>
              <text fill="#64748b" fontSize="10" textAnchor="end" x="155" y={position.y + Math.max(24, position.height / 2 + 13)}>{money(item.value)}</text>
            </g>
          );
        })}
        <text fill="#0f172a" fontSize="14" fontWeight="600" textAnchor="middle" x="440" y="158">Cash available</text>
        <text fill="#64748b" fontSize="11" textAnchor="middle" x="440" y="178">{money(sourceTotal)}</text>
        {sinks.map((item, index) => {
          const position = sinkPositions[index];
          return (
            <g key={`sink-${item.label}`}>
              <rect fill={item.color} height={position.height} rx="3" width={nodeWidth} x="702" y={position.y} />
              <text fill="#334155" fontSize="12" textAnchor="start" x="720" y={position.y + Math.max(12, position.height / 2)}>{item.label}</text>
              <text fill="#64748b" fontSize="10" textAnchor="start" x="720" y={position.y + Math.max(24, position.height / 2 + 13)}>{money(item.value)}</text>
            </g>
          );
        })}
      </svg>
      {sourceTotal !== sinkTotal && (
        <p className="mt-2 text-xs text-amber-700">
          Sankey totals differ by {money(sourceTotal - sinkTotal)}; inspect unclassified cash-flow accounts.
        </p>
      )}
    </div>
  );
}

function EarningsSankey({ summary }: { summary: FinancialSummary }) {
  const signedFlows = [
    { label: "Gross revenue", signed: summary.revenue_micros, color: "#4f46e5" },
    { label: "Other income", signed: summary.other_income_micros, color: "#0f766e" },
    { label: "Cost of goods sold", signed: -summary.cost_of_goods_sold_micros, color: "#d97706" },
    { label: "Operating expenses", signed: -summary.operating_expense_micros, color: "#e11d48" },
    {
      label: summary.net_income_micros >= 0 ? "Net income retained" : "Net loss",
      signed: -summary.net_income_micros,
      color: summary.net_income_micros >= 0 ? "#16a34a" : "#be123c",
    },
  ];
  const sources = signedFlows
    .filter((flow) => flow.signed > 0)
    .map((flow) => ({ label: flow.label, value: flow.signed, color: flow.color }));
  const sinks = signedFlows
    .filter((flow) => flow.signed < 0)
    .map((flow) => ({ label: flow.label, value: -flow.signed, color: flow.color }));
  const sourceTotal = sources.reduce((sum, item) => sum + item.value, 0);
  const sinkTotal = sinks.reduce((sum, item) => sum + item.value, 0);
  const total = Math.max(sourceTotal, sinkTotal);
  if (!total) return <p className="text-sm text-slate-500">No income-statement activity to visualize.</p>;

  const top = 24;
  const height = 220;
  const scale = height / total;
  let sourceY = top;
  let sinkY = top;
  let sourceOffset = top;
  let sinkOffset = top;
  const sourcePositions = sources.map((item) => {
    const position = { y: sourceY, height: item.value * scale };
    sourceY += position.height;
    return position;
  });
  const sinkPositions = sinks.map((item) => {
    const position = { y: sinkY, height: item.value * scale };
    sinkY += position.height;
    return position;
  });
  const paths = [
    ...sources.map((item, index) => {
      const position = sourcePositions[index];
      const middleY = sourceOffset;
      sourceOffset += position.height;
      return {
        d: `M 178 ${position.y} C 270 ${position.y}, 285 ${middleY}, 370 ${middleY} L 370 ${middleY + position.height} C 285 ${middleY + position.height}, 270 ${position.y + position.height}, 178 ${position.y + position.height} Z`,
        color: item.color,
      };
    }),
    ...sinks.map((item, index) => {
      const position = sinkPositions[index];
      const middleY = sinkOffset;
      sinkOffset += position.height;
      return {
        d: `M 510 ${middleY} C 600 ${middleY}, 615 ${position.y}, 702 ${position.y} L 702 ${position.y + position.height} C 615 ${position.y + position.height}, 600 ${middleY + position.height}, 510 ${middleY + position.height} Z`,
        color: item.color,
      };
    }),
  ];

  return (
    <div className="overflow-x-auto">
      <svg aria-label="Revenue to net income Sankey diagram" className="h-auto min-w-[760px] w-full" role="img" viewBox="0 0 880 285">
        <rect fill="#f1f5f9" height={height} rx="10" width={140} x="370" y={top} />
        {paths.map((path, index) => <path d={path.d} fill={path.color} fillOpacity="0.24" key={index} />)}
        {sources.map((item, index) => {
          const position = sourcePositions[index];
          return (
            <g key={`earnings-source-${item.label}`}>
              <rect fill={item.color} height={position.height} rx="3" width="12" x="166" y={position.y} />
              <text fill="#334155" fontSize="12" textAnchor="end" x="155" y={position.y + Math.max(12, position.height / 2)}>{item.label}</text>
              <text fill="#64748b" fontSize="10" textAnchor="end" x="155" y={position.y + Math.max(24, position.height / 2 + 13)}>{money(item.value)}</text>
            </g>
          );
        })}
        <text fill="#0f172a" fontSize="13" fontWeight="600" textAnchor="middle" x="440" y="126">Income applied</text>
        <text fill="#64748b" fontSize="11" textAnchor="middle" x="440" y="146">{money(sourceTotal)}</text>
        {sinks.map((item, index) => {
          const position = sinkPositions[index];
          return (
            <g key={`earnings-sink-${item.label}`}>
              <rect fill={item.color} height={position.height} rx="3" width="12" x="702" y={position.y} />
              <text fill="#334155" fontSize="12" textAnchor="start" x="720" y={position.y + Math.max(12, position.height / 2)}>{item.label}</text>
              <text fill="#64748b" fontSize="10" textAnchor="start" x="720" y={position.y + Math.max(24, position.height / 2 + 13)}>{money(item.value)}</text>
            </g>
          );
        })}
      </svg>
      {sourceTotal !== sinkTotal && (
        <p className="mt-2 text-xs text-amber-700">
          Income statement does not balance by {money(sourceTotal - sinkTotal)}; inspect ledger classification.
        </p>
      )}
      <p className="mt-2 text-xs text-slate-500">“Net income retained” is the period contribution, not the closing retained-earnings account balance.</p>
    </div>
  );
}

export default function AccountingWorkspace({
  session,
  onBackToClients,
}: {
  session: LoginSession;
  onBackToClients: () => void;
}) {
  const [tab, setTab] = useState<AccountingTab>("overview");
  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const [collapsedAccounts, setCollapsedAccounts] = useState<Set<string>>(() => new Set());
  const [summary, setSummary] = useState<FinancialSummary | null>(null);
  const [cashFlow, setCashFlow] = useState<CashFlowReport | null>(null);
  const [cashFlowStart, setCashFlowStart] = useState(() => {
    const now = new Date();
    return localDateValue(new Date(now.getFullYear(), now.getMonth(), 1));
  });
  const [cashFlowEnd, setCashFlowEnd] = useState(() => localDateValue(new Date()));
  const [costCenters, setCostCenters] = useState<CostCenterProfitabilitySummary[]>([]);
  const [journals, setJournals] = useState<JournalSummary[]>([]);
  const [expenses, setExpenses] = useState<ExpenseVoucherSummary[]>([]);
  const [assets, setAssets] = useState<FixedAssetSummary[]>([]);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [period, setPeriod] = useState(currentPeriod);
  const [seal, setSeal] = useState<MerkleSeal | null>(null);
  const [benford, setBenford] = useState<BenfordReport | null>(null);
  const [bankAccountUuid, setBankAccountUuid] = useState("");
  const [bankAmount, setBankAmount] = useState("");
  const [bankFeeRate, setBankFeeRate] = useState("0");
  const [bankTolerance, setBankTolerance] = useState("0.01");
  const [bankCandidates, setBankCandidates] = useState<BankCandidate[]>([]);
  const [invoiceNumber, setInvoiceNumber] = useState("");
  const [vendorUuid, setVendorUuid] = useState("");
  const [expenseAccountUuid, setExpenseAccountUuid] = useState("");
  const [netAmount, setNetAmount] = useState("");
  const [taxAmount, setTaxAmount] = useState("0");
  const [withholding, setWithholding] = useState("0");
  const [dueDate, setDueDate] = useState("");
  const [receiptFile, setReceiptFile] = useState<File | null>(null);
  const [assetTag, setAssetTag] = useState("");
  const [assetName, setAssetName] = useState("");
  const [assetCost, setAssetCost] = useState("");
  const [assetSalvage, setAssetSalvage] = useState("0");
  const [assetLife, setAssetLife] = useState("60");

  const reload = useCallback(async () => {
    setError("");
    try {
      const monthStart = epochSecondsStartOfMonth();
      const monthEnd = Math.floor(Date.now() / 1000);
      const [nextAccounts, nextSummary, nextCenters, nextJournals, nextExpenses, nextAssets] =
        await Promise.all([
          api.accountingAccounts(session.session_token),
          api.accountingSummary(session.session_token, monthStart, monthEnd),
          api.costCenterProfitability(session.session_token, monthStart, monthEnd),
          api.accountingJournals(session.session_token, 100),
          api.expenseVouchers(session.session_token, 100),
          api.fixedAssets(session.session_token),
        ]);
      setAccounts(nextAccounts);
      setSummary(nextSummary);
      setCostCenters(nextCenters);
      setJournals(nextJournals);
      setExpenses(nextExpenses);
      setAssets(nextAssets);
      const clearing = nextAccounts.find((account) => account.account_code === "1120");
      if (clearing && !bankAccountUuid) setBankAccountUuid(clearing.account_uuid);
      const expenseAccount = nextAccounts.find((account) => account.account_code === "6100");
      if (expenseAccount && !expenseAccountUuid) setExpenseAccountUuid(expenseAccount.account_uuid);
    } catch (reason) {
      setError(describeError(reason));
    }
  }, [session.session_token, bankAccountUuid, expenseAccountUuid]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const expenseAccounts = useMemo(
    () => accounts.filter((account) =>
      ["operating_expense", "cost_of_goods_sold", "other_income_expense"].includes(
        account.account_class,
      ),
    ),
    [accounts],
  );

  const accountIdsWithChildren = useMemo(
    () => new Set(accounts.flatMap((account) => account.parent_uuid ? [account.parent_uuid] : [])),
    [accounts],
  );

  const visibleAccounts = useMemo(() => {
    const visible: AccountSummary[] = [];
    const collapsedRightEdges: number[] = [];
    for (const account of accounts) {
      while (
        collapsedRightEdges.length > 0 &&
        account.nested_set_left > collapsedRightEdges[collapsedRightEdges.length - 1]
      ) {
        collapsedRightEdges.pop();
      }
      if (collapsedRightEdges.length > 0) continue;
      visible.push(account);
      if (collapsedAccounts.has(account.account_uuid) && accountIdsWithChildren.has(account.account_uuid)) {
        collapsedRightEdges.push(account.nested_set_right);
      }
    }
    return visible;
  }, [accounts, accountIdsWithChildren, collapsedAccounts]);

  async function perform(action: () => Promise<unknown>, successMessage: string) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await action();
      setNotice(successMessage);
      await reload();
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      setBusy(false);
    }
  }

  async function submitExpense(event: FormEvent) {
    event.preventDefault();
    if (!receiptFile) {
      setError("Attach a supported receipt image before submitting.");
      return;
    }
    if (receiptFile.size > 15 * 1024 * 1024) {
      setError("Receipt images must be 15 MiB or smaller.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const bytes = Array.from(new Uint8Array(await receiptFile.arrayBuffer()));
      const today = Math.floor(Date.now() / 1000);
      const input: ExpenseVoucherInput = {
        vendor_uuid: vendorUuid.trim(),
        vendor_tax_id: null,
        external_invoice_number: invoiceNumber.trim(),
        expense_category_account_uuid: expenseAccountUuid,
        cost_center_uuid: null,
        transaction_date_epoch: today,
        due_date_epoch: dueDate ? Math.floor(new Date(`${dueDate}T00:00:00`).getTime() / 1000) : today,
        net_amount_micros: microsFromInput(netAmount),
        tax_amount_micros: microsFromInput(taxAmount),
        withholding_tax_micros: microsFromInput(withholding),
        payment_method: "bank_transfer",
        recurrence_cron_expression: null,
        receipt_image_bytes: bytes,
      };
      await api.submitExpense(session.session_token, input);
      setNotice("Expense voucher submitted for approval.");
      setInvoiceNumber("");
      setNetAmount("");
      setTaxAmount("0");
      setWithholding("0");
      setReceiptFile(null);
      await reload();
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      setBusy(false);
    }
  }

  async function loadBankCandidates() {
    setError("");
    try {
      const candidates = await api.bankCandidates(
        session.session_token,
        bankAccountUuid,
        epochSecondsStartOfMonth(),
        Math.floor(Date.now() / 1000),
      );
      setBankCandidates(candidates);
      setNotice(`${candidates.length} unreconciled debit entries loaded.`);
    } catch (reason) {
      setError(describeError(reason));
    }
  }

  async function loadCashFlow() {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const report = await api.accountingCashFlow(
        session.session_token,
        epochForLocalDate(cashFlowStart, false),
        epochForLocalDate(cashFlowEnd, true),
      );
      setCashFlow(report);
      setNotice("Cash-flow statement generated from posted journal activity.");
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      setBusy(false);
    }
  }

  async function submitAsset(event: FormEvent) {
    event.preventDefault();
    const expenseAccount = accounts.find((account) => account.account_code === "6100");
    const contraAccount = accounts.find((account) => account.account_code === "1590");
    if (!expenseAccount || !contraAccount) {
      setError("Required depreciation control accounts are not configured.");
      return;
    }
    await perform(
      () => api.createFixedAsset(session.session_token, {
        asset_tag: assetTag.trim(),
        name: assetName.trim(),
        serial_number: null,
        assigned_resource_uuid: null,
        acquisition_date_epoch: Math.floor(Date.now() / 1000),
        acquisition_cost_micros: microsFromInput(assetCost),
        salvage_value_micros: microsFromInput(assetSalvage),
        useful_life_months: Number(assetLife),
        depreciation_method: "straight_line",
        total_capacity_units: null,
        depreciation_expense_account_uuid: expenseAccount.account_uuid,
        accumulated_depreciation_account_uuid: contraAccount.account_uuid,
        cost_center_uuid: null,
      }),
      "Fixed asset registered and acquisition journal posted.",
    );
    setAssetTag("");
    setAssetName("");
    setAssetCost("");
    setAssetSalvage("0");
  }

  async function reconcile(event: FormEvent) {
    event.preventDefault();
    try {
      const net = microsFromInput(bankAmount);
      const fee = microsFromInput(bankFeeRate);
      const tolerance = microsFromInput(bankTolerance);
      await perform(
        () => api.reconcileBankSubset(
          session.session_token,
          bankAccountUuid,
          `manual-${Date.now()}`,
          net,
          fee,
          tolerance,
          bankCandidates,
        ),
        "Bank statement subset matched and recorded.",
      );
      setBankCandidates([]);
    } catch (reason) {
      setError(describeError(reason));
    }
  }

  const tabs: { key: AccountingTab; label: string }[] = [
    { key: "overview", label: "Overview" },
    { key: "cashflow", label: "Cash flow" },
    { key: "expenses", label: "Expenses & AP" },
    { key: "audit", label: "Ledger & Audit" },
    { key: "assets", label: "Fixed Assets" },
    { key: "reconciliation", label: "Reconciliation" },
  ];

  return (
    <main className="accounting-workspace min-h-screen bg-slate-50 pb-12">
      <header className="border-b border-slate-200 bg-white">
        <div className="mx-auto flex max-w-[1500px] items-center justify-between gap-4 px-5 py-5">
          <div className="flex items-center gap-4">
            <button className="icon-button" onClick={onBackToClients} type="button" aria-label="Back">
              ←
            </button>
            <div>
              <p className="eyebrow">WABI FINANCE</p>
              <h1 className="text-2xl font-semibold text-slate-950">Accounting &amp; controls</h1>
            </div>
          </div>
          <button className="secondary-button" disabled={busy} onClick={() => void reload()} type="button">
            Refresh records
          </button>
        </div>
        <nav className="mx-auto flex max-w-[1500px] gap-2 overflow-x-auto px-5 pb-4">
          {tabs.map((item) => (
            <button
              aria-current={tab === item.key ? "page" : undefined}
              className={`nav-item whitespace-nowrap ${tab === item.key ? "nav-item-active" : ""}`}
              key={item.key}
              onClick={() => setTab(item.key)}
              type="button"
            >
              {item.label}
            </button>
          ))}
        </nav>
      </header>

      <div className="mx-auto max-w-[1500px] space-y-5 px-5 py-6">
        {error && <div className="rounded-xl border border-rose-200 bg-rose-50 p-4 text-sm text-rose-800" role="alert">{error}</div>}
        {notice && <div className="rounded-xl border border-emerald-200 bg-emerald-50 p-4 text-sm text-emerald-800" role="status">{notice}</div>}

        {tab === "overview" && (
          <>
            <section className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {[
                ["Assets", summary?.assets_micros ?? 0],
                ["Liabilities", summary?.liabilities_micros ?? 0],
                ["Equity", summary?.equity_micros ?? 0],
                ["Cash movement this month", summary?.cash_change_micros ?? 0],
                ["Revenue this month", summary?.revenue_micros ?? 0],
                ["Other income this month", summary?.other_income_micros ?? 0],
                ["Net income this month", summary?.net_income_micros ?? 0],
              ].map(([label, amount]) => (
                <article className="panel p-5" key={label}>
                  <p className="eyebrow">{label}</p>
                  <p className="mt-2 text-2xl font-semibold text-slate-950">{money(Number(amount))}</p>
                </article>
              ))}
            </section>
            <Panel eyebrow="PROFIT & LOSS" title="Earnings bridge">
              <div className="space-y-4">
                {[
                  ["Revenue", summary?.revenue_micros ?? 0, "bg-indigo-500"],
                  ["Other income", summary?.other_income_micros ?? 0, "bg-teal-500"],
                  ["Cost of goods sold", summary?.cost_of_goods_sold_micros ?? 0, "bg-amber-500"],
                  ["Operating expenses", summary?.operating_expense_micros ?? 0, "bg-rose-400"],
                  ["Net income", summary?.net_income_micros ?? 0, "bg-emerald-500"],
                ].map(([label, amount, color]) => {
                  const totalIncome = Math.max(1, (summary?.revenue_micros ?? 0) + (summary?.other_income_micros ?? 0));
                  const ratio = Math.min(100, Math.abs(Number(amount)) / totalIncome * 100);
                  return (
                    <div className="grid items-center gap-3 sm:grid-cols-[180px_1fr_150px]" key={label}>
                      <p className="text-sm font-medium text-slate-600">{label}</p>
                      <div className="h-3 overflow-hidden rounded-full bg-slate-100">
                        <div className={`h-full rounded-full ${color}`} style={{ width: `${ratio}%` }} />
                      </div>
                      <p className="text-right text-sm font-semibold tabular-nums">{money(Number(amount))}</p>
                    </div>
                  );
                })}
                <p className="text-xs text-slate-500">The bridge uses posted income-statement activity for the selected period.</p>
                {summary && <div className="border-t border-slate-100 pt-4"><EarningsSankey summary={summary} /></div>}
              </div>
            </Panel>
            <Panel eyebrow="DIMENSIONAL REPORTING" title="Cost-center profitability">
              <div className="overflow-auto">
                <table className="w-full text-left text-sm">
                  <thead className="bg-slate-50 text-xs uppercase text-slate-500">
                    <tr><th className="px-3 py-2">Cost center</th><th className="px-3 py-2 text-right">Revenue</th><th className="px-3 py-2 text-right">COGS</th><th className="px-3 py-2 text-right">Operating expense</th><th className="px-3 py-2 text-right">Net income</th></tr>
                  </thead>
                  <tbody>
                    {costCenters.map((center) => (
                      <tr className="border-t border-slate-100" key={center.cost_center_uuid}>
                        <td className="px-3 py-3"><span className="font-mono text-xs text-slate-500">{center.code}</span><span className="ml-2 font-medium">{center.name}</span></td>
                        <td className="px-3 py-3 text-right">{money(center.revenue_micros)}</td>
                        <td className="px-3 py-3 text-right">{money(center.cost_of_goods_sold_micros)}</td>
                        <td className="px-3 py-3 text-right">{money(center.operating_expense_micros)}</td>
                        <td className="px-3 py-3 text-right font-semibold">{money(center.net_income_micros)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                {costCenters.length === 0 && <p className="py-6 text-sm text-slate-500">Create cost centers and assign posted journal lines to report profitability by dimension.</p>}
              </div>
            </Panel>
            <div className="grid gap-5 xl:grid-cols-[1.3fr_1fr]">
              <Panel eyebrow="GENERAL LEDGER" title="Chart of accounts">
                <div className="max-h-[560px] overflow-auto">
                  <table className="w-full text-left text-sm">
                    <thead className="sticky top-0 bg-slate-50 text-xs uppercase text-slate-500">
                      <tr><th className="px-3 py-2">Account</th><th className="px-3 py-2">Class</th><th className="px-3 py-2">Cash flow</th><th className="px-3 py-2 text-right">Balance</th></tr>
                    </thead>
                    <tbody>
                      {visibleAccounts.map((account) => (
                        <tr className="border-t border-slate-100" key={account.account_uuid}>
                          <td className="px-3 py-3" style={{ paddingLeft: `${12 + account.depth_level * 18}px` }}>
                            {accountIdsWithChildren.has(account.account_uuid) ? (
                              <button
                                aria-label={`${collapsedAccounts.has(account.account_uuid) ? "Expand" : "Collapse"} ${account.name}`}
                                aria-expanded={!collapsedAccounts.has(account.account_uuid)}
                                className="mr-2 inline-flex h-5 w-5 items-center justify-center rounded text-slate-500 hover:bg-slate-100"
                                onClick={() => setCollapsedAccounts((current) => {
                                  const next = new Set(current);
                                  if (next.has(account.account_uuid)) next.delete(account.account_uuid);
                                  else next.add(account.account_uuid);
                                  return next;
                                })}
                                type="button"
                              >
                                {collapsedAccounts.has(account.account_uuid) ? "+" : "−"}
                              </button>
                            ) : <span className="mr-2 inline-block h-5 w-5" />}
                            <span className="font-mono text-xs text-slate-500">{account.account_code}</span>
                            <span className="ml-2 font-medium text-slate-800">{account.name}</span>
                          </td>
                          <td className="px-3 py-3 capitalize text-slate-500">{account.account_class.replaceAll("_", " ")}</td>
                          <td className={`px-3 py-3 capitalize ${account.cash_flow_category === "unclassified" ? "text-amber-700" : "text-slate-500"}`}>{account.cash_flow_category.replaceAll("_", " ")}</td>
                          <td className="px-3 py-3 text-right tabular-nums">{money(account.cached_balance_micros)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Panel>
              <Panel eyebrow="POSTED ACTIVITY" title="Recent journal entries">
                <div className="space-y-3">
                  {journals.slice(0, 8).map((journal) => (
                    <div className="border-b border-slate-100 pb-3 last:border-0" key={journal.journal_uuid}>
                      <div className="flex justify-between gap-3">
                        <p className="font-medium text-slate-800">{journal.narration}</p>
                        <p className="shrink-0 text-xs text-slate-500">#{journal.monotonic_entry_number}</p>
                      </div>
                      <p className="mt-1 text-xs text-slate-500">{journal.accounting_period_id} · {journal.source_module.replaceAll("_", " ")}</p>
                      <p className="mt-1 font-mono text-[10px] text-slate-400">{journal.merkle_leaf_hash.slice(0, 24)}…</p>
                    </div>
                  ))}
                  {journals.length === 0 && <p className="text-sm text-slate-500">No journal entries have been posted.</p>}
                </div>
              </Panel>
            </div>
          </>
        )}

        {tab === "cashflow" && (
          <div className="space-y-5">
            <Panel eyebrow="STATEMENT PERIOD" title="Generate a cash-flow statement">
              <div className="flex flex-wrap items-end gap-3">
                <label className="field-label">From<input className="field-input" type="date" value={cashFlowStart} onChange={(event) => setCashFlowStart(event.target.value)} /></label>
                <label className="field-label">Through<input className="field-input" type="date" value={cashFlowEnd} onChange={(event) => setCashFlowEnd(event.target.value)} /></label>
                <button className="primary-button" disabled={busy} onClick={() => void loadCashFlow()} type="button">Generate report</button>
              </div>
              <p className="mt-3 text-xs leading-5 text-slate-500">
                Cash and clearing accounts are identified by their cash-flow mapping. Unclassified movements remain visible and are included in the reconciliation.
              </p>
            </Panel>

            {cashFlow && (
              <>
                <section className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
                  {[
                    ["Opening cash", cashFlow.opening_cash_micros],
                    ["Closing cash", cashFlow.closing_cash_micros],
                    ["Direct operating cash flow", cashFlow.direct_operating_cash_flow_micros],
                    ["Indirect operating cash flow", cashFlow.indirect_operating_cash_flow_micros],
                  ].map(([label, amount]) => (
                    <article className="panel p-5" key={label}>
                      <p className="eyebrow">{label}</p>
                      <p className="mt-2 text-xl font-semibold text-slate-950">{money(Number(amount))}</p>
                    </article>
                  ))}
                </section>

                <Panel eyebrow="DIRECT METHOD" title="Cash receipts and payments by activity">
                  <div className="overflow-auto">
                    <table className="w-full text-left text-sm">
                      <thead className="bg-slate-50 text-xs uppercase text-slate-500">
                        <tr><th className="px-3 py-2">Activity</th><th className="px-3 py-2 text-right">Inflows</th><th className="px-3 py-2 text-right">Outflows</th><th className="px-3 py-2 text-right">Net</th></tr>
                      </thead>
                      <tbody>
                        {cashFlow.direct_categories.map((category) => (
                          <tr className="border-t border-slate-100" key={category.category}>
                            <td className="px-3 py-3 capitalize">{category.category.replaceAll("_", " ")}</td>
                            <td className="px-3 py-3 text-right">{money(category.inflows_micros)}</td>
                            <td className="px-3 py-3 text-right">{money(category.outflows_micros)}</td>
                            <td className="px-3 py-3 text-right font-semibold">{money(category.net_micros)}</td>
                          </tr>
                        ))}
                        <tr className="border-t-2 border-slate-300 font-semibold">
                          <td className="px-3 py-3">Net cash change</td><td /><td />
                          <td className="px-3 py-3 text-right">{money(cashFlow.closing_cash_micros - cashFlow.opening_cash_micros)}</td>
                        </tr>
                      </tbody>
                    </table>
                  </div>
                </Panel>

                <div className="grid gap-5 xl:grid-cols-2">
                  <Panel eyebrow="INDIRECT METHOD" title="Operating cash-flow reconciliation">
                    <dl className="space-y-3 text-sm">
                      <div className="flex justify-between gap-4"><dt>Net income</dt><dd className="font-medium tabular-nums">{money(cashFlow.net_income_micros)}</dd></div>
                      <div className="flex justify-between gap-4"><dt>Depreciation add-backs</dt><dd className="font-medium tabular-nums">{money(cashFlow.depreciation_addbacks_micros)}</dd></div>
                      <div className="flex justify-between gap-4"><dt>Operating working-capital adjustment</dt><dd className="font-medium tabular-nums">{money(cashFlow.working_capital_adjustment_micros)}</dd></div>
                      <div className="flex justify-between gap-4 border-t border-slate-200 pt-3 font-semibold"><dt>Indirect operating cash flow</dt><dd className="tabular-nums">{money(cashFlow.indirect_operating_cash_flow_micros)}</dd></div>
                      <div className="flex justify-between gap-4"><dt>Investing cash flow</dt><dd className="font-medium tabular-nums">{money(cashFlow.investing_cash_flow_micros)}</dd></div>
                      <div className="flex justify-between gap-4"><dt>Financing cash flow</dt><dd className="font-medium tabular-nums">{money(cashFlow.financing_cash_flow_micros)}</dd></div>
                      <div className="flex justify-between gap-4"><dt>Unclassified cash flow</dt><dd className="font-medium tabular-nums">{money(cashFlow.unclassified_cash_flow_micros)}</dd></div>
                    </dl>
                    <div className={`mt-4 rounded-lg p-3 text-sm ${cashFlow.reconciliation_difference_micros === 0 ? "bg-emerald-50 text-emerald-900" : "bg-amber-50 text-amber-900"}`}>
                      <p className="font-semibold">{cashFlow.reconciliation_difference_micros === 0 ? "Cash movement reconciles" : "Review cash-flow mapping"}</p>
                      <p>Difference to ledger cash movement: {money(cashFlow.reconciliation_difference_micros)}</p>
                      <p className="mt-1 text-xs">The indirect operating calculation adds back depreciation and adjusts operating current assets and liabilities. Additional non-cash adjustments must be classified in the chart of accounts.</p>
                    </div>
                  </Panel>
                  <Panel eyebrow="CASH MOVEMENT" title="Period Sankey">
                    <CashFlowSankey report={cashFlow} />
                  </Panel>
                </div>
              </>
            )}
          </div>
        )}

        {tab === "expenses" && (
          <div className="grid gap-5 xl:grid-cols-[minmax(320px,0.8fr)_1.2fr]">
            <Panel eyebrow="AP WORKFLOW" title="Submit expense voucher">
              <form className="space-y-4" onSubmit={(event) => void submitExpense(event)}>
                <label className="field-label">Vendor UUID<input className="field-input" required value={vendorUuid} onChange={(event) => setVendorUuid(event.target.value)} /></label>
                <label className="field-label">Invoice number<input className="field-input" required value={invoiceNumber} onChange={(event) => setInvoiceNumber(event.target.value)} /></label>
                <label className="field-label">Expense account
                  <select className="field-input" required value={expenseAccountUuid} onChange={(event) => setExpenseAccountUuid(event.target.value)}>
                    {expenseAccounts.map((account) => <option key={account.account_uuid} value={account.account_uuid}>{account.account_code} · {account.name}</option>)}
                  </select>
                </label>
                <div className="grid grid-cols-3 gap-3">
                  <label className="field-label">Net amount<input className="field-input" inputMode="decimal" required value={netAmount} onChange={(event) => setNetAmount(event.target.value)} /></label>
                  <label className="field-label">Tax<input className="field-input" inputMode="decimal" value={taxAmount} onChange={(event) => setTaxAmount(event.target.value)} /></label>
                  <label className="field-label">Withheld<input className="field-input" inputMode="decimal" value={withholding} onChange={(event) => setWithholding(event.target.value)} /></label>
                </div>
                <label className="field-label">Due date<input className="field-input" type="date" value={dueDate} onChange={(event) => setDueDate(event.target.value)} /></label>
                <label className="field-label">Receipt image<input accept="image/jpeg,image/png,image/webp" className="field-input" required type="file" onChange={(event) => setReceiptFile(event.target.files?.[0] ?? null)} /></label>
                <button className="primary-button w-full" disabled={busy} type="submit">{busy ? "Submitting…" : "Submit for approval"}</button>
              </form>
            </Panel>
            <Panel eyebrow="APPROVAL QUEUE" title="Expense vouchers">
              <div className="space-y-3">
                {expenses.map((expense) => (
                  <article className="rounded-xl border border-slate-200 p-4" key={expense.expense_uuid}>
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div><p className="font-medium">{expense.normalized_invoice_number}</p><p className="text-xs text-slate-500">Vendor {expense.vendor_uuid} · due {new Date(expense.due_date_epoch * 1000).toLocaleDateString()}</p></div>
                      <div className="text-right"><p className="font-semibold">{money(expense.total_amount_micros)}</p><p className="text-xs capitalize text-slate-500">{expense.status.replaceAll("_", " ")}</p></div>
                    </div>
                    {expense.status === "pending_approval" && (
                      <button className="secondary-button mt-3" disabled={busy} onClick={() => void perform(() => api.approveExpense(session.session_token, expense.expense_uuid), "Expense approved.")} type="button">Approve voucher</button>
                    )}
                    {expense.status === "approved" && (
                      <button className="secondary-button mt-3" disabled={busy} onClick={() => void perform(() => api.postExpense(session.session_token, expense.expense_uuid), "Expense posted to the ledger.")} type="button">Post to ledger</button>
                    )}
                    {["posted", "partially_paid"].includes(expense.status) &&
                      expense.paid_amount_micros < expense.total_amount_micros && (
                        <button
                          className="secondary-button mt-3"
                          disabled={busy || !bankAccountUuid}
                          onClick={() => {
                            const outstanding =
                              expense.total_amount_micros - expense.paid_amount_micros;
                            if (window.confirm(`Record an external payment of ${money(outstanding)}?`)) {
                              void perform(
                                () => api.payExpense(
                                  session.session_token,
                                  expense.expense_uuid,
                                  bankAccountUuid,
                                  outstanding,
                                  Math.floor(Date.now() / 1000),
                                ),
                                "Expense payment recorded.",
                              );
                            }
                          }}
                          type="button"
                        >
                          Record outstanding payment · {money(expense.total_amount_micros - expense.paid_amount_micros)}
                        </button>
                      )}
                  </article>
                ))}
                {expenses.length === 0 && <p className="text-sm text-slate-500">No expense vouchers recorded.</p>}
              </div>
            </Panel>
          </div>
        )}

        {tab === "audit" && (
          <div className="grid gap-5 xl:grid-cols-[0.8fr_1.2fr]">
            <Panel eyebrow="PERIOD CONTROL" title="Merkle integrity and audit">
              <div className="space-y-4">
                <label className="field-label">Accounting period<input className="field-input" placeholder="YYYY-MM" value={period} onChange={(event) => setPeriod(event.target.value)} /></label>
                <div className="flex flex-wrap gap-2">
                  <button className="secondary-button" disabled={busy} onClick={() => void perform(async () => setSeal(await api.verifyAccountingPeriod(session.session_token, period)), "Period integrity verified.")} type="button">Verify seal</button>
                  <button className="primary-button" disabled={busy} onClick={() => void perform(async () => setSeal(await api.sealAccountingPeriod(session.session_token, period)), "Accounting period sealed.")} type="button">Seal period</button>
                  <button className="secondary-button" disabled={busy} onClick={() => void perform(async () => setBenford(await api.benfordReport(session.session_token, microsFromInput("1000"))), "Benford analysis complete.")} type="button">Run Benford analysis</button>
                </div>
                {seal && <div className="rounded-lg bg-slate-50 p-3 text-xs"><p className="font-medium">Root · {seal.journal_count} journal entries</p><p className="mt-1 break-all font-mono text-slate-500">{seal.root_sha3_256}</p><p className="mt-2 break-all font-mono text-slate-500">Signature {seal.signature_der_hex}</p></div>}
                {benford && <div className={`rounded-lg p-3 text-sm ${benford.flagged ? "bg-amber-50 text-amber-900" : "bg-emerald-50 text-emerald-900"}`}><p className="font-semibold">{benford.flagged ? "Review indicated" : "No statistical flag"}</p><p>n={benford.sample_size} · χ²={benford.chi_square.toFixed(3)} · KS={benford.ks_distance.toFixed(3)}</p>{benford.insufficient_sample && <p>Sample is too small for a meaningful Benford assessment.</p>}</div>}
                <p className="text-xs leading-5 text-slate-500">Sealing is irreversible. It closes the period and records a signature over the period Merkle root.</p>
              </div>
            </Panel>
            <Panel eyebrow="APPEND-ONLY" title="Journal register">
              <div className="max-h-[540px] overflow-auto">
                <table className="w-full text-left text-sm">
                  <thead className="sticky top-0 bg-slate-50 text-xs uppercase text-slate-500"><tr><th className="px-3 py-2">Entry</th><th className="px-3 py-2">Period / source</th><th className="px-3 py-2 text-right">Debit</th><th className="px-3 py-2 text-right">Credit</th></tr></thead>
                  <tbody>{journals.map((journal) => <tr className="border-t border-slate-100" key={journal.journal_uuid}><td className="px-3 py-3"><p className="font-medium">#{journal.monotonic_entry_number} · {journal.narration}</p><p className="font-mono text-[10px] text-slate-400">{journal.journal_uuid}</p></td><td className="px-3 py-3 text-slate-500">{journal.accounting_period_id}<br />{journal.source_module.replaceAll("_", " ")}</td><td className="px-3 py-3 text-right tabular-nums">{money(journal.debit_total_micros)}</td><td className="px-3 py-3 text-right tabular-nums">{money(journal.credit_total_micros)}</td></tr>)}</tbody>
                </table>
              </div>
            </Panel>
          </div>
        )}

        {tab === "assets" && (
          <>
          <Panel eyebrow="CAPITAL ASSET" title="Register an asset">
            <form className="grid gap-3 md:grid-cols-5" onSubmit={(event) => void submitAsset(event)}>
              <label className="field-label">Asset tag<input className="field-input" required value={assetTag} onChange={(event) => setAssetTag(event.target.value)} /></label>
              <label className="field-label">Name<input className="field-input" required value={assetName} onChange={(event) => setAssetName(event.target.value)} /></label>
              <label className="field-label">Acquisition cost<input className="field-input" inputMode="decimal" required value={assetCost} onChange={(event) => setAssetCost(event.target.value)} /></label>
              <label className="field-label">Salvage value<input className="field-input" inputMode="decimal" value={assetSalvage} onChange={(event) => setAssetSalvage(event.target.value)} /></label>
              <label className="field-label">Life (months)<input className="field-input" inputMode="numeric" min={1} max={1200} required type="number" value={assetLife} onChange={(event) => setAssetLife(event.target.value)} /></label>
              <button className="primary-button md:col-span-5" disabled={busy} type="submit">Register and post acquisition</button>
            </form>
          </Panel>
          <Panel eyebrow="FIXED ASSETS" title="Asset register and depreciation">
            <div className="mb-4 flex flex-wrap items-end gap-3">
              <label className="field-label">Run period<input className="field-input" value={period} onChange={(event) => setPeriod(event.target.value)} /></label>
              <button className="primary-button" disabled={busy} onClick={() => void perform(() => api.accountingDepreciation(session.session_token, period, {}), "Monthly depreciation posted.")} type="button">Post monthly depreciation</button>
            </div>
            <div className="overflow-auto">
              <table className="w-full text-left text-sm">
                <thead className="bg-slate-50 text-xs uppercase text-slate-500"><tr><th className="px-3 py-2">Asset</th><th className="px-3 py-2">Method / life</th><th className="px-3 py-2 text-right">Cost</th><th className="px-3 py-2 text-right">Accumulated depreciation</th><th className="px-3 py-2 text-right">Book value</th></tr></thead>
                <tbody>{assets.map((asset) => <tr className="border-t border-slate-100" key={asset.asset_uuid}><td className="px-3 py-3"><p className="font-medium">{asset.name}</p><p className="text-xs text-slate-500">{asset.asset_tag} · {asset.status}</p></td><td className="px-3 py-3 capitalize text-slate-500">{asset.depreciation_method.replaceAll("_", " ")} · {asset.useful_life_months} months</td><td className="px-3 py-3 text-right">{money(asset.acquisition_cost_micros)}</td><td className="px-3 py-3 text-right">{money(asset.accumulated_depreciation_micros)}</td><td className="px-3 py-3 text-right font-semibold">{money(asset.net_book_value_micros)}</td></tr>)}</tbody>
              </table>
              {assets.length === 0 && <p className="py-8 text-center text-sm text-slate-500">No assets registered.</p>}
            </div>
          </Panel>
          </>
        )}

        {tab === "reconciliation" && (
          <div className="grid gap-5 xl:grid-cols-[0.75fr_1.25fr]">
            <Panel eyebrow="BANK MATCHING" title="Find a deposit subset">
              <form className="space-y-4" onSubmit={(event) => void reconcile(event)}>
                <label className="field-label">Bank / clearing account
                  <select className="field-input" value={bankAccountUuid} onChange={(event) => setBankAccountUuid(event.target.value)}>
                    {accounts.filter((account) => account.account_class === "asset").map((account) => <option key={account.account_uuid} value={account.account_uuid}>{account.account_code} · {account.name}</option>)}
                  </select>
                </label>
                <label className="field-label">Statement net deposit<input className="field-input" inputMode="decimal" required value={bankAmount} onChange={(event) => setBankAmount(event.target.value)} /></label>
                <label className="field-label">Gateway fee rate (decimal percent)<input className="field-input" inputMode="decimal" value={bankFeeRate} onChange={(event) => setBankFeeRate(event.target.value)} /><span className="text-xs text-slate-500">Enter 0.02 for 2%.</span></label>
                <label className="field-label">Tolerance<input className="field-input" inputMode="decimal" value={bankTolerance} onChange={(event) => setBankTolerance(event.target.value)} /></label>
                <button className="secondary-button w-full" onClick={() => void loadBankCandidates()} type="button">Load unreconciled deposits</button>
                <button className="primary-button w-full" disabled={busy || bankCandidates.length === 0} type="submit">Reconcile matching subset</button>
              </form>
            </Panel>
            <Panel eyebrow="CANDIDATE TRANSACTIONS" title={`${bankCandidates.length} available lines`}>
              <div className="max-h-[520px] space-y-2 overflow-auto">
                {bankCandidates.map((candidate) => <div className="flex justify-between rounded-lg bg-slate-50 px-3 py-2 text-sm" key={candidate.line_uuid}><span className="font-mono text-xs text-slate-500">{candidate.line_uuid}</span><span className="font-medium">{money(candidate.amount_micros)}</span></div>)}
                {bankCandidates.length === 0 && <p className="text-sm text-slate-500">Load the current month’s unreconciled debit lines to begin matching.</p>}
              </div>
            </Panel>
          </div>
        )}
      </div>
    </main>
  );
}
