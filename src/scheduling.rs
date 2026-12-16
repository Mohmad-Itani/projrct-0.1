use crate::database::DatabaseState;
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Datelike, Timelike, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Mutex,
};
use thiserror::Error;
use uuid::Uuid;

const SLOT_QUANTUM_MS: i64 = 5 * 60 * 1000;
const MAX_PLANNING_HORIZON_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MAX_DAG_STAGES: usize = 64;

#[derive(Debug, Error)]
pub enum SchedulingError {
    #[error("scheduling input is invalid")]
    InvalidInput,
    #[error("no conflict-free resource allocation was found")]
    NoAvailability,
    #[error("an appointment or resource was not found")]
    NotFound,
    #[error("the requested appointment state transition is not allowed")]
    InvalidTransition,
    #[error("the append-only accounting ledger is inconsistent")]
    LedgerInvariant,
    #[error("appointment receipt signature is invalid")]
    InvalidSignature,
    #[error("local database operation failed")]
    Database,
    #[error("scheduler state lock is unavailable")]
    LockUnavailable,
    #[error("appointment inventory backflush failed")]
    Inventory(#[from] crate::inventory::InventoryError),
}

impl From<rusqlite::Error> for SchedulingError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceType {
    Doctor,
    Stylist,
    Technician,
    ConsultationRoom,
    SurgeryRoom,
    SalonChair,
    MedicalDevice,
    RentalItem,
}

impl ResourceType {
    fn as_db(self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Stylist => "stylist",
            Self::Technician => "technician",
            Self::ConsultationRoom => "consultation_room",
            Self::SurgeryRoom => "surgery_room",
            Self::SalonChair => "salon_chair",
            Self::MedicalDevice => "medical_device",
            Self::RentalItem => "rental_item",
        }
    }

    fn from_db(value: &str) -> Result<Self, SchedulingError> {
        match value {
            "doctor" => Ok(Self::Doctor),
            "stylist" => Ok(Self::Stylist),
            "technician" => Ok(Self::Technician),
            "consultation_room" => Ok(Self::ConsultationRoom),
            "surgery_room" => Ok(Self::SurgeryRoom),
            "salon_chair" => Ok(Self::SalonChair),
            "medical_device" => Ok(Self::MedicalDevice),
            "rental_item" => Ok(Self::RentalItem),
            _ => Err(SchedulingError::Database),
        }
    }

    fn is_staff(self) -> bool {
        matches!(self, Self::Doctor | Self::Stylist | Self::Technician)
    }

    fn is_room(self) -> bool {
        matches!(
            self,
            Self::ConsultationRoom | Self::SurgeryRoom | Self::SalonChair
        )
    }

    fn is_equipment(self) -> bool {
        matches!(self, Self::MedicalDevice | Self::RentalItem)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkingHours {
    /// UTC weekday, Monday = 0 and Sunday = 6.
    pub weekday: u8,
    pub open_minute: u16,
    pub close_minute: u16,
}

impl WorkingHours {
    fn validate(&self) -> Result<(), SchedulingError> {
        if self.weekday > 6
            || self.open_minute >= self.close_minute
            || self.close_minute > 1440
        {
            return Err(SchedulingError::InvalidInput);
        }
        Ok(())
    }

    fn contains(&self, start_ms: i64, end_ms: i64) -> bool {
        let Some(start) = DateTime::<Utc>::from_timestamp_millis(start_ms) else {
            return false;
        };
        let Some(end) = DateTime::<Utc>::from_timestamp_millis(end_ms.saturating_sub(1)) else {
            return false;
        };
        start.date_naive() == end.date_naive()
            && start.weekday().num_days_from_monday() as u8 == self.weekday
            && start.hour() * 60 + start.minute() >= u32::from(self.open_minute)
            && end.hour() * 60 + end.minute() < u32::from(self.close_minute)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewResource {
    pub name: String,
    pub resource_type: ResourceType,
    pub working_hours: Vec<WorkingHours>,
    pub hourly_cost_rate_minor_units: i64,
    pub currency_code: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceSummary {
    pub resource_uuid: String,
    pub name: String,
    pub resource_type: ResourceType,
    pub working_hours: Vec<WorkingHours>,
    pub hourly_cost_rate_minor_units: i64,
    pub currency_code: String,
}

#[derive(Debug, Clone)]
struct Resource {
    resource_uuid: String,
    resource_type: ResourceType,
    working_hours: Vec<WorkingHours>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageResources {
    #[serde(default)]
    pub staff_candidates: Vec<String>,
    #[serde(default)]
    pub room_candidates: Vec<String>,
    #[serde(default)]
    pub equipment_candidates: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceStage {
    pub stage_id: String,
    pub duration_ms: i64,
    #[serde(default)]
    pub cleanup_buffer_ms: i64,
    #[serde(default)]
    pub resources: StageResources,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageConstraint {
    pub from_stage: String,
    pub to_stage: String,
    #[serde(default)]
    pub min_gap_ms: i64,
    pub max_gap_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceDag {
    pub stages: Vec<ServiceStage>,
    #[serde(default)]
    pub constraints: Vec<StageConstraint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewServiceBlueprint {
    pub name: String,
    pub base_price_minor_units: i64,
    pub tax_category: String,
    pub currency_code: String,
    pub dag: ServiceDag,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceBlueprintSummary {
    pub service_uuid: String,
    pub name: String,
    pub base_price_minor_units: i64,
    pub tax_category: String,
    pub currency_code: String,
    pub dag: ServiceDag,
}

#[derive(Debug, Clone)]
struct ServiceBlueprint {
    service_uuid: String,
    name: String,
    base_price_minor_units: i64,
    currency_code: String,
    dag: ServiceDag,
    topological_order: Vec<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppointmentStatus {
    Booked,
    Confirmed,
    Arrived,
    InProgress,
    CompletedPendingPayment,
    Settled,
    Cancelled,
    NoShow,
}

impl AppointmentStatus {
    fn as_db(&self) -> &'static str {
        match self {
            Self::Booked => "booked",
            Self::Confirmed => "confirmed",
            Self::Arrived => "arrived",
            Self::InProgress => "in_progress",
            Self::CompletedPendingPayment => "completed_pending_payment",
            Self::Settled => "settled",
            Self::Cancelled => "cancelled",
            Self::NoShow => "no_show",
        }
    }

    fn from_db(value: &str) -> Result<Self, SchedulingError> {
        match value {
            "booked" => Ok(Self::Booked),
            "confirmed" => Ok(Self::Confirmed),
            "arrived" => Ok(Self::Arrived),
            "in_progress" => Ok(Self::InProgress),
            "completed_pending_payment" => Ok(Self::CompletedPendingPayment),
            "settled" => Ok(Self::Settled),
            "cancelled" => Ok(Self::Cancelled),
            "no_show" => Ok(Self::NoShow),
            _ => Err(SchedulingError::Database),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AppointmentSegment {
    pub segment_uuid: String,
    pub stage_id: String,
    pub stage_index: usize,
    pub start_epoch_ms: i64,
    pub end_epoch_ms: i64,
    pub cleanup_buffer_ms: i64,
    pub assigned_staff_uuid: Option<String>,
    pub assigned_room_uuid: Option<String>,
    pub assigned_equipment_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppointmentSummary {
    pub appointment_uuid: String,
    pub client_uuid: String,
    pub service_uuid: String,
    pub booking_reference: String,
    pub status_state_machine: AppointmentStatus,
    pub deposit_required_minor_units: i64,
    pub deposit_paid_minor_units: i64,
    pub no_show_probability: f64,
    pub start_epoch_ms: i64,
    pub end_epoch_ms: i64,
    pub segments: Vec<AppointmentSegment>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookedAppointment {
    pub appointment: AppointmentSummary,
    pub receipt_signature_base64: String,
    pub high_no_show_risk: bool,
}

#[derive(Debug, Clone)]
struct Occupancy {
    resource_uuid: String,
    start_ms: i64,
    occupied_end_ms: i64,
    segment_uuid: String,
    appointment_uuid: String,
}

struct IntervalNode {
    occupancy: Occupancy,
    height: i16,
    max_end_ms: i64,
    total_occupied_ms: i64,
    left: Option<Box<IntervalNode>>,
    right: Option<Box<IntervalNode>>,
}

#[derive(Default)]
struct IntervalTree {
    root: Option<Box<IntervalNode>>,
}

impl IntervalNode {
    fn new(occupancy: Occupancy) -> Box<Self> {
        let max_end_ms = occupancy.occupied_end_ms;
        let total_occupied_ms = occupancy
            .occupied_end_ms
            .saturating_sub(occupancy.start_ms);
        Box::new(Self {
            occupancy,
            height: 1,
            max_end_ms,
            total_occupied_ms,
            left: None,
            right: None,
        })
    }

    fn height(node: &Option<Box<Self>>) -> i16 {
        node.as_ref().map_or(0, |node| node.height)
    }

    fn update(node: &mut Box<Self>) {
        node.height = 1 + Self::height(&node.left).max(Self::height(&node.right));
        node.max_end_ms = node
            .occupancy
            .occupied_end_ms
            .max(node.left.as_ref().map_or(i64::MIN, |child| child.max_end_ms))
            .max(node.right.as_ref().map_or(i64::MIN, |child| child.max_end_ms));
        node.total_occupied_ms = node
            .occupancy
            .occupied_end_ms
            .saturating_sub(node.occupancy.start_ms)
            .saturating_add(
                node.left
                    .as_ref()
                    .map_or(0, |child| child.total_occupied_ms),
            )
            .saturating_add(
                node.right
                    .as_ref()
                    .map_or(0, |child| child.total_occupied_ms),
            );
    }

    fn rotate_right(mut root: Box<Self>) -> Box<Self> {
        let mut pivot = root.left.take().expect("AVL left rotation invariant");
        root.left = pivot.right.take();
        Self::update(&mut root);
        pivot.right = Some(root);
        Self::update(&mut pivot);
        pivot
    }

    fn rotate_left(mut root: Box<Self>) -> Box<Self> {
        let mut pivot = root.right.take().expect("AVL right rotation invariant");
        root.right = pivot.left.take();
        Self::update(&mut root);
        pivot.left = Some(root);
        Self::update(&mut pivot);
        pivot
    }

    fn balance(mut node: Box<Self>) -> Box<Self> {
        Self::update(&mut node);
        let factor = Self::height(&node.left) - Self::height(&node.right);
        if factor > 1 {
            if let Some(left) = node.left.as_ref() {
                if Self::height(&left.left) < Self::height(&left.right) {
                    node.left = node.left.take().map(Self::rotate_left);
                }
            }
            return Self::rotate_right(node);
        }
        if factor < -1 {
            if let Some(right) = node.right.as_ref() {
                if Self::height(&right.right) < Self::height(&right.left) {
                    node.right = node.right.take().map(Self::rotate_right);
                }
            }
            return Self::rotate_left(node);
        }
        node
    }
}

impl IntervalTree {
    fn insert(&mut self, occupancy: Occupancy) {
        self.root = Some(Self::insert_node(self.root.take(), occupancy));
    }

    fn insert_node(
        node: Option<Box<IntervalNode>>,
        occupancy: Occupancy,
    ) -> Box<IntervalNode> {
        let Some(mut node) = node else {
            return IntervalNode::new(occupancy);
        };
        let key = (&occupancy.start_ms, &occupancy.segment_uuid);
        let node_key = (
            &node.occupancy.start_ms,
            &node.occupancy.segment_uuid,
        );
        if key < node_key {
            node.left = Some(Self::insert_node(node.left.take(), occupancy));
        } else {
            node.right = Some(Self::insert_node(node.right.take(), occupancy));
        }
        IntervalNode::balance(node)
    }

    fn overlaps(&self, start_ms: i64, end_ms: i64) -> Vec<Occupancy> {
        let mut result = Vec::new();
        Self::query(&self.root, start_ms, end_ms, &mut result);
        result
    }

    fn query(
        node: &Option<Box<IntervalNode>>,
        start_ms: i64,
        end_ms: i64,
        result: &mut Vec<Occupancy>,
    ) {
        let Some(node) = node else {
            return;
        };
        if node
            .left
            .as_ref()
            .is_some_and(|left| left.max_end_ms > start_ms)
        {
            Self::query(&node.left, start_ms, end_ms, result);
        }
        if node.occupancy.start_ms < end_ms && start_ms < node.occupancy.occupied_end_ms {
            result.push(node.occupancy.clone());
        }
        if node.occupancy.start_ms < end_ms {
            Self::query(&node.right, start_ms, end_ms, result);
        }
    }

    fn predecessor(&self, before_ms: i64) -> Option<&Occupancy> {
        let mut current = self.root.as_deref();
        let mut candidate = None;
        while let Some(node) = current {
            if node.occupancy.start_ms < before_ms {
                candidate = Some(&node.occupancy);
                current = node.right.as_deref();
            } else {
                current = node.left.as_deref();
            }
        }
        candidate
    }

    fn successor(&self, at_or_after_ms: i64) -> Option<&Occupancy> {
        let mut current = self.root.as_deref();
        let mut candidate = None;
        while let Some(node) = current {
            if node.occupancy.start_ms >= at_or_after_ms {
                candidate = Some(&node.occupancy);
                current = node.left.as_deref();
            } else {
                current = node.right.as_deref();
            }
        }
        candidate
    }

    fn total_occupied_ms(&self) -> i64 {
        self.root
            .as_ref()
            .map_or(0, |node| node.total_occupied_ms)
    }
}

#[derive(Default)]
struct ScheduleIndex {
    resources: HashMap<String, Resource>,
    trees: HashMap<String, IntervalTree>,
    appointments: HashMap<String, Vec<Occupancy>>,
}

impl ScheduleIndex {
    fn insert_occupancy(&mut self, occupancy: Occupancy) {
        self.trees
            .entry(occupancy.resource_uuid.clone())
            .or_default()
            .insert(occupancy.clone());
        self.appointments
            .entry(occupancy.appointment_uuid.clone())
            .or_default()
            .push(occupancy);
    }

    fn resource_conflicts(&self, resource_uuid: &str, start_ms: i64, end_ms: i64) -> bool {
        self.trees
            .get(resource_uuid)
            .is_some_and(|tree| !tree.overlaps(start_ms, end_ms).is_empty())
    }

    fn remove_appointment(&mut self, appointment_uuid: &str) {
        let mut updated = Self {
            resources: self.resources.clone(),
            ..Self::default()
        };
        for (stored_appointment, occupancies) in &self.appointments {
            if stored_appointment != appointment_uuid {
                for occupancy in occupancies {
                    updated.insert_occupancy(occupancy.clone());
                }
            }
        }
        *self = updated;
    }

    fn without_appointment(&self, appointment_uuid: &str) -> Self {
        let mut result = Self {
            resources: self.resources.clone(),
            ..Self::default()
        };
        for (stored_appointment, occupancies) in &self.appointments {
            if stored_appointment != appointment_uuid {
                for occupancy in occupancies {
                    result.insert_occupancy(occupancy.clone());
                }
            }
        }
        result
    }
}

pub struct AppointmentEngine {
    database: DatabaseState,
    signing_key: SigningKey,
    index: Mutex<ScheduleIndex>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookingRequest {
    pub client_uuid: String,
    pub service_uuid: String,
    pub requested_start_epoch_ms: i64,
    pub creator_user_uuid: String,
    #[serde(default)]
    pub deposit_paid_minor_units: i64,
    #[serde(default)]
    pub deposit_required_minor_units: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NoShowFeatures {
    pub past_bookings: u32,
    pub past_no_shows: u32,
    pub lead_time_days: f64,
    pub deposit_ratio: f64,
    pub weather_or_weekend: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NoShowModel {
    pub intercept: f64,
    pub history_weight: f64,
    pub lead_time_weight: f64,
    pub deposit_weight: f64,
    pub weather_weekend_weight: f64,
}

impl Default for NoShowModel {
    fn default() -> Self {
        Self {
            intercept: -2.0,
            history_weight: 2.5,
            lead_time_weight: 0.15,
            deposit_weight: 1.5,
            weather_weekend_weight: 0.4,
        }
    }
}

impl NoShowModel {
    pub fn probability(self, features: NoShowFeatures) -> Result<f64, SchedulingError> {
        if features.past_no_shows > features.past_bookings
            || !features.lead_time_days.is_finite()
            || features.lead_time_days < 0.0
            || !features.deposit_ratio.is_finite()
            || !(0.0..=1.0).contains(&features.deposit_ratio)
        {
            return Err(SchedulingError::InvalidInput);
        }
        let alpha = 1.0;
        let beta = 9.0;
        let smoothed_rate = (alpha + f64::from(features.past_no_shows))
            / (alpha + beta + f64::from(features.past_bookings));
        let score = self.intercept
            + self.history_weight * smoothed_rate
            + self.lead_time_weight * (features.lead_time_days + 1.0).ln()
            - self.deposit_weight * features.deposit_ratio
            + self.weather_weekend_weight
                * (if features.weather_or_weekend {
                    1.0
                } else {
                    0.0
                });
        if !score.is_finite() {
            return Err(SchedulingError::InvalidInput);
        }
        Ok(1.0 / (1.0 + (-score).exp()))
    }
}

        fn parse_uuid(value: &str) -> Result<(), SchedulingError> {
            Uuid::parse_str(value)
                .map(|_| ())
                .map_err(|_| SchedulingError::InvalidInput)
        }

        fn validate_dag(dag: &ServiceDag) -> Result<Vec<usize>, SchedulingError> {
            if dag.stages.is_empty() || dag.stages.len() > MAX_DAG_STAGES {
                return Err(SchedulingError::InvalidInput);
            }
            let mut stage_indexes = HashMap::with_capacity(dag.stages.len());
            for (index, stage) in dag.stages.iter().enumerate() {
                if stage.stage_id.trim().is_empty()
                    || stage.stage_id.len() > 80
                    || stage.duration_ms <= 0
                    || stage.duration_ms > 24 * 60 * 60 * 1000
                    || stage.cleanup_buffer_ms < 0
                    || stage.cleanup_buffer_ms > 4 * 60 * 60 * 1000
                    || stage.resources.staff_candidates.len() > 32
                    || stage.resources.room_candidates.len() > 32
                    || stage.resources.equipment_candidates.len() > 32
                    || stage_indexes.insert(stage.stage_id.as_str(), index).is_some()
                {
                    return Err(SchedulingError::InvalidInput);
                }
                for candidate in stage
                    .resources
                    .staff_candidates
                    .iter()
                    .chain(&stage.resources.room_candidates)
                    .chain(&stage.resources.equipment_candidates)
                {
                    parse_uuid(candidate)?;
                }
            }
            let mut indegree = vec![0_usize; dag.stages.len()];
            let mut adjacency = vec![Vec::new(); dag.stages.len()];
            let mut unique_edges = HashSet::new();
            for constraint in &dag.constraints {
                let Some(&from) = stage_indexes.get(constraint.from_stage.as_str()) else {
                    return Err(SchedulingError::InvalidInput);
                };
                let Some(&to) = stage_indexes.get(constraint.to_stage.as_str()) else {
                    return Err(SchedulingError::InvalidInput);
                };
                if from == to
                    || constraint.min_gap_ms < 0
                    || constraint.max_gap_ms.is_some_and(|max| max < constraint.min_gap_ms)
                    || !unique_edges.insert((from, to))
                {
                    return Err(SchedulingError::InvalidInput);
                }
                adjacency[from].push(to);
                indegree[to] += 1;
            }
            let mut ready = VecDeque::new();
            for (index, degree) in indegree.iter().enumerate() {
                if *degree == 0 {
                    ready.push_back(index);
                }
            }
            let mut order = Vec::with_capacity(dag.stages.len());
            while let Some(index) = ready.pop_front() {
                order.push(index);
                for &next in &adjacency[index] {
                    indegree[next] -= 1;
                    if indegree[next] == 0 {
                        ready.push_back(next);
                    }
                }
            }
            if order.len() != dag.stages.len() {
                return Err(SchedulingError::InvalidInput);
            }
            Ok(order)
        }

        fn load_blueprint(
            connection: &Connection,
            service_uuid: &str,
        ) -> Result<ServiceBlueprint, SchedulingError> {
            parse_uuid(service_uuid)?;
            let (name, price, currency, dag_json) = connection
                .query_row(
                    "SELECT name, base_price_minor_units, currency_code, stages_dag_json
                     FROM wabi_service_blueprints
                     WHERE service_uuid = ?1 AND is_active = 1",
                    [service_uuid],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    },
                )
                .optional()?
                .ok_or(SchedulingError::NotFound)?;
            let dag: ServiceDag =
                serde_json::from_str(&dag_json).map_err(|_| SchedulingError::Database)?;
            let topological_order = validate_dag(&dag).map_err(|_| SchedulingError::Database)?;
            Ok(ServiceBlueprint {
                service_uuid: service_uuid.to_owned(),
                name,
                base_price_minor_units: price,
                currency_code: currency,
                dag,
                topological_order,
            })
        }

        #[derive(Clone)]
        struct PlannedInterval {
            resource_uuid: String,
            start_ms: i64,
            end_ms: i64,
            segment_uuid: String,
        }

        fn plan_dag(
            blueprint: &ServiceBlueprint,
            index: &ScheduleIndex,
            requested_start_ms: i64,
            horizon_end_ms: i64,
            fixed_start_ms: Option<i64>,
        ) -> Result<Vec<AppointmentSegment>, SchedulingError> {
            if requested_start_ms < 0 || horizon_end_ms <= requested_start_ms {
                return Err(SchedulingError::InvalidInput);
            }
            let mut planned = Vec::<AppointmentSegment>::with_capacity(blueprint.dag.stages.len());
            let mut local_occupancies = Vec::<PlannedInterval>::new();
            let mut stage_positions = HashMap::<&str, usize>::new();

            for (position, stage_index) in blueprint.topological_order.iter().copied().enumerate() {
                let stage = &blueprint.dag.stages[stage_index];
                let mut earliest = requested_start_ms;
                let mut latest = horizon_end_ms.saturating_sub(stage.duration_ms + stage.cleanup_buffer_ms);
                let incoming = blueprint
                    .dag
                    .constraints
                    .iter()
                    .filter(|constraint| constraint.to_stage == stage.stage_id)
                    .collect::<Vec<_>>();
                for constraint in &incoming {
                    let parent_position = *stage_positions
                        .get(constraint.from_stage.as_str())
                        .ok_or(SchedulingError::InvalidInput)?;
                    let parent = &planned[parent_position];
                    earliest = earliest.max(parent.end_epoch_ms.saturating_add(constraint.min_gap_ms));
                    if let Some(max_gap) = constraint.max_gap_ms {
                        latest = latest.min(parent.end_epoch_ms.saturating_add(max_gap));
                    }
                }
                if incoming.is_empty() {
                    if let Some(fixed_start) = fixed_start_ms {
                    earliest = earliest.max(fixed_start);
                    latest = latest.min(fixed_start);
                    }
                }
                if earliest > latest {
                    return Err(SchedulingError::NoAvailability);
                }
                let mut candidate = earliest;
                let mut allocation = None;
                while candidate <= latest {
                    if let Some(assignment) = resolve_stage_resources(
                        &stage.resources,
                        index,
                        &local_occupancies,
                        candidate,
                        stage.duration_ms,
                        stage.cleanup_buffer_ms,
                    )? {
                        allocation = Some(assignment);
                        break;
                    }
                    if fixed_start_ms.is_some() && incoming.is_empty() {
                        break;
                    }
                    candidate = candidate.saturating_add(SLOT_QUANTUM_MS);
                }
                let Some((staff, room, equipment)) = allocation else {
                    return Err(SchedulingError::NoAvailability);
                };
                let end_ms = candidate.saturating_add(stage.duration_ms);
                let segment = AppointmentSegment {
                    segment_uuid: Uuid::new_v4().to_string(),
                    stage_id: stage.stage_id.clone(),
                    stage_index: position,
                    start_epoch_ms: candidate,
                    end_epoch_ms: end_ms,
                    cleanup_buffer_ms: stage.cleanup_buffer_ms,
                    assigned_staff_uuid: staff,
                    assigned_room_uuid: room,
                    assigned_equipment_uuid: equipment,
                };
                for resource_uuid in segment_resource_ids(&segment).into_iter().flatten() {
                    local_occupancies.push(PlannedInterval {
                        resource_uuid,
                        start_ms: segment.start_epoch_ms,
                        end_ms: segment
                            .end_epoch_ms
                            .saturating_add(segment.cleanup_buffer_ms),
                        segment_uuid: segment.segment_uuid.clone(),
                    });
                }
                stage_positions.insert(stage.stage_id.as_str(), planned.len());
                planned.push(segment);
            }
            planned.sort_by_key(|segment| segment.stage_index);
            Ok(planned)
        }

        fn resolve_stage_resources(
            requirements: &StageResources,
            index: &ScheduleIndex,
            local: &[PlannedInterval],
            start_ms: i64,
            duration_ms: i64,
            cleanup_ms: i64,
        ) -> Result<Option<(Option<String>, Option<String>, Option<String>)>, SchedulingError> {
            let end_ms = start_ms
                .saturating_add(duration_ms)
                .saturating_add(cleanup_ms);
            let staff = choose_resource(
                &requirements.staff_candidates,
                index,
                local,
                start_ms,
                end_ms,
                ResourceType::is_staff,
            )?;
            if !requirements.staff_candidates.is_empty() && staff.is_none() {
                return Ok(None);
            }
            let room = choose_resource(
                &requirements.room_candidates,
                index,
                local,
                start_ms,
                end_ms,
                ResourceType::is_room,
            )?;
            if !requirements.room_candidates.is_empty() && room.is_none() {
                return Ok(None);
            }
            let equipment = choose_resource(
                &requirements.equipment_candidates,
                index,
                local,
                start_ms,
                end_ms,
                ResourceType::is_equipment,
            )?;
            if !requirements.equipment_candidates.is_empty() && equipment.is_none() {
                return Ok(None);
            }
            Ok(Some((staff, room, equipment)))
        }

        fn choose_resource(
            candidates: &[String],
            index: &ScheduleIndex,
            local: &[PlannedInterval],
            start_ms: i64,
            end_ms: i64,
            expected_type: fn(ResourceType) -> bool,
        ) -> Result<Option<String>, SchedulingError> {
            for resource_uuid in candidates {
                let Some(resource) = index.resources.get(resource_uuid) else {
                    continue;
                };
                if !expected_type(resource.resource_type) {
                    return Err(SchedulingError::InvalidInput);
                }
                if resource.working_hours.iter().any(|hours| hours.contains(start_ms, end_ms))
                    && !index.resource_conflicts(resource_uuid, start_ms, end_ms)
                    && !local.iter().any(|interval| {
                        interval.resource_uuid == *resource_uuid
                            && start_ms < interval.end_ms
                            && interval.start_ms < end_ms
                    })
                {
                    return Ok(Some(resource.resource_uuid.clone()));
                }
            }
            Ok(None)
        }

        fn segment_resource_ids(segment: &AppointmentSegment) -> [Option<String>; 3] {
            [
                segment.assigned_staff_uuid.clone(),
                segment.assigned_room_uuid.clone(),
                segment.assigned_equipment_uuid.clone(),
            ]
        }

        fn insert_segment(
            transaction: &Transaction<'_>,
            appointment_uuid: &str,
            segment: &AppointmentSegment,
        ) -> Result<(), SchedulingError> {
            transaction.execute(
                "INSERT INTO wabi_appointment_segments (
                    segment_uuid, appointment_uuid, stage_id, stage_index,
                    start_epoch_ms, end_epoch_ms, cleanup_buffer_ms,
                    assigned_staff_uuid, assigned_room_uuid, assigned_equipment_uuid
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    segment.segment_uuid,
                    appointment_uuid,
                    segment.stage_id,
                    segment.stage_index as i64,
                    segment.start_epoch_ms,
                    segment.end_epoch_ms,
                    segment.cleanup_buffer_ms,
                    segment.assigned_staff_uuid,
                    segment.assigned_room_uuid,
                    segment.assigned_equipment_uuid
                ],
            )?;
            Ok(())
        }

        fn has_persisted_conflict(
            transaction: &Transaction<'_>,
            segments: &[AppointmentSegment],
            excluded_appointment_uuid: Option<&str>,
        ) -> Result<bool, SchedulingError> {
            for segment in segments {
                let occupied_end = segment
                    .end_epoch_ms
                    .saturating_add(segment.cleanup_buffer_ms);
                for resource_uuid in segment_resource_ids(segment).into_iter().flatten() {
                    let exists: bool = transaction.query_row(
                        "SELECT EXISTS(
                            SELECT 1 FROM wabi_appointment_segments AS s
                            JOIN wabi_appointments AS a USING (appointment_uuid)
                            WHERE a.status_state_machine NOT IN
                                ('cancelled', 'no_show', 'completed_pending_payment', 'settled')
                              AND (?3 IS NULL OR a.appointment_uuid <> ?3)
                              AND (
                                s.assigned_staff_uuid = ?1
                                OR s.assigned_room_uuid = ?1
                                OR s.assigned_equipment_uuid = ?1
                              )
                              AND s.start_epoch_ms < ?2
                              AND s.end_epoch_ms + s.cleanup_buffer_ms > ?4
                         )",
                        params![
                            resource_uuid,
                            occupied_end,
                            excluded_appointment_uuid,
                            segment.start_epoch_ms
                        ],
                        |row| row.get(0),
                    )?;
                    if exists {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }

        fn receipt_payload(
            appointment_uuid: &str,
            client_uuid: &str,
            start_epoch_ms: i64,
            deposit_minor_units: i64,
        ) -> Vec<u8> {
            let mut payload = b"WABI_APPOINTMENT_RECEIPT_V1\0".to_vec();
            payload.extend_from_slice(appointment_uuid.as_bytes());
            payload.extend_from_slice(client_uuid.as_bytes());
            payload.extend_from_slice(&start_epoch_ms.to_be_bytes());
            payload.extend_from_slice(&deposit_minor_units.to_be_bytes());
            payload
        }

        fn reschedule_payload(
            appointment_uuid: &str,
            actor_user_uuid: &str,
            previous_start_ms: i64,
            next_start_ms: i64,
            occurred_at_ms: i64,
        ) -> Vec<u8> {
            let mut payload = b"WABI_APPOINTMENT_RESCHEDULE_V1\0".to_vec();
            payload.extend_from_slice(appointment_uuid.as_bytes());
            payload.extend_from_slice(actor_user_uuid.as_bytes());
            payload.extend_from_slice(&previous_start_ms.to_be_bytes());
            payload.extend_from_slice(&next_start_ms.to_be_bytes());
            payload.extend_from_slice(&occurred_at_ms.to_be_bytes());
            payload
        }

        pub fn verify_appointment_receipt(
            verifying_key_bytes: &[u8; 32],
            appointment_uuid: &str,
            client_uuid: &str,
            start_epoch_ms: i64,
            deposit_minor_units: i64,
            signature_base64: &str,
        ) -> Result<(), SchedulingError> {
            parse_uuid(appointment_uuid)?;
            parse_uuid(client_uuid)?;
            let verifying_key = VerifyingKey::from_bytes(verifying_key_bytes)
                .map_err(|_| SchedulingError::InvalidSignature)?;
            let signature_bytes = STANDARD
                .decode(signature_base64)
                .map_err(|_| SchedulingError::InvalidSignature)?;
            let signature = Signature::from_slice(&signature_bytes)
                .map_err(|_| SchedulingError::InvalidSignature)?;
            let payload = receipt_payload(
                appointment_uuid,
                client_uuid,
                start_epoch_ms,
                deposit_minor_units,
            );
            verifying_key
                .verify(&payload, &signature)
                .map_err(|_| SchedulingError::InvalidSignature)
        }

        fn client_no_show_history(
            transaction: &Transaction<'_>,
            client_uuid: &str,
        ) -> Result<(u32, u32), SchedulingError> {
            let (bookings, no_shows): (i64, i64) = transaction.query_row(
                "SELECT
                    SUM(CASE WHEN status_state_machine IN
                        ('settled', 'cancelled', 'no_show') THEN 1 ELSE 0 END),
                    SUM(CASE WHEN status_state_machine = 'no_show' THEN 1 ELSE 0 END)
                 FROM wabi_appointments WHERE client_uuid = ?1",
                [client_uuid],
                |row| Ok((row.get::<_, Option<i64>>(0)?.unwrap_or(0), row.get::<_, Option<i64>>(1)?.unwrap_or(0))),
            )?;
            Ok((
                u32::try_from(bookings).map_err(|_| SchedulingError::Database)?,
                u32::try_from(no_shows).map_err(|_| SchedulingError::Database)?,
            ))
        }

        fn append_ledger_entry(
            transaction: &Transaction<'_>,
            signing_key: &SigningKey,
            appointment_uuid: &str,
            entry_kind: &str,
            amount_minor_units: i64,
            currency_code: &str,
            actor_user_uuid: &str,
        ) -> Result<String, SchedulingError> {
            if amount_minor_units <= 0
                || !matches!(
                    entry_kind,
                    "service_charge" | "deposit_received" | "payment_received" | "refund"
                )
            {
                return Err(SchedulingError::LedgerInvariant);
            }
            let previous_hash: Option<Vec<u8>> = transaction
                .query_row(
                    "SELECT entry_hash FROM wabi_appointment_ledger_entries
                     WHERE appointment_uuid = ?1 ORDER BY rowid DESC LIMIT 1",
                    [appointment_uuid],
                    |row| row.get(0),
                )
                .optional()?;
            let entry_uuid = Uuid::new_v4().to_string();
            let created_at_epoch_ms = Utc::now().timestamp_millis();
            let payload = ledger_payload(
                &entry_uuid,
                appointment_uuid,
                entry_kind,
                amount_minor_units,
                currency_code,
                actor_user_uuid,
                created_at_epoch_ms,
                previous_hash.as_deref(),
            );
            let signature = signing_key.sign(&payload).to_bytes();
            let entry_hash: [u8; 32] = Sha256::digest(&payload).into();
            transaction.execute(
                "INSERT INTO wabi_appointment_ledger_entries (
                    ledger_entry_uuid, appointment_uuid, entry_kind, amount_minor_units,
                    currency_code, created_by_user, created_at_epoch_ms,
                    previous_entry_hash, entry_hash, entry_signature
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    entry_uuid,
                    appointment_uuid,
                    entry_kind,
                    amount_minor_units,
                    currency_code,
                    actor_user_uuid,
                    created_at_epoch_ms,
                    previous_hash,
                    entry_hash.as_slice(),
                    signature.as_slice()
                ],
            )?;
            Ok(entry_uuid)
        }

        fn ledger_payload(
            entry_uuid: &str,
            appointment_uuid: &str,
            entry_kind: &str,
            amount_minor_units: i64,
            currency_code: &str,
            actor_user_uuid: &str,
            created_at_epoch_ms: i64,
            previous_hash: Option<&[u8]>,
        ) -> Vec<u8> {
            let mut payload = b"WABI_APPOINTMENT_LEDGER_V1\0".to_vec();
            for value in [entry_uuid, appointment_uuid, entry_kind, currency_code, actor_user_uuid] {
                payload.extend_from_slice(&(value.len() as u32).to_be_bytes());
                payload.extend_from_slice(value.as_bytes());
            }
            payload.extend_from_slice(&amount_minor_units.to_be_bytes());
            payload.extend_from_slice(&created_at_epoch_ms.to_be_bytes());
            if let Some(hash) = previous_hash {
                payload.extend_from_slice(&(hash.len() as u32).to_be_bytes());
                payload.extend_from_slice(hash);
            } else {
                payload.extend_from_slice(&0_u32.to_be_bytes());
            }
            payload
        }

        fn transition_payload(
            appointment_uuid: &str,
            previous_state: &str,
            next_state: &str,
            actor_user_uuid: &str,
            occurred_at_epoch_ms: i64,
            ledger_entry_uuid: Option<&str>,
        ) -> Vec<u8> {
            let mut payload = b"WABI_APPOINTMENT_TRANSITION_V1\0".to_vec();
            for value in [
                appointment_uuid,
                previous_state,
                next_state,
                actor_user_uuid,
                ledger_entry_uuid.unwrap_or(""),
            ] {
                payload.extend_from_slice(&(value.len() as u32).to_be_bytes());
                payload.extend_from_slice(value.as_bytes());
            }
            payload.extend_from_slice(&occurred_at_epoch_ms.to_be_bytes());
            payload
        }

        fn transition_allowed(current: &AppointmentStatus, next: &AppointmentStatus) -> bool {
            matches!(
                (current, next),
                (AppointmentStatus::Booked, AppointmentStatus::Confirmed)
                    | (AppointmentStatus::Booked, AppointmentStatus::Cancelled)
                    | (AppointmentStatus::Booked, AppointmentStatus::NoShow)
                    | (AppointmentStatus::Confirmed, AppointmentStatus::Arrived)
                    | (AppointmentStatus::Confirmed, AppointmentStatus::Cancelled)
                    | (AppointmentStatus::Confirmed, AppointmentStatus::NoShow)
                    | (AppointmentStatus::Arrived, AppointmentStatus::InProgress)
                    | (
                        AppointmentStatus::InProgress,
                        AppointmentStatus::CompletedPendingPayment
                    )
                    | (
                        AppointmentStatus::CompletedPendingPayment,
                        AppointmentStatus::Settled
                    )
            )
        }

        fn load_appointment(
            connection: &Connection,
            appointment_uuid: &str,
        ) -> Result<AppointmentSummary, SchedulingError> {
            let (client_uuid, service_uuid, booking_reference, status, deposit_required,
                deposit_paid, probability, start, end) = connection.query_row(
                "SELECT client_uuid, service_uuid, booking_reference, status_state_machine,
                        deposit_required_minor_units, deposit_paid_minor_units,
                        no_show_probability, start_epoch_ms, end_epoch_ms
                 FROM wabi_appointments WHERE appointment_uuid = ?1",
                [appointment_uuid],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, f64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                )),
            )?;
            let mut statement = connection.prepare(
                "SELECT segment_uuid, stage_id, stage_index, start_epoch_ms, end_epoch_ms,
                        cleanup_buffer_ms, assigned_staff_uuid, assigned_room_uuid,
                        assigned_equipment_uuid
                 FROM wabi_appointment_segments WHERE appointment_uuid = ?1
                 ORDER BY stage_index",
            )?;
            let rows = statement.query_map([appointment_uuid], |row| {
                Ok(AppointmentSegment {
                    segment_uuid: row.get(0)?,
                    stage_id: row.get(1)?,
                    stage_index: row.get::<_, i64>(2)? as usize,
                    start_epoch_ms: row.get(3)?,
                    end_epoch_ms: row.get(4)?,
                    cleanup_buffer_ms: row.get(5)?,
                    assigned_staff_uuid: row.get(6)?,
                    assigned_room_uuid: row.get(7)?,
                    assigned_equipment_uuid: row.get(8)?,
                })
            })?;
            let segments = rows.collect::<Result<Vec<_>, _>>()?;
            Ok(AppointmentSummary {
                appointment_uuid: appointment_uuid.to_owned(),
                client_uuid,
                service_uuid,
                booking_reference,
                status_state_machine: AppointmentStatus::from_db(&status)?,
                deposit_required_minor_units: deposit_required,
                deposit_paid_minor_units: deposit_paid,
                no_show_probability: probability,
                start_epoch_ms: start,
                end_epoch_ms: end,
                segments,
            })
        }

        pub fn calculate_queue_waits(
            waiting: &[(i64, i64)],
            arrival_rate_per_hour: f64,
            service_rate_per_server_hour: f64,
            server_count: usize,
            active_services: &[ActiveService],
            now_epoch_ms: i64,
        ) -> Result<Vec<QueueWaitEstimate>, SchedulingError> {
            if !arrival_rate_per_hour.is_finite()
                || arrival_rate_per_hour < 0.0
                || !service_rate_per_server_hour.is_finite()
                || service_rate_per_server_hour <= 0.0
                || server_count == 0
                || server_count > 256
                || waiting.iter().any(|(_, duration)| *duration <= 0)
                || active_services.iter().any(|service| service.planned_duration_ms <= 0)
            {
                return Err(SchedulingError::InvalidInput);
            }
            let servers = server_count as f64;
            let system_capacity = servers * service_rate_per_server_hour;
            if arrival_rate_per_hour >= system_capacity {
                return Err(SchedulingError::InvalidInput);
            }
            let offered_load = arrival_rate_per_hour / service_rate_per_server_hour;
            let utilization = arrival_rate_per_hour / system_capacity;
            let mut partial_sum = 0.0;
            let mut term = 1.0;
            for index in 0..server_count {
                if index > 0 {
                    term *= offered_load / index as f64;
                }
                partial_sum += term;
            }
            let mut final_term = term * offered_load / servers;
            final_term /= 1.0 - utilization;
            let wait_probability = final_term / (partial_sum + final_term);
            let mmc_wait_ms = if arrival_rate_per_hour == 0.0 {
                0.0
            } else {
                wait_probability / (system_capacity - arrival_rate_per_hour) * 3_600_000.0
            };
            let active_remaining_ms = active_services.iter().fold(0_i64, |sum, service| {
                let elapsed = now_epoch_ms.saturating_sub(service.started_at_epoch_ms).max(0);
                sum.saturating_add(service.planned_duration_ms.saturating_sub(elapsed).max(0))
            });
            let base_wait_ms = mmc_wait_ms + active_remaining_ms as f64 / servers;
            let mut cumulative_ahead_ms = 0_i64;
            let mut estimates = Vec::with_capacity(waiting.len());
            for (ticket_number, duration_ms) in waiting {
                let wait_ms = base_wait_ms + cumulative_ahead_ms as f64 / servers;
                estimates.push(QueueWaitEstimate {
                    ticket_number: *ticket_number,
                    estimated_wait_ms: wait_ms.min(i64::MAX as f64).max(0.0) as i64,
                });
                cumulative_ahead_ms = cumulative_ahead_ms.saturating_add(*duration_ms);
            }
            Ok(estimates)
        }

        pub fn little_law_wait_ms(queue_population: usize, arrival_rate_per_hour: f64) -> Option<f64> {
            if !arrival_rate_per_hour.is_finite() || arrival_rate_per_hour <= 0.0 {
                return None;
            }
            Some(queue_population as f64 / arrival_rate_per_hour * 3_600_000.0)
        }

        pub(crate) fn app_error(error: SchedulingError) -> crate::AppError {
            match error {
                SchedulingError::InvalidInput => crate::AppError::InvalidInput,
                SchedulingError::NoAvailability => crate::AppError::NoAvailability,
                SchedulingError::InvalidTransition => crate::AppError::InvalidTransition,
                SchedulingError::LedgerInvariant | SchedulingError::InvalidSignature => {
                    crate::AppError::IntegrityViolation
                }
                SchedulingError::NotFound => crate::AppError::SchedulingRecordNotFound,
                SchedulingError::Inventory(error) => crate::inventory::app_error(error),
                SchedulingError::Database | SchedulingError::LockUnavailable => {
                    crate::AppError::DatabaseUnavailable
                }
            }
        }

        fn validate_segment_constraints(
            dag: &ServiceDag,
            segments: &[AppointmentSegment],
        ) -> Result<(), SchedulingError> {
            let by_id = segments
                .iter()
                .map(|segment| (segment.stage_id.as_str(), segment))
                .collect::<HashMap<_, _>>();
            for constraint in &dag.constraints {
                let parent = by_id
                    .get(constraint.from_stage.as_str())
                    .ok_or(SchedulingError::InvalidInput)?;
                let child = by_id
                    .get(constraint.to_stage.as_str())
                    .ok_or(SchedulingError::InvalidInput)?;
                let gap = child.start_epoch_ms.saturating_sub(parent.end_epoch_ms);
                if gap < constraint.min_gap_ms
                    || constraint.max_gap_ms.is_some_and(|maximum| gap > maximum)
                {
                    return Err(SchedulingError::NoAvailability);
                }
            }
            Ok(())
        }

        fn validate_and_add_segments(
            index: &mut ScheduleIndex,
            appointment_uuid: &str,
            segments: &[AppointmentSegment],
        ) -> Result<(), SchedulingError> {
            let mut local = Vec::<PlannedInterval>::new();
            for segment in segments {
                if segment.start_epoch_ms < Utc::now().timestamp_millis()
                    || segment.end_epoch_ms <= segment.start_epoch_ms
                    || segment.cleanup_buffer_ms < 0
                {
                    return Err(SchedulingError::InvalidInput);
                }
                let occupied_end = segment
                    .end_epoch_ms
                    .saturating_add(segment.cleanup_buffer_ms);
                for resource_uuid in segment_resource_ids(segment).into_iter().flatten() {
                    let resource = index
                        .resources
                        .get(&resource_uuid)
                        .ok_or(SchedulingError::NotFound)?;
                    if !resource
                        .working_hours
                        .iter()
                        .any(|hours| hours.contains(segment.start_epoch_ms, occupied_end))
                        || index.resource_conflicts(&resource_uuid, segment.start_epoch_ms, occupied_end)
                        || local.iter().any(|interval| {
                            interval.resource_uuid == resource_uuid
                                && segment.start_epoch_ms < interval.end_ms
                                && interval.start_ms < occupied_end
                        })
                    {
                        return Err(SchedulingError::NoAvailability);
                    }
                    local.push(PlannedInterval {
                        resource_uuid,
                        start_ms: segment.start_epoch_ms,
                        end_ms: occupied_end,
                        segment_uuid: segment.segment_uuid.clone(),
                    });
                }
            }
            for interval in local {
                let occupancy = Occupancy {
                    resource_uuid: interval.resource_uuid,
                    start_ms: interval.start_ms,
                    occupied_end_ms: interval.end_ms,
                    segment_uuid: interval.segment_uuid,
                    appointment_uuid: appointment_uuid.to_owned(),
                };
                index.insert_occupancy(occupancy);
            }
            Ok(())
        }

        fn score_slot(
            segments: &[AppointmentSegment],
            index: &ScheduleIndex,
            minimum_service_gap_ms: i64,
        ) -> Option<f64> {
            let mut before_cost = 0.0;
            let mut after_cost = 0.0;
            let mut resource_ids = HashSet::new();
            let mut planned_durations = HashMap::<String, i64>::new();
            for segment in segments {
                let occupied_end = segment
                    .end_epoch_ms
                    .saturating_add(segment.cleanup_buffer_ms);
                for resource_uuid in segment_resource_ids(segment).into_iter().flatten() {
                    resource_ids.insert(resource_uuid.clone());
                    *planned_durations.entry(resource_uuid.clone()).or_default() +=
                        segment.cleanup_buffer_ms + segment.end_epoch_ms - segment.start_epoch_ms;
                    if let Some(tree) = index.trees.get(&resource_uuid) {
                        if let Some(previous) = tree.predecessor(segment.start_epoch_ms) {
                            let gap = segment
                                .start_epoch_ms
                                .saturating_sub(previous.occupied_end_ms);
                            before_cost += gap_penalty(gap, minimum_service_gap_ms)?;
                        }
                        if let Some(next) = tree.successor(occupied_end) {
                            let gap = next.start_ms.saturating_sub(occupied_end);
                            after_cost += gap_penalty(gap, minimum_service_gap_ms)?;
                        }
                    }
                }
            }
            let mut resource_loads = resource_ids
                .iter()
                .map(|resource_uuid| {
                    let existing = index
                        .trees
                        .get(resource_uuid)
                        .map_or(0, IntervalTree::total_occupied_ms);
                    (existing.saturating_add(*planned_durations.get(resource_uuid).unwrap_or(&0))
                        as f64)
                        / 3_600_000.0
                })
                .collect::<Vec<_>>();
            if resource_loads.is_empty() {
                resource_loads.push(0.0);
            }
            let mean = resource_loads.iter().sum::<f64>() / resource_loads.len() as f64;
            let load_variance = resource_loads
                .iter()
                .map(|load| (load - mean).powi(2))
                .sum::<f64>()
                / resource_loads.len() as f64;
            Some(before_cost + after_cost + 0.2 * load_variance)
        }

        fn gap_penalty(gap_ms: i64, minimum_service_gap_ms: i64) -> Option<f64> {
            if gap_ms < 0 {
                return None;
            }
            if gap_ms == 0 {
                return Some(-100.0);
            }
            if gap_ms < minimum_service_gap_ms {
                return None;
            }
            Some(gap_ms as f64 / 60_000.0)
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            fn empty_resources() -> StageResources {
                StageResources {
                    staff_candidates: Vec::new(),
                    room_candidates: Vec::new(),
                    equipment_candidates: Vec::new(),
                }
            }

            #[test]
            fn augmented_interval_tree_finds_conflicts_and_respects_touching_edges() {
                let mut tree = IntervalTree::default();
                tree.insert(Occupancy {
                    resource_uuid: "r".to_owned(),
                    start_ms: 10,
                    occupied_end_ms: 20,
                    segment_uuid: "a".to_owned(),
                    appointment_uuid: "appt-a".to_owned(),
                });
                tree.insert(Occupancy {
                    resource_uuid: "r".to_owned(),
                    start_ms: 30,
                    occupied_end_ms: 45,
                    segment_uuid: "b".to_owned(),
                    appointment_uuid: "appt-b".to_owned(),
                });
                assert_eq!(tree.overlaps(19, 21).len(), 1);
                assert!(tree.overlaps(20, 30).is_empty());
                assert_eq!(tree.predecessor(30).unwrap().occupied_end_ms, 20);
                assert_eq!(tree.successor(20).unwrap().start_ms, 30);
            }

            #[test]
            fn releasing_an_appointment_removes_its_resource_occupancy() {
                let mut index = ScheduleIndex::default();
                for (appointment_uuid, start_ms) in [("cancelled", 10), ("kept", 30)] {
                    index.insert_occupancy(Occupancy {
                        resource_uuid: "resource".to_owned(),
                        start_ms,
                        occupied_end_ms: start_ms + 10,
                        segment_uuid: format!("segment-{appointment_uuid}"),
                        appointment_uuid: appointment_uuid.to_owned(),
                    });
                }

                index.remove_appointment("cancelled");

                assert!(!index.resource_conflicts("resource", 10, 20));
                assert!(index.resource_conflicts("resource", 30, 40));
            }

            #[test]
            fn validates_cycles_in_service_stage_graphs() {
                let dag = ServiceDag {
                    stages: vec![
                        ServiceStage {
                            stage_id: "apply".to_owned(),
                            duration_ms: 10,
                            cleanup_buffer_ms: 0,
                            resources: empty_resources(),
                        },
                        ServiceStage {
                            stage_id: "wash".to_owned(),
                            duration_ms: 10,
                            cleanup_buffer_ms: 0,
                            resources: empty_resources(),
                        },
                    ],
                    constraints: vec![
                        StageConstraint {
                            from_stage: "apply".to_owned(),
                            to_stage: "wash".to_owned(),
                            min_gap_ms: 5,
                            max_gap_ms: Some(20),
                        },
                        StageConstraint {
                            from_stage: "wash".to_owned(),
                            to_stage: "apply".to_owned(),
                            min_gap_ms: 5,
                            max_gap_ms: Some(20),
                        },
                    ],
                };
                assert!(matches!(
                    validate_dag(&dag),
                    Err(SchedulingError::InvalidInput)
                ));
            }

            #[test]
            fn beta_binomial_logistic_model_is_bounded_and_validated() {
                let model = NoShowModel::default();
                let probability = model
                    .probability(NoShowFeatures {
                        past_bookings: 4,
                        past_no_shows: 2,
                        lead_time_days: 14.0,
                        deposit_ratio: 0.2,
                        weather_or_weekend: true,
                    })
                    .unwrap();
                assert!((0.0..=1.0).contains(&probability));
                assert!(model
                    .probability(NoShowFeatures {
                        past_bookings: 1,
                        past_no_shows: 2,
                        lead_time_days: 1.0,
                        deposit_ratio: 0.0,
                        weather_or_weekend: false,
                    })
                    .is_err());
            }

            #[test]
            fn queue_wait_uses_capacity_and_progress_adjustment() {
                let estimates = calculate_queue_waits(
                    &[(3, 10 * 60_000), (4, 20 * 60_000)],
                    2.0,
                    3.0,
                    2,
                    &[ActiveService {
                        started_at_epoch_ms: 1_000,
                        planned_duration_ms: 30 * 60_000,
                    }],
                    11 * 60_000,
                )
                .unwrap();
                assert_eq!(estimates.len(), 2);
                assert!(estimates[0].estimated_wait_ms > 0);
                assert!(estimates[1].estimated_wait_ms > estimates[0].estimated_wait_ms);
                assert!(little_law_wait_ms(4, 2.0).is_some());
            }
        }
#[derive(Debug, Clone, Serialize)]
pub struct SlotRecommendation {
    pub start_epoch_ms: i64,
    pub end_epoch_ms: i64,
    pub penalty_cost: f64,
    pub assigned_resource_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueWaitEstimate {
    pub ticket_number: i64,
    pub estimated_wait_ms: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct ActiveService {
    pub started_at_epoch_ms: i64,
    pub planned_duration_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueStage {
    Waiting,
    Called,
    InService,
    Completed,
    Left,
}

impl QueueStage {
    fn as_db(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Called => "called",
            Self::InService => "in_service",
            Self::Completed => "completed",
            Self::Left => "left",
        }
    }

    fn from_db(value: &str) -> Result<Self, SchedulingError> {
        match value {
            "waiting" => Ok(Self::Waiting),
            "called" => Ok(Self::Called),
            "in_service" => Ok(Self::InService),
            "completed" => Ok(Self::Completed),
            "left" => Ok(Self::Left),
            _ => Err(SchedulingError::Database),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueTicket {
    pub ticket_number: i64,
    pub priority_score: f64,
    pub arrival_epoch_ms: i64,
    pub estimated_service_duration_ms: i64,
    pub current_stage: QueueStage,
}

impl AppointmentEngine {
    pub fn new(
        database: DatabaseState,
        signing_key_bytes: [u8; 32],
    ) -> Result<Self, SchedulingError> {
        let signing_key = SigningKey::from_bytes(&signing_key_bytes);
        let mut index = ScheduleIndex::default();
        let connection = database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        {
            let mut statement = connection.prepare(
                "SELECT resource_uuid, resource_type, working_hours_json
                 FROM wabi_resources WHERE is_active = 1",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (resource_uuid, resource_type, hours_json) = row?;
                let working_hours: Vec<WorkingHours> = serde_json::from_str(&hours_json)
                    .map_err(|_| SchedulingError::Database)?;
                index.resources.insert(
                    resource_uuid.clone(),
                    Resource {
                        resource_uuid,
                        resource_type: ResourceType::from_db(&resource_type)?,
                        working_hours,
                    },
                );
            }
        }
        let now_ms = Utc::now().timestamp_millis();
        {
            let mut statement = connection.prepare(
                "SELECT s.segment_uuid, s.appointment_uuid, s.start_epoch_ms,
                        s.end_epoch_ms, s.cleanup_buffer_ms,
                        s.assigned_staff_uuid, s.assigned_room_uuid,
                        s.assigned_equipment_uuid
                 FROM wabi_appointment_segments AS s
                 JOIN wabi_appointments AS a USING (appointment_uuid)
                 WHERE a.status_state_machine NOT IN
                    ('cancelled', 'no_show', 'completed_pending_payment', 'settled')
                   AND s.end_epoch_ms + s.cleanup_buffer_ms > ?1",
            )?;
            let rows = statement.query_map([now_ms], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?;
            for row in rows {
                let (segment_id, appointment_id, start, end, cleanup, staff, room, equipment) =
                    row?;
                for resource_uuid in [staff, room, equipment].into_iter().flatten() {
                    index.insert_occupancy(Occupancy {
                        resource_uuid,
                        start_ms: start,
                        occupied_end_ms: end.saturating_add(cleanup),
                        segment_uuid: segment_id.clone(),
                        appointment_uuid: appointment_id.clone(),
                    });
                }
            }
        }
        drop(connection);
        Ok(Self {
            database,
            signing_key,
            index: Mutex::new(index),
        })
    }

    pub fn verifying_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn verify_ledger_chain(&self, appointment_uuid: &str) -> Result<(), SchedulingError> {
        parse_uuid(appointment_uuid)?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT ledger_entry_uuid, entry_kind, amount_minor_units, currency_code,
                    created_by_user, created_at_epoch_ms, previous_entry_hash,
                    entry_hash, entry_signature
             FROM wabi_appointment_ledger_entries
             WHERE appointment_uuid = ?1 ORDER BY rowid",
        )?;
        let rows = statement.query_map([appointment_uuid], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<Vec<u8>>>(6)?,
                row.get::<_, Vec<u8>>(7)?,
                row.get::<_, Vec<u8>>(8)?,
            ))
        })?;
        let entries = rows.collect::<Result<Vec<_>, _>>()?;
        let verifying_key = self.signing_key.verifying_key();
        let mut expected_previous: Option<Vec<u8>> = None;
        for (
            entry_uuid,
            kind,
            amount,
            currency,
            actor,
            created_at,
            previous,
            stored_hash,
            signature_bytes,
        ) in entries
        {
            if previous != expected_previous {
                return Err(SchedulingError::InvalidSignature);
            }
            let payload = ledger_payload(
                &entry_uuid,
                appointment_uuid,
                &kind,
                amount,
                &currency,
                &actor,
                created_at,
                previous.as_deref(),
            );
            let computed_hash: [u8; 32] = Sha256::digest(&payload).into();
            if stored_hash.as_slice() != computed_hash.as_slice() {
                return Err(SchedulingError::InvalidSignature);
            }
            let signature = Signature::from_slice(&signature_bytes)
                .map_err(|_| SchedulingError::InvalidSignature)?;
            verifying_key
                .verify(&payload, &signature)
                .map_err(|_| SchedulingError::InvalidSignature)?;
            expected_previous = Some(stored_hash);
        }
        Ok(())
    }

    pub fn create_resource(&self, input: NewResource) -> Result<String, SchedulingError> {
        if input.name.trim().is_empty()
            || input.name.len() > 160
            || input.hourly_cost_rate_minor_units < 0
            || input.currency_code.len() != 3
            || !input.currency_code.bytes().all(|byte| byte.is_ascii_uppercase())
            || input.working_hours.is_empty()
        {
            return Err(SchedulingError::InvalidInput);
        }
        for hours in &input.working_hours {
            hours.validate()?;
        }
        let resource_uuid = Uuid::new_v4().to_string();
        let working_hours_json = serde_json::to_string(&input.working_hours)
            .map_err(|_| SchedulingError::InvalidInput)?;
        let mut index = self
            .index
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        connection.execute(
            "INSERT INTO wabi_resources (
                resource_uuid, name, resource_type, working_hours_json,
                hourly_cost_rate_minor_units, currency_code
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                resource_uuid,
                input.name.trim(),
                input.resource_type.as_db(),
                working_hours_json,
                input.hourly_cost_rate_minor_units,
                input.currency_code
            ],
        )?;
        index.resources.insert(
            resource_uuid.clone(),
            Resource {
                resource_uuid: resource_uuid.clone(),
                resource_type: input.resource_type,
                working_hours: input.working_hours,
            },
        );
        Ok(resource_uuid)
    }

    pub fn list_resources(&self) -> Result<Vec<ResourceSummary>, SchedulingError> {
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT resource_uuid, name, resource_type, working_hours_json,
                    hourly_cost_rate_minor_units, currency_code
             FROM wabi_resources WHERE is_active = 1 ORDER BY resource_type, name",
        )?;
        let rows = statement.query_map([], |row| {
            let resource_type: String = row.get(2)?;
            let hours_json: String = row.get(3)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                resource_type,
                hours_json,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (resource_uuid, name, resource_type, hours, hourly_cost, currency) = row?;
            Ok(ResourceSummary {
                resource_uuid,
                name,
                resource_type: ResourceType::from_db(&resource_type)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?,
                working_hours: serde_json::from_str(&hours)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?,
                hourly_cost_rate_minor_units: hourly_cost,
                currency_code: currency,
            })
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()
        .map_err(SchedulingError::from)
    }

    pub fn create_service_blueprint(
        &self,
        input: NewServiceBlueprint,
    ) -> Result<String, SchedulingError> {
        if input.name.trim().is_empty()
            || input.name.len() > 160
            || input.tax_category.trim().is_empty()
            || input.tax_category.len() > 64
            || input.base_price_minor_units <= 0
            || input.currency_code.len() != 3
            || !input.currency_code.bytes().all(|byte| byte.is_ascii_uppercase())
        {
            return Err(SchedulingError::InvalidInput);
        }
        let order = validate_dag(&input.dag)?;
        let _ = order;
        let dag_json =
            serde_json::to_string(&input.dag).map_err(|_| SchedulingError::InvalidInput)?;
        let service_uuid = Uuid::new_v4().to_string();
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        connection.execute(
            "INSERT INTO wabi_service_blueprints (
                service_uuid, name, base_price_minor_units, tax_category,
                currency_code, stages_dag_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                service_uuid,
                input.name.trim(),
                input.base_price_minor_units,
                input.tax_category.trim(),
                input.currency_code,
                dag_json
            ],
        )?;
        Ok(service_uuid)
    }

    pub fn list_service_blueprints(
        &self,
    ) -> Result<Vec<ServiceBlueprintSummary>, SchedulingError> {
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT service_uuid, name, base_price_minor_units, tax_category,
                    currency_code, stages_dag_json
             FROM wabi_service_blueprints WHERE is_active = 1 ORDER BY name",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (service_uuid, name, price, tax, currency, dag_json) = row?;
            Ok(ServiceBlueprintSummary {
                service_uuid,
                name,
                base_price_minor_units: price,
                tax_category: tax,
                currency_code: currency,
                dag: serde_json::from_str(&dag_json)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?,
            })
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()
        .map_err(SchedulingError::from)
    }

    pub fn find_optimal_slots(
        &self,
        service_uuid: &str,
        window_start_ms: i64,
        window_end_ms: i64,
        minimum_service_gap_ms: i64,
        limit: usize,
    ) -> Result<Vec<SlotRecommendation>, SchedulingError> {
        parse_uuid(service_uuid)?;
        if window_start_ms < Utc::now().timestamp_millis()
            || window_end_ms <= window_start_ms
            || window_end_ms.saturating_sub(window_start_ms) > MAX_PLANNING_HORIZON_MS
            || minimum_service_gap_ms < 0
            || limit == 0
        {
            return Err(SchedulingError::InvalidInput);
        }
        let index = self
            .index
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let blueprint = load_blueprint(&connection, service_uuid)?;
        let mut recommendations = Vec::new();
        let mut start = window_start_ms;
        while start < window_end_ms {
            if let Ok(segments) = plan_dag(
                &blueprint,
                &index,
                start,
                window_end_ms,
                Some(start),
            ) {
                if let Some(penalty_cost) =
                    score_slot(&segments, &index, minimum_service_gap_ms)
                {
                    if let (Some(first), Some(last)) = (
                        segments.iter().map(|segment| segment.start_epoch_ms).min(),
                        segments.iter().map(|segment| segment.end_epoch_ms).max(),
                    ) {
                        let mut assigned_resource_ids = segments
                            .iter()
                            .flat_map(segment_resource_ids)
                            .flatten()
                            .collect::<Vec<_>>();
                        assigned_resource_ids.sort();
                        assigned_resource_ids.dedup();
                        recommendations.push(SlotRecommendation {
                            start_epoch_ms: first,
                            end_epoch_ms: last,
                            penalty_cost,
                            assigned_resource_ids,
                        });
                    }
                }
            }
            start = start.saturating_add(SLOT_QUANTUM_MS);
        }
        recommendations.sort_by(|left, right| {
            left.penalty_cost
                .total_cmp(&right.penalty_cost)
                .then_with(|| left.start_epoch_ms.cmp(&right.start_epoch_ms))
        });
        recommendations.dedup_by_key(|slot| slot.start_epoch_ms);
        recommendations.truncate(limit.min(100));
        Ok(recommendations)
    }

    pub fn book_appointment(
        &self,
        request: BookingRequest,
        model: NoShowModel,
    ) -> Result<BookedAppointment, SchedulingError> {
        parse_uuid(&request.client_uuid)?;
        parse_uuid(&request.creator_user_uuid)?;
        if request.requested_start_epoch_ms < Utc::now().timestamp_millis()
            || request.deposit_required_minor_units < 0
            || request.deposit_paid_minor_units < 0
            || request.deposit_paid_minor_units > request.deposit_required_minor_units
        {
            return Err(SchedulingError::InvalidInput);
        }

        let mut index = self
            .index
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let blueprint = load_blueprint(&transaction, &request.service_uuid)?;
        if blueprint.base_price_minor_units <= 0
            || request.deposit_required_minor_units > blueprint.base_price_minor_units
        {
            return Err(SchedulingError::InvalidInput);
        }
        let history = client_no_show_history(&transaction, &request.client_uuid)?;
        let booking_time = DateTime::<Utc>::from_timestamp_millis(request.requested_start_epoch_ms)
            .ok_or(SchedulingError::InvalidInput)?;
        let lead_time_days = request
            .requested_start_epoch_ms
            .saturating_sub(Utc::now().timestamp_millis()) as f64
            / 86_400_000.0;
        let deposit_ratio = (request.deposit_paid_minor_units as f64
            / blueprint.base_price_minor_units as f64)
            .clamp(0.0, 1.0);
        let probability = model.probability(NoShowFeatures {
            past_bookings: history.0,
            past_no_shows: history.1,
            lead_time_days,
            deposit_ratio,
            weather_or_weekend: booking_time.weekday().num_days_from_monday() >= 5,
        })?;
        let high_risk = probability > 0.35;
        let minimum_risk_deposit = if high_risk {
            blueprint.base_price_minor_units.saturating_mul(2) / 10
        } else {
            0
        };
        let deposit_required = request
            .deposit_required_minor_units
            .max(minimum_risk_deposit);
        if request.deposit_paid_minor_units > deposit_required {
            return Err(SchedulingError::InvalidInput);
        }
        let horizon = request
            .requested_start_epoch_ms
            .saturating_add(MAX_PLANNING_HORIZON_MS);
        let segments = plan_dag(
            &blueprint,
            &index,
            request.requested_start_epoch_ms,
            horizon,
            None,
        )?;
        if has_persisted_conflict(&transaction, &segments, None)? {
            return Err(SchedulingError::NoAvailability);
        }
        let appointment_uuid = Uuid::new_v4().to_string();
        let booking_reference = format!("W-{}", Uuid::new_v4().simple().to_string()[..10].to_uppercase());
        let start = segments
            .iter()
            .map(|segment| segment.start_epoch_ms)
            .min()
            .ok_or(SchedulingError::InvalidInput)?;
        let end = segments
            .iter()
            .map(|segment| segment.end_epoch_ms)
            .max()
            .ok_or(SchedulingError::InvalidInput)?;
        let receipt_payload = receipt_payload(
            &appointment_uuid,
            &request.client_uuid,
            start,
            deposit_required,
        );
        let receipt_signature = self.signing_key.sign(&receipt_payload).to_bytes();
        transaction.execute(
            "INSERT INTO wabi_appointments (
                appointment_uuid, client_uuid, service_uuid, booking_reference,
                deposit_required_minor_units, deposit_paid_minor_units,
                no_show_probability, cryptographic_receipt_signature,
                receipt_payload, created_by_user, start_epoch_ms, end_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                appointment_uuid,
                request.client_uuid,
                request.service_uuid,
                booking_reference,
                deposit_required,
                request.deposit_paid_minor_units,
                probability,
                receipt_signature.as_slice(),
                receipt_payload,
                request.creator_user_uuid,
                start,
                end
            ],
        )?;
        transaction.execute(
            "INSERT INTO wabi_appointment_receipts (
                receipt_uuid, appointment_uuid, receipt_payload,
                receipt_signature, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                Uuid::new_v4().to_string(),
                appointment_uuid,
                receipt_payload,
                receipt_signature.as_slice(),
                Utc::now().timestamp_millis()
            ],
        )?;
        for segment in &segments {
            insert_segment(&transaction, &appointment_uuid, segment)?;
        }
        if request.deposit_paid_minor_units > 0 {
            append_ledger_entry(
                &transaction,
                &self.signing_key,
                &appointment_uuid,
                "deposit_received",
                request.deposit_paid_minor_units,
                &blueprint.currency_code,
                &request.creator_user_uuid,
            )?;
        }
        transaction.commit()?;
        for segment in &segments {
            for resource_uuid in segment_resource_ids(segment).into_iter().flatten() {
                index.insert_occupancy(Occupancy {
                    resource_uuid,
                    start_ms: segment.start_epoch_ms,
                    occupied_end_ms: segment
                        .end_epoch_ms
                        .saturating_add(segment.cleanup_buffer_ms),
                    segment_uuid: segment.segment_uuid.clone(),
                    appointment_uuid: appointment_uuid.clone(),
                });
            }
        }
        let appointment = AppointmentSummary {
            appointment_uuid,
            client_uuid: request.client_uuid,
            service_uuid: request.service_uuid,
            booking_reference,
            status_state_machine: AppointmentStatus::Booked,
            deposit_required_minor_units: deposit_required,
            deposit_paid_minor_units: request.deposit_paid_minor_units,
            no_show_probability: probability,
            start_epoch_ms: start,
            end_epoch_ms: end,
            segments,
        };
        Ok(BookedAppointment {
            appointment,
            receipt_signature_base64: STANDARD.encode(receipt_signature),
            high_no_show_risk: high_risk,
        })
    }

    pub fn receive_deposit(
        &self,
        appointment_uuid: &str,
        actor_user_uuid: &str,
        amount_minor_units: i64,
    ) -> Result<i64, SchedulingError> {
        parse_uuid(appointment_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if amount_minor_units <= 0 {
            return Err(SchedulingError::InvalidInput);
        }
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (status, required, paid, currency): (String, i64, i64, String) = transaction
            .query_row(
                "SELECT a.status_state_machine, a.deposit_required_minor_units,
                        a.deposit_paid_minor_units, s.currency_code
                 FROM wabi_appointments AS a
                 JOIN wabi_service_blueprints AS s USING (service_uuid)
                 WHERE a.appointment_uuid = ?1",
                [appointment_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(SchedulingError::NotFound)?;
        if !matches!(status.as_str(), "booked" | "confirmed")
            || paid.saturating_add(amount_minor_units) > required
        {
            return Err(SchedulingError::LedgerInvariant);
        }
        append_ledger_entry(
            &transaction,
            &self.signing_key,
            appointment_uuid,
            "deposit_received",
            amount_minor_units,
            &currency,
            actor_user_uuid,
        )?;
        let updated = paid.saturating_add(amount_minor_units);
        transaction.execute(
            "UPDATE wabi_appointments SET deposit_paid_minor_units = ?1
             WHERE appointment_uuid = ?2",
            params![updated, appointment_uuid],
        )?;
        transaction.commit()?;
        Ok(updated)
    }

    pub fn reschedule_appointment(
        &self,
        appointment_uuid: &str,
        requested_start_epoch_ms: i64,
        actor_user_uuid: &str,
    ) -> Result<AppointmentSummary, SchedulingError> {
        parse_uuid(appointment_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if requested_start_epoch_ms < Utc::now().timestamp_millis() {
            return Err(SchedulingError::InvalidInput);
        }
        let mut index = self
            .index
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = load_appointment(&transaction, appointment_uuid)?;
        if !matches!(current.status_state_machine, AppointmentStatus::Booked) {
            return Err(SchedulingError::InvalidTransition);
        }
        let blueprint = load_blueprint(&transaction, &current.service_uuid)?;
        let delta = requested_start_epoch_ms.saturating_sub(current.start_epoch_ms);
        let moved_segments = current
            .segments
            .iter()
            .cloned()
            .map(|mut segment| {
                segment.start_epoch_ms = segment.start_epoch_ms.saturating_add(delta);
                segment.end_epoch_ms = segment.end_epoch_ms.saturating_add(delta);
                segment
            })
            .collect::<Vec<_>>();
        validate_segment_constraints(&blueprint.dag, &moved_segments)?;
        let mut next_index = index.without_appointment(appointment_uuid);
        validate_and_add_segments(&mut next_index, appointment_uuid, &moved_segments)?;
        if has_persisted_conflict(
            &transaction,
            &moved_segments,
            Some(appointment_uuid),
        )? {
            return Err(SchedulingError::NoAvailability);
        }
        let new_start = moved_segments
            .iter()
            .map(|segment| segment.start_epoch_ms)
            .min()
            .ok_or(SchedulingError::InvalidInput)?;
        let new_end = moved_segments
            .iter()
            .map(|segment| segment.end_epoch_ms)
            .max()
            .ok_or(SchedulingError::InvalidInput)?;
        let payload = receipt_payload(
            &current.appointment_uuid,
            &current.client_uuid,
            new_start,
            current.deposit_required_minor_units,
        );
        let signature = self.signing_key.sign(&payload).to_bytes();
        let occurred_at_epoch_ms = Utc::now().timestamp_millis();
        let event_signature = self.signing_key.sign(&reschedule_payload(
            appointment_uuid,
            actor_user_uuid,
            current.start_epoch_ms,
            new_start,
            occurred_at_epoch_ms,
        )).to_bytes();
        transaction.execute(
            "INSERT INTO wabi_appointment_reschedule_events (
                reschedule_uuid, appointment_uuid, actor_user_uuid,
                previous_start_epoch_ms, next_start_epoch_ms,
                occurred_at_epoch_ms, event_signature
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                Uuid::new_v4().to_string(),
                appointment_uuid,
                actor_user_uuid,
                current.start_epoch_ms,
                new_start,
                occurred_at_epoch_ms,
                event_signature.as_slice()
            ],
        )?;
        transaction.execute(
            "INSERT INTO wabi_appointment_receipts (
                receipt_uuid, appointment_uuid, receipt_payload,
                receipt_signature, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                Uuid::new_v4().to_string(),
                appointment_uuid,
                payload,
                signature.as_slice(),
                Utc::now().timestamp_millis()
            ],
        )?;
        transaction.execute(
            "UPDATE wabi_appointments
             SET start_epoch_ms = ?1, end_epoch_ms = ?2,
                 receipt_payload = ?3, cryptographic_receipt_signature = ?4
             WHERE appointment_uuid = ?5 AND status_state_machine = 'booked'",
            params![
                new_start,
                new_end,
                payload,
                signature.as_slice(),
                appointment_uuid
            ],
        )?;
        for segment in &moved_segments {
            transaction.execute(
                "UPDATE wabi_appointment_segments
                 SET start_epoch_ms = ?1, end_epoch_ms = ?2
                 WHERE segment_uuid = ?3",
                params![segment.start_epoch_ms, segment.end_epoch_ms, segment.segment_uuid],
            )?;
        }
        transaction.commit()?;
        *index = next_index;
        let mut updated = current;
        updated.start_epoch_ms = new_start;
        updated.end_epoch_ms = new_end;
        updated.segments = moved_segments;
        Ok(updated)
    }

    pub fn list_appointments(
        &self,
        start_epoch_ms: i64,
        end_epoch_ms: i64,
    ) -> Result<Vec<AppointmentSummary>, SchedulingError> {
        if start_epoch_ms < 0 || end_epoch_ms <= start_epoch_ms {
            return Err(SchedulingError::InvalidInput);
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let appointment_ids = {
            let mut statement = connection.prepare(
                "SELECT appointment_uuid FROM wabi_appointments
                 WHERE start_epoch_ms < ?2 AND end_epoch_ms > ?1
                   AND status_state_machine NOT IN ('cancelled', 'no_show')
                 ORDER BY start_epoch_ms",
            )?;
            let rows = statement.query_map(params![start_epoch_ms, end_epoch_ms], |row| {
                row.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        appointment_ids
            .iter()
            .map(|appointment_id| load_appointment(&connection, appointment_id))
            .collect()
    }

    pub fn transition_appointment(
        &self,
        appointment_uuid: &str,
        next: AppointmentStatus,
        actor_user_uuid: &str,
        payment_amount_minor_units: i64,
        inventory: &crate::inventory::InventoryEngine,
    ) -> Result<AppointmentStatus, SchedulingError> {
        parse_uuid(appointment_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if !inventory.shares_database(&self.database) {
            return Err(SchedulingError::InvalidInput);
        }
        let next_name = next.as_db();
        if payment_amount_minor_units < 0 {
            return Err(SchedulingError::InvalidInput);
        }
        let mut index = self
            .index
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (current, service_uuid, currency_code) = transaction
            .query_row(
                "SELECT a.status_state_machine, a.service_uuid, s.currency_code
                 FROM wabi_appointments AS a
                 JOIN wabi_service_blueprints AS s USING (service_uuid)
                 WHERE a.appointment_uuid = ?1",
                [appointment_uuid],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or(SchedulingError::NotFound)?;
        let current_status = AppointmentStatus::from_db(&current)?;
        if !transition_allowed(&current_status, &next) {
            return Err(SchedulingError::InvalidTransition);
        }
        if matches!(next, AppointmentStatus::Confirmed) {
            let (required, paid): (i64, i64) = transaction.query_row(
                "SELECT deposit_required_minor_units, deposit_paid_minor_units
                 FROM wabi_appointments WHERE appointment_uuid = ?1",
                [appointment_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if paid < required {
                return Err(SchedulingError::LedgerInvariant);
            }
        }
        let mut ledger_entry_id = None;
        if matches!(next, AppointmentStatus::CompletedPendingPayment) {
            inventory.backflush_appointment_tx(
                &transaction,
                appointment_uuid,
                actor_user_uuid,
                Utc::now().timestamp_millis(),
            )?;
            let charge: i64 = transaction.query_row(
                "SELECT base_price_minor_units FROM wabi_service_blueprints
                 WHERE service_uuid = ?1",
                [&service_uuid],
                |row| row.get(0),
            )?;
            if charge <= 0 {
                return Err(SchedulingError::LedgerInvariant);
            }
            ledger_entry_id = Some(append_ledger_entry(
                &transaction,
                &self.signing_key,
                appointment_uuid,
                "service_charge",
                charge,
                &currency_code,
                actor_user_uuid,
            )?);
        }
        if matches!(next, AppointmentStatus::Settled) {
            let balance: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(CASE
                   WHEN entry_kind IN ('service_charge', 'refund') THEN amount_minor_units
                   WHEN entry_kind IN ('deposit_received', 'payment_received') THEN -amount_minor_units
                   ELSE 0 END), 0)
                 FROM wabi_appointment_ledger_entries WHERE appointment_uuid = ?1",
                [appointment_uuid],
                |row| row.get(0),
            )?;
            if balance <= 0 || payment_amount_minor_units != balance {
                return Err(SchedulingError::LedgerInvariant);
            }
            ledger_entry_id = Some(append_ledger_entry(
                &transaction,
                &self.signing_key,
                appointment_uuid,
                "payment_received",
                payment_amount_minor_units,
                &currency_code,
                actor_user_uuid,
            )?);
        }
        let occurred_at_epoch_ms = Utc::now().timestamp_millis();
        let transition_id = Uuid::new_v4().to_string();
        let signed_payload = transition_payload(
            appointment_uuid,
            &current,
            next_name,
            actor_user_uuid,
            occurred_at_epoch_ms,
            ledger_entry_id.as_deref(),
        );
        let transition_signature = self.signing_key.sign(&signed_payload).to_bytes();
        transaction.execute(
            "INSERT INTO wabi_appointment_transitions (
                transition_uuid, appointment_uuid, previous_state, next_state,
                actor_user_uuid, occurred_at_epoch_ms, ledger_entry_uuid,
                transition_signature
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                transition_id,
                appointment_uuid,
                current,
                next_name,
                actor_user_uuid,
                occurred_at_epoch_ms,
                ledger_entry_id,
                transition_signature.as_slice()
            ],
        )?;
        transaction.execute(
            "UPDATE wabi_appointments SET status_state_machine = ?1
             WHERE appointment_uuid = ?2 AND status_state_machine = ?3",
            params![next_name, appointment_uuid, current],
        )?;
        transaction.commit()?;
        if matches!(
            next,
            AppointmentStatus::CompletedPendingPayment
                | AppointmentStatus::Settled
                | AppointmentStatus::Cancelled
                | AppointmentStatus::NoShow
        ) {
            index.remove_appointment(appointment_uuid);
        }
        Ok(next)
    }

    pub fn enqueue_walkin(
        &self,
        client_uuid: &str,
        estimated_service_duration_ms: i64,
        priority_score: f64,
        service_resource_uuid: Option<&str>,
    ) -> Result<i64, SchedulingError> {
        parse_uuid(client_uuid)?;
        if estimated_service_duration_ms <= 0 || !priority_score.is_finite() {
            return Err(SchedulingError::InvalidInput);
        }
        if let Some(resource_uuid) = service_resource_uuid {
            parse_uuid(resource_uuid)?;
        }
        let queue_uuid = Uuid::new_v4().to_string();
        let arrival_epoch_ms = Utc::now().timestamp_millis();
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let next_ticket: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(assigned_ticket_number), 0) + 1 FROM wabi_walkin_queue",
            [],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO wabi_walkin_queue (
                queue_uuid, client_uuid, priority_score, arrival_epoch_ms,
                estimated_service_duration_ms, assigned_ticket_number,
                service_resource_uuid
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                queue_uuid,
                client_uuid,
                priority_score,
                arrival_epoch_ms,
                estimated_service_duration_ms,
                next_ticket,
                service_resource_uuid
            ],
        )?;
        transaction.commit()?;
        Ok(next_ticket)
    }

    pub fn list_walkin_queue(&self) -> Result<Vec<QueueTicket>, SchedulingError> {
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT assigned_ticket_number, priority_score, arrival_epoch_ms,
                    estimated_service_duration_ms, current_stage
             FROM wabi_walkin_queue
             WHERE current_stage IN ('waiting', 'called', 'in_service')
             ORDER BY priority_score DESC, arrival_epoch_ms ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let stage: String = row.get(4)?;
            Ok(QueueTicket {
                ticket_number: row.get(0)?,
                priority_score: row.get(1)?,
                arrival_epoch_ms: row.get(2)?,
                estimated_service_duration_ms: row.get(3)?,
                current_stage: QueueStage::from_db(&stage)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(SchedulingError::from)
    }

    pub fn update_queue_stage(
        &self,
        ticket_number: i64,
        next_stage: QueueStage,
        service_resource_uuid: Option<&str>,
    ) -> Result<(), SchedulingError> {
        if ticket_number <= 0 {
            return Err(SchedulingError::InvalidInput);
        }
        if let Some(resource_uuid) = service_resource_uuid {
            parse_uuid(resource_uuid)?;
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let current: String = connection
            .query_row(
                "SELECT current_stage FROM wabi_walkin_queue
                 WHERE assigned_ticket_number = ?1",
                [ticket_number],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(SchedulingError::NotFound)?;
        let current_stage = QueueStage::from_db(&current)?;
        let allowed = matches!(
            (current_stage, next_stage),
            (QueueStage::Waiting, QueueStage::Called)
                | (QueueStage::Waiting, QueueStage::Left)
                | (QueueStage::Called, QueueStage::InService)
                | (QueueStage::Called, QueueStage::Left)
                | (QueueStage::InService, QueueStage::Completed)
        );
        if !allowed {
            return Err(SchedulingError::InvalidTransition);
        }
        connection.execute(
            "UPDATE wabi_walkin_queue
             SET current_stage = ?1,
                 service_started_epoch_ms = CASE
                    WHEN ?1 = 'in_service' THEN ?5
                    ELSE service_started_epoch_ms
                 END,
                 service_resource_uuid = COALESCE(?2, service_resource_uuid)
             WHERE assigned_ticket_number = ?3 AND current_stage = ?4",
            params![
                next_stage.as_db(),
                service_resource_uuid,
                ticket_number,
                current,
                Utc::now().timestamp_millis()
            ],
        )?;
        Ok(())
    }

    pub fn queue_wait_estimates(
        &self,
        arrival_rate_per_hour: f64,
        service_rate_per_server_hour: f64,
        server_count: usize,
        active_services: &[ActiveService],
        now_epoch_ms: i64,
    ) -> Result<Vec<QueueWaitEstimate>, SchedulingError> {
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| SchedulingError::LockUnavailable)?;
        let mut active = active_services.to_vec();
        {
            let mut active_statement = connection.prepare(
                "SELECT service_started_epoch_ms, estimated_service_duration_ms
                 FROM wabi_walkin_queue
                 WHERE current_stage = 'in_service'
                   AND service_started_epoch_ms IS NOT NULL",
            )?;
            let active_rows = active_statement.query_map([], |row| {
                Ok(ActiveService {
                    started_at_epoch_ms: row.get(0)?,
                    planned_duration_ms: row.get(1)?,
                })
            })?;
            active.extend(active_rows.collect::<Result<Vec<_>, _>>()?);
        }
        let mut statement = connection.prepare(
            "SELECT assigned_ticket_number, estimated_service_duration_ms
             FROM wabi_walkin_queue WHERE current_stage = 'waiting'
             ORDER BY priority_score DESC, arrival_epoch_ms ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let entries = rows.collect::<Result<Vec<_>, _>>()?;
        calculate_queue_waits(
            &entries,
            arrival_rate_per_hour,
            service_rate_per_server_hour,
            server_count,
            &active,
            now_epoch_ms,
        )
    }
}
