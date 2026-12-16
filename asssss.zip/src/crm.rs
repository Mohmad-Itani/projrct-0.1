use crate::{database::DatabaseState, AppError};
use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20poly1305::{
    aead::{Aead, Payload},
    ChaCha20Poly1305, KeyInit, Nonce,
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Sha256;
use std::{
    io::{Cursor, Read},
    path::Path,
    sync::MutexGuard,
};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;
use zeroize::Zeroizing;

const FIELD_KEY_INFO: &[u8] = b"wabi/crm/field-encryption/v1";
const INDEX_KEY_INFO: &[u8] = b"wabi/crm/blind-index/v1";
const FIELD_KDF_SALT: &[u8] = b"Wabi CRM HKDF SHA-256 v1";
const NONCE_BYTES: usize = 12;

#[derive(Debug, Error)]
pub enum CrmError {
    #[error("invalid CRM input")]
    InvalidInput,
    #[error("field encryption or authentication failed")]
    Cryptography,
    #[error("profile encoding is invalid")]
    Serialization,
    #[error("local database operation failed")]
    Database,
    #[error("attachment exceeds the supported size limit")]
    AttachmentTooLarge,
    #[error("profile changed before it could be read")]
    ProfileChanged,
}

impl From<rusqlite::Error> for CrmError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncryptedField {
    pub nonce: String,
    pub ciphertext: String,
}

pub struct FieldCrypto {
    field_key: Zeroizing<[u8; 32]>,
    index_key: Zeroizing<[u8; 32]>,
}

impl FieldCrypto {
    pub fn from_database_key(database_key: &[u8; 32]) -> Result<Self, CrmError> {
        let hkdf = Hkdf::<Sha256>::new(Some(FIELD_KDF_SALT), database_key);
        let mut field_key = Zeroizing::new([0_u8; 32]);
        let mut index_key = Zeroizing::new([0_u8; 32]);
        hkdf.expand(FIELD_KEY_INFO, &mut *field_key)
            .map_err(|_| CrmError::Cryptography)?;
        hkdf.expand(INDEX_KEY_INFO, &mut *index_key)
            .map_err(|_| CrmError::Cryptography)?;
        Ok(Self {
            field_key,
            index_key,
        })
    }

    pub fn encrypt_text(
        &self,
        client_id: &str,
        field_name: &str,
        plaintext: &str,
    ) -> Result<EncryptedField, CrmError> {
        let (nonce, ciphertext) =
            self.encrypt_bytes(client_id, field_name, plaintext.as_bytes())?;
        Ok(EncryptedField {
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        })
    }

    pub fn decrypt_text(
        &self,
        client_id: &str,
        field_name: &str,
        encrypted: &EncryptedField,
    ) -> Result<Zeroizing<String>, CrmError> {
        let nonce = STANDARD
            .decode(&encrypted.nonce)
            .map_err(|_| CrmError::Cryptography)?;
        if nonce.len() != NONCE_BYTES {
            return Err(CrmError::Cryptography);
        }
        let ciphertext = STANDARD
            .decode(&encrypted.ciphertext)
            .map_err(|_| CrmError::Cryptography)?;
        let aad = field_aad(client_id, field_name);
        let cipher = ChaCha20Poly1305::new_from_slice(&*self.field_key)
            .map_err(|_| CrmError::Cryptography)?;
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: &aad,
                    },
                )
                .map_err(|_| CrmError::Cryptography)?,
        );
        let text =
            std::str::from_utf8(&plaintext).map_err(|_| CrmError::Cryptography)?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    pub fn blind_index(
        &self,
        field_name: &str,
        value: &str,
    ) -> Result<[u8; 32], CrmError> {
        let normalized: String = match field_name {
            "phone" | "national_id" => value
                .chars()
                .filter_map(|character| match character {
                    '0'..='9' => Some(character),
                    '\u{0660}'..='\u{0669}' => char::from_u32(
                        u32::from('0') + u32::from(character) - u32::from('\u{0660}'),
                    ),
                    '\u{06f0}'..='\u{06f9}' => char::from_u32(
                        u32::from('0') + u32::from(character) - u32::from('\u{06f0}'),
                    ),
                    _ => None,
                })
                .collect(),
            "email" => value
                .trim()
                .nfkc()
                .flat_map(char::to_lowercase)
                .collect(),
            _ => return Err(CrmError::InvalidInput),
        };
        if normalized.is_empty() {
            return Err(CrmError::InvalidInput);
        }

        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*self.index_key)
            .map_err(|_| CrmError::Cryptography)?;
        mac.update(b"wabi/crm/blind-index/v1\0");
        mac.update(field_name.as_bytes());
        mac.update(b"\0");
        mac.update(normalized.as_bytes());
        Ok(mac.finalize().into_bytes().into())
    }

    fn encrypt_bytes(
        &self,
        client_id: &str,
        field_name: &str,
        plaintext: &[u8],
    ) -> Result<([u8; NONCE_BYTES], Vec<u8>), CrmError> {
        let mut nonce = [0_u8; NONCE_BYTES];
        OsRng.fill_bytes(&mut nonce);
        let aad = field_aad(client_id, field_name);
        let cipher = ChaCha20Poly1305::new_from_slice(&*self.field_key)
            .map_err(|_| CrmError::Cryptography)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| CrmError::Cryptography)?;
        Ok((nonce, ciphertext))
    }
}

fn field_aad(client_id: &str, field_name: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(client_id.len() + field_name.len() + 1);
    aad.extend_from_slice(client_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(field_name.as_bytes());
    aad
}

fn encrypt_blob(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, CrmError> {
    let (nonce, ciphertext) = crypto.encrypt_bytes(client_id, field_name, plaintext)?;
    let mut blob = Vec::with_capacity(nonce.len() + ciphertext.len());
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientTier {
    Retail,
    Wholesale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentTerms {
    DueOnReceipt,
    Net15,
    Net30,
    Net60,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HairPorosity {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClinicProfile {
    pub blood_type: Option<EncryptedField>,
    pub chronic_diseases: Vec<EncryptedField>,
    pub drug_allergies: Vec<EncryptedField>,
    pub surgical_history: Vec<EncryptedField>,
    pub insurance_policy_details: Option<EncryptedField>,
    pub clinical_notes: Option<EncryptedField>,
    pub dental_chart: EncryptedField,
    pub prescriptions: EncryptedField,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DentalStatus {
    Healthy,
    Monitor,
    NeedsTreatment,
    Missing,
    Crown,
    Implant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DentalChartEntry {
    pub tooth_number: u8,
    pub status: DentalStatus,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prescription {
    pub medication: String,
    pub dosage: String,
    pub frequency: String,
    pub started_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsurancePolicyDetails {
    pub provider: String,
    pub policy_number: String,
    pub group_number: Option<String>,
    pub member_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SalonProfile {
    pub skin_phototype: u8,
    pub hair_porosity: HairPorosity,
    pub chemical_formulas: Vec<EncryptedField>,
    pub preferred_stylist_id: Option<String>,
    pub allergy_patch_test_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SalonColorFormula {
    pub name: String,
    pub formula: String,
    pub color_hex: String,
    pub oxidizer: String,
    pub processing_minutes: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShippingAddress {
    pub label: String,
    pub recipient: String,
    pub address_line_1: String,
    pub address_line_2: Option<String>,
    pub city: String,
    pub region: Option<String>,
    pub postal_code: String,
    pub country_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreProfile {
    pub tax_identification_number: Option<EncryptedField>,
    pub tier: ClientTier,
    pub preferred_payment_terms: PaymentTerms,
    pub shipping_addresses: Vec<EncryptedField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientProfile {
    Clinic(ClinicProfile),
    Salon(SalonProfile),
    Store(StoreProfile),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClinicProfileInput {
    pub blood_type: Option<String>,
    pub chronic_diseases: Vec<String>,
    pub drug_allergies: Vec<String>,
    pub surgical_history: Vec<String>,
    pub insurance_policy_details: Option<InsurancePolicyDetails>,
    pub clinical_notes: Option<String>,
    pub dental_chart: Vec<DentalChartEntry>,
    pub prescriptions: Vec<Prescription>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SalonProfileInput {
    pub skin_phototype: u8,
    pub hair_porosity: HairPorosity,
    pub chemical_formulas: Vec<SalonColorFormula>,
    pub preferred_stylist_id: Option<String>,
    pub allergy_patch_test_date: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreProfileInput {
    pub tax_identification_number: Option<String>,
    pub tier: ClientTier,
    pub preferred_payment_terms: PaymentTerms,
    pub shipping_addresses: Vec<ShippingAddress>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientProfileInput {
    Clinic(ClinicProfileInput),
    Salon(SalonProfileInput),
    Store(StoreProfileInput),
}

impl ClientProfileInput {
    pub fn encrypt(
        self,
        crypto: &FieldCrypto,
        client_id: &str,
    ) -> Result<ClientProfile, CrmError> {
        Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
        match self {
            Self::Clinic(input) => {
                if input
                    .dental_chart
                    .iter()
                    .any(|entry| !valid_tooth_number(entry.tooth_number))
                    || input.prescriptions.iter().any(|prescription| {
                        prescription.medication.trim().is_empty()
                            || prescription.dosage.trim().is_empty()
                            || prescription.frequency.trim().is_empty()
                    })
                {
                    return Err(CrmError::InvalidInput);
                }
                Ok(ClientProfile::Clinic(ClinicProfile {
                    blood_type: input
                        .blood_type
                        .as_deref()
                        .map(|value| crypto.encrypt_text(client_id, "blood_type", value))
                        .transpose()?,
                    chronic_diseases: encrypt_text_items(
                        crypto,
                        client_id,
                        "chronic_disease",
                        input.chronic_diseases,
                    )?,
                    drug_allergies: encrypt_text_items(
                        crypto,
                        client_id,
                        "drug_allergy",
                        input.drug_allergies,
                    )?,
                    surgical_history: encrypt_text_items(
                        crypto,
                        client_id,
                        "surgical_history",
                        input.surgical_history,
                    )?,
                    insurance_policy_details: input
                        .insurance_policy_details
                        .as_ref()
                        .map(|value| encrypt_json(crypto, client_id, "insurance_policy_details", value))
                        .transpose()?,
                    clinical_notes: input
                        .clinical_notes
                        .as_deref()
                        .map(|value| crypto.encrypt_text(client_id, "clinical_notes", value))
                        .transpose()?,
                    dental_chart: encrypt_json(
                        crypto,
                        client_id,
                        "dental_chart",
                        &input.dental_chart,
                    )?,
                    prescriptions: encrypt_json(
                        crypto,
                        client_id,
                        "prescriptions",
                        &input.prescriptions,
                    )?,
                }))
            }
            Self::Salon(input) => {
                if !(1..=6).contains(&input.skin_phototype)
                    || input.chemical_formulas.iter().any(|formula| {
                        formula.name.trim().is_empty()
                            || formula.formula.trim().is_empty()
                            || formula.oxidizer.trim().is_empty()
                            || !valid_color_hex(&formula.color_hex)
                            || !(1..=240).contains(&formula.processing_minutes)
                    })
                {
                    return Err(CrmError::InvalidInput);
                }
                let chemical_formulas = input
                    .chemical_formulas
                    .iter()
                    .map(|formula| encrypt_json(crypto, client_id, "chemical_formula", formula))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ClientProfile::Salon(SalonProfile {
                    skin_phototype: input.skin_phototype,
                    hair_porosity: input.hair_porosity,
                    chemical_formulas,
                    preferred_stylist_id: input.preferred_stylist_id,
                    allergy_patch_test_date: input.allergy_patch_test_date,
                }))
            }
            Self::Store(input) => {
                if input.shipping_addresses.iter().any(|address| {
                    address.label.trim().is_empty()
                        || address.recipient.trim().is_empty()
                        || address.address_line_1.trim().is_empty()
                        || address.city.trim().is_empty()
                        || address.postal_code.trim().is_empty()
                        || address.country_code.len() != 2
                        || !address.country_code.bytes().all(|byte| byte.is_ascii_uppercase())
                }) {
                    return Err(CrmError::InvalidInput);
                }
                let tax_identification_number = input
                    .tax_identification_number
                    .as_deref()
                    .map(|value| {
                        crypto.encrypt_text(
                            client_id,
                            "tax_identification_number",
                            value,
                        )
                    })
                    .transpose()?;
                let shipping_addresses = input
                    .shipping_addresses
                    .iter()
                    .map(|address| encrypt_json(crypto, client_id, "shipping_address", address))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ClientProfile::Store(StoreProfile {
                    tax_identification_number,
                    tier: input.tier,
                    preferred_payment_terms: input.preferred_payment_terms,
                    shipping_addresses,
                }))
            }

        }
    }

    fn decrypt(
        crypto: &FieldCrypto,
        client_id: &str,
        profile: ClientProfile,
    ) -> Result<Self, CrmError> {
        match profile {
            ClientProfile::Clinic(profile) => Ok(Self::Clinic(ClinicProfileInput {
                blood_type: profile
                    .blood_type
                    .as_ref()
                    .map(|value| crypto.decrypt_text(client_id, "blood_type", value))
                    .transpose()?
                    .map(|value| value.to_string()),
                chronic_diseases: decrypt_text_items(
                    crypto,
                    client_id,
                    "chronic_disease",
                    profile.chronic_diseases,
                )?,
                drug_allergies: decrypt_text_items(
                    crypto,
                    client_id,
                    "drug_allergy",
                    profile.drug_allergies,
                )?,
                surgical_history: decrypt_text_items(
                    crypto,
                    client_id,
                    "surgical_history",
                    profile.surgical_history,
                )?,
                insurance_policy_details: profile
                    .insurance_policy_details
                    .as_ref()
                    .map(|value| decrypt_json(crypto, client_id, "insurance_policy_details", value))
                    .transpose()?,
                clinical_notes: profile
                    .clinical_notes
                    .as_ref()
                    .map(|value| crypto.decrypt_text(client_id, "clinical_notes", value))
                    .transpose()?
                    .map(|value| value.to_string()),
                dental_chart: decrypt_json(
                    crypto,
                    client_id,
                    "dental_chart",
                    &profile.dental_chart,
                )?,
                prescriptions: decrypt_json(
                    crypto,
                    client_id,
                    "prescriptions",
                    &profile.prescriptions,
                )?,
            })),
            ClientProfile::Salon(profile) => Ok(Self::Salon(SalonProfileInput {
                skin_phototype: profile.skin_phototype,
                hair_porosity: profile.hair_porosity,
                chemical_formulas: profile
                    .chemical_formulas
                    .iter()
                    .map(|formula| decrypt_json(crypto, client_id, "chemical_formula", formula))
                    .collect::<Result<Vec<_>, _>>()?,
                preferred_stylist_id: profile.preferred_stylist_id,
                allergy_patch_test_date: profile.allergy_patch_test_date,
            })),
            ClientProfile::Store(profile) => Ok(Self::Store(StoreProfileInput {
                tax_identification_number: profile
                    .tax_identification_number
                    .as_ref()
                    .map(|value| {
                        crypto.decrypt_text(client_id, "tax_identification_number", value)
                    })
                    .transpose()?
                    .map(|value| value.to_string()),
                tier: profile.tier,
                preferred_payment_terms: profile.preferred_payment_terms,
                shipping_addresses: profile
                    .shipping_addresses
                    .iter()
                    .map(|address| decrypt_json(crypto, client_id, "shipping_address", address))
                    .collect::<Result<Vec<_>, _>>()?,
            })),
        }
    }
}

fn encrypt_json<T: Serialize>(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    value: &T,
) -> Result<EncryptedField, CrmError> {
    let serialized = Zeroizing::new(
        serde_json::to_string(value).map_err(|_| CrmError::Serialization)?,
    );
    crypto.encrypt_text(client_id, field_name, &serialized)
}

fn decrypt_json<T: DeserializeOwned>(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    encrypted: &EncryptedField,
) -> Result<T, CrmError> {
    let serialized = crypto.decrypt_text(client_id, field_name, encrypted)?;
    serde_json::from_str(&serialized).map_err(|_| CrmError::Serialization)
}

fn encrypt_text_items(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    values: Vec<String>,
) -> Result<Vec<EncryptedField>, CrmError> {
    values
        .iter()
        .map(|value| crypto.encrypt_text(client_id, field_name, value))
        .collect()
}

fn decrypt_text_items(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    values: Vec<EncryptedField>,
) -> Result<Vec<String>, CrmError> {
    values
        .iter()
        .map(|value| {
            crypto
                .decrypt_text(client_id, field_name, value)
                .map(|text| text.to_string())
        })
        .collect()
}

fn valid_tooth_number(number: u8) -> bool {
    let quadrant = number / 10;
    let position = number % 10;
    (1..=4).contains(&quadrant) && (1..=8).contains(&position)
        || (5..=8).contains(&quadrant) && (1..=5).contains(&position)
}

fn valid_color_hex(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewClient {
    pub client_code: String,
    pub full_name: String,
    pub phone: Option<String>,
    pub national_id: Option<String>,
    pub email: Option<String>,
    pub gender: Option<String>,
    pub birth_date: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ClientSummary {
    pub client_id: String,
    pub client_code: String,
    pub full_name: String,
    pub loyalty_points_balance: i64,
    pub credit_limit_minor_units: Option<i64>,
    pub current_debt_minor_units: Option<i64>,
    pub rfm_segment: Option<String>,
    pub churn_probability: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientEventKind {
    Visit,
    Invoice,
}

impl ClientEventKind {
    fn as_database_value(self) -> &'static str {
        match self {
            Self::Visit => "visit",
            Self::Invoice => "invoice",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientEventStatus {
    Completed,
    Voided,
    Refunded,
}

impl ClientEventStatus {
    fn as_database_value(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Voided => "voided",
            Self::Refunded => "refunded",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewClientEvent {
    pub event_kind: ClientEventKind,
    pub occurred_at_unix_seconds: i64,
    pub status: ClientEventStatus,
    pub net_amount_minor_units: i64,
    pub currency_code: String,
}

#[derive(Debug, Serialize)]
pub struct ClientEvent {
    pub transaction_id: String,
    pub event_kind: ClientEventKind,
    pub occurred_at_unix_seconds: i64,
    pub status: ClientEventStatus,
    pub net_amount_minor_units: i64,
    pub currency_code: String,
}

pub fn create_client(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    input: NewClient,
) -> Result<String, CrmError> {
    if input.client_code.trim().is_empty()
        || input.full_name.trim().is_empty()
        || input.client_code.len() > 64
        || input.full_name.len() > 256
    {
        return Err(CrmError::InvalidInput);
    }

    let NewClient {
        client_code,
        full_name,
        phone,
        national_id,
        email,
        gender,
        birth_date,
    } = input;
    let client_id = Uuid::new_v4().to_string();
    let phone = phone.map(Zeroizing::new);
    let national_id = national_id.map(Zeroizing::new);
    let email = email.map(Zeroizing::new);
    let phone_blind_index = phone
        .as_deref()
        .map(|value| crypto.blind_index("phone", value))
        .transpose()?;
    let phone_encrypted = phone
        .as_deref()
        .map(|value| encrypt_blob(crypto, &client_id, "phone", value.as_bytes()))
        .transpose()?;
    let national_id_blind_index = national_id
        .as_deref()
        .map(|value| crypto.blind_index("national_id", value))
        .transpose()?;
    let national_id_encrypted = national_id
        .as_deref()
        .map(|value| encrypt_blob(crypto, &client_id, "national_id", value.as_bytes()))
        .transpose()?;
    let email_blind_index = email
        .as_deref()
        .map(|value| crypto.blind_index("email", value))
        .transpose()?;
    let email_encrypted = email
        .as_deref()
        .map(|value| encrypt_blob(crypto, &client_id, "email", value.as_bytes()))
        .transpose()?;

    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection.execute(
        "INSERT INTO wabi_clients (
            client_id, client_code, full_name, phone_blind_index, phone_encrypted,
            national_id_blind_index, national_id_encrypted, email_blind_index, email,
            gender, birth_date
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            client_id,
            client_code.trim(),
            full_name.trim(),
            phone_blind_index.as_ref().map(|value| value.as_slice()),
            phone_encrypted,
            national_id_blind_index
                .as_ref()
                .map(|value| value.as_slice()),
            national_id_encrypted,
            email_blind_index.as_ref().map(|value| value.as_slice()),
            email_encrypted,
            gender,
            birth_date,
        ],
    )?;
    Ok(client_id)
}

pub fn save_client_profile(
    database: &DatabaseState,
    client_id: &str,
    profile: &ClientProfile,
) -> Result<(), CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    let profile_kind = match profile {
        ClientProfile::Clinic(_) => "clinic",
        ClientProfile::Salon(_) => "salon",
        ClientProfile::Store(_) => "store",
    };
    let profile_json =
        serde_json::to_string(profile).map_err(|_| CrmError::Serialization)?;
    let connection: MutexGuard<'_, rusqlite::Connection> = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection.execute(
        "INSERT INTO wabi_client_profiles (client_id, profile_kind, profile_json)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(client_id) DO UPDATE SET
            profile_kind = excluded.profile_kind,
            profile_json = excluded.profile_json,
            updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![client_id, profile_kind, profile_json],
    )?;
    Ok(())
}

pub fn list_clients(
    database: &DatabaseState,
    limit: u32,
    offset: u32,
) -> Result<Vec<ClientSummary>, CrmError> {
    if limit == 0 || limit > 1000 {
        return Err(CrmError::InvalidInput);
    }
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let mut statement = connection.prepare(
        "SELECT client_id, client_code, full_name,
                loyalty_points_balance, credit_limit_minor_units,
                current_debt_minor_units, rfm_segment, churn_probability
         FROM wabi_clients ORDER BY full_name COLLATE NOCASE
         LIMIT ?1 OFFSET ?2",
    )?;
    let rows = statement.query_map(params![limit, offset], |row| {
        Ok(ClientSummary {
            client_id: row.get(0)?,
            client_code: row.get(1)?,
            full_name: row.get(2)?,
            loyalty_points_balance: row.get(3)?,
            credit_limit_minor_units: Some(row.get(4)?),
            current_debt_minor_units: Some(row.get(5)?),
            rfm_segment: row.get(6)?,
            churn_probability: row.get(7)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(CrmError::from)
}

pub fn get_client_summary(
    database: &DatabaseState,
    client_id: &str,
) -> Result<Option<ClientSummary>, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection
        .query_row(
            "SELECT client_id, client_code, full_name,
                    loyalty_points_balance, credit_limit_minor_units,
                    current_debt_minor_units, rfm_segment, churn_probability
             FROM wabi_clients WHERE client_id = ?1",
            [client_id],
            |row| {
                Ok(ClientSummary {
                    client_id: row.get(0)?,
                    client_code: row.get(1)?,
                    full_name: row.get(2)?,
                    loyalty_points_balance: row.get(3)?,
                    credit_limit_minor_units: Some(row.get(4)?),
                    current_debt_minor_units: Some(row.get(5)?),
                    rfm_segment: row.get(6)?,
                    churn_probability: row.get(7)?,
                })
            },
        )
        .optional()
        .map_err(CrmError::from)
}

pub fn record_client_event(
    database: &DatabaseState,
    client_id: &str,
    event: NewClientEvent,
) -> Result<String, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    if event.net_amount_minor_units < 0
        || event.currency_code.len() != 3
        || !event.currency_code.bytes().all(|byte| byte.is_ascii_uppercase())
    {
        return Err(CrmError::InvalidInput);
    }
    let transaction_id = Uuid::new_v4().to_string();
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection.execute(
        "INSERT INTO wabi_client_transactions (
            transaction_id, client_id, event_kind, occurred_at, status,
            net_amount_minor_units, currency_code
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            transaction_id,
            client_id,
            event.event_kind.as_database_value(),
            event.occurred_at_unix_seconds,
            event.status.as_database_value(),
            event.net_amount_minor_units,
            event.currency_code
        ],
    )?;
    Ok(transaction_id)
}

pub fn list_client_events(
    database: &DatabaseState,
    client_id: &str,
    limit: u32,
) -> Result<Vec<ClientEvent>, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    if limit == 0 || limit > 1000 {
        return Err(CrmError::InvalidInput);
    }
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let mut statement = connection.prepare(
        "SELECT transaction_id, event_kind, occurred_at, status,
                net_amount_minor_units, currency_code
         FROM wabi_client_transactions
         WHERE client_id = ?1 ORDER BY occurred_at DESC LIMIT ?2",
    )?;
    let rows = statement.query_map(params![client_id, limit], |row| {
        let event_kind = match row.get::<_, String>(1)?.as_str() {
            "visit" => ClientEventKind::Visit,
            "invoice" => ClientEventKind::Invoice,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        let status = match row.get::<_, String>(3)?.as_str() {
            "completed" => ClientEventStatus::Completed,
            "voided" => ClientEventStatus::Voided,
            "refunded" => ClientEventStatus::Refunded,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Ok(ClientEvent {
            transaction_id: row.get(0)?,
            event_kind,
            occurred_at_unix_seconds: row.get(2)?,
            status,
            net_amount_minor_units: row.get(4)?,
            currency_code: row.get(5)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(CrmError::from)
}

pub fn get_business_mode(database: &DatabaseState) -> Result<String, CrmError> {
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection
        .query_row(
            "SELECT business_mode FROM wabi_system_config WHERE singleton_id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(CrmError::from)
}

pub fn set_business_mode(database: &DatabaseState, mode: &str) -> Result<(), CrmError> {
    if !matches!(mode, "retail" | "clinic" | "salon") {
        return Err(CrmError::InvalidInput);
    }
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let changed = connection.execute(
        "UPDATE wabi_system_config
         SET business_mode = ?1
         WHERE singleton_id = 1
           AND NOT EXISTS (
               SELECT 1 FROM wabi_client_profiles WHERE profile_kind <> ?1
           )",
        [mode],
    )?;
    if changed != 1 {
        return Err(CrmError::InvalidInput);
    }
    Ok(())
}

pub fn find_clients_by_phone(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    phone: &str,
) -> Result<Vec<ClientSummary>, CrmError> {
    let index = crypto.blind_index("phone", phone)?;
    find_clients_by_blind_index(database, "phone_blind_index", &index)
}

pub fn find_clients_by_national_id(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    national_id: &str,
) -> Result<Vec<ClientSummary>, CrmError> {
    let index = crypto.blind_index("national_id", national_id)?;
    find_clients_by_blind_index(database, "national_id_blind_index", &index)
}

pub fn find_clients_by_email(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    email: &str,
) -> Result<Vec<ClientSummary>, CrmError> {
    let index = crypto.blind_index("email", email)?;
    find_clients_by_blind_index(database, "email_blind_index", &index)
}

fn find_clients_by_blind_index(
    database: &DatabaseState,
    indexed_column: &str,
    index: &[u8; 32],
) -> Result<Vec<ClientSummary>, CrmError> {
    let query = match indexed_column {
        "phone_blind_index" => {
            "SELECT client_id, client_code, full_name,
                    loyalty_points_balance, credit_limit_minor_units,
                    current_debt_minor_units, rfm_segment, churn_probability
             FROM wabi_clients WHERE phone_blind_index = ?1"
        }
        "national_id_blind_index" => {
            "SELECT client_id, client_code, full_name,
                    loyalty_points_balance, credit_limit_minor_units,
                    current_debt_minor_units, rfm_segment, churn_probability
             FROM wabi_clients WHERE national_id_blind_index = ?1"
        }
        "email_blind_index" => {
            "SELECT client_id, client_code, full_name,
                    loyalty_points_balance, credit_limit_minor_units,
                    current_debt_minor_units, rfm_segment, churn_probability
             FROM wabi_clients WHERE email_blind_index = ?1"
        }
        _ => return Err(CrmError::InvalidInput),
    };
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let mut statement = connection.prepare(query)?;
    let rows = statement.query_map([index.as_slice()], |row| {
        Ok(ClientSummary {
            client_id: row.get(0)?,
            client_code: row.get(1)?,
            full_name: row.get(2)?,
            loyalty_points_balance: row.get(3)?,
            credit_limit_minor_units: Some(row.get(4)?),
            current_debt_minor_units: Some(row.get(5)?),
            rfm_segment: row.get(6)?,
            churn_probability: row.get(7)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(CrmError::from)
}

pub fn client_names(database: &DatabaseState) -> Result<Vec<(String, String)>, CrmError> {
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let mut statement =
        connection.prepare("SELECT client_id, full_name FROM wabi_clients")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(CrmError::from)
}

pub fn get_client_profile(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    client_id: &str,
    expected_kind: Option<&str>,
) -> Result<Option<ClientProfileInput>, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    let profile_row = {
        let connection = database
            .connection
            .lock()
            .map_err(|_| CrmError::Database)?;
        connection
            .query_row(
                "SELECT profile_kind, profile_json FROM wabi_client_profiles
                 WHERE client_id = ?1",
                [client_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
    };
    match (expected_kind, profile_row) {
        (None, None) => Ok(None),
        (Some(expected), Some((actual, json))) if expected == actual => {
            let profile: ClientProfile =
                serde_json::from_str(&json).map_err(|_| CrmError::Serialization)?;
            ClientProfileInput::decrypt(crypto, client_id, profile).map(Some)
        }
        _ => Err(CrmError::ProfileChanged),
    }
}

pub fn get_client_profile_kind(
    database: &DatabaseState,
    client_id: &str,
) -> Result<Option<String>, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    let connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    connection
        .query_row(
            "SELECT profile_kind FROM wabi_client_profiles WHERE client_id = ?1",
            [client_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(CrmError::from)
}

pub fn app_error(error: CrmError) -> AppError {
    match error {
        CrmError::InvalidInput => AppError::InvalidInput,
        CrmError::Database => AppError::DatabaseUnavailable,
        CrmError::AttachmentTooLarge => AppError::InvalidInput,
        CrmError::ProfileChanged => AppError::Forbidden,
        CrmError::Cryptography | CrmError::Serialization => AppError::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_cipher_binds_ciphertext_to_client_and_field() {
        let crypto = FieldCrypto::from_database_key(&[7_u8; 32]).unwrap();
        let client_id = Uuid::new_v4().to_string();
        let encrypted = crypto
            .encrypt_text(&client_id, "clinical_notes", "private note")
            .unwrap();

        assert_eq!(
            crypto
                .decrypt_text(&client_id, "clinical_notes", &encrypted)
                .unwrap()
                .as_str(),
            "private note"
        );
        assert!(crypto
            .decrypt_text(&Uuid::new_v4().to_string(), "clinical_notes", &encrypted)
            .is_err());
        assert!(crypto
            .decrypt_text(&client_id, "prescriptions", &encrypted)
            .is_err());
    }

    #[test]
    fn blind_indexes_normalize_digits_and_separate_fields() {
        let crypto = FieldCrypto::from_database_key(&[9_u8; 32]).unwrap();
        let ascii_phone = crypto.blind_index("phone", "+1 (202) 555-0100").unwrap();
        let arabic_phone = crypto
            .blind_index("phone", "١٢٠٢٥٥٥٠١٠٠")
            .unwrap();
        let national_id = crypto.blind_index("national_id", "12025550100").unwrap();

        assert_eq!(ascii_phone, arabic_phone);
        assert_ne!(ascii_phone, national_id);
    }
}

const MAX_ATTACHMENT_BYTES: usize = 128 * 1024 * 1024;
const ATTACHMENT_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct ClientAttachmentMetadata {
    pub attachment_id: String,
    pub client_id: String,
    pub file_name: String,
    pub media_type: String,
    pub plaintext_size_bytes: u64,
    pub created_at: String,
}

pub fn store_client_attachment(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    client_id: &str,
    file_name: &str,
    media_type: &str,
    plaintext: &[u8],
) -> Result<String, CrmError> {
    Uuid::parse_str(client_id).map_err(|_| CrmError::InvalidInput)?;
    if plaintext.len() > MAX_ATTACHMENT_BYTES
        || file_name.is_empty()
        || file_name.len() > 255
        || Path::new(file_name).file_name().and_then(|name| name.to_str()) != Some(file_name)
        || media_type.is_empty()
        || media_type.len() > 128
    {
        return Err(if plaintext.len() > MAX_ATTACHMENT_BYTES {
            CrmError::AttachmentTooLarge
        } else {
            CrmError::InvalidInput
        });
    }

    let compressed = Zeroizing::new(
        zstd::stream::encode_all(Cursor::new(plaintext), 9)
            .map_err(|_| CrmError::Cryptography)?,
    );
    let chunks = compressed.chunks(ATTACHMENT_CHUNK_BYTES).collect::<Vec<_>>();
    let chunk_count = chunks.len();
    let attachment_id = Uuid::new_v4().to_string();
    let plaintext_size = i64::try_from(plaintext.len()).map_err(|_| CrmError::AttachmentTooLarge)?;
    let compressed_size =
        i64::try_from(compressed.len()).map_err(|_| CrmError::AttachmentTooLarge)?;
    let mut connection = database
        .connection
        .lock()
        .map_err(|_| CrmError::Database)?;
    let transaction = connection.transaction().map_err(CrmError::from)?;
    transaction.execute(
        "INSERT INTO wabi_client_attachments (
            attachment_id, client_id, file_name, media_type,
            plaintext_size_bytes, compressed_size_bytes, chunk_count
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            attachment_id,
            client_id,
            file_name,
            media_type,
            plaintext_size,
            compressed_size,
            chunk_count as i64
        ],
    )?;
    for (chunk_index, chunk) in chunks.into_iter().enumerate() {
        let label = format!("attachment:{attachment_id}:{chunk_index}");
        let encrypted_chunk = encrypt_blob(crypto, client_id, &label, chunk)?;
        transaction.execute(
            "INSERT INTO wabi_client_attachment_chunks
             (attachment_id, chunk_index, encrypted_chunk)
             VALUES (?1, ?2, ?3)",
            params![attachment_id, chunk_index as i64, encrypted_chunk],
        )?;
    }
    transaction.commit().map_err(CrmError::from)?;
    Ok(attachment_id)
}

pub fn load_client_attachment(
    database: &DatabaseState,
    crypto: &FieldCrypto,
    attachment_id: &str,
) -> Result<(ClientAttachmentMetadata, Zeroizing<Vec<u8>>), CrmError> {
    Uuid::parse_str(attachment_id).map_err(|_| CrmError::InvalidInput)?;
    let (metadata, compressed_size, expected_chunk_count, encrypted_chunks) = {
        let connection = database
            .connection
            .lock()
            .map_err(|_| CrmError::Database)?;
        let (metadata, compressed_size, expected_chunk_count) = connection.query_row(
            "SELECT attachment_id, client_id, file_name, media_type,
                    plaintext_size_bytes, compressed_size_bytes, chunk_count, created_at
             FROM wabi_client_attachments WHERE attachment_id = ?1",
            [attachment_id],
            |row| {
                Ok((
                    ClientAttachmentMetadata {
                        attachment_id: row.get(0)?,
                        client_id: row.get(1)?,
                        file_name: row.get(2)?,
                        media_type: row.get(3)?,
                        plaintext_size_bytes: row.get::<_, i64>(4)? as u64,
                        created_at: row.get(7)?,
                    },
                    row.get::<_, i64>(5)? as usize,
                    row.get::<_, i64>(6)? as usize,
                ))
            },
        )?;
        let mut statement = connection.prepare(
            "SELECT encrypted_chunk FROM wabi_client_attachment_chunks
             WHERE attachment_id = ?1 ORDER BY chunk_index",
        )?;
        let chunks = statement
            .query_map([attachment_id], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        (
            metadata,
            compressed_size,
            expected_chunk_count,
            chunks,
        )
    };

    if metadata.plaintext_size_bytes > MAX_ATTACHMENT_BYTES as u64
        || compressed_size > MAX_ATTACHMENT_BYTES + 1024 * 1024
        || expected_chunk_count == 0
        || encrypted_chunks.len() != expected_chunk_count
        || expected_chunk_count != compressed_size.div_ceil(ATTACHMENT_CHUNK_BYTES)
    {
        return Err(CrmError::AttachmentTooLarge);
    }
    let mut compressed = Zeroizing::new(Vec::with_capacity(compressed_size));
    for (chunk_index, encrypted_chunk) in encrypted_chunks.iter().enumerate() {
        let label = format!("attachment:{attachment_id}:{chunk_index}");
        let plaintext_chunk =
            decrypt_blob(crypto, &metadata.client_id, &label, encrypted_chunk)?;
        compressed.extend_from_slice(&plaintext_chunk);
        if compressed.len() > compressed_size {
            return Err(CrmError::Cryptography);
        }
    }
    if compressed.len() != compressed_size {
        return Err(CrmError::Cryptography);
    }
    let decoder = zstd::stream::read::Decoder::new(Cursor::new(compressed.as_slice()))
        .map_err(|_| CrmError::Cryptography)?;
    let mut plaintext = Zeroizing::new(Vec::with_capacity(
        metadata.plaintext_size_bytes as usize,
    ));
    decoder
        .take(metadata.plaintext_size_bytes.saturating_add(1))
        .read_to_end(&mut plaintext)
        .map_err(|_| CrmError::Cryptography)?;
    if plaintext.len() as u64 != metadata.plaintext_size_bytes {
        return Err(CrmError::Cryptography);
    }
    Ok((metadata, plaintext))
}

fn decrypt_blob(
    crypto: &FieldCrypto,
    client_id: &str,
    field_name: &str,
    blob: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CrmError> {
    if blob.len() < NONCE_BYTES {
        return Err(CrmError::Cryptography);
    }
    let (nonce, ciphertext) = blob.split_at(NONCE_BYTES);
    let aad = field_aad(client_id, field_name);
    let cipher = ChaCha20Poly1305::new_from_slice(&*crypto.field_key)
        .map_err(|_| CrmError::Cryptography)?;
    cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| CrmError::Cryptography)
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[test]
    fn authenticated_fields_bind_to_client_and_field_name() {
        let crypto = FieldCrypto::from_database_key(&[7_u8; 32]).unwrap();
        let encrypted = crypto
            .encrypt_text("client-a", "clinical_notes", "private note")
            .unwrap();
        assert_eq!(
            crypto
                .decrypt_text("client-a", "clinical_notes", &encrypted)
                .unwrap()
                .as_str(),
            "private note"
        );
        assert!(crypto
            .decrypt_text("client-b", "clinical_notes", &encrypted)
            .is_err());
        assert!(crypto
            .decrypt_text("client-a", "drug_allergy", &encrypted)
            .is_err());
    }

    #[test]
    fn phone_blind_indexes_normalize_spacing_and_arabic_digits() {
        let crypto = FieldCrypto::from_database_key(&[8_u8; 32]).unwrap();
        assert_eq!(
            crypto.blind_index("phone", "+1 (202) 555-0100").unwrap(),
            crypto.blind_index("phone", "١٢٠٢٥٥٥٠١٠٠").unwrap()
        );
        assert_ne!(
            crypto.blind_index("phone", "12025550100").unwrap(),
            crypto.blind_index("national_id", "12025550100").unwrap()
        );
    }
}
