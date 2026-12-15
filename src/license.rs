use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
use rsa::{
    pkcs8::DecodePublicKey,
    pss::{Signature, VerifyingKey},
    traits::PublicKeyParts, RsaPublicKey,
};
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use sha3::{Digest, Sha3_512};
use signature::Verifier;
use std::{fs, path::Path};
use subtle::ConstantTimeEq;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct HardwareIdentifiers {
    pub motherboard_uuid: String,
    pub processor_id: String,
    pub primary_disk_serial: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Store,
    Clinic,
    Salon,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicensePayload {
    pub hwid: String,
    pub created_at: String,
    pub edition: Edition,
}

#[derive(Debug, Deserialize)]
struct LicenseFile {
    payload: LicensePayload,
    signature: String,
}

#[derive(Debug, Error)]
pub enum LicenseError {
    #[error("license file could not be read")]
    Read,
    #[error("license file is malformed")]
    Format,
    #[error("license signature is invalid")]
    Signature,
    #[error("license timestamp is invalid")]
    Timestamp,
    #[error("license is not valid for this device")]
    Device,
    #[error("public verification key is invalid")]
    PublicKey,
}

pub struct LicenseVerifier {
    public_key: RsaPublicKey,
}

pub fn derive_hwid(ids: &HardwareIdentifiers) -> [u8; 64] {
    let mut hasher = Sha3_512::new();
    hasher.update(ids.motherboard_uuid.as_bytes());
    hasher.update(ids.processor_id.as_bytes());
    hasher.update(ids.primary_disk_serial.as_bytes());
    hasher.update(b"Wabi");
    hasher.finalize().into()
}

impl LicenseVerifier {
    pub fn from_public_key_pem(pem: &str) -> Result<Self, LicenseError> {
        let public_key =
            RsaPublicKey::from_public_key_pem(pem).map_err(|_| LicenseError::PublicKey)?;
        if public_key.n().bits() != 4096 {
            return Err(LicenseError::PublicKey);
        }
        Ok(Self { public_key })
    }

    pub fn verify_file(
        &self,
        path: &Path,
        expected_hwid: &[u8; 64],
    ) -> Result<LicensePayload, LicenseError> {
        let file = fs::read(path).map_err(|_| LicenseError::Read)?;
        let license: LicenseFile =
            serde_json::from_slice(&file).map_err(|_| LicenseError::Format)?;

        let created_at = DateTime::parse_from_rfc3339(&license.payload.created_at)
            .map_err(|_| LicenseError::Timestamp)?;
        if created_at.with_timezone(&Utc) > Utc::now() {
            return Err(LicenseError::Timestamp);
        }

        let signature_bytes = STANDARD
            .decode(license.signature)
            .map_err(|_| LicenseError::Format)?;
        let signature =
            Signature::try_from(signature_bytes.as_slice()).map_err(|_| LicenseError::Format)?;

        let signed_payload =
            serde_json::to_vec(&license.payload).map_err(|_| LicenseError::Format)?;
        VerifyingKey::<Sha512>::new(self.public_key.clone())
            .verify(&signed_payload, &signature)
            .map_err(|_| LicenseError::Signature)?;

        let supplied_hwid = hex::decode(&license.payload.hwid).map_err(|_| LicenseError::Device)?;
        if supplied_hwid.len() != expected_hwid.len()
            || !bool::from(supplied_hwid.as_slice().ct_eq(expected_hwid))
        {
            return Err(LicenseError::Device);
        }

        Ok(license.payload)
    }
}
