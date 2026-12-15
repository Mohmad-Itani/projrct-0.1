import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from "react";
import { emit, emitTo, listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { api } from "../api";
import type {
  AppointmentStatus,
  AppointmentSummary,
  LoginSession,
  QueueStage,
  QueueTicket,
  QueueWaitEstimate,
  ResourceSummary,
  ServiceBlueprintSummary,
  SlotRecommendation,
} from "../types";

type CalendarView = "day" | "week" | "split-staff" | "room-matrix";

const DAY_START_HOUR = 8;
const HOURS_VISIBLE = 12;
const TIMELINE_WIDTH = 1440;
const ROW_HEIGHT = 72;
const SLOT_MS = 5 * 60_000;

function utcDayStart(value: string): number {
  const [year, month, day] = value.split("-").map(Number);
  return Date.UTC(year, month - 1, day);
}

function formatTime(epochMs: number): string {
  return new Intl.DateTimeFormat(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    timeZone: "UTC",
  }).format(epochMs);
}

function formatDuration(milliseconds: number): string {
  const minutes = Math.max(0, Math.round(milliseconds / 60_000));
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder ? `${hours}h ${remainder}m` : `${hours}h`;
}

function formatMoney(minorUnits: number, currency: string): string {
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency,
    maximumFractionDigits: 2,
  }).format(minorUnits / 100);
}

function appointmentNextStatus(status: AppointmentStatus): AppointmentStatus | null {
  const transitions: Partial<Record<AppointmentStatus, AppointmentStatus>> = {
    booked: "confirmed",
    confirmed: "arrived",
    arrived: "in_progress",
    in_progress: "completed_pending_payment",
    completed_pending_payment: "settled",
  };
  return transitions[status] ?? null;
}

function resourceCategory(type: ResourceSummary["resource_type"]): "staff" | "room" | "equipment" {
  if (["doctor", "stylist", "technician"].includes(type)) return "staff";
  if (["consultation_room", "surgery_room", "salon_chair"].includes(type)) return "room";
  return "equipment";
}

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "The scheduling request could not be completed.";
}

function currentDateValue(): string {
  return new Date().toISOString().slice(0, 10);
}

function timeFromEpoch(epochMs: number): string {
  return new Date(epochMs).toISOString().slice(11, 16);
}

function toUtcEpoch(date: string, time: string): number {
  const [year, month, day] = date.split("-").map(Number);
  const [hour, minute] = time.split(":").map(Number);
  return Date.UTC(year, month - 1, day, hour, minute);
}

function AppointmentBookingDialog({
  session,
  date,
  services,
  onClose,
  onBooked,
}: {
  session: LoginSession;
  date: string;
  services: ServiceBlueprintSummary[];
  onClose: () => void;
  onBooked: (appointment: AppointmentSummary, highRisk: boolean) => void;
}) {
  const [clientUuid, setClientUuid] = useState("");
  const [serviceUuid, setServiceUuid] = useState(services[0]?.service_uuid ?? "");
  const [startTime, setStartTime] = useState("09:00");
  const [slots, setSlots] = useState<SlotRecommendation[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const selectedService = services.find((service) => service.service_uuid === serviceUuid);

  async function findSlots() {
    if (!serviceUuid) return;
    setBusy(true);
    setError("");
    try {
      const start = utcDayStart(date) + DAY_START_HOUR * 3_600_000;
      const end = start + HOURS_VISIBLE * 3_600_000;
      setSlots(await api.optimalSlots(session.session_token, serviceUuid, start, end));
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  async function submit() {
    if (!clientUuid.trim() || !serviceUuid) {
      setError("Enter a client UUID and choose a service.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const booked = await api.bookAppointment(session.session_token, {
        client_uuid: clientUuid.trim(),
        service_uuid: serviceUuid,
        requested_start_epoch_ms: toUtcEpoch(date, startTime),
        creator_user_uuid: session.user_id,
        deposit_paid_minor_units: 0,
        deposit_required_minor_units: 0,
      });
      onBooked(booked.appointment, booked.high_no_show_risk);
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-slate-950/55 p-4 backdrop-blur-sm">
      <section className="panel w-full max-w-2xl p-6">
        <div className="mb-5 flex items-start justify-between">
          <div>
            <p className="eyebrow">COMPOUND BOOKING</p>
            <h2 className="mt-1 text-xl font-semibold">Schedule a service</h2>
          </div>
          <button className="icon-button" onClick={onClose} type="button" aria-label="Close">
            ×
          </button>
        </div>
        {services.length === 0 ? (
          <p className="text-sm text-slate-500">
            No active service blueprints are configured yet.
          </p>
        ) : (
          <>
            <label className="field-label">
              Client UUID
              <input
                autoComplete="off"
                className="field-input font-mono text-xs"
                maxLength={36}
                value={clientUuid}
                onChange={(event) => setClientUuid(event.target.value.trim())}
                placeholder="Client record UUID"
              />
            </label>
            <div className="mt-4 grid gap-4 sm:grid-cols-3">
              <label className="field-label sm:col-span-2">
                Service
                <select
                  className="field-input"
                  value={serviceUuid}
                  onChange={(event) => {
                    setServiceUuid(event.target.value);
                    setSlots([]);
                  }}
                >
                  {services.map((service) => (
                    <option key={service.service_uuid} value={service.service_uuid}>
                      {service.name} · {formatMoney(service.base_price_minor_units, service.currency_code)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="field-label">
                UTC start
                <input
                  className="field-input"
                  type="time"
                  value={startTime}
                  onChange={(event) => setStartTime(event.target.value)}
                />
              </label>
            </div>
            {selectedService && (
              <p className="mt-3 text-xs text-slate-500">
                {selectedService.dag.stages.length} linked stages · all resource hours are interpreted in UTC.
              </p>
            )}
            <div className="mt-5 flex flex-wrap items-center gap-2">
              <button
                className="button-secondary"
                disabled={busy || !serviceUuid}
                onClick={() => void findSlots()}
                type="button"
              >
                {busy ? "Finding slots…" : "Find optimal slots"}
              </button>
              {slots.map((slot) => (
                <button
                  className="optimal-slot-chip"
                  key={slot.start_epoch_ms}
                  onClick={() => setStartTime(timeFromEpoch(slot.start_epoch_ms))}
                  type="button"
                  title={`Cost ${slot.penalty_cost.toFixed(2)} · ${slot.assigned_resource_ids.length} resources`}
                >
                  ✦ {formatTime(slot.start_epoch_ms)}
                </button>
              ))}
            </div>
          </>
        )}
        {error && <p className="error-banner mt-4">{error}</p>}
        <div className="mt-6 flex justify-end gap-3">
          <button className="button-secondary" onClick={onClose} type="button">
            Cancel
          </button>
          <button
            className="button-primary"
            disabled={busy || services.length === 0}
            onClick={() => void submit()}
            type="button"
          >
            Book appointment
          </button>
        </div>
      </section>
    </div>
  );
}

function AppointmentBoard({
  appointments,
  resources,
  dateStart,
  view,
  onMove,
}: {
  appointments: AppointmentSummary[];
  resources: ResourceSummary[];
  dateStart: number;
  view: CalendarView;
  onMove: (appointmentUuid: string, startEpochMs: number) => void;
}) {
  const [draggingId, setDraggingId] = useState("");
  const scrollRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const filteredResources = useMemo(() => {
    if (view === "split-staff") {
      return resources.filter((resource) => resourceCategory(resource.resource_type) === "staff");
    }
    if (view === "room-matrix") {
      return resources.filter((resource) => resourceCategory(resource.resource_type) === "room");
    }
    return resources;
  }, [resources, view]);
  const resourceRows = filteredResources.length
    ? filteredResources
    : [{ resource_uuid: "__unassigned", name: "Unassigned", resource_type: "technician" as const }];
  const visibleStart = dateStart + DAY_START_HOUR * 3_600_000;
  const visibleEnd = visibleStart + HOURS_VISIBLE * 3_600_000;
  const boardHeight = Math.max(ROW_HEIGHT, resourceRows.length * ROW_HEIGHT);

  const visibleAppointments = appointments.filter(
    (appointment) =>
      appointment.start_epoch_ms < visibleEnd && appointment.end_epoch_ms > visibleStart,
  );
  const connectors = visibleAppointments.flatMap((appointment) => {
    const segments = [...appointment.segments].sort(
      (left, right) => left.stage_index - right.stage_index,
    );
    return segments.slice(0, -1).map((segment, index) => {
      const next = segments[index + 1];
      const leftResource =
        segment.assigned_staff_uuid ??
        segment.assigned_room_uuid ??
        segment.assigned_equipment_uuid;
      const rightResource =
        next.assigned_staff_uuid ?? next.assigned_room_uuid ?? next.assigned_equipment_uuid;
      const leftRow = resourceRows.findIndex((resource) => resource.resource_uuid === leftResource);
      const rightRow = resourceRows.findIndex((resource) => resource.resource_uuid === rightResource);
      if (leftRow < 0 || rightRow < 0) return null;
      const x1 =
        ((segment.end_epoch_ms - visibleStart) / (HOURS_VISIBLE * 3_600_000)) * TIMELINE_WIDTH;
      const x2 =
        ((next.start_epoch_ms - visibleStart) / (HOURS_VISIBLE * 3_600_000)) * TIMELINE_WIDTH;
      const y1 = leftRow * ROW_HEIGHT + ROW_HEIGHT / 2;
      const y2 = rightRow * ROW_HEIGHT + ROW_HEIGHT / 2;
      return (
        <path
          d={`M ${x1} ${y1} C ${x1 + 28} ${y1}, ${x2 - 28} ${y2}, ${x2} ${y2}`}
          fill="none"
          key={`${appointment.appointment_uuid}-${segment.segment_uuid}`}
          stroke="rgba(45, 154, 117, .68)"
          strokeDasharray="4 4"
          strokeWidth="2"
        />
      );
    });
  });

  function dropOnTimeline(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    const appointmentUuid = event.dataTransfer.getData("text/wabi-appointment");
    if (!appointmentUuid || !gridRef.current) return;
    const bounds = gridRef.current.getBoundingClientRect();
    const position = Math.max(0, Math.min(TIMELINE_WIDTH, event.clientX - bounds.left));
    const minutes = Math.round((position / TIMELINE_WIDTH) * HOURS_VISIBLE * 60 / 5) * 5;
    const start = visibleStart + minutes * 60_000;
    setDraggingId("");
    onMove(appointmentUuid, start);
  }

  return (
    <div className="schedule-timeline-scroll" ref={scrollRef}>
      <div className="schedule-timeline" style={{ width: `${TIMELINE_WIDTH + 210}px` }}>
        <div className="schedule-time-header">
          <div className="schedule-resource-label">RESOURCE / UTC</div>
          <div className="schedule-time-ruler" style={{ width: `${TIMELINE_WIDTH}px` }}>
            {Array.from({ length: HOURS_VISIBLE + 1 }, (_, index) => (
              <span
                key={index}
                style={{ left: `${(index / HOURS_VISIBLE) * TIMELINE_WIDTH}px` }}
              >
                {String(DAY_START_HOUR + index).padStart(2, "0")}:00
              </span>
            ))}
          </div>
        </div>
        <div className="schedule-body">
          <div className="schedule-resource-column">
            {resourceRows.map((resource) => (
              <div className="schedule-resource-row" key={resource.resource_uuid}>
                <span>{resource.name}</span>
                <small>{resource.resource_type.replaceAll("_", " ")}</small>
              </div>
            ))}
          </div>
          <div
            className="schedule-grid"
            ref={gridRef}
            onDragOver={(event) => event.preventDefault()}
            onDrop={dropOnTimeline}
            style={{ height: `${boardHeight}px`, width: `${TIMELINE_WIDTH}px` }}
          >
            <div className="schedule-hour-lines" aria-hidden="true">
              {Array.from({ length: HOURS_VISIBLE + 1 }, (_, index) => (
                <span
                  key={index}
                  style={{ left: `${(index / HOURS_VISIBLE) * TIMELINE_WIDTH}px` }}
                />
              ))}
            </div>
            <svg
              aria-hidden="true"
              className="schedule-connectors"
              height={boardHeight}
              width={TIMELINE_WIDTH}
            >
              {connectors}
            </svg>
            {visibleAppointments.flatMap((appointment) =>
              appointment.segments.map((segment) => {
                const resourceId =
                  view === "split-staff"
                    ? segment.assigned_staff_uuid
                    : view === "room-matrix"
                      ? segment.assigned_room_uuid
                      : segment.assigned_staff_uuid ??
                        segment.assigned_room_uuid ??
                        segment.assigned_equipment_uuid;
                const row = resourceRows.findIndex(
                  (resource) => resource.resource_uuid === resourceId,
                );
                if (row < 0) return null;
                const left =
                  ((segment.start_epoch_ms - visibleStart) /
                    (HOURS_VISIBLE * 3_600_000)) *
                  TIMELINE_WIDTH;
                const width = Math.max(
                  26,
                  ((segment.end_epoch_ms - segment.start_epoch_ms) /
                    (HOURS_VISIBLE * 3_600_000)) *
                    TIMELINE_WIDTH,
                );
                const draggable = appointment.status_state_machine === "booked";
                return (
                  <button
                    className={`appointment-segment ${draggingId === appointment.appointment_uuid ? "appointment-segment-dragging" : ""}`}
                    draggable={draggable}
                    key={segment.segment_uuid}
                    onDragEnd={() => setDraggingId("")}
                    onDragStart={(event) => {
                      setDraggingId(appointment.appointment_uuid);
                      event.dataTransfer.setData(
                        "text/wabi-appointment",
                        appointment.appointment_uuid,
                      );
                      event.dataTransfer.effectAllowed = "move";
                    }}
                    style={{
                      left: `${left}px`,
                      top: `${row * ROW_HEIGHT + 10}px`,
                      width: `${width}px`,
                      transform: "translateZ(0)",
                    }}
                    title={`${segment.stage_id} · ${formatTime(segment.start_epoch_ms)}–${formatTime(segment.end_epoch_ms)} · ${appointment.status_state_machine}`}
                    type="button"
                  >
                    <span>{segment.stage_id}</span>
                    <small>{formatTime(segment.start_epoch_ms)}</small>
                  </button>
                );
              }),
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

function WaitingRoomDisplay() {
  const [sessionToken, setSessionToken] = useState("");
  const [queue, setQueue] = useState<QueueTicket[]>([]);
  const [waits, setWaits] = useState<QueueWaitEstimate[]>([]);
  const [error, setError] = useState("");
  const announced = useRef(new Set<number>());

  useEffect(() => {
    let unlistenAuth: (() => void) | undefined;
    let cancelled = false;
    async function handshake() {
      unlistenAuth = await listen<string>("wabi:waiting-room-auth", (event) => {
        if (!cancelled) setSessionToken(event.payload);
      });
      await emit("wabi:waiting-room-ready");
    }
    void handshake().catch((reason: unknown) => setError(errorText(reason)));
    return () => {
      cancelled = true;
      unlistenAuth?.();
    };
  }, []);

  const refresh = useCallback(async () => {
    if (!sessionToken) return;
    try {
      const [nextQueue, nextWaits] = await Promise.all([
        api.queue(sessionToken),
        api.queueWaits(sessionToken, 3, 2, 2),
      ]);
      for (const ticket of nextQueue) {
        if (ticket.current_stage === "called" && !announced.current.has(ticket.ticket_number)) {
          announced.current.add(ticket.ticket_number);
          if ("speechSynthesis" in window) {
            const utterance = new SpeechSynthesisUtterance(
              `Ticket number ${ticket.ticket_number}, please come to reception.`,
            );
            utterance.rate = 0.9;
            window.speechSynthesis.speak(utterance);
          }
        }
      }
      setQueue(nextQueue);
      setWaits(nextWaits);
      setError("");
    } catch (reason) {
      setError(errorText(reason));
    }
  }, [sessionToken]);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 10_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const waitByTicket = new Map(waits.map((wait) => [wait.ticket_number, wait.estimated_wait_ms]));

  return (
    <main className="waiting-room-screen">
      <header className="waiting-room-header">
        <div className="brand-lockup">
          <div className="brand-mark">w</div>
          <div>
            <p className="text-xl font-semibold">wabi</p>
            <p className="eyebrow">WAITING ROOM</p>
          </div>
        </div>
        <span className="waiting-room-live"><span className="secure-dot" /> LIVE QUEUE</span>
      </header>
      <section className="waiting-room-content">
        <div>
          <p className="eyebrow">NOW SERVING</p>
          <h1 className="waiting-room-title">
            {queue.find((ticket) => ticket.current_stage === "called")
              ? `Ticket ${queue.find((ticket) => ticket.current_stage === "called")?.ticket_number}`
              : "Please wait"}
          </h1>
          <p className="mt-3 text-slate-500">Your private ticket number will be called here.</p>
        </div>
        <div className="waiting-room-grid">
          {queue.map((ticket) => (
            <article
              className={`waiting-ticket ${ticket.current_stage === "called" ? "waiting-ticket-called" : ""}`}
              key={ticket.ticket_number}
            >
              <span>Ticket</span>
              <strong>{ticket.ticket_number.toString().padStart(3, "0")}</strong>
              <small>
                {ticket.current_stage === "called"
                  ? "Please come to reception"
                  : `~${formatDuration(waitByTicket.get(ticket.ticket_number) ?? 0)}`}
              </small>
            </article>
          ))}
        </div>
        {error && <p className="error-banner">{error}</p>}
      </section>
      <footer className="waiting-room-footer">
        <span>Wabi local service queue</span>
        <span>{new Intl.DateTimeFormat(undefined, { timeStyle: "short" }).format(new Date())}</span>
      </footer>
    </main>
  );
}

export function isWaitingRoomDisplay(): boolean {
  return new URLSearchParams(window.location.search).get("display") === "waiting-room";
}

export { WaitingRoomDisplay };

export default function SchedulingWorkspace({
  session,
  businessMode,
  onBackToClients,
}: {
  session: LoginSession;
  businessMode: string;
  onBackToClients: () => void;
}) {
  const [view, setView] = useState<CalendarView>("day");
  const [selectedDate, setSelectedDate] = useState(currentDateValue);
  const [appointments, setAppointments] = useState<AppointmentSummary[]>([]);
  const [resources, setResources] = useState<ResourceSummary[]>([]);
  const [services, setServices] = useState<ServiceBlueprintSummary[]>([]);
  const [queue, setQueue] = useState<QueueTicket[]>([]);
  const [waits, setWaits] = useState<QueueWaitEstimate[]>([]);
  const [showBooking, setShowBooking] = useState(false);
  const [clientUuid, setClientUuid] = useState("");
  const [queueDuration, setQueueDuration] = useState(30);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [nowServingResource, setNowServingResource] = useState("");
  const [activeAppointment, setActiveAppointment] = useState<AppointmentSummary | null>(null);

  const visibleStart = useMemo(() => utcDayStart(selectedDate), [selectedDate]);
  const visibleEnd = visibleStart + (view === "week" ? 7 : 1) * 86_400_000;

  const refresh = useCallback(async () => {
    setError("");
    try {
      const [nextAppointments, nextResources, nextServices, nextQueue, nextWaits] =
        await Promise.all([
          api.appointments(session.session_token, visibleStart, visibleEnd),
          api.resources(session.session_token),
          api.services(session.session_token),
          api.queue(session.session_token),
          api.queueWaits(session.session_token, 3, 2, 2),
        ]);
      setAppointments(nextAppointments);
      setResources(nextResources);
      setServices(nextServices);
      setQueue(nextQueue);
      setWaits(nextWaits);
    } catch (reason) {
      setError(errorText(reason));
    }
  }, [session.session_token, visibleEnd, visibleStart]);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 30_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  async function moveAppointment(appointmentUuid: string, requestedStart: number) {
    setBusy(true);
    setNotice("");
    try {
      await api.rescheduleAppointment(
        session.session_token,
        appointmentUuid,
        Math.round(requestedStart / SLOT_MS) * SLOT_MS,
      );
      setNotice("Appointment moved. A newly signed receipt was recorded.");
      await refresh();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  async function advanceAppointment(appointment: AppointmentSummary) {
    const next = appointmentNextStatus(appointment.status_state_machine);
    if (!next) return;
    const service = services.find((item) => item.service_uuid === appointment.service_uuid);
    const payment =
      next === "settled"
        ? Math.max(
            0,
            (service?.base_price_minor_units ?? 0) -
              appointment.deposit_paid_minor_units,
          )
        : 0;
    setBusy(true);
    setError("");
    try {
      await api.transitionAppointment(
        session.session_token,
        appointment.appointment_uuid,
        next,
        payment,
      );
      setActiveAppointment(null);
      await refresh();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  async function enqueueWalkin() {
    setBusy(true);
    setError("");
    try {
      const ticket = await api.enqueueWalkin(
        session.session_token,
        clientUuid.trim(),
        queueDuration * 60_000,
      );
      setClientUuid("");
      setNotice(`Walk-in ticket ${ticket.toString().padStart(3, "0")} added.`);
      await refresh();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  async function advanceQueue(ticket: QueueTicket) {
    const next: Partial<Record<QueueStage, QueueStage>> = {
      waiting: "called",
      called: "in_service",
      in_service: "completed",
    };
    const nextStage = next[ticket.current_stage];
    if (!nextStage) return;
    setBusy(true);
    try {
      await api.setQueueStage(
        session.session_token,
        ticket.ticket_number,
        nextStage,
        nextStage === "in_service" ? nowServingResource || null : null,
      );
      await refresh();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }

  async function openWaitingRoom() {
    let unlistenReady: (() => void) | undefined;
    try {
      const existing = await WebviewWindow.getByLabel("wabi-waiting-room");
      if (existing) {
        await existing.show();
        await existing.setFocus();
        await existing.emit("wabi:waiting-room-auth", session.session_token);
        return;
      }
      unlistenReady = await listen("wabi:waiting-room-ready", async () => {
        await emitTo(
          "wabi-waiting-room",
          "wabi:waiting-room-auth",
          session.session_token,
        );
      });
      const tv = new WebviewWindow("wabi-waiting-room", {
        url: "index.html?display=waiting-room",
        title: "Wabi Waiting Room",
        width: 1280,
        height: 720,
        minWidth: 800,
        minHeight: 450,
      });
      tv.once("tauri://created", () => setNotice("Waiting room display opened."));
      tv.once("tauri://error", (event) => setError(String(event.payload)));
      tv.once("tauri://destroyed", () => {
        unlistenReady?.();
        unlistenReady = undefined;
      });
    } catch (reason) {
      unlistenReady?.();
      setError(errorText(reason));
    }
  }

  const waitByTicket = new Map(waits.map((wait) => [wait.ticket_number, wait.estimated_wait_ms]));
  const viewButtons: Array<[CalendarView, string]> = [
    ["day", "Day"],
    ["week", "Week"],
    ["split-staff", "Split staff"],
    ["room-matrix", "Room matrix"],
  ];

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
          <button className="nav-item" onClick={onBackToClients} type="button">
            <span>◫</span> Clients
          </button>
          <button className="nav-item nav-item-active" type="button">
            <span>◷</span> Scheduling
          </button>
        </div>
        <div className="sidebar-bottom">
          <div className="secure-indicator">
            <span className="secure-dot" />
            <span>Local resource calendar</span>
          </div>
          <p className="mt-4 text-xs text-slate-500">Signed in as {session.username}</p>
        </div>
      </aside>

      <main className="min-w-0">
        <header className="workspace-header">
          <div>
            <p className="eyebrow">RESOURCE ALLOCATION</p>
            <h1 className="mt-1 text-2xl font-semibold tracking-tight">Appointments</h1>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <span className="hidden text-sm text-slate-500 lg:inline">Offline · UTC timeline</span>
            <button className="button-secondary" onClick={() => void openWaitingRoom()} type="button">
              Waiting room display
            </button>
            <button className="button-primary" onClick={() => setShowBooking(true)} type="button">
              + Book service
            </button>
          </div>
        </header>

        <section className="workspace-content scheduling-content">
          <div className="metric-row">
            <article className="metric-card">
              <p className="metric-label">Scheduled</p>
              <p className="metric-value">{appointments.length}</p>
              <p className="metric-foot">Appointments in this range</p>
            </article>
            <article className="metric-card">
              <p className="metric-label">Active resources</p>
              <p className="metric-value">{resources.length}</p>
              <p className="metric-foot">Staff, rooms and equipment</p>
            </article>
            <article className="metric-card">
              <p className="metric-label">Waiting queue</p>
              <p className="metric-value">{queue.length}</p>
              <p className="metric-foot">Priority-adjusted estimates</p>
            </article>
          </div>

          <div className="panel schedule-panel">
            <div className="schedule-toolbar">
              <div className="flex flex-wrap items-center gap-2">
                {viewButtons.map(([id, label]) => (
                  <button
                    className={`schedule-view-button ${view === id ? "schedule-view-active" : ""}`}
                    key={id}
                    onClick={() => setView(id)}
                    type="button"
                  >
                    {label}
                  </button>
                ))}
              </div>
              <div className="flex items-center gap-2">
                <button
                  aria-label="Previous day"
                  className="icon-button"
                  onClick={() => {
                    const delta = view === "week" ? 7 : 1;
                    setSelectedDate(
                      new Date(visibleStart - delta * 86_400_000).toISOString().slice(0, 10),
                    );
                  }}
                  type="button"
                >
                  ‹
                </button>
                <input
                  aria-label="Calendar date in UTC"
                  className="field-input schedule-date"
                  type="date"
                  value={selectedDate}
                  onChange={(event) => setSelectedDate(event.target.value)}
                />
                <button
                  aria-label="Next day"
                  className="icon-button"
                  onClick={() => {
                    const delta = view === "week" ? 7 : 1;
                    setSelectedDate(
                      new Date(visibleStart + delta * 86_400_000).toISOString().slice(0, 10),
                    );
                  }}
                  type="button"
                >
                  ›
                </button>
              </div>
            </div>
            {view === "week" ? (
              <div className="week-appointment-grid">
                {Array.from({ length: 7 }, (_, index) => {
                  const dayStart = visibleStart + index * 86_400_000;
                  const dayAppointments = appointments.filter(
                    (appointment) =>
                      appointment.start_epoch_ms >= dayStart &&
                      appointment.start_epoch_ms < dayStart + 86_400_000,
                  );
                  return (
                    <section className="week-day" key={dayStart}>
                      <h3>
                        {new Intl.DateTimeFormat(undefined, {
                          weekday: "short",
                          day: "numeric",
                          timeZone: "UTC",
                        }).format(dayStart)}
                      </h3>
                      {dayAppointments.map((appointment) => (
                        <button
                          className="week-appointment"
                          key={appointment.appointment_uuid}
                          onClick={() => setActiveAppointment(appointment)}
                          type="button"
                        >
                          <strong>{formatTime(appointment.start_epoch_ms)}</strong>
                          <span>{appointment.booking_reference}</span>
                          <small>{appointment.status_state_machine.replaceAll("_", " ")}</small>
                        </button>
                      ))}
                    </section>
                  );
                })}
              </div>
            ) : (
              <AppointmentBoard
                appointments={appointments}
                dateStart={visibleStart}
                onMove={(id, time) => void moveAppointment(id, time)}
                resources={resources}
                view={view}
              />
            )}
          </div>

          <div className="grid gap-5 xl:grid-cols-[minmax(0,1.35fr)_minmax(320px,.65fr)]">
            <section className="panel queue-panel">
              <div className="schedule-panel-heading">
                <div>
                  <p className="eyebrow">WALK-IN MANAGEMENT</p>
                  <h2 className="mt-1 text-lg font-semibold">Live queue</h2>
                </div>
                <span className="text-xs text-slate-500">M/M/c + live service progress</span>
              </div>
              <div className="queue-add-row">
                <input
                  className="field-input font-mono text-xs"
                  maxLength={36}
                  placeholder="Client UUID"
                  value={clientUuid}
                  onChange={(event) => setClientUuid(event.target.value.trim())}
                />
                <input
                  aria-label="Estimated service minutes"
                  className="field-input queue-duration-input"
                  min={5}
                  max={600}
                  type="number"
                  value={queueDuration}
                  onChange={(event) => setQueueDuration(Number(event.target.value))}
                />
                <button
                  className="button-primary"
                  disabled={busy || clientUuid.trim().length !== 36}
                  onClick={() => void enqueueWalkin()}
                  type="button"
                >
                  Add walk-in
                </button>
              </div>
              <label className="field-label mt-3 max-w-sm">
                Active service resource
                <select
                  className="field-input"
                  value={nowServingResource}
                  onChange={(event) => setNowServingResource(event.target.value)}
                >
                  <option value="">Auto / unspecified</option>
                  {resources.map((resource) => (
                    <option key={resource.resource_uuid} value={resource.resource_uuid}>
                      {resource.name}
                    </option>
                  ))}
                </select>
              </label>
              <div className="queue-list">
                {queue.length === 0 ? (
                  <p className="empty-state">No active walk-ins.</p>
                ) : (
                  queue.map((ticket) => (
                    <div className="queue-row" key={ticket.ticket_number}>
                      <span className="queue-ticket-number">
                        {ticket.ticket_number.toString().padStart(3, "0")}
                      </span>
                      <span className="min-w-0 flex-1">
                        <strong>Ticket {ticket.ticket_number}</strong>
                        <small>
                          {ticket.current_stage.replaceAll("_", " ")} ·{" "}
                          ~{formatDuration(waitByTicket.get(ticket.ticket_number) ?? 0)}
                        </small>
                      </span>
                      {ticket.current_stage !== "completed" && ticket.current_stage !== "left" && (
                        <button
                          className="button-secondary"
                          disabled={busy}
                          onClick={() => void advanceQueue(ticket)}
                          type="button"
                        >
                          {ticket.current_stage === "waiting"
                            ? "Call"
                            : ticket.current_stage === "called"
                              ? "Start"
                              : "Complete"}
                        </button>
                      )}
                    </div>
                  ))
                )}
              </div>
            </section>

            <section className="panel schedule-panel-padding">
              <p className="eyebrow">APPOINTMENT LEDGER</p>
              <h2 className="mt-1 text-lg font-semibold">Today’s bookings</h2>
              <div className="appointment-list">
                {appointments.slice(0, 8).map((appointment) => {
                  const service = services.find(
                    (item) => item.service_uuid === appointment.service_uuid,
                  );
                  return (
                    <button
                      className="appointment-list-row"
                      key={appointment.appointment_uuid}
                      onClick={() => setActiveAppointment(appointment)}
                      type="button"
                    >
                      <span>
                        <strong>{formatTime(appointment.start_epoch_ms)}</strong>
                        <small>{appointment.booking_reference}</small>
                      </span>
                      <span className="text-right">
                        <strong>{service?.name ?? "Service"}</strong>
                        <small>
                          {Math.round(appointment.no_show_probability * 100)}% no-show risk
                        </small>
                      </span>
                    </button>
                  );
                })}
                {appointments.length === 0 && (
                  <p className="mt-5 text-sm text-slate-500">No appointments in this range.</p>
                )}
              </div>
            </section>
          </div>
          {error && <p className="error-banner">{error}</p>}
          {notice && <p className="schedule-notice" role="status">{notice}</p>}
          {busy && <p className="text-xs text-slate-500">Saving locally…</p>}
        </section>
      </main>

      {showBooking && (
        <AppointmentBookingDialog
          date={selectedDate}
          onBooked={(appointment, highRisk) => {
            setShowBooking(false);
            setNotice(
              highRisk
                ? `Booked ${appointment.booking_reference}; deposit required due to elevated no-show risk.`
                : `Booked ${appointment.booking_reference}; receipt signed.`,
            );
            void refresh();
          }}
          onClose={() => setShowBooking(false)}
          services={services}
          session={session}
        />
      )}
      {activeAppointment && (
        <div className="fixed inset-0 z-40 grid place-items-center bg-slate-950/45 p-4">
          <section className="panel w-full max-w-md p-6">
            <p className="eyebrow">APPOINTMENT DETAIL</p>
            <h2 className="mt-1 text-xl font-semibold">{activeAppointment.booking_reference}</h2>
            <p className="mt-2 text-sm text-slate-500">
              {formatTime(activeAppointment.start_epoch_ms)} ·{" "}
              {activeAppointment.status_state_machine.replaceAll("_", " ")}
            </p>
            <p className="mt-1 text-sm text-slate-500">
              No-show risk {Math.round(activeAppointment.no_show_probability * 100)}% · deposit{" "}
              {formatMoney(
                activeAppointment.deposit_paid_minor_units,
                services.find((item) => item.service_uuid === activeAppointment.service_uuid)
                  ?.currency_code ?? "USD",
              )}
              {" / "}
              {formatMoney(
                activeAppointment.deposit_required_minor_units,
                services.find((item) => item.service_uuid === activeAppointment.service_uuid)
                  ?.currency_code ?? "USD",
              )}
            </p>
            <div className="mt-4 space-y-2">
              {activeAppointment.segments.map((segment) => (
                <div className="segment-detail-row" key={segment.segment_uuid}>
                  <span>{segment.stage_id}</span>
                  <span>{formatTime(segment.start_epoch_ms)}–{formatTime(segment.end_epoch_ms)}</span>
                </div>
              ))}
            </div>
            <div className="mt-6 flex justify-between gap-3">
              <button
                className="button-secondary"
                onClick={() => setActiveAppointment(null)}
                type="button"
              >
                Close
              </button>
              {appointmentNextStatus(activeAppointment.status_state_machine) && (
                <button
                  className="button-primary"
                  disabled={busy}
                  onClick={() => void advanceAppointment(activeAppointment)}
                  type="button"
                >
                  {activeAppointment.status_state_machine === "completed_pending_payment"
                    ? "Settle & record payment"
                    : `Advance to ${appointmentNextStatus(activeAppointment.status_state_machine)?.replaceAll("_", " ")}`}
                </button>
              )}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
