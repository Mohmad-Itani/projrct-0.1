import { useEffect, useMemo, useState, type FormEvent } from "react";
import { api, sanitizeText } from "../api";
import type {
  BusinessMode,
  ClientEvent,
  ClientProfileInput,
  ClientSummary,
  DentalStatus,
  LoginSession,
  Prescription,
  RfmSegment,
  ShippingAddress,
} from "../types";

type Tab = "overview" | "dental" | "prescriptions" | "notes" | "formulas" | "appointments" | "credit" | "purchases";

const clinicTabs: { id: Tab; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "dental", label: "Dental chart" },
  { id: "prescriptions", label: "Prescriptions" },
  { id: "notes", label: "Clinical notes" },
];
const salonTabs: { id: Tab; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "formulas", label: "Color formulas" },
  { id: "appointments", label: "Appointments" },
];
const storeTabs: { id: Tab; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "credit", label: "Credit ledger" },
  { id: "purchases", label: "Purchase matrix" },
];

function defaultProfile(mode: BusinessMode): ClientProfileInput {
  if (mode === "clinic") {
    return {
      kind: "clinic",
      blood_type: null,
      chronic_diseases: [],
      drug_allergies: [],
      surgical_history: [],
      insurance_policy_details: null,
      clinical_notes: null,
      dental_chart: [],
      prescriptions: [],
    };
  }
  if (mode === "salon") {
    return {
      kind: "salon",
      skin_phototype: 3,
      hair_porosity: "medium",
      chemical_formulas: [],
      preferred_stylist_id: null,
      allergy_patch_test_date: null,
    };
  }
  return {
    kind: "store",
    tax_identification_number: null,
    tier: "retail",
    preferred_payment_terms: "due_on_receipt",
    shipping_addresses: [],
  };
}

function segmentName(segment: RfmSegment | null): string {
  return segment?.replaceAll("_", " ") ?? "Not scored";
}

function formatMoney(minor: number, currency = "USD"): string {
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency,
    maximumFractionDigits: 2,
  }).format(minor / 100);
}

function RfmScore({ client }: { client: ClientSummary }) {
  const churn = client.churn_probability;
  return (
    <div className="dossier-metrics">
      <div>
        <span className="metric-label">Relationship tier</span>
        <strong className="mt-1 block capitalize">{segmentName(client.rfm_segment)}</strong>
      </div>
      <div>
        <span className="metric-label">Loyalty balance</span>
        <strong className="mt-1 block">{client.loyalty_points_balance.toLocaleString()} pts</strong>
      </div>
      <div>
        <span className="metric-label">Churn estimate</span>
        <strong className="mt-1 block">
          {churn === null ? "Not scored" : `${Math.round(churn * 100)}%`}
        </strong>
      </div>
    </div>
  );
}

function ClinicPanel({
  profile,
  setProfile,
  tab,
}: {
  profile: Extract<ClientProfileInput, { kind: "clinic" }>;
  setProfile: (value: ClientProfileInput) => void;
  tab: Tab;
}) {
  const [prescription, setPrescription] = useState<Prescription>({
    medication: "",
    dosage: "",
    frequency: "",
    started_at: new Date().toISOString().slice(0, 10),
    ended_at: null,
  });
  const update = (patch: Partial<typeof profile>) => setProfile({ ...profile, ...patch });

  if (tab === "dental") {
    const upperLeft = [18, 17, 16, 15, 14, 13, 12, 11];
    const upperRight = [21, 22, 23, 24, 25, 26, 27, 28];
    const lowerRight = [48, 47, 46, 45, 44, 43, 42, 41];
    const lowerLeft = [31, 32, 33, 34, 35, 36, 37, 38];
    const statusFor = (number: number): DentalStatus =>
      profile.dental_chart.find((entry) => entry.tooth_number === number)?.status ?? "healthy";
    const cycleStatus: DentalStatus[] = [
      "healthy",
      "monitor",
      "needs_treatment",
      "missing",
      "crown",
      "implant",
    ];
    function toggleTooth(number: number) {
      const current = statusFor(number);
      const next = cycleStatus[(cycleStatus.indexOf(current) + 1) % cycleStatus.length];
      update({
        dental_chart: [
          ...profile.dental_chart.filter((entry) => entry.tooth_number !== number),
          { tooth_number: number, status: next, notes: null },
        ],
      });
    }
    return (
      <section>
        <div className="mb-5">
          <p className="eyebrow">CLINICAL RECORD</p>
          <h3 className="section-title">Dental chart</h3>
          <p className="section-help">Select a tooth to cycle through its chart status.</p>
        </div>
        <div className="dental-chart">
          <div className="tooth-row">
            {[...upperLeft, ...upperRight].map((tooth) => (
              <button
                aria-label={`Tooth ${tooth}, ${statusFor(tooth)}`}
                className={`tooth tooth-${statusFor(tooth)}`}
                key={tooth}
                onClick={() => toggleTooth(tooth)}
                type="button"
              >
                {tooth}
              </button>
            ))}
          </div>
          <div className="tooth-row tooth-row-lower">
            {[...lowerLeft, ...lowerRight].map((tooth) => (
              <button
                aria-label={`Tooth ${tooth}, ${statusFor(tooth)}`}
                className={`tooth tooth-${statusFor(tooth)}`}
                key={tooth}
                onClick={() => toggleTooth(tooth)}
                type="button"
              >
                {tooth}
              </button>
            ))}
          </div>
          <div className="mt-5 flex flex-wrap gap-3 text-xs text-slate-500">
            {cycleStatus.map((status) => (
              <span className="inline-flex items-center gap-1.5 capitalize" key={status}>
                <i className={`legend-dot tooth-${status}`} /> {status.replaceAll("_", " ")}
              </span>
            ))}
          </div>
        </div>
      </section>
    );
  }

  if (tab === "prescriptions") {
    function addPrescription(event: FormEvent) {
      event.preventDefault();
      if (!prescription.medication.trim() || !prescription.dosage.trim()) return;
      update({
        prescriptions: [
          ...profile.prescriptions,
          {
            ...prescription,
            medication: sanitizeText(prescription.medication.trim(), 120),
            dosage: sanitizeText(prescription.dosage.trim(), 80),
            frequency: sanitizeText(prescription.frequency.trim(), 120),
          },
        ],
      });
      setPrescription({
        medication: "",
        dosage: "",
        frequency: "",
        started_at: new Date().toISOString().slice(0, 10),
        ended_at: null,
      });
    }
    return (
      <section>
        <p className="eyebrow">TREATMENT HISTORY</p>
        <h3 className="section-title">Prescriptions</h3>
        <form className="panel-soft my-5 grid gap-3 p-4 sm:grid-cols-2" onSubmit={addPrescription}>
          <input
            aria-label="Medication"
            className="field-input"
            placeholder="Medication"
            value={prescription.medication}
            onChange={(event) =>
              setPrescription({ ...prescription, medication: sanitizeText(event.target.value, 120) })
            }
          />
          <input
            aria-label="Dosage"
            className="field-input"
            placeholder="Dosage"
            value={prescription.dosage}
            onChange={(event) =>
              setPrescription({ ...prescription, dosage: sanitizeText(event.target.value, 80) })
            }
          />
          <input
            aria-label="Frequency"
            className="field-input"
            placeholder="Frequency"
            value={prescription.frequency}
            onChange={(event) =>
              setPrescription({ ...prescription, frequency: sanitizeText(event.target.value, 120) })
            }
          />
          <input
            aria-label="Start date"
            className="field-input"
            type="date"
            value={prescription.started_at}
            onChange={(event) => setPrescription({ ...prescription, started_at: event.target.value })}
          />
          <button className="button-secondary sm:col-span-2" type="submit">
            Add prescription to draft
          </button>
        </form>
        {profile.prescriptions.length ? (
          <div className="divide-y divide-slate-200/70 dark:divide-white/10">
            {profile.prescriptions.map((item, index) => (
              <article className="timeline-row" key={`${item.started_at}-${item.medication}-${index}`}>
                <span className="timeline-dot" />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-baseline justify-between gap-2">
                    <strong>{item.medication}</strong>
                    <span className="text-xs text-slate-500">{item.started_at}</span>
                  </div>
                  <p className="mt-1 text-sm text-slate-500">
                    {item.dosage} · {item.frequency}
                  </p>
                </div>
              </article>
            ))}
          </div>
        ) : (
          <p className="empty-inline">No prescriptions recorded.</p>
        )}
      </section>
    );
  }

  if (tab === "notes") {
    return (
      <section>
        <p className="eyebrow">SENSITIVE HEALTH INFORMATION</p>
        <h3 className="section-title">Clinical profile</h3>
        <div className="mt-5 grid gap-4">
          <label className="field-label">
            Blood type
            <input
              className="field-input max-w-xs"
              maxLength={8}
              value={profile.blood_type ?? ""}
              onChange={(event) => update({ blood_type: sanitizeText(event.target.value, 8) || null })}
            />
          </label>
          <label className="field-label">
            Chronic diseases · one per line
            <textarea
              className="field-input min-h-24"
              value={profile.chronic_diseases.join("\n")}
              onChange={(event) =>
                update({
                  chronic_diseases: event.target.value
                    .split("\n")
                    .map((line) => sanitizeText(line, 200))
                    .filter(Boolean),
                })
              }
            />
          </label>
          <label className="field-label">
            Drug allergies · one per line
            <textarea
              className="field-input min-h-24"
              value={profile.drug_allergies.join("\n")}
              onChange={(event) =>
                update({
                  drug_allergies: event.target.value
                    .split("\n")
                    .map((line) => sanitizeText(line, 200))
                    .filter(Boolean),
                })
              }
            />
          </label>
          <label className="field-label">
            Clinical notes
            <textarea
              className="field-input min-h-40"
              value={profile.clinical_notes ?? ""}
              onChange={(event) =>
                update({ clinical_notes: sanitizeText(event.target.value, 20_000) || null })
              }
            />
          </label>
        </div>
      </section>
    );
  }

  return (
    <section>
      <p className="eyebrow">PATIENT OVERVIEW</p>
      <h3 className="section-title">Clinical snapshot</h3>
      <div className="mt-5 grid gap-3 sm:grid-cols-2">
        <InfoTile label="Blood type" value={profile.blood_type ?? "Not recorded"} />
        <InfoTile label="Known allergies" value={`${profile.drug_allergies.length} recorded`} />
        <InfoTile label="Ongoing conditions" value={`${profile.chronic_diseases.length} recorded`} />
        <InfoTile label="Prescriptions" value={`${profile.prescriptions.length} active/history`} />
      </div>
      {profile.clinical_notes && (
        <div className="panel-soft mt-5 p-4">
          <p className="eyebrow">LATEST NOTE</p>
          <p className="mt-2 whitespace-pre-wrap text-sm leading-6">{profile.clinical_notes}</p>
        </div>
      )}
    </section>
  );
}

function SalonPanel({
  profile,
  setProfile,
  tab,
  events,
}: {
  profile: Extract<ClientProfileInput, { kind: "salon" }>;
  setProfile: (value: ClientProfileInput) => void;
  tab: Tab;
  events: ClientEvent[];
}) {
  const [formulaName, setFormulaName] = useState("");
  const [formulaText, setFormulaText] = useState("");
  const [color, setColor] = useState("#a66f62");
  const [oxidizer, setOxidizer] = useState("20 vol");
  const [minutes, setMinutes] = useState(35);
  const update = (patch: Partial<typeof profile>) => setProfile({ ...profile, ...patch });

  if (tab === "formulas") {
    function addFormula(event: FormEvent) {
      event.preventDefault();
      if (!formulaName.trim() || !formulaText.trim()) return;
      update({
        chemical_formulas: [
          ...profile.chemical_formulas,
          {
            name: sanitizeText(formulaName.trim(), 80),
            formula: sanitizeText(formulaText.trim(), 500),
            color_hex: color,
            oxidizer: sanitizeText(oxidizer, 40),
            processing_minutes: minutes,
          },
        ],
      });
      setFormulaName("");
      setFormulaText("");
    }
    return (
      <section>
        <p className="eyebrow">COLOR LAB</p>
        <h3 className="section-title">Formula library</h3>
        <form className="panel-soft my-5 grid gap-3 p-4 sm:grid-cols-2" onSubmit={addFormula}>
          <input
            aria-label="Formula name"
            className="field-input"
            placeholder="Formula name"
            value={formulaName}
            onChange={(event) => setFormulaName(sanitizeText(event.target.value, 80))}
          />
          <input
            aria-label="Color swatch"
            className="h-11 w-full cursor-pointer rounded-xl border border-slate-200 bg-transparent p-1 dark:border-white/10"
            type="color"
            value={color}
            onChange={(event) => setColor(event.target.value)}
          />
          <input
            aria-label="Mix formula"
            className="field-input"
            placeholder="Color formula"
            value={formulaText}
            onChange={(event) => setFormulaText(sanitizeText(event.target.value, 500))}
          />
          <input
            aria-label="Oxidizer"
            className="field-input"
            placeholder="Oxidizer"
            value={oxidizer}
            onChange={(event) => setOxidizer(sanitizeText(event.target.value, 40))}
          />
          <label className="field-label">
            Processing time · minutes
            <input
              className="field-input"
              max={240}
              min={1}
              type="number"
              value={minutes}
              onChange={(event) => setMinutes(Number(event.target.value))}
            />
          </label>
          <button className="button-secondary self-end" type="submit">
            Add formula
          </button>
        </form>
        {profile.chemical_formulas.length ? (
          <div className="grid gap-3 sm:grid-cols-2">
            {profile.chemical_formulas.map((formula, index) => (
              <article
                className="formula-card"
                key={`${formula.name}-${index}`}
                style={{ borderLeftColor: formula.color_hex }}
              >
                <span className="formula-swatch" style={{ backgroundColor: formula.color_hex }} />
                <div className="min-w-0">
                  <h4 className="truncate font-medium">{formula.name}</h4>
                  <p className="mt-1 truncate text-sm text-slate-500">{formula.formula}</p>
                  <p className="mt-2 text-xs text-slate-400">
                    {formula.oxidizer} · {formula.processing_minutes} min
                  </p>
                </div>
              </article>
            ))}
          </div>
        ) : (
          <p className="empty-inline">No saved formulas.</p>
        )}
      </section>
    );
  }

  if (tab === "appointments") {
    return (
      <section>
        <p className="eyebrow">VISIT HISTORY</p>
        <h3 className="section-title">Appointment timeline</h3>
        <ActivityTimeline events={events.filter((event) => event.event_kind === "visit")} />
      </section>
    );
  }

  return (
    <section>
      <p className="eyebrow">SALON PROFILE</p>
      <h3 className="section-title">Care preferences</h3>
      <div className="mt-5 grid gap-3 sm:grid-cols-2">
        <InfoTile label="Skin phototype" value={`Fitzpatrick ${profile.skin_phototype}`} />
        <InfoTile label="Hair porosity" value={profile.hair_porosity} />
        <InfoTile label="Preferred stylist" value={profile.preferred_stylist_id ?? "Not assigned"} />
        <InfoTile label="Patch test" value={profile.allergy_patch_test_date ?? "Not recorded"} />
      </div>
      <p className="mt-5 text-sm text-slate-500">
        Saved chemical formulas are authenticated-encrypted in the local database.
      </p>
    </section>
  );
}

function StorePanel({
  profile,
  setProfile,
  tab,
  client,
  events,
}: {
  profile: Extract<ClientProfileInput, { kind: "store" }>;
  setProfile: (value: ClientProfileInput) => void;
  tab: Tab;
  client: ClientSummary;
  events: ClientEvent[];
}) {
  const [address, setAddress] = useState<ShippingAddress>({
    label: "",
    recipient: "",
    address_line_1: "",
    address_line_2: null,
    city: "",
    region: null,
    postal_code: "",
    country_code: "US",
  });
  if (tab === "credit") {
    return (
      <section>
        <p className="eyebrow">ACCOUNTING</p>
        <h3 className="section-title">Credit ledger</h3>
        <div className="mt-5 grid gap-3 sm:grid-cols-2">
          <InfoTile
            label="Credit limit"
            value={
              client.credit_limit_minor_units === null
                ? "Restricted"
                : formatMoney(client.credit_limit_minor_units)
            }
          />
          <InfoTile
            label="Current debt"
            value={
              client.current_debt_minor_units === null
                ? "Restricted"
                : formatMoney(client.current_debt_minor_units)
            }
          />
          <InfoTile
            label="Available credit"
            value={
              client.credit_limit_minor_units === null || client.current_debt_minor_units === null
                ? "Restricted"
                : formatMoney(
                    Math.max(0, client.credit_limit_minor_units - client.current_debt_minor_units),
                  )
            }
          />
          <InfoTile label="Terms" value={profile.preferred_payment_terms.replaceAll("_", " ")} />
        </div>
        <ActivityTimeline events={events.filter((event) => event.event_kind === "invoice")} />
      </section>
    );
  }
  if (tab === "purchases") {
    const monthly = new Map<string, number>();
    for (const event of events) {
      if (event.event_kind !== "invoice" || event.status !== "completed") continue;
      const month = new Date(event.occurred_at_unix_seconds * 1000).toLocaleDateString(undefined, {
        year: "numeric",
        month: "short",
      });
      monthly.set(month, (monthly.get(month) ?? 0) + event.net_amount_minor_units);
    }
    const purchases = [...monthly.entries()].slice(0, 8).reverse();
    const max = Math.max(1, ...purchases.map(([, total]) => total));
    return (
      <section>
        <p className="eyebrow">PURCHASE PATTERN</p>
        <h3 className="section-title">Invoice matrix</h3>
        {purchases.length ? (
          <div className="mt-6 space-y-4">
            {purchases.map(([month, total]) => (
              <div className="purchase-row" key={month}>
                <span className="w-16 shrink-0 text-xs text-slate-500">{month}</span>
                <div className="purchase-track">
                  <div className="purchase-bar" style={{ width: `${(total / max) * 100}%` }} />
                </div>
                <span className="w-24 shrink-0 text-right text-xs tabular-nums">
                  {formatMoney(total)}
                </span>
              </div>
            ))}
          </div>
        ) : (
          <p className="empty-inline">No completed invoices to chart.</p>
        )}
      </section>
    );
  }

  function addAddress(event: FormEvent) {
    event.preventDefault();
    setProfile({
      ...profile,
      shipping_addresses: [
        ...profile.shipping_addresses,
        {
          ...address,
          label: sanitizeText(address.label.trim(), 80),
          recipient: sanitizeText(address.recipient.trim(), 120),
          address_line_1: sanitizeText(address.address_line_1.trim(), 200),
          city: sanitizeText(address.city.trim(), 100),
          postal_code: sanitizeText(address.postal_code.trim(), 32),
          country_code: address.country_code.toUpperCase().slice(0, 2),
        },
      ],
    });
    setAddress({ ...address, label: "", recipient: "", address_line_1: "", city: "", postal_code: "" });
  }
  return (
    <section>
      <p className="eyebrow">CUSTOMER PROFILE</p>
      <h3 className="section-title">Commercial preferences</h3>
      <div className="mt-5 grid gap-4 sm:grid-cols-2">
        <label className="field-label">
          Customer tier
          <select
            className="field-input"
            value={profile.tier}
            onChange={(event) =>
              setProfile({ ...profile, tier: event.target.value as typeof profile.tier })
            }
          >
            <option value="retail">Retail</option>
            <option value="wholesale">Wholesale</option>
          </select>
        </label>
        <label className="field-label">
          Payment terms
          <select
            className="field-input"
            value={profile.preferred_payment_terms}
            onChange={(event) =>
              setProfile({
                ...profile,
                preferred_payment_terms: event.target.value as typeof profile.preferred_payment_terms,
              })
            }
          >
            <option value="due_on_receipt">Due on receipt</option>
            <option value="net15">Net 15</option>
            <option value="net30">Net 30</option>
            <option value="net60">Net 60</option>
          </select>
        </label>
        <label className="field-label sm:col-span-2">
          Tax identification number
          <input
            className="field-input max-w-lg"
            value={profile.tax_identification_number ?? ""}
            onChange={(event) =>
              setProfile({
                ...profile,
                tax_identification_number: sanitizeText(event.target.value, 64) || null,
              })
            }
          />
        </label>
      </div>
      <form className="panel-soft mt-6 grid gap-3 p-4 sm:grid-cols-2" onSubmit={addAddress}>
        <p className="eyebrow sm:col-span-2">ADD SHIPPING ADDRESS</p>
        {([
          ["label", "Label"],
          ["recipient", "Recipient"],
          ["address_line_1", "Address"],
          ["city", "City"],
          ["postal_code", "Postal code"],
          ["country_code", "Country code"],
        ] as const).map(([field, label]) => (
          <label className="field-label" key={field}>
            {label}
            <input
              className="field-input"
              required
              value={address[field] ?? ""}
              onChange={(event) =>
                setAddress({ ...address, [field]: sanitizeText(event.target.value, 200) })
              }
            />
          </label>
        ))}
        <button className="button-secondary sm:col-span-2" type="submit">
          Add address to draft
        </button>
      </form>
      {profile.shipping_addresses.map((item, index) => (
        <div className="mt-3 rounded-xl border border-slate-200/70 p-3 text-sm dark:border-white/10" key={`${item.label}-${index}`}>
          <strong>{item.label}</strong>
          <p className="mt-1 text-slate-500">
            {item.recipient} · {item.address_line_1}, {item.city} {item.postal_code} {item.country_code}
          </p>
        </div>
      ))}
    </section>
  );
}

function InfoTile({ label, value }: { label: string; value: string }) {
  return (
    <div className="panel-soft p-4">
      <p className="metric-label">{label}</p>
      <p className="mt-2 break-words font-medium capitalize">{value}</p>
    </div>
  );
}

function ActivityTimeline({ events }: { events: ClientEvent[] }) {
  if (!events.length) return <p className="empty-inline mt-6">No activity recorded.</p>;
  return (
    <div className="mt-6 divide-y divide-slate-200/70 dark:divide-white/10">
      {events.map((event) => (
        <article className="timeline-row" key={event.transaction_id}>
          <span className={`timeline-dot ${event.status !== "completed" ? "timeline-dot-muted" : ""}`} />
          <div className="flex min-w-0 flex-1 flex-wrap items-center justify-between gap-2">
            <div>
              <strong className="capitalize">{event.event_kind}</strong>
              <p className="mt-1 text-xs capitalize text-slate-500">{event.status}</p>
            </div>
            <div className="text-right">
              <strong className="tabular-nums">
                {formatMoney(event.net_amount_minor_units, event.currency_code)}
              </strong>
              <p className="mt-1 text-xs text-slate-500">
                {new Date(event.occurred_at_unix_seconds * 1000).toLocaleDateString()}
              </p>
            </div>
          </div>
        </article>
      ))}
    </div>
  );
}

export default function ClientDossier({
  businessMode,
  client,
  session,
  onClose,
  onUpdated,
}: {
  businessMode: BusinessMode;
  client: ClientSummary;
  session: LoginSession;
  onClose: () => void;
  onUpdated: (client: ClientSummary) => void;
}) {
  const [profile, setProfile] = useState<ClientProfileInput | null>(null);
  const [events, setEvents] = useState<ClientEvent[]>([]);
  const [activityError, setActivityError] = useState("");
  const [activeTab, setActiveTab] = useState<Tab>("overview");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const activeMode = profile?.kind ?? businessMode;
  const tabs = activeMode === "clinic" ? clinicTabs : activeMode === "salon" ? salonTabs : storeTabs;

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    setProfile(null);
    setEvents([]);
    setActivityError("");
    setActiveTab("overview");
    setSaved(false);
    api
      .profile(session.session_token, client.client_id)
      .then((result) => {
        if (active) setProfile(result);
      })
      .catch((reason: unknown) => {
        if (active) setError(reason instanceof Error ? reason.message : String(reason));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    api
      .activities(session.session_token, client.client_id)
      .then((result) => {
        if (active) setEvents(result);
      })
      .catch((reason: unknown) => {
        if (active) setActivityError(reason instanceof Error ? reason.message : String(reason));
      });
    return () => {
      active = false;
    };
  }, [client.client_id, session.session_token]);

  const profileSummary = useMemo(() => {
    if (!profile) return "No domain profile";
    return profile.kind === "clinic"
      ? "Patient dossier"
      : profile.kind === "salon"
        ? "Salon client"
        : "Retail customer";
  }, [profile]);

  async function saveProfile() {
    if (!profile) return;
    setSaving(true);
    setSaved(false);
    setError("");
    try {
      await api.saveProfile(session.session_token, client.client_id, profile);
      setSaved(true);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  }

  async function saveActivity(
    event_kind: "visit" | "invoice",
    net_amount_minor_units = 0,
  ) {
    try {
      await api.recordActivity(session.session_token, client.client_id, {
        event_kind,
        occurred_at_unix_seconds: Math.floor(Date.now() / 1000),
        status: "completed",
        net_amount_minor_units,
        currency_code: "USD",
      });
      setEvents(await api.activities(session.session_token, client.client_id));
      setSaved(true);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }

  const currentProfile = profile;
  return (
    <div className="fixed inset-0 z-30 flex justify-end bg-slate-950/25 backdrop-blur-[2px]">
      <button
        aria-label="Close dossier"
        className="absolute inset-0 cursor-default"
        onClick={onClose}
      />
      <aside className="dossier-drawer relative z-10 flex h-full w-full max-w-3xl flex-col shadow-panel">
        <header className="dossier-header">
          <div className="flex min-w-0 items-center gap-4">
            <span className="avatar avatar-large">{client.full_name.slice(0, 1).toUpperCase()}</span>
            <div className="min-w-0">
              <p className="eyebrow">{profileSummary}</p>
              <h2 className="truncate text-xl font-semibold">{client.full_name}</h2>
              <p className="text-xs text-slate-500">{client.client_code}</p>
            </div>
          </div>
          <div className="flex items-center gap-2">
            {profile && (
              <button className="button-primary button-compact" disabled={saving} onClick={() => void saveProfile()}>
                {saving ? "Saving…" : "Save changes"}
              </button>
            )}
            <button className="icon-button" onClick={onClose} aria-label="Close dossier">
              ×
            </button>
          </div>
        </header>
        <div className="border-b border-slate-200/70 px-6 dark:border-white/10 sm:px-8">
          <RfmScore client={client} />
        </div>
        <nav className="dossier-tabs" aria-label="Client dossier sections">
          {tabs.map((tab) => (
            <button
              aria-current={activeTab === tab.id ? "page" : undefined}
              className={`dossier-tab ${activeTab === tab.id ? "dossier-tab-active" : ""}`}
              key={tab.id}
              onClick={() => setActiveTab(tab.id)}
            >
              {tab.label}
            </button>
          ))}
        </nav>
        <div className="dossier-content">
          {activityError && (
            <p className="error-banner mb-4" role="alert">
              Activity history is unavailable: {activityError}
            </p>
          )}
          {loading ? (
            <div className="empty-inline">Loading protected profile…</div>
          ) : !currentProfile && error ? (
            <section className="empty-profile">
              <div className="empty-icon">!</div>
              <h3 className="font-medium">Profile unavailable</h3>
              <p className="mt-2 max-w-sm text-sm leading-6 text-slate-500">
                The current session cannot read this profile or the protected record is unavailable.
              </p>
            </section>
          ) : !currentProfile ? (
            <section className="empty-profile">
              <div className="empty-icon">✳</div>
              <h3 className="font-medium">Create a {businessMode} profile</h3>
              <p className="mt-2 max-w-sm text-sm leading-6 text-slate-500">
                Domain-specific fields are encrypted before they enter the local database.
              </p>
              <button
                className="button-primary mt-5"
                onClick={() => {
                  setProfile(defaultProfile(businessMode));
                  setError("");
                }}
              >
                Create profile
              </button>
            </section>
          ) : currentProfile.kind === "clinic" ? (
            <ClinicPanel profile={currentProfile} setProfile={setProfile} tab={activeTab} />
          ) : currentProfile.kind === "salon" ? (
            <SalonPanel
              events={events}
              profile={currentProfile}
              setProfile={setProfile}
              tab={activeTab}
            />
          ) : (
            <StorePanel
              client={client}
              events={events}
              profile={currentProfile}
              setProfile={setProfile}
              tab={activeTab}
            />
          )}
          {error && <p className="error-banner mt-5" role="alert">{error}</p>}
          {saved && <p className="success-banner mt-5">Changes saved locally.</p>}
          {profile && (
            <div className="mt-6 border-t border-slate-200/70 pt-5 dark:border-white/10">
              <button
                className="button-secondary"
                onClick={() =>
                  void saveActivity(
                    activeMode === "salon" || activeMode === "clinic" ? "visit" : "invoice",
                  )
                }
              >
                Record {activeMode === "salon" || activeMode === "clinic" ? "visit" : "invoice"}
              </button>
            </div>
          )}
        </div>
      </aside>
    </div>
  );
}
