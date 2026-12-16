use crate::{database::DatabaseState, AppError};
use rusqlite::params;
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};
use thiserror::Error;

const DAYS_PER_YEAR: i64 = 365;
const SECONDS_PER_DAY: i64 = 86_400;
const INTERVAL_SMOOTHING_ALPHA: f64 = 0.3;

#[derive(Debug, Clone, Copy)]
pub struct CompletedActivity {
    pub occurred_at_unix_seconds: i64,
    pub event_kind: ActivityKind,
    pub net_amount_minor_units: i64,
}

#[derive(Debug, Clone, Copy)]
pub enum ActivityKind {
    Visit,
    Invoice,
}

#[derive(Debug, Clone)]
pub struct ClientActivityHistory {
    pub client_id: String,
    pub completed_activities: Vec<CompletedActivity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RfmSegment {
    DiamondVip,
    LoyalRegular,
    Promising,
    AtRisk,
    Hibernating,
}

impl RfmSegment {
    pub fn as_database_value(self) -> &'static str {
        match self {
            Self::DiamondVip => "diamond_vip",
            Self::LoyalRegular => "loyal_regular",
            Self::Promising => "promising",
            Self::AtRisk => "at_risk",
            Self::Hibernating => "hibernating",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientRfmMetrics {
    pub client_id: String,
    pub recency_days: u64,
    pub frequency_last_365_days: u64,
    pub monetary_minor_units: i64,
    pub recency_z_score: f64,
    pub frequency_z_score: f64,
    pub monetary_z_score: f64,
    pub composite_score: f64,
    pub segment: RfmSegment,
    pub average_intervisit_days: f64,
    pub churn_probability: f64,
}

#[derive(Debug, Error)]
pub enum IntelligenceError {
    #[error("invalid RFM parameters")]
    InvalidInput,
    #[error("local database operation failed")]
    Database,
    #[error("background worker could not be started")]
    WorkerStart,
}

impl From<rusqlite::Error> for IntelligenceError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

#[derive(Clone, Copy)]
struct RawMetrics {
    recency_days: f64,
    frequency: f64,
    monetary: f64,
    average_intervisit_days: f64,
    churn_probability: f64,
}

pub fn calculate_rfm(
    histories: &[ClientActivityHistory],
    now_unix_seconds: i64,
    default_intervisit_days: f64,
) -> Result<Vec<ClientRfmMetrics>, IntelligenceError> {
    if !default_intervisit_days.is_finite() || default_intervisit_days <= 0.0 {
        return Err(IntelligenceError::InvalidInput);
    }
    if histories.is_empty() {
        return Ok(Vec::new());
    }

    let mut raw = Vec::with_capacity(histories.len());
    for history in histories {
        let mut events = history.completed_activities.clone();
        events.sort_unstable_by_key(|activity| activity.occurred_at_unix_seconds);
        let last_activity = events
            .last()
            .map(|activity| activity.occurred_at_unix_seconds);
        let recency_days = last_activity
            .map(|last| now_unix_seconds.saturating_sub(last).max(0) as f64 / SECONDS_PER_DAY as f64)
            .unwrap_or(DAYS_PER_YEAR as f64);
        let frequency = events
            .iter()
            .filter(|activity| {
                activity.occurred_at_unix_seconds
                    >= now_unix_seconds.saturating_sub(DAYS_PER_YEAR * SECONDS_PER_DAY)
                    && activity.occurred_at_unix_seconds <= now_unix_seconds
            })
            .count() as f64;
        let monetary = events
            .iter()
            .filter(|activity| matches!(activity.event_kind, ActivityKind::Invoice))
            .fold(0_i64, |sum, activity| {
                sum.saturating_add(activity.net_amount_minor_units.max(0))
            });
        let intervals = events
            .windows(2)
            .map(|pair| {
                (pair[1].occurred_at_unix_seconds - pair[0].occurred_at_unix_seconds).max(0)
                    as f64
                    / SECONDS_PER_DAY as f64
            });
        let average_intervisit_days = intervals.fold(None, |average: Option<f64>, interval| {
            Some(match average {
                Some(previous) => {
                    INTERVAL_SMOOTHING_ALPHA * interval
                        + (1.0 - INTERVAL_SMOOTHING_ALPHA) * previous
                }
                None => interval,
            })
        });
        let average_intervisit_days =
            average_intervisit_days.unwrap_or(default_intervisit_days).max(1.0);
        let elapsed_days = recency_days;
        let churn_probability =
            (1.0 - (-(std::f64::consts::LN_2 * elapsed_days / average_intervisit_days)).exp())
                .clamp(0.0, 1.0);
        raw.push(RawMetrics {
            recency_days,
            frequency,
            monetary: monetary as f64,
            average_intervisit_days,
            churn_probability,
        });
    }

    let recency_z = z_scores(raw.iter().map(|value| (value.recency_days + 1.0).ln()));
    let frequency_z = z_scores(raw.iter().map(|value| (value.frequency + 1.0).ln()));
    let monetary_z = z_scores(raw.iter().map(|value| (value.monetary + 1.0).ln()));

    Ok(histories
        .iter()
        .zip(raw)
        .zip(recency_z.into_iter().zip(frequency_z).zip(monetary_z))
        .map(
            |((history, metrics), ((recency_z_score, frequency_z_score), monetary_z_score))| {
                let composite_score = -0.25 * recency_z_score
                    + 0.35 * frequency_z_score
                    + 0.40 * monetary_z_score;
                let segment = classify_segment(composite_score, recency_z_score, metrics.recency_days);
                ClientRfmMetrics {
                    client_id: history.client_id.clone(),
                    recency_days: metrics.recency_days.floor() as u64,
                    frequency_last_365_days: metrics.frequency as u64,
                    monetary_minor_units: metrics.monetary as i64,
                    recency_z_score,
                    frequency_z_score,
                    monetary_z_score,
                    composite_score,
                    segment,
                    average_intervisit_days: metrics.average_intervisit_days,
                    churn_probability: metrics.churn_probability,
                }
            },
        )
        .collect())
}

fn z_scores(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let values: Vec<f64> = values.collect();
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    let standard_deviation = variance.sqrt();
    if standard_deviation == 0.0 {
        return vec![0.0; values.len()];
    }
    values
        .into_iter()
        .map(|value| (value - mean) / standard_deviation)
        .collect()
}

fn classify_segment(
    composite_score: f64,
    recency_z_score: f64,
    recency_days: f64,
) -> RfmSegment {
    if recency_days >= 180.0 {
        RfmSegment::Hibernating
    } else if recency_z_score >= 1.0 {
        RfmSegment::AtRisk
    } else if composite_score >= 1.0 {
        RfmSegment::DiamondVip
    } else if composite_score >= 0.0 {
        RfmSegment::LoyalRegular
    } else if composite_score >= -0.75 {
        RfmSegment::Promising
    } else {
        RfmSegment::AtRisk
    }
}

pub fn refresh_rfm_segments(
    database: &DatabaseState,
    now_unix_seconds: i64,
    default_intervisit_days: f64,
) -> Result<Vec<ClientRfmMetrics>, IntelligenceError> {
    let mut connection = database
        .connection
        .lock()
        .map_err(|_| IntelligenceError::Database)?;
    let transaction = connection.transaction()?;

    let client_ids = {
        let mut statement = transaction.prepare("SELECT client_id FROM wabi_clients")?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    let mut histories: HashMap<String, Vec<CompletedActivity>> = client_ids
        .iter()
        .map(|client_id| (client_id.clone(), Vec::new()))
        .collect();

    {
        let mut statement = transaction.prepare(
            "SELECT client_id, event_kind, occurred_at, net_amount_minor_units
             FROM wabi_client_transactions
             WHERE status = 'completed'
             ORDER BY client_id, occurred_at",
        )?;
        let rows = statement.query_map([], |row| {
            let event_kind = match row.get::<_, String>(1)?.as_str() {
                "visit" => ActivityKind::Visit,
                "invoice" => ActivityKind::Invoice,
                _ => return Err(rusqlite::Error::InvalidQuery),
            };
            Ok((
                row.get::<_, String>(0)?,
                CompletedActivity {
                    occurred_at_unix_seconds: row.get(2)?,
                    event_kind,
                    net_amount_minor_units: row.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (client_id, activity) = row?;
            if let Some(history) = histories.get_mut(&client_id) {
                history.push(activity);
            }
        }
    }

    let histories = histories
        .into_iter()
        .map(|(client_id, completed_activities)| ClientActivityHistory {
            client_id,
            completed_activities,
        })
        .collect::<Vec<_>>();
    let metrics = calculate_rfm(&histories, now_unix_seconds, default_intervisit_days)?;
    {
        let mut statement = transaction.prepare(
            "UPDATE wabi_clients
             SET rfm_segment = ?1, churn_probability = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE client_id = ?3",
        )?;
        for metric in &metrics {
            statement.execute(params![
                metric.segment.as_database_value(),
                metric.churn_probability,
                metric.client_id,
            ])?;
        }
    }
    transaction.commit()?;
    Ok(metrics)
}

#[derive(Debug, Clone, Serialize)]
pub enum RfmWorkerMessage {
    Refreshed { updated_clients: usize },
    Failed { reason: String },
}

pub struct RfmWorker {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl RfmWorker {
    pub fn start(
        database: DatabaseState,
        interval: Duration,
        default_intervisit_days: f64,
    ) -> Result<(Self, Receiver<RfmWorkerMessage>), IntelligenceError> {
        if interval.is_zero()
            || !default_intervisit_days.is_finite()
            || default_intervisit_days <= 0.0
        {
            return Err(IntelligenceError::InvalidInput);
        }
        let (stop_sender, stop_receiver) = mpsc::channel::<()>();
        let (message_sender, message_receiver) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("wabi-rfm-refresh".to_owned())
            .spawn(move || {
                let mut initial_refresh = true;
                loop {
                    if !initial_refresh {
                        match stop_receiver.recv_timeout(interval) {
                            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                            Err(RecvTimeoutError::Timeout) => {}
                        }
                    }
                    initial_refresh = false;
                    let result = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|_| IntelligenceError::InvalidInput)
                        .and_then(|duration| {
                            i64::try_from(duration.as_secs())
                                .map_err(|_| IntelligenceError::InvalidInput)
                        })
                        .and_then(|now| {
                            refresh_rfm_segments(&database, now, default_intervisit_days)
                        });
                    let message = match result {
                        Ok(metrics) => RfmWorkerMessage::Refreshed {
                            updated_clients: metrics.len(),
                        },
                        Err(error) => RfmWorkerMessage::Failed {
                            reason: error.to_string(),
                        },
                    };
                    match message_sender.try_send(message) {
                        Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                        Err(mpsc::TrySendError::Disconnected(_)) => break,
                    }
                }
            })
            .map_err(|_| IntelligenceError::WorkerStart)?;
        Ok((
            Self {
                stop: stop_sender,
                thread: Some(thread),
            },
            message_receiver,
        ))
    }
}

impl Drop for RfmWorker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn app_error(error: IntelligenceError) -> AppError {
    match error {
        IntelligenceError::InvalidInput => AppError::InvalidInput,
        IntelligenceError::Database | IntelligenceError::WorkerStart => {
            AppError::DatabaseUnavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn churn_uses_exponential_survival_decay() {
        let now = 1_700_000_000;
        let history = ClientActivityHistory {
            client_id: "one".to_owned(),
            completed_activities: vec![
                CompletedActivity {
                    occurred_at_unix_seconds: now - 60 * SECONDS_PER_DAY,
                    event_kind: ActivityKind::Visit,
                    net_amount_minor_units: 0,
                },
                CompletedActivity {
                    occurred_at_unix_seconds: now,
                    event_kind: ActivityKind::Invoice,
                    net_amount_minor_units: 100,
                },
            ],
        };
        let metrics = calculate_rfm(&[history], now + 60 * SECONDS_PER_DAY, 30.0).unwrap();
        assert!((metrics[0].churn_probability - 0.5).abs() < 0.0001);
    }

    #[test]
    fn zero_variance_has_finite_zero_z_scores() {
        let now = 1_700_000_000;
        let histories = vec![
            ClientActivityHistory {
                client_id: "one".to_owned(),
                completed_activities: vec![],
            },
            ClientActivityHistory {
                client_id: "two".to_owned(),
                completed_activities: vec![],
            },
        ];
        let metrics = calculate_rfm(&histories, now, 30.0).unwrap();
        assert!(metrics.iter().all(|metric| {
            metric.recency_z_score == 0.0
                && metric.frequency_z_score == 0.0
                && metric.monetary_z_score == 0.0
        }));
    }
}
