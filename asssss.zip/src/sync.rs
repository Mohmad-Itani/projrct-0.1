use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct HlcTimestamp {
    pub physical_ms: i64,
    pub logical_counter: u32,
    pub node_id: String,
}

impl HlcTimestamp {
    pub fn encode_persisted(&self) -> Result<[u8; 12], HlcError> {
        if self.physical_ms < 0 {
            return Err(HlcError::InvalidPhysicalTime);
        }
        let mut encoded = [0_u8; 12];
        encoded[..8].copy_from_slice(&self.physical_ms.to_be_bytes());
        encoded[8..].copy_from_slice(&self.logical_counter.to_be_bytes());
        Ok(encoded)
    }

    pub fn decode_persisted(node_id: impl Into<String>, bytes: &[u8]) -> Result<Self, HlcError> {
        if bytes.len() != 12 {
            return Err(HlcError::InvalidEncodedTimestamp);
        }
        let physical_ms = i64::from_be_bytes(
            bytes[..8]
                .try_into()
                .map_err(|_| HlcError::InvalidEncodedTimestamp)?,
        );
        if physical_ms < 0 {
            return Err(HlcError::InvalidPhysicalTime);
        }
        let logical_counter = u32::from_be_bytes(
            bytes[8..]
                .try_into()
                .map_err(|_| HlcError::InvalidEncodedTimestamp)?,
        );
        let node_id = node_id.into();
        if node_id.trim().is_empty() {
            return Err(HlcError::EmptyNodeId);
        }
        Ok(Self {
            physical_ms,
            logical_counter,
            node_id,
        })
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum HlcError {
    #[error("physical time must be non-negative")]
    InvalidPhysicalTime,
    #[error("logical clock counter overflow")]
    CounterOverflow,
    #[error("node identifier must not be empty")]
    EmptyNodeId,
    #[error("persisted timestamp must contain exactly 12 bytes")]
    InvalidEncodedTimestamp,
}

pub struct HlcClock {
    node_id: String,
    last: HlcTimestamp,
}

impl HlcClock {
    pub fn new(node_id: impl Into<String>) -> Result<Self, HlcError> {
        let node_id = node_id.into();
        if node_id.trim().is_empty() {
            return Err(HlcError::EmptyNodeId);
        }
        Ok(Self {
            last: HlcTimestamp {
                physical_ms: 0,
                logical_counter: 0,
                node_id: node_id.clone(),
            },
            node_id,
        })
    }

    pub fn current(&self) -> &HlcTimestamp {
        &self.last
    }

    pub fn from_timestamp(last: HlcTimestamp) -> Result<Self, HlcError> {
        if last.physical_ms < 0 {
            return Err(HlcError::InvalidPhysicalTime);
        }
        if last.node_id.trim().is_empty() {
            return Err(HlcError::EmptyNodeId);
        }
        Ok(Self {
            node_id: last.node_id.clone(),
            last,
        })
    }

    pub fn tick_at(&mut self, physical_ms: i64) -> Result<HlcTimestamp, HlcError> {
        if physical_ms < 0 {
            return Err(HlcError::InvalidPhysicalTime);
        }
        let next_physical_ms = self.last.physical_ms.max(physical_ms);
        let logical_counter = if next_physical_ms == self.last.physical_ms {
            self.last
                .logical_counter
                .checked_add(1)
                .ok_or(HlcError::CounterOverflow)?
        } else {
            0
        };
        self.store(next_physical_ms, logical_counter)
    }

    pub fn receive_at(
        &mut self,
        remote: &HlcTimestamp,
        physical_ms: i64,
    ) -> Result<HlcTimestamp, HlcError> {
        if physical_ms < 0 || remote.physical_ms < 0 {
            return Err(HlcError::InvalidPhysicalTime);
        }
        let next_physical_ms = self
            .last
            .physical_ms
            .max(remote.physical_ms)
            .max(physical_ms);
        let logical_counter = match (
            next_physical_ms == self.last.physical_ms,
            next_physical_ms == remote.physical_ms,
        ) {
            (true, true) => self
                .last
                .logical_counter
                .max(remote.logical_counter)
                .checked_add(1)
                .ok_or(HlcError::CounterOverflow)?,
            (true, false) => self
                .last
                .logical_counter
                .checked_add(1)
                .ok_or(HlcError::CounterOverflow)?,
            (false, true) => remote
                .logical_counter
                .checked_add(1)
                .ok_or(HlcError::CounterOverflow)?,
            (false, false) => 0,
        };
        self.store(next_physical_ms, logical_counter)
    }

    fn store(
        &mut self,
        physical_ms: i64,
        logical_counter: u32,
    ) -> Result<HlcTimestamp, HlcError> {
        self.last = HlcTimestamp {
            physical_ms,
            logical_counter,
            node_id: self.node_id.clone(),
        };
        Ok(self.last.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{HlcClock, HlcError, HlcTimestamp};

    #[test]
    fn persisted_timestamp_round_trips_in_big_endian_form() {
        let timestamp = HlcTimestamp {
            physical_ms: 0x0102_0304_0506_0708,
            logical_counter: 0x090a_0b0c,
            node_id: "node-a".into(),
        };
        let encoded = timestamp.encode_persisted().unwrap();
        assert_eq!(&encoded, b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c");
        assert_eq!(HlcTimestamp::decode_persisted("node-a", &encoded).unwrap(), timestamp);
    }

    #[test]
    fn local_ticks_remain_monotonic_when_wall_clock_moves_backwards() {
        let mut clock = HlcClock::new("node-a").unwrap();
        let first = clock.tick_at(100).unwrap();
        let second = clock.tick_at(90).unwrap();
        assert_eq!(second.physical_ms, first.physical_ms);
        assert_eq!(second.logical_counter, first.logical_counter + 1);
    }

    #[test]
    fn receiving_message_advances_above_both_causal_counters() {
        let mut clock = HlcClock::new("node-a").unwrap();
        let local = clock.tick_at(100).unwrap();
        let remote = HlcTimestamp {
            physical_ms: 100,
            logical_counter: 7,
            node_id: "node-b".into(),
        };
        let merged = clock.receive_at(&remote, 95).unwrap();
        assert_eq!(merged.physical_ms, 100);
        assert_eq!(merged.logical_counter, 8);
        assert!(merged > local);
    }

    #[test]
    fn newer_physical_time_resets_counter() {
        let mut clock = HlcClock::new("node-a").unwrap();
        clock.tick_at(100).unwrap();
        let next = clock.tick_at(101).unwrap();
        assert_eq!(next.physical_ms, 101);
        assert_eq!(next.logical_counter, 0);
    }

    #[test]
    fn counter_overflow_is_reported_instead_of_saturating() {
        let mut clock = HlcClock::new("node-a").unwrap();
        clock.last.logical_counter = u32::MAX;
        assert_eq!(clock.tick_at(0), Err(HlcError::CounterOverflow));
    }
}