use serde::Serialize;
use std::collections::{HashMap, HashSet};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum ClientSearchError {
    #[error("client id is not a valid UUID")]
    InvalidClientId,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientSearchHit {
    pub client_id: String,
    pub full_name: String,
    pub similarity: f64,
}

#[derive(Debug, Clone)]
struct SearchRecord {
    full_name: String,
    normalized_name: String,
    trigrams: Vec<u64>,
}

#[derive(Default)]
pub struct ClientSearchIndex {
    records: HashMap<Uuid, SearchRecord>,
    postings: HashMap<u64, Vec<Uuid>>,
}

impl ClientSearchIndex {
    pub fn from_clients<I>(clients: I) -> Result<Self, ClientSearchError>
    where
        I: IntoIterator<Item = (String, String)>,
    {
        let mut index = Self::default();
        for (client_id, full_name) in clients {
            index.insert(&client_id, full_name)?;
        }
        Ok(index)
    }

    pub fn insert(
        &mut self,
        client_id: &str,
        full_name: String,
    ) -> Result<(), ClientSearchError> {
        let client_uuid =
            Uuid::parse_str(client_id).map_err(|_| ClientSearchError::InvalidClientId)?;
        self.remove(client_uuid);
        let normalized_name = normalize_name(&full_name);
        let grams = trigrams(&normalized_name);
        for gram in &grams {
            self.postings.entry(*gram).or_default().push(client_uuid);
        }
        self.records.insert(
            client_uuid,
            SearchRecord {
                full_name,
                normalized_name,
                trigrams: grams,
            },
        );
        Ok(())
    }

    pub fn remove(&mut self, client_id: Uuid) {
        let Some(record) = self.records.remove(&client_id) else {
            return;
        };
        for gram in record.trigrams {
            let empty = if let Some(posting) = self.postings.get_mut(&gram) {
                if let Some(index) = posting.iter().position(|candidate| *candidate == client_id) {
                    posting.swap_remove(index);
                }
                posting.is_empty()
            } else {
                false
            };
            if empty {
                self.postings.remove(&gram);
            }
        }
    }

    pub fn search(
        &self,
        query: &str,
        threshold: f64,
        limit: usize,
    ) -> Vec<ClientSearchHit> {
        if !threshold.is_finite() || !(0.82..=1.0).contains(&threshold) || limit == 0 {
            return Vec::new();
        }
        let normalized_query = normalize_name(query);
        if normalized_query.is_empty() {
            return Vec::new();
        }
        let query_grams = trigrams(&normalized_query);
        let mut candidates = HashSet::new();
        for gram in &query_grams {
            if let Some(posting) = self.postings.get(gram) {
                candidates.extend(posting.iter().copied());
            }
        }

        let mut hits = candidates
            .into_iter()
            .filter_map(|client_id| {
                let record = self.records.get(&client_id)?;
                let similarity = jaro_winkler(&normalized_query, &record.normalized_name);
                (similarity >= threshold).then(|| ClientSearchHit {
                    client_id: client_id.to_string(),
                    full_name: record.full_name.clone(),
                    similarity,
                })
            })
            .collect::<Vec<_>>();
        hits.sort_by(|left, right| {
            right
                .similarity
                .total_cmp(&left.similarity)
                .then_with(|| left.full_name.cmp(&right.full_name))
        });
        hits.truncate(limit);
        hits
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

pub fn normalize_name(value: &str) -> String {
    value
        .nfkc()
        .flat_map(char::to_lowercase)
        .map(|character| match character {
            '\u{0623}' | '\u{0625}' | '\u{0622}' => '\u{0627}',
            '\u{0629}' => '\u{0647}',
            '\u{064A}' => '\u{0649}',
            other => other,
        })
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn trigrams(value: &str) -> Vec<u64> {
    let mut padded = vec![' ', ' '];
    padded.extend(value.chars());
    padded.push(' ');
    if padded.len() < 3 {
        return Vec::new();
    }
    let mut grams = padded
        .windows(3)
        .map(|window| {
            ((window[0] as u64) << 42) | ((window[1] as u64) << 21) | window[2] as u64
        })
        .collect::<Vec<_>>();
    grams.sort_unstable();
    grams.dedup();
    grams
}

pub fn jaro_winkler(left: &str, right: &str) -> f64 {
    if left == right {
        return 1.0;
    }
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }

    let match_window = (left.len().max(right.len()) / 2).saturating_sub(1);
    let mut left_matches = vec![false; left.len()];
    let mut right_matches = vec![false; right.len()];
    let mut matches = 0_usize;

    for (left_index, left_character) in left.iter().enumerate() {
        let start = left_index.saturating_sub(match_window);
        let end = (left_index + match_window + 1).min(right.len());
        for right_index in start..end {
            if !right_matches[right_index] && *left_character == right[right_index] {
                left_matches[left_index] = true;
                right_matches[right_index] = true;
                matches += 1;
                break;
            }
        }
    }

    if matches == 0 {
        return 0.0;
    }
    let mut transpositions = 0_usize;
    let mut right_match_index = 0;
    for (left_index, left_character) in left.iter().enumerate() {
        if !left_matches[left_index] {
            continue;
        }
        while !right_matches[right_match_index] {
            right_match_index += 1;
        }
        if *left_character != right[right_match_index] {
            transpositions += 1;
        }
        right_match_index += 1;
    }

    let matching = matches as f64;
    let jaro = (matching / left.len() as f64
        + matching / right.len() as f64
        + (matching - (transpositions / 2) as f64) / matching)
        / 3.0;
    let prefix = left
        .iter()
        .zip(right.iter())
        .take(4)
        .take_while(|(left_character, right_character)| left_character == right_character)
        .count() as f64;
    jaro + prefix * 0.1 * (1.0 - jaro)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_arabic_name_variants() {
        assert_eq!(normalize_name("أحمد، إيمان آية"), "احمدايمانايه");
    }

    #[test]
    fn ranks_typo_matches_and_obeys_threshold() {
        let mut index = ClientSearchIndex::default();
        let id = Uuid::new_v4().to_string();
        index.insert(&id, "Jonathan Smith".to_owned()).unwrap();
        assert_eq!(index.search("Jonathn Smith", 0.82, 10).len(), 1);
        assert!(index.search("zzzzzz", 0.82, 10).is_empty());
    }
}
