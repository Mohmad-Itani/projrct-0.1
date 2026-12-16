import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { api, sanitizeText } from "./api";
import ClientDossier from "./components/ClientDossier";
import LoginPanel from "./components/LoginPanel";
import SchedulingWorkspace, {
  isWaitingRoomDisplay,
  WaitingRoomDisplay,
} from "./components/SchedulingWorkspace";
import InventoryWorkspace from "./components/InventoryWorkspace";
import PosWorkspace from "./components/PosWorkspace";
import AccountingWorkspace from "./components/AccountingWorkspace";
import RevenueWorkspace from "./components/RevenueWorkspace";
import ExecutiveWorkspace from "./components/ExecutiveWorkspace";
import { LanguagePicker } from "./localization";
import type {
  BusinessMode,
  ClientSearchHit,
  ClientSummary,
  LoginSession,
  NewClientInput,
  RfmWorkerMessage,
} from "./types";

const PAGE_SIZE = 500;

type WorkspaceSection =
  | "clients"
  | "scheduling"
  | "inventory"
  | "pos"
  | "accounting"
  | "revenue"
  | "executive";

type WorkspaceCommand = {
  section: WorkspaceSection;
  title: string;
  description: string;
  terms: string[];
};

const WORKSPACE_COMMANDS: WorkspaceCommand[] = [
  { section: "clients", title: "Open client directory", description: "Clients and profiles", terms: ["client", "clients", "customer", "crm"] },
  { section: "scheduling", title: "Open appointments", description: "Bookings and waiting room", terms: ["appointment", "appointments", "book", "booking", "schedule", "visit"] },
  { section: "inventory", title: "Open inventory", description: "Products, batches, and stock", terms: ["inventory", "inv", "stock", "batch", "product"] },
  { section: "pos", title: "Open point of sale", description: "Register and checkout", terms: ["pos", "sale", "sales", "checkout", "cart", "cashier"] },
  { section: "accounting", title: "Open accounting", description: "Journal, accounts, and finance", terms: ["accounting", "journal", "ledger", "rent", "finance"] },
  { section: "revenue", title: "Open packages and loyalty", description: "Packages, vouchers, and rewards", terms: ["package", "loyalty", "voucher", "revenue", "promotion"] },
  { section: "executive", title: "Open executive overview", description: "Analytics and business performance", terms: ["executive", "analytics", "report", "dashboard", "performance"] },
];

function commandIntent(query: string): WorkspaceSection | null {
  const normalized = query.toLowerCase();
  if (/\b(book|booking|appointment|appointments|schedule)\b/.test(normalized)) return "scheduling";
  if (/\b(inv|inventory|stock|batch|product)\b/.test(normalized)) return "inventory";
  if (/\b(journal|ledger|rent|accounting|finance)\b/.test(normalized)) return "accounting";
  if (/\b(pos|sale|sales|checkout|cart)\b/.test(normalized)) return "pos";
  if (/\b(client|clients|customer|crm)\b/.test(normalized)) return "clients";
  if (/\b(package|loyalty|voucher|revenue|promotion)\b/.test(normalized)) return "revenue";
  if (/\b(executive|analytics|report|dashboard|performance)\b/.test(normalized)) return "executive";
  return null;
}

function GlobalCommandPalette({
  onClose,
  onNavigate,
}: {
  onClose: () => void;
  onNavigate: (section: WorkspaceSection) => void;
}) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const intent = commandIntent(query);
  const normalizedQuery = query.trim().toLowerCase();
  const matches = WORKSPACE_COMMANDS.filter((command) => {
    if (!normalizedQuery) return true;
    if (command.section === intent) return true;
    const searchable = `${command.title} ${command.description} ${command.terms.join(" ")}`.toLowerCase();
    return normalizedQuery.split(/\s+/).some((term) => searchable.includes(term));
  });

  useEffect(() => inputRef.current?.focus(), []);
  useEffect(() => setActiveIndex(0), [query]);

  function activate(command: WorkspaceCommand) {
    onNavigate(command.section);
    onClose();
  }

  return (
    <div className="command-overlay" onMouseDown={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}>
      <section aria-label="Global command palette" aria-modal="true" className="command-palette" role="dialog">
        <div className="command-input-row">
          <span aria-hidden="true" className="command-mark">⌕</span>
          <input
            aria-label="Search commands"
            autoComplete="off"
            className="command-input"
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") onClose();
              if (event.key === "ArrowDown" && matches.length) {
                event.preventDefault();
                setActiveIndex((index) => (index + 1) % matches.length);
              }
              if (event.key === "ArrowUp" && matches.length) {
                event.preventDefault();
                setActiveIndex((index) => (index + matches.length - 1) % matches.length);
              }
              if (event.key === "Enter" && matches[activeIndex]) activate(matches[activeIndex]);
            }}
            placeholder="Find a workspace or type a command..."
            ref={inputRef}
            value={query}
          />
          <kbd>ESC</kbd>
        </div>
        <div className="command-results" role="listbox" aria-label="Workspace commands">
          {matches.map((command, index) => (
            <button
              aria-selected={index === activeIndex}
              className={`command-result${index === activeIndex ? " command-result-active" : ""}`}
              key={command.section}
              onClick={() => activate(command)}
              onMouseEnter={() => setActiveIndex(index)}
              role="option"
              type="button"
            >
              <span className="command-result-copy">
                <span>{command.title}</span>
                <small>{command.description}</small>
              </span>
              <span aria-hidden="true" className="command-result-arrow">↵</span>
            </button>
          ))}
          {matches.length === 0 && <p className="command-empty">No matching workspace commands.</p>}
        </div>
        <footer className="command-footer"><span>WORKSPACES</span><span>↑ ↓ navigate · ↵ open</span></footer>
      </section>
    </div>
  );
}

function MobileWorkspaceNav({
  section,
  onNavigate,
  onSignOut,
}: {
  section: WorkspaceSection;
  onNavigate: (section: WorkspaceSection) => void;
  onSignOut: () => void;
}) {
  const [moreOpen, setMoreOpen] = useState(false);
  const primarySections: Array<{ section: WorkspaceSection; label: string; icon: string }> = [
    { section: "clients", label: "Clients", icon: "◫" },
    { section: "scheduling", label: "Visits", icon: "◷" },
    { section: "inventory", label: "Stock", icon: "▤" },
    { section: "pos", label: "POS", icon: "＄" },
  ];
  const moreSections: Array<{ section: WorkspaceSection; label: string; icon: string }> = [
    { section: "accounting", label: "Accounting", icon: "▧" },
    { section: "revenue", label: "Packages & loyalty", icon: "◇" },
    { section: "executive", label: "Executive BI", icon: "⌁" },
  ];
  const moreActive = moreSections.some((item) => item.section === section);

  useEffect(() => setMoreOpen(false), [section]);

  return (
    <nav aria-label="Workspace navigation" className="mobile-workspace-nav">
      {moreOpen && (
        <div aria-label="More navigation and account" className="mobile-more-menu" id="mobile-more-menu">
          {moreSections.map((item) => (
            <button
              aria-current={section === item.section ? "page" : undefined}
              className="mobile-more-item"
              key={item.section}
              onClick={() => onNavigate(item.section)}
              type="button"
            >
              <span aria-hidden="true">{item.icon}</span>
              {item.label}
            </button>
          ))}
          <LanguagePicker className="mobile-language-picker" />
          <button
            className="mobile-more-item mobile-more-item-signout"
            onClick={() => {
              setMoreOpen(false);
              onSignOut();
            }}
            type="button"
          >
            <span aria-hidden="true">↗</span>
            Sign out
          </button>
        </div>
      )}
      {primarySections.map((item) => (
        <button
          aria-current={section === item.section ? "page" : undefined}
          className={`mobile-nav-item${section === item.section ? " mobile-nav-item-active" : ""}`}
          key={item.section}
          onClick={() => onNavigate(item.section)}
          type="button"
        >
          <span aria-hidden="true">{item.icon}</span>
          {item.label}
        </button>
      ))}
      <button
        aria-controls="mobile-more-menu"
        aria-expanded={moreOpen}
        className={`mobile-nav-item${moreActive ? " mobile-nav-item-active" : ""}`}
        onClick={() => setMoreOpen((open) => !open)}
        type="button"
      >
        <span aria-hidden="true">···</span>
        More
      </button>
    </nav>
  );
}

function displayError(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "code" in error) {
    return String((error as { code: unknown }).code);
  }
  return "The request could not be completed.";
}

function ToastMessage({ message, onDismiss }: { message: string; onDismiss: () => void }) {
  if (!message) return null;
  return (
    <div className="toast" role="status">
      <span>{message}</span>
      <button aria-label="Dismiss" onClick={onDismiss} type="button">×</button>
    </div>
  );
}

function formatCurrency(minorUnits: number): string {
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 2,
  }).format(minorUnits / 100);
}

function segmentLabel(segment: string | null): string {
  return segment?.replaceAll("_", " ") ?? "Not scored";
}

function AddClientDialog({
  session,
  onClose,
  onCreated,
}: {
  session: LoginSession;
  onClose: () => void;
  onCreated: (clientId: string) => void;
}) {
  const [values, setValues] = useState<NewClientInput>({
    client_code: "",
    full_name: "",
    phone: null,
    national_id: null,
    email: null,
    gender: null,
    birth_date: null,
  });
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  function update<K extends keyof NewClientInput>(
    key: K,
    value: NewClientInput[K],
  ) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setSaving(true);
    setError("");
    try {
      const clientId = await api.createClient(session.session_token, {
        ...values,
        client_code: sanitizeText(values.client_code.trim(), 64),
        full_name: sanitizeText(values.full_name.trim(), 256),
      });
      onCreated(clientId);
      onClose();
    } catch (reason) {
      setError(displayError(reason));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="fixed inset-0 z-40 grid place-items-center bg-slate-950/50 p-4 backdrop-blur-sm">
      <form className="panel w-full max-w-xl p-7" onSubmit={submit}>
        <div className="mb-6 flex items-start justify-between">
          <div>
            <p className="eyebrow">CLIENT RECORD</p>
            <h2 className="mt-1 text-2xl font-semibold">Add a client</h2>
          </div>
          <button className="icon-button" onClick={onClose} type="button" aria-label="Close">
            ×
          </button>
        </div>
        <div className="grid gap-4 sm:grid-cols-2">
          <label className="field-label">
            Client code
            <input
              autoFocus
              className="field-input"
              maxLength={64}
              required
              value={values.client_code}
              onChange={(event) => update("client_code", sanitizeText(event.target.value, 64))}
            />
          </label>
          <label className="field-label">
            Full name
            <input
              className="field-input"
              maxLength={256}
              required
              value={values.full_name}
              onChange={(event) => update("full_name", sanitizeText(event.target.value, 256))}
            />
          </label>
          <label className="field-label">
            Phone
            <input
              className="field-input"
              inputMode="tel"
              value={values.phone ?? ""}
              onChange={(event) => update("phone", sanitizeText(event.target.value, 64) || null)}
            />
          </label>
          <label className="field-label">
            National ID
            <input
              className="field-input"
              value={values.national_id ?? ""}
              onChange={(event) =>
                update("national_id", sanitizeText(event.target.value, 64) || null)
              }
            />
          </label>
          <label className="field-label">
            Email
            <input
              className="field-input"
              type="email"
              value={values.email ?? ""}
              onChange={(event) => update("email", sanitizeText(event.target.value, 254) || null)}
            />
          </label>
          <label className="field-label">
            Birth date
            <input
              className="field-input"
              type="date"
              value={values.birth_date ?? ""}
              onChange={(event) => update("birth_date", event.target.value || null)}
            />
          </label>
        </div>
        {error && <p className="error-banner mt-4">{error}</p>}
        <div className="mt-7 flex justify-end gap-3">
          <button className="button-secondary" onClick={onClose} type="button">
            Cancel
          </button>
          <button className="button-primary" disabled={saving} type="submit">
            {saving ? "Saving…" : "Create client"}
          </button>
        </div>
      </form>
    </div>
  );
}

function ClientWorkspace({
  session,
  businessMode,
  onOpenScheduling,
  onOpenInventory,
  onOpenPos,
  onOpenAccounting,
  onOpenRevenue,
  onOpenExecutive,
}: {
  session: LoginSession;
  businessMode: BusinessMode;
  onOpenScheduling: () => void;
  onOpenInventory: () => void;
  onOpenPos: () => void;
  onOpenAccounting: () => void;
  onOpenRevenue: () => void;
  onOpenExecutive: () => void;
}) {
  const [clients, setClients] = useState<ClientSummary[]>([]);
  const [selected, setSelected] = useState<ClientSummary | null>(null);
  const [query, setQuery] = useState("");
  const [searchHits, setSearchHits] = useState<ClientSearchHit[]>([]);
  const [searchError, setSearchError] = useState("");
  const [loading, setLoading] = useState(false);
  const [hasMore, setHasMore] = useState(true);
  const [showNewClient, setShowNewClient] = useState(false);
  const [listError, setListError] = useState("");
  const [page, setPage] = useState(0);
  const scrollRef = useRef<HTMLDivElement>(null);
  const requestLock = useRef(false);

  const fetchPage = useCallback(
    async (offset: number, replace: boolean) => {
      if (requestLock.current) return;
      requestLock.current = true;
      setLoading(true);
      setListError("");
      try {
        const result = await api.clients(session.session_token, PAGE_SIZE, offset);
        setClients((current) => (replace ? result : [...current, ...result]));
        setHasMore(result.length === PAGE_SIZE);
        setPage(offset / PAGE_SIZE);
      } catch (error) {
        setListError(displayError(error));
      } finally {
        requestLock.current = false;
        setLoading(false);
      }
    },
    [session.session_token],
  );

  useEffect(() => {
    setClients([]);
    setHasMore(true);
    void fetchPage(0, true);
  }, [fetchPage]);

  useEffect(() => {
    let active = true;
    const cleanQuery = sanitizeText(query.trim(), 100);
    if (!cleanQuery) {
      setSearchHits([]);
      setSearchError("");
      return () => {
        active = false;
      };
    }
    const timer = window.setTimeout(() => {
      api
        .search(session.session_token, cleanQuery)
        .then((hits) => {
          if (active) {
            setSearchHits(hits);
            setSearchError("");
          }
        })
        .catch((error: unknown) => {
          if (active) setSearchError(displayError(error));
        });
    }, 140);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [query, session.session_token]);

  const virtualRows = useMemo(
    () => clients.map((client) => ({ id: client.client_id, client })),
    [clients],
  );
  const rowVirtualizer = useVirtualizer({
    count: virtualRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 64,
    overscan: 10,
  });
  const virtualItems = rowVirtualizer.getVirtualItems();
  const lastVirtualIndex = virtualItems.at(-1)?.index ?? 0;

  useEffect(() => {
    if (
      hasMore &&
      !loading &&
      virtualRows.length > 0 &&
      lastVirtualIndex >= virtualRows.length - 30
    ) {
      void fetchPage((page + 1) * PAGE_SIZE, false);
    }
  }, [fetchPage, hasMore, lastVirtualIndex, loading, page, virtualRows.length]);

  async function openHit(hit: ClientSearchHit) {
    try {
      const client = await api.client(session.session_token, hit.client_id);
      if (!client) throw new Error("This client is no longer available.");
      setSelected(client);
      setQuery("");
    } catch (error) {
      setSearchError(displayError(error));
    }
  }

  function onCreated(clientId: string) {
    void api
      .client(session.session_token, clientId)
      .then((client) => {
        if (!client) throw new Error("The new client was created but could not be loaded.");
        setClients((current) => {
          const withoutClient = current.filter(
            (existing) => existing.client_id !== client.client_id,
          );
          const insertAt = withoutClient.findIndex(
            (existing) =>
              client.full_name.localeCompare(existing.full_name, undefined, {
                sensitivity: "base",
              }) < 0,
          );
          if (insertAt < 0) return [...withoutClient, client];
          return [
            ...withoutClient.slice(0, insertAt),
            client,
            ...withoutClient.slice(insertAt),
          ];
        });
        setSelected(client);
      })
      .catch((error: unknown) => setListError(displayError(error)));
  }

  return (
    <div className="workspace-grid">
      <aside className="sidebar">
        <div className="brand-lockup">
          <div className="brand-mark">w</div>
          <div>
            <p className="font-semibold tracking-tight">wabi</p>
            <p className="text-[10px] uppercase tracking-[0.2em] text-slate-400">
              {businessMode} workspace
            </p>
          </div>
        </div>
        <div className="mt-10 space-y-1">
          <p className="sidebar-label">Workspace</p>
          <button className="nav-item nav-item-active">
            <span>◫</span> Clients
          </button>
          <button className="nav-item" onClick={onOpenScheduling} type="button">
            <span>◷</span> Appointments
          </button>
          <button className="nav-item" onClick={onOpenInventory} type="button">
            <span>▤</span> Inventory
          </button>
          <button className="nav-item" onClick={onOpenPos} type="button">
            <span>＄</span> Point of sale
          </button>
          <button className="nav-item" onClick={onOpenAccounting} type="button">
            <span>▧</span> Accounting
          </button>
          <button className="nav-item" onClick={onOpenRevenue} type="button">
            <span>◇</span> Packages & loyalty
          </button>
          <button className="nav-item" onClick={onOpenExecutive} type="button">
            <span>⌁</span> Executive BI
          </button>
        </div>
        <div className="sidebar-bottom">
          <div className="secure-indicator">
            <span className="secure-dot" />
            <span>Encrypted local vault</span>
          </div>
          <p className="mt-4 text-xs text-slate-500">Signed in as {session.username}</p>
        </div>
      </aside>

      <main className="min-w-0">
        <header className="workspace-header">
          <div>
            <p className="eyebrow">RELATIONSHIP MANAGEMENT</p>
            <h1 className="mt-1 text-2xl font-semibold tracking-tight">Clients</h1>
          </div>
          <div className="flex items-center gap-3">
            <span className="hidden text-sm text-slate-500 md:inline">
              Offline · Changes stay on this device
            </span>
            <button className="button-primary" onClick={() => setShowNewClient(true)}>
              <span className="mr-2">＋</span> Add client
            </button>
          </div>
        </header>

        <section className="workspace-content">
          <div className="metric-row">
            <article className="metric-card">
              <p className="metric-label">Visible clients</p>
              <p className="metric-value">{clients.length.toLocaleString()}</p>
              <p className="metric-foot">{hasMore ? "Loading in pages" : "All records loaded"}</p>
            </article>
            <article className="metric-card">
              <p className="metric-label">Active edition</p>
              <p className="metric-value capitalize">{businessMode}</p>
              <p className="metric-foot">Polymorphic client workspace</p>
            </article>
            <article className="metric-card">
              <p className="metric-label">Client intelligence</p>
              <p className="metric-value">RFM</p>
              <p className="metric-foot">Local hourly refresh</p>
            </article>
          </div>

          <div className="panel overflow-hidden">
            <div className="grid-toolbar">
              <div className="relative min-w-0 flex-1">
                <span className="search-icon">⌕</span>
                <input
                  aria-label="Search clients"
                  className="search-input"
                  placeholder="Search a name — typos and Arabic variants supported"
                  value={query}
                  onChange={(event) => setQuery(sanitizeText(event.target.value, 100))}
                />
                {searchHits.length > 0 && query.trim() && (
                  <div className="search-popover">
                    {searchHits.map((hit) => (
                      <button
                        className="search-hit"
                        key={hit.client_id}
                        onClick={() => void openHit(hit)}
                      >
                        <span className="avatar avatar-small">
                          {hit.full_name.slice(0, 1).toUpperCase()}
                        </span>
                        <span className="min-w-0 flex-1 truncate text-left">
                          {hit.full_name}
                        </span>
                        <span className="text-xs tabular-nums text-slate-400">
                          {Math.round(hit.similarity * 100)}%
                        </span>
                      </button>
                    ))}
                  </div>
                )}
                {searchError && <p className="error-banner mt-2">{searchError}</p>}
              </div>
              <span className="hidden text-xs text-slate-500 sm:block">
                {clients.length.toLocaleString()} loaded
              </span>
            </div>

            <div className="client-grid-header">
              <span>Client</span>
              <span>Relationship</span>
              <span>Credit</span>
              <span>Debt</span>
              <span>Churn</span>
            </div>
            <div className="client-grid-scroll" ref={scrollRef}>
              {listError ? (
                <div className="empty-state text-rose-600">{listError}</div>
              ) : clients.length === 0 && !loading ? (
                <div className="empty-state">
                  <div className="empty-icon">◫</div>
                  <h3 className="font-medium">Your client book starts here</h3>
                  <p className="mt-1 text-sm text-slate-500">
                    Add a client to begin building a private, local relationship history.
                  </p>
                </div>
              ) : (
                <div
                  className="relative"
                  style={{ height: `${rowVirtualizer.getTotalSize()}px` }}
                >
                  {virtualItems.map((virtualRow) => {
                    const client = virtualRows[virtualRow.index]?.client;
                    if (!client) return null;
                    return (
                      <button
                        className="client-grid-row"
                        key={client.client_id}
                        onClick={() => setSelected(client)}
                        style={{
                          height: `${virtualRow.size}px`,
                          transform: `translateY(${virtualRow.start}px)`,
                        }}
                      >
                        <span className="flex min-w-0 items-center gap-3">
                          <span className="avatar">
                            {client.full_name.slice(0, 1).toUpperCase()}
                          </span>
                          <span className="min-w-0">
                            <span className="block truncate font-medium">{client.full_name}</span>
                            <span className="block truncate text-xs text-slate-500">
                              {client.client_code}
                            </span>
                          </span>
                        </span>
                        <span>
                          <span
                            className={`segment-pill segment-${client.rfm_segment ?? "none"}`}
                          >
                            {segmentLabel(client.rfm_segment)}
                          </span>
                          <span className="ml-2 hidden text-xs text-slate-500 lg:inline">
                            {client.loyalty_points_balance.toLocaleString()} pts
                          </span>
                        </span>
                        <span className="tabular-nums">
                          {client.credit_limit_minor_units === null
                            ? "Restricted"
                            : formatCurrency(client.credit_limit_minor_units)}
                        </span>
                        <span className="tabular-nums">
                          {client.current_debt_minor_units === null
                            ? "Restricted"
                            : formatCurrency(client.current_debt_minor_units)}
                        </span>
                        <span className="tabular-nums">
                          {client.churn_probability === null
                            ? "—"
                            : `${Math.round(client.churn_probability * 100)}%`}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}
              {loading && <div className="list-loading">Loading local records…</div>}
            </div>
          </div>
        </section>
      </main>

      {selected && (
        <ClientDossier
          businessMode={businessMode}
          client={selected}
          onClose={() => setSelected(null)}
          onUpdated={(client) => {
            setSelected(client);
            setClients((current) =>
              current.map((item) => (item.client_id === client.client_id ? client : item)),
            );
          }}
          session={session}
        />
      )}
      {showNewClient && (
        <AddClientDialog
          onClose={() => setShowNewClient(false)}
          onCreated={onCreated}
          session={session}
        />
      )}
    </div>
  );
}

export default function App() {
  const [session, setSession] = useState<LoginSession | null>(null);
  const [businessMode, setBusinessMode] = useState<BusinessMode>("retail");
  const [toast, setToast] = useState("");
  const [section, setSection] = useState<WorkspaceSection>("clients");
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [privacyBlurred, setPrivacyBlurred] = useState(false);

  useEffect(() => {
    function handleGlobalShortcut(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        if (session) setCommandPaletteOpen((open) => !open);
      }
      if (event.ctrlKey && event.shiftKey && event.key.toLowerCase() === "l") {
        event.preventDefault();
        setCommandPaletteOpen(false);
        setPrivacyBlurred((blurred) => !blurred);
      }
      if (event.key === "Escape" && privacyBlurred) setPrivacyBlurred(false);
    }
    window.addEventListener("keydown", handleGlobalShortcut);
    return () => window.removeEventListener("keydown", handleGlobalShortcut);
  }, [privacyBlurred, session]);

  useEffect(() => {
    if (!session) return;
    let active = true;
    api
      .businessMode(session.session_token)
      .then((mode) => {
        if (active) setBusinessMode(mode);
      })
      .catch((error: unknown) => {
        if (active) setToast(displayError(error));
      });
    const timer = window.setInterval(() => {
      api
        .rfmMessages(session.session_token)
        .then((messages: RfmWorkerMessage[]) => {
          const failure = messages.find((message) => "Failed" in message);
          if (active && failure && "Failed" in failure) setToast(failure.Failed.reason);
        })
        .catch((error: unknown) => {
          if (active) setToast(displayError(error));
        });
    }, 30_000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [session]);

  async function signOut() {
    if (session) {
      try {
        await api.logout(session.session_token);
        setToast("");
      } catch (error) {
        setToast(displayError(error));
      } finally {
        setSession(null);
      }
    }
  }

  if (isWaitingRoomDisplay()) {
    return <WaitingRoomDisplay />;
  }

  if (!session) {
    return (
      <>
        <LoginPanel
          onAuthenticated={(authenticatedSession) => {
            setToast("");
            setSession(authenticatedSession);
          }}
        />
        <ToastMessage message={toast} onDismiss={() => setToast("")} />
      </>
    );
  }

  return (
    <>
      <div aria-hidden={privacyBlurred} className={privacyBlurred ? "privacy-blur-content" : undefined}>
      {section === "clients" ? (
        <ClientWorkspace
          businessMode={businessMode}
          onOpenScheduling={() => setSection("scheduling")}
          onOpenInventory={() => setSection("inventory")}
          onOpenPos={() => setSection("pos")}
          onOpenAccounting={() => setSection("accounting")}
          onOpenRevenue={() => setSection("revenue")}
          onOpenExecutive={() => setSection("executive")}
          session={session}
        />
      ) : section === "scheduling" ? (
        <SchedulingWorkspace
          businessMode={businessMode}
          onBackToClients={() => setSection("clients")}
          session={session}
        />
      ) : section === "inventory" ? (
        <InventoryWorkspace
          businessMode={businessMode}
          onBackToClients={() => setSection("clients")}
          onOpenScheduling={() => setSection("scheduling")}
          session={session}
        />
      ) : section === "pos" ? (
        <PosWorkspace
          businessMode={businessMode}
          onBackToClients={() => setSection("clients")}
          session={session}
        />
      ) : section === "accounting" ? (
        <AccountingWorkspace
          onBackToClients={() => setSection("clients")}
          session={session}
        />
      ) : section === "revenue" ? (
        <RevenueWorkspace
          businessMode={businessMode}
          onBackToClients={() => setSection("clients")}
          session={session}
        />
      ) : (
        <ExecutiveWorkspace
          onBackToClients={() => setSection("clients")}
          session={session}
        />
      )}
      <LanguagePicker className="desktop-language-picker" />
      <MobileWorkspaceNav onNavigate={setSection} onSignOut={() => void signOut()} section={section} />
      <button aria-label="Sign out" className="signout-button" onClick={() => void signOut()} title="Sign out">
        ↗
      </button>
      <ToastMessage message={toast} onDismiss={() => setToast("")} />
      </div>
      {privacyBlurred && (
        <div className="privacy-cover" role="alertdialog" aria-modal="true" aria-label="Privacy screen active">
          <button autoFocus className="privacy-reveal" onClick={() => setPrivacyBlurred(false)} type="button">
            <span aria-hidden="true">◉</span>
            Privacy screen active
            <small>Press Ctrl+Shift+L or Enter to reveal</small>
          </button>
        </div>
      )}
      {commandPaletteOpen && !privacyBlurred && (
        <GlobalCommandPalette
          onClose={() => setCommandPaletteOpen(false)}
          onNavigate={setSection}
        />
      )}
    </>
  );
}
