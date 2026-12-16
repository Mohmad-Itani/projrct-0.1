import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";

const root = path.dirname(fileURLToPath(import.meta.url));
const dist = path.join(root, "frontend", "dist");
const port = Number(process.env.PORT ?? 4173);
const users = new Map();
const clients = new Map();
let sessionCounter = 0;
const collectionCommands = new Set([
  "calculate_client_cohort_survival",
  "calculate_markov_client_lifetime_value",
  "classify_inventory_service_demand",
  "find_optimal_appointment_slots",
  "get_client_activity_record",
  "get_cost_center_profitability",
  "list_blind_inventory_stocktake_lines",
  "list_client_package_wallets",
  "list_inventory_forensic_alerts",
  "list_inventory_scale_ports",
  "list_unreconciled_bank_candidates",
  "recommend_revenue_associated_items",
  "refresh_revenue_association_rules",
  "search_clients",
  "take_rfm_worker_messages",
  "estimate_waiting_room_times",
  "calculate_pos_installments",
  "deduct_inventory_stock",
  "record_appointment_consumable_usage",
  "run_fixed_asset_depreciation",
  "solve_reciprocal_cost_center_allocation",
]);

function sendJson(response, status, value) {
  response.writeHead(status, {
    "Content-Type": "application/json",
    "Cache-Control": "no-store",
  });
  response.end(JSON.stringify(value));
}

function demoResponse(command, args) {
  if (command === "bootstrap_owner_user") {
    const username = String(args.username ?? "").trim();
    if (!username) throw new Error("Username is required.");
    if (users.size > 0) throw new Error("Owner account already exists.");
    users.set(username, String(args.password ?? ""));
    return "Owner account created.";
  }
  if (command === "login_user") {
    const username = String(args.username ?? "").trim();
    const password = String(args.password ?? "");
    if (users.size === 0) throw new Error("Create the owner account first.");
    if (users.get(username) !== password) throw new Error("Invalid username or password.");
    return {
      user_id: "00000000-0000-4000-8000-000000000001",
      username,
      permissions_bitmask: -1,
      session_token: `local-session-${++sessionCounter}`,
    };
  }
  if (command === "logout_user") return null;
  if (command === "get_business_mode_record") return "retail";
  if (command === "list_clients_page") {
    const offset = Math.max(0, Number(args.offset ?? 0));
    const limit = Math.max(0, Number(args.limit ?? 500));
    return [...clients.values()].slice(offset, offset + limit);
  }
  if (command === "search_clients") {
    const query = String(args.query ?? "").trim().toLowerCase();
    return [...clients.values()]
      .filter((client) => client.full_name.toLowerCase().includes(query))
      .slice(0, Math.max(0, Number(args.limit ?? 12)))
      .map((client) => ({ ...client, similarity: 1 }));
  }
  if (command === "get_client_summary_record") {
    return clients.get(String(args.clientId ?? "")) ?? null;
  }
  if (command === "create_client_record") {
    const input = args.input ?? {};
    const code = String(input.client_code ?? "").trim();
    const name = String(input.full_name ?? "").trim();
    if (!code || !name) throw new Error("Client code and full name are required.");
    if ([...clients.values()].some((client) => client.client_code === code)) {
      throw new Error("Client code already exists.");
    }
    const clientId = randomUUID();
    clients.set(clientId, {
      client_id: clientId,
      client_code: code,
      full_name: name,
      loyalty_points_balance: 0,
      credit_limit_minor_units: null,
      current_debt_minor_units: null,
      rfm_segment: null,
      churn_probability: null,
    });
    return clientId;
  }
  if (command === "get_client_profile_record") return null;
  if (command === "record_client_activity") return randomUUID();
  if (command === "evaluate_three_way_match") {
    const input = args.input ?? {};
    const poPrice = Number(input.po_unit_price_micros);
    const invoicePrice = Number(input.invoice_unit_price_micros);
    const ordered = Number(input.ordered_quantity_micros);
    const received = Number(input.received_quantity_micros);
    const invoiced = Number(input.invoiced_quantity_micros);
    const priceTolerance = Number(input.price_tolerance);
    const quantityTolerance = Number(input.quantity_tolerance);
    if (
      ![poPrice, invoicePrice, ordered, received, invoiced, priceTolerance, quantityTolerance].every(Number.isFinite)
      || poPrice <= 0
      || invoicePrice < 0
      || ordered <= 0
      || received < 0
      || invoiced < 0
      || priceTolerance < 0
      || priceTolerance > 1
      || quantityTolerance < 0
      || quantityTolerance > 1
    ) {
      throw new Error("Three-way match input is invalid.");
    }
    const priceVariance = invoicePrice - poPrice;
    const expectedQuantity = Math.min(ordered, received);
    const quantityVariance = invoiced - expectedQuantity;
    const priceDivergence = Math.abs(priceVariance) / poPrice;
    const quantityDivergence = received === 0
      ? (invoiced === 0 ? 0 : Number.MAX_VALUE)
      : Math.abs(quantityVariance) / received;
    const exact = received > 0
      && priceVariance === 0
      && invoiced === expectedQuantity
      && received === ordered;
    const withinTolerance = received > 0
      && priceDivergence <= priceTolerance
      && quantityDivergence <= quantityTolerance;
    const status = exact
      ? "exact_match"
      : withinTolerance
        ? "within_tolerance_auto_approved"
        : "exception_quarantined";
    return {
      price_variance_micros: priceVariance,
      quantity_variance_micros: quantityVariance,
      price_divergence: priceDivergence,
      quantity_divergence: quantityDivergence,
      payable_quarantined: status === "exception_quarantined",
      status,
    };
  }
  if (command === "get_executive_analytics_snapshot") {
    return {
      daily_rollups: [],
      quarantined_match_count: 0,
      open_match_count: 0,
      security_event_count_30d: 0,
    };
  }
  if (collectionCommands.has(command)) return [];
  if (command.startsWith("list_") || command.endsWith("_s")) return [];
  if (command.includes("wallet") || command.includes("summary")) return null;
  throw new Error(`This action is unavailable in the local demo: ${command}`);
}

const server = http.createServer(async (request, response) => {
  const url = new URL(request.url ?? "/", `http://${request.headers.host ?? "localhost"}`);

  if (url.pathname === "/api/health") {
    sendJson(response, 200, { ok: true });
    return;
  }

  if (url.pathname === "/api/reset" && request.method === "POST") {
    users.clear();
    clients.clear();
    sessionCounter = 0;
    sendJson(response, 200, { ok: true });
    return;
  }

  if (url.pathname === "/api/invoke" && request.method === "POST") {
    let body = "";
    for await (const chunk of request) body += chunk;
    try {
      const payload = JSON.parse(body);
      sendJson(response, 200, demoResponse(String(payload.command ?? ""), payload.args ?? {}));
    } catch (error) {
      sendJson(response, 400, {
        error: error instanceof Error ? error.message : "Web API request failed.",
      });
    }
    return;
  }

  let pathname = decodeURIComponent(url.pathname);
  if (pathname === "/") pathname = "/index.html";
  const filePath = path.resolve(dist, `.${pathname}`);
  if (!filePath.startsWith(dist + path.sep)) {
    sendJson(response, 403, { error: "Forbidden" });
    return;
  }

  fs.readFile(filePath, (error, data) => {
    if (error) {
      fs.readFile(path.join(dist, "index.html"), (fallbackError, fallbackData) => {
        if (fallbackError) {
          response.writeHead(404, { "Content-Type": "text/plain" });
          response.end("Frontend build not found. Run npm run build.");
          return;
        }
        response.writeHead(200, { "Content-Type": "text/html" });
        response.end(fallbackData);
      });
      return;
    }
    const ext = path.extname(filePath);
    const types = {
      ".html": "text/html",
      ".js": "text/javascript",
      ".css": "text/css",
      ".json": "application/json",
      ".svg": "image/svg+xml",
      ".png": "image/png",
    };
    response.writeHead(200, { "Content-Type": types[ext] ?? "application/octet-stream" });
    response.end(data);
  });
});

server.listen(port, "0.0.0.0", () => {
  console.log(`Wabi web app running at http://localhost:${port}`);
});
