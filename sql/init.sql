PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS wabi_cluster_nodes (
    node_uuid TEXT PRIMARY KEY CHECK (length(node_uuid) = 36),
    node_name TEXT NOT NULL CHECK (length(trim(node_name)) BETWEEN 1 AND 128),
    terminal_role TEXT NOT NULL CHECK (terminal_role IN (
        'Primary_Master', 'Reception_Workstation', 'Doctor_Consultation_PC',
        'Salon_Checkin_Kiosk', 'Backoffice_Accounting_PC'
    )),
    static_x25519_public_key BLOB NOT NULL
        CHECK (length(static_x25519_public_key) = 32),
    last_seen_hlc_timestamp BLOB NOT NULL DEFAULT X'000000000000000000000000'
        CHECK (length(last_seen_hlc_timestamp) = 12),
    lan_ip_endpoint TEXT,
    is_authorized_bool INTEGER NOT NULL DEFAULT 0
        CHECK (is_authorized_bool IN (0, 1)),
    owner_authorization_ed25519_sig BLOB
        CHECK (
            owner_authorization_ed25519_sig IS NULL
            OR length(owner_authorization_ed25519_sig) = 64
        ),
    CHECK (
        (is_authorized_bool = 0 AND owner_authorization_ed25519_sig IS NULL)
        OR (is_authorized_bool = 1 AND owner_authorization_ed25519_sig IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS wabi_crdt_oplog (
    op_uuid TEXT PRIMARY KEY CHECK (length(op_uuid) = 36),
    hlc_physical_ms INTEGER NOT NULL CHECK (hlc_physical_ms >= 0),
    hlc_logical_counter INTEGER NOT NULL
        CHECK (hlc_logical_counter BETWEEN 0 AND 4294967295),
    origin_node_uuid TEXT NOT NULL
        REFERENCES wabi_cluster_nodes(node_uuid) ON DELETE RESTRICT,
    target_table_name TEXT NOT NULL CHECK (length(target_table_name) BETWEEN 1 AND 128),
    target_row_uuid TEXT NOT NULL CHECK (length(target_row_uuid) = 36),
    column_name TEXT NOT NULL CHECK (length(column_name) BETWEEN 1 AND 128),
    serialized_value_encrypted BLOB NOT NULL,
    merkle_tree_bucket_hash BLOB NOT NULL
        CHECK (length(merkle_tree_bucket_hash) = 32),
    op_ed25519_signature BLOB NOT NULL
        CHECK (length(op_ed25519_signature) = 64),
    UNIQUE (origin_node_uuid, hlc_physical_ms, hlc_logical_counter, op_uuid)
);

CREATE INDEX IF NOT EXISTS idx_wabi_crdt_oplog_hlc
    ON wabi_crdt_oplog(hlc_physical_ms, hlc_logical_counter, origin_node_uuid);
CREATE INDEX IF NOT EXISTS idx_wabi_crdt_oplog_target
    ON wabi_crdt_oplog(target_table_name, target_row_uuid, column_name);

CREATE TABLE IF NOT EXISTS wabi_backup_snapshots (
    snapshot_uuid TEXT PRIMARY KEY CHECK (length(snapshot_uuid) = 36),
    creation_epoch_ms INTEGER NOT NULL CHECK (creation_epoch_ms >= 0),
    wal_checkpoint_lsn INTEGER NOT NULL CHECK (wal_checkpoint_lsn >= 0),
    uncompressed_bytes INTEGER NOT NULL CHECK (uncompressed_bytes >= 0),
    zstd_compressed_bytes INTEGER NOT NULL CHECK (zstd_compressed_bytes >= 0),
    reed_solomon_data_shards_k INTEGER NOT NULL
        CHECK (reed_solomon_data_shards_k BETWEEN 1 AND 255),
    reed_solomon_parity_shards_m INTEGER NOT NULL
        CHECK (reed_solomon_parity_shards_m BETWEEN 1 AND 255),
    shard_manifest_json TEXT NOT NULL CHECK (json_valid(shard_manifest_json)),
    master_merkle_root BLOB NOT NULL CHECK (length(master_merkle_root) = 32),
    xchacha20_nonce BLOB NOT NULL CHECK (length(xchacha20_nonce) = 24),
    snapshot_blake3_mac BLOB NOT NULL CHECK (length(snapshot_blake3_mac) = 32),
    CHECK (reed_solomon_data_shards_k + reed_solomon_parity_shards_m <= 255)
);

CREATE TABLE IF NOT EXISTS wabi_shamir_key_shares (
    share_index INTEGER PRIMARY KEY CHECK (share_index BETWEEN 1 AND 255),
    threshold_required INTEGER NOT NULL CHECK (threshold_required BETWEEN 2 AND 255),
    total_shares INTEGER NOT NULL CHECK (total_shares BETWEEN threshold_required AND 255),
    public_commitment_point_hex TEXT NOT NULL
        CHECK (length(public_commitment_point_hex) > 0),
    share_creation_epoch INTEGER NOT NULL CHECK (share_creation_epoch >= 0),
    verification_hash BLOB NOT NULL CHECK (length(verification_hash) = 32)
);

CREATE TABLE IF NOT EXISTS wabi_system_config (
    singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    business_mode TEXT NOT NULL
        CHECK (business_mode IN ('retail', 'clinic', 'salon')),
    tax_rate_basis_points INTEGER NOT NULL DEFAULT 0
        CHECK (tax_rate_basis_points BETWEEN 0 AND 10000),
    currency_code TEXT NOT NULL DEFAULT 'USD'
        CHECK (length(currency_code) = 3),
    cryptographic_state BLOB NOT NULL DEFAULT X''
);

INSERT OR IGNORE INTO wabi_system_config (
    singleton_id,
    business_mode,
    tax_rate_basis_points,
    currency_code,
    cryptographic_state
) VALUES (1, 'retail', 0, 'USD', X'');

CREATE TABLE IF NOT EXISTS wabi_vertical_profiles (
    profile_uuid TEXT PRIMARY KEY CHECK (length(profile_uuid) = 36),
    active_vertical_bitmask INTEGER NOT NULL
        CHECK (active_vertical_bitmask BETWEEN 1 AND 7
               AND (active_vertical_bitmask & ~7) = 0),
    terminology_dictionary_json TEXT NOT NULL
        CHECK (json_valid(terminology_dictionary_json)
               AND json_type(terminology_dictionary_json) = 'object'),
    regulatory_preset_enum TEXT NOT NULL CHECK (regulatory_preset_enum IN (
        'general', 'hipaa_us', 'gdpr', 'clinic', 'dental', 'aesthetic',
        'salon', 'retail', 'pharmacy', 'wholesale'
    )),
    license_signature BLOB NOT NULL CHECK (length(license_signature) = 64),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    updated_at_epoch_ms INTEGER NOT NULL CHECK (updated_at_epoch_ms >= created_at_epoch_ms)
);

CREATE TABLE IF NOT EXISTS wabi_clinic_encounters (
    encounter_uuid TEXT PRIMARY KEY CHECK (length(encounter_uuid) = 36),
    appointment_uuid TEXT NOT NULL UNIQUE
        REFERENCES wabi_appointments(appointment_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    patient_uuid TEXT NOT NULL
        REFERENCES wabi_clients(client_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    doctor_uuid TEXT NOT NULL
        REFERENCES wabi_users(user_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    icd10_diagnosis_codes_json TEXT NOT NULL
        CHECK (json_valid(icd10_diagnosis_codes_json)
               AND json_type(icd10_diagnosis_codes_json) = 'array'),
    cpt_procedure_codes_json TEXT NOT NULL
        CHECK (json_valid(cpt_procedure_codes_json)
               AND json_type(cpt_procedure_codes_json) = 'array'),
    vitals_json TEXT NOT NULL
        CHECK (json_valid(vitals_json) AND json_type(vitals_json) = 'object'),
    anatomical_markers_encrypted BLOB NOT NULL,
    soap_notes_encrypted BLOB NOT NULL,
    completed_at_epoch_ms INTEGER NOT NULL CHECK (completed_at_epoch_ms >= 0),
    locked_at_epoch_ms INTEGER CHECK (locked_at_epoch_ms IS NULL OR locked_at_epoch_ms >= completed_at_epoch_ms),
    malpractice_seal_ed25519_sig BLOB
        CHECK (malpractice_seal_ed25519_sig IS NULL
               OR length(malpractice_seal_ed25519_sig) = 64),
    CHECK ((locked_at_epoch_ms IS NULL AND malpractice_seal_ed25519_sig IS NULL)
           OR (locked_at_epoch_ms IS NOT NULL AND malpractice_seal_ed25519_sig IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS idx_wabi_clinic_encounters_patient
    ON wabi_clinic_encounters(patient_uuid, completed_at_epoch_ms DESC);

CREATE TRIGGER IF NOT EXISTS trg_wabi_clinic_encounters_locked_no_update
BEFORE UPDATE ON wabi_clinic_encounters
WHEN OLD.locked_at_epoch_ms IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'sealed clinical encounters are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_clinic_encounters_no_delete
BEFORE DELETE ON wabi_clinic_encounters
BEGIN
    SELECT RAISE(ABORT, 'clinical encounter history cannot be deleted');
END;

CREATE TABLE IF NOT EXISTS wabi_clinic_encounter_addenda (
    addendum_uuid TEXT PRIMARY KEY CHECK (length(addendum_uuid) = 36),
    encounter_uuid TEXT NOT NULL
        REFERENCES wabi_clinic_encounters(encounter_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    author_doctor_uuid TEXT NOT NULL
        REFERENCES wabi_users(user_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    clarification_encrypted BLOB NOT NULL,
    previous_addendum_hash BLOB NOT NULL CHECK (length(previous_addendum_hash) = 32),
    addendum_ed25519_sig BLOB NOT NULL CHECK (length(addendum_ed25519_sig) = 64),
    addendum_hash BLOB NOT NULL CHECK (length(addendum_hash) = 32),
    UNIQUE (encounter_uuid, addendum_hash)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_clinic_addenda_no_update
BEFORE UPDATE ON wabi_clinic_encounter_addenda
BEGIN
    SELECT RAISE(ABORT, 'clinical addenda are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_clinic_addenda_no_delete
BEFORE DELETE ON wabi_clinic_encounter_addenda
BEGIN
    SELECT RAISE(ABORT, 'clinical addenda cannot be deleted');
END;

CREATE TABLE IF NOT EXISTS wabi_clinic_prescriptions (
    rx_uuid TEXT PRIMARY KEY CHECK (length(rx_uuid) = 36),
    encounter_uuid TEXT NOT NULL
        REFERENCES wabi_clinic_encounters(encounter_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    drug_atc_code TEXT NOT NULL CHECK (length(trim(drug_atc_code)) BETWEEN 1 AND 16),
    medication_name TEXT NOT NULL CHECK (length(trim(medication_name)) BETWEEN 1 AND 256),
    dosage_mg_micros INTEGER NOT NULL CHECK (dosage_mg_micros > 0),
    frequency_hours INTEGER NOT NULL CHECK (frequency_hours BETWEEN 1 AND 8760),
    duration_days INTEGER NOT NULL CHECK (duration_days BETWEEN 1 AND 3650),
    calculated_bsa_m2_micros INTEGER CHECK (calculated_bsa_m2_micros IS NULL OR calculated_bsa_m2_micros > 0),
    calculated_crcl_ml_min_micros INTEGER CHECK (calculated_crcl_ml_min_micros IS NULL OR calculated_crcl_ml_min_micros > 0),
    interaction_override_reason_encrypted BLOB,
    doctor_digital_signature BLOB NOT NULL CHECK (length(doctor_digital_signature) = 64),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_salon_patch_tests (
    patch_test_uuid TEXT PRIMARY KEY CHECK (length(patch_test_uuid) = 36),
    client_uuid TEXT NOT NULL
        REFERENCES wabi_clients(client_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    performed_by_user_uuid TEXT NOT NULL
        REFERENCES wabi_users(user_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    performed_at_epoch_ms INTEGER NOT NULL CHECK (performed_at_epoch_ms >= 0),
    outcome TEXT NOT NULL CHECK (outcome IN ('negative', 'positive', 'inconclusive')),
    test_product_encrypted BLOB NOT NULL,
    signature_ed25519 BLOB NOT NULL CHECK (length(signature_ed25519) = 64),
    record_hash BLOB NOT NULL CHECK (length(record_hash) = 32)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_salon_patch_tests_no_update
BEFORE UPDATE ON wabi_salon_patch_tests
BEGIN
    SELECT RAISE(ABORT, 'patch-test records are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_salon_patch_tests_no_delete
BEFORE DELETE ON wabi_salon_patch_tests
BEGIN
    SELECT RAISE(ABORT, 'patch-test records cannot be deleted');
END;

CREATE TABLE IF NOT EXISTS wabi_salon_color_formulas (
    formula_uuid TEXT PRIMARY KEY CHECK (length(formula_uuid) = 36),
    client_uuid TEXT NOT NULL
        REFERENCES wabi_clients(client_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    appointment_uuid TEXT
        REFERENCES wabi_appointments(appointment_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    stylist_uuid TEXT NOT NULL
        REFERENCES wabi_users(user_id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    natural_hair_level INTEGER NOT NULL CHECK (natural_hair_level BETWEEN 1 AND 10),
    grey_percentage INTEGER NOT NULL CHECK (grey_percentage BETWEEN 0 AND 100),
    porosity_index INTEGER NOT NULL CHECK (porosity_index BETWEEN 0 AND 100),
    target_cie_lab_vector_json TEXT NOT NULL
        CHECK (json_valid(target_cie_lab_vector_json)
               AND json_type(target_cie_lab_vector_json) = 'array'
               AND json_array_length(target_cie_lab_vector_json) = 3),
    developer_peroxide_volume INTEGER NOT NULL CHECK (developer_peroxide_volume IN (10, 20, 30, 40)),
    mixing_ratio_micros INTEGER NOT NULL CHECK (mixing_ratio_micros > 0),
    dispensed_pigment_grams_json TEXT NOT NULL
        CHECK (json_valid(dispensed_pigment_grams_json)
               AND json_type(dispensed_pigment_grams_json) = 'object'),
    processing_duration_minutes INTEGER NOT NULL CHECK (processing_duration_minutes BETWEEN 1 AND 600),
    heat_applied_bool INTEGER NOT NULL CHECK (heat_applied_bool IN (0, 1)),
    patch_test_verified_uuid TEXT NOT NULL
        REFERENCES wabi_salon_patch_tests(patch_test_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    formula_mac BLOB NOT NULL CHECK (length(formula_mac) = 32),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE INDEX IF NOT EXISTS idx_wabi_salon_formulas_client
    ON wabi_salon_color_formulas(client_uuid, created_at_epoch_ms DESC);

CREATE TRIGGER IF NOT EXISTS trg_wabi_salon_formulas_no_update
BEFORE UPDATE ON wabi_salon_color_formulas
BEGIN
    SELECT RAISE(ABORT, 'dispensed color formulas are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_salon_formula_patch_test_required
BEFORE INSERT ON wabi_salon_color_formulas
WHEN NOT EXISTS (
    SELECT 1
    FROM wabi_salon_patch_tests AS patch_test
    WHERE patch_test.patch_test_uuid = NEW.patch_test_verified_uuid
      AND patch_test.client_uuid = NEW.client_uuid
      AND patch_test.outcome = 'negative'
    AND patch_test.performed_at_epoch_ms <= CAST(strftime('%s', 'now') AS INTEGER) * 1000 - 172800000
)
BEGIN
    SELECT RAISE(ABORT, 'a matching negative patch test at least 48 hours old is required');
END;

CREATE TABLE IF NOT EXISTS wabi_store_variant_matrix (
    variant_uuid TEXT PRIMARY KEY CHECK (length(variant_uuid) = 36),
    parent_product_uuid TEXT NOT NULL
        REFERENCES wabi_products(product_uuid) ON UPDATE RESTRICT ON DELETE RESTRICT,
    attribute_combination_json TEXT NOT NULL
        CHECK (json_valid(attribute_combination_json)
               AND json_type(attribute_combination_json) = 'object'),
    ean13_barcode TEXT UNIQUE
        CHECK (ean13_barcode IS NULL
               OR (length(ean13_barcode) = 13 AND ean13_barcode NOT GLOB '*[^0-9]*')),
    scale_plu_code TEXT UNIQUE
        CHECK (scale_plu_code IS NULL
               OR (length(scale_plu_code) BETWEEN 1 AND 8 AND scale_plu_code NOT GLOB '*[^0-9]*')),
    serial_imei_tracking_bool INTEGER NOT NULL DEFAULT 0
        CHECK (serial_imei_tracking_bool IN (0, 1)),
    warranty_duration_days INTEGER NOT NULL DEFAULT 0 CHECK (warranty_duration_days >= 0),
    b2b_tier_pricing_json TEXT NOT NULL DEFAULT '{}'
        CHECK (json_valid(b2b_tier_pricing_json)
               AND json_type(b2b_tier_pricing_json) = 'object'),
    linear_shelf_cm_micros INTEGER NOT NULL DEFAULT 0
        CHECK (linear_shelf_cm_micros >= 0),
    UNIQUE (parent_product_uuid, attribute_combination_json)
);

CREATE INDEX IF NOT EXISTS idx_wabi_store_variant_parent
    ON wabi_store_variant_matrix(parent_product_uuid);

CREATE TABLE IF NOT EXISTS wabi_roles (
    role_id INTEGER PRIMARY KEY,
    role_name TEXT NOT NULL UNIQUE,
    permissions_bitmask INTEGER NOT NULL
);

INSERT OR IGNORE INTO wabi_roles (role_id, role_name, permissions_bitmask)
VALUES
    (1, 'owner', -1),
    (2, 'clinic_practitioner', 240),
    (3, 'salon_stylist', 1328),
    (4, 'retail_manager', 2619),
    (5, 'accountant', 22544384),
    (6, 'finance_approver', 11010048);

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 4100
WHERE role_name IN ('clinic_practitioner', 'salon_stylist', 'retail_manager');

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 57344
WHERE role_name = 'retail_manager';

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 65536
WHERE role_name IN ('retail_manager', 'clinic_practitioner', 'salon_stylist');

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 458752
WHERE role_name = 'retail_manager';

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 131072
WHERE role_name IN ('clinic_practitioner', 'salon_stylist');

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 4294967296
WHERE role_name IN ('owner', 'accountant', 'finance_approver', 'retail_manager');

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 8589934592
WHERE role_name IN ('owner', 'finance_approver', 'retail_manager');

CREATE TABLE IF NOT EXISTS wabi_users (
    user_id TEXT PRIMARY KEY
        CHECK (
            length(user_id) = 36
            AND substr(user_id, 9, 1) = '-'
            AND substr(user_id, 14, 1) = '-'
            AND substr(user_id, 19, 1) = '-'
            AND substr(user_id, 24, 1) = '-'
            AND substr(user_id, 15, 1) = '4'
            AND lower(substr(user_id, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    username TEXT NOT NULL COLLATE NOCASE UNIQUE
        CHECK (length(username) BETWEEN 1 AND 128),
    password_hash TEXT NOT NULL,
    failed_login_attempts INTEGER NOT NULL DEFAULT 0
        CHECK (failed_login_attempts >= 0),
    lockout_until_timestamp INTEGER,
    role_id INTEGER NOT NULL REFERENCES wabi_roles(role_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    is_active INTEGER NOT NULL DEFAULT 1
        CHECK (is_active IN (0, 1))
);

CREATE INDEX IF NOT EXISTS idx_wabi_users_role_id
    ON wabi_users(role_id);

CREATE TABLE IF NOT EXISTS wabi_clients (
    client_id TEXT PRIMARY KEY
        CHECK (
            length(client_id) = 36
            AND substr(client_id, 9, 1) = '-'
            AND substr(client_id, 14, 1) = '-'
            AND substr(client_id, 19, 1) = '-'
            AND substr(client_id, 24, 1) = '-'
            AND substr(client_id, 15, 1) = '4'
            AND lower(substr(client_id, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    client_code TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL,
    phone_blind_index BLOB
        CHECK (phone_blind_index IS NULL OR length(phone_blind_index) = 32),
    phone_encrypted BLOB,
    national_id_blind_index BLOB
        CHECK (
            national_id_blind_index IS NULL
            OR length(national_id_blind_index) = 32
        ),
    national_id_encrypted BLOB,
    email_blind_index BLOB
        CHECK (email_blind_index IS NULL OR length(email_blind_index) = 32),
    email BLOB,
    gender TEXT,
    birth_date TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    loyalty_points_balance INTEGER NOT NULL DEFAULT 0
        CHECK (loyalty_points_balance >= 0),
    credit_limit_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (credit_limit_minor_units >= 0),
    current_debt_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (current_debt_minor_units >= 0),
    rfm_segment TEXT
        CHECK (
            rfm_segment IS NULL
            OR rfm_segment IN (
                'diamond_vip', 'loyal_regular', 'promising',
                'at_risk', 'hibernating'
            )
        ),
    churn_probability REAL
        CHECK (
            churn_probability IS NULL
            OR (churn_probability >= 0.0 AND churn_probability <= 1.0)
        ),
    CHECK (
        (phone_blind_index IS NULL AND phone_encrypted IS NULL)
        OR (phone_blind_index IS NOT NULL AND phone_encrypted IS NOT NULL)
    ),
    CHECK (
        (national_id_blind_index IS NULL AND national_id_encrypted IS NULL)
        OR (
            national_id_blind_index IS NOT NULL
            AND national_id_encrypted IS NOT NULL
        )
    ),
    CHECK (
        (email_blind_index IS NULL AND email IS NULL)
        OR (email_blind_index IS NOT NULL AND email IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_wabi_clients_name
    ON wabi_clients(full_name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_wabi_clients_phone_blind_index
    ON wabi_clients(phone_blind_index);
CREATE INDEX IF NOT EXISTS idx_wabi_clients_national_id_blind_index
    ON wabi_clients(national_id_blind_index);
CREATE INDEX IF NOT EXISTS idx_wabi_clients_email_blind_index
    ON wabi_clients(email_blind_index);
CREATE INDEX IF NOT EXISTS idx_wabi_clients_segment
    ON wabi_clients(rfm_segment);

CREATE TABLE IF NOT EXISTS wabi_client_profiles (
    client_id TEXT PRIMARY KEY
        REFERENCES wabi_clients(client_id) ON DELETE CASCADE,
    profile_kind TEXT NOT NULL
        CHECK (profile_kind IN ('clinic', 'salon', 'store')),
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK (schema_version = 1),
    profile_json TEXT NOT NULL
        CHECK (
            json_valid(profile_json)
            AND json_type(profile_json, '$.kind') = 'text'
            AND json_extract(profile_json, '$.kind') = profile_kind
        ),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS wabi_client_transactions (
    transaction_id TEXT PRIMARY KEY
        CHECK (
            length(transaction_id) = 36
            AND substr(transaction_id, 9, 1) = '-'
            AND substr(transaction_id, 14, 1) = '-'
            AND substr(transaction_id, 19, 1) = '-'
            AND substr(transaction_id, 24, 1) = '-'
            AND substr(transaction_id, 15, 1) = '4'
            AND lower(substr(transaction_id, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    client_id TEXT NOT NULL
        REFERENCES wabi_clients(client_id) ON DELETE CASCADE,
    event_kind TEXT NOT NULL CHECK (event_kind IN ('visit', 'invoice')),
    occurred_at INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('completed', 'voided', 'refunded')),
    net_amount_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (net_amount_minor_units >= 0),
    currency_code TEXT NOT NULL CHECK (length(currency_code) = 3)
);

CREATE INDEX IF NOT EXISTS idx_wabi_client_transactions_rfm
    ON wabi_client_transactions(client_id, status, occurred_at);

CREATE TABLE IF NOT EXISTS wabi_client_attachments (
    attachment_id TEXT PRIMARY KEY
        CHECK (
            length(attachment_id) = 36
            AND substr(attachment_id, 9, 1) = '-'
            AND substr(attachment_id, 14, 1) = '-'
            AND substr(attachment_id, 19, 1) = '-'
            AND substr(attachment_id, 24, 1) = '-'
            AND substr(attachment_id, 15, 1) = '4'
            AND lower(substr(attachment_id, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    client_id TEXT NOT NULL
        REFERENCES wabi_clients(client_id) ON DELETE CASCADE,
    file_name TEXT NOT NULL,
    media_type TEXT NOT NULL,
    plaintext_size_bytes INTEGER NOT NULL CHECK (plaintext_size_bytes >= 0),
    compressed_size_bytes INTEGER NOT NULL CHECK (compressed_size_bytes >= 0),
    chunk_count INTEGER NOT NULL CHECK (chunk_count > 0),
    compression TEXT NOT NULL DEFAULT 'zstd'
        CHECK (compression = 'zstd'),
    compression_level INTEGER NOT NULL DEFAULT 9
        CHECK (compression_level = 9),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS wabi_client_attachment_chunks (
    attachment_id TEXT NOT NULL
        REFERENCES wabi_client_attachments(attachment_id) ON DELETE CASCADE,
    chunk_index INTEGER NOT NULL CHECK (chunk_index >= 0),
    encrypted_chunk BLOB NOT NULL,
    PRIMARY KEY (attachment_id, chunk_index)
);

CREATE INDEX IF NOT EXISTS idx_wabi_client_attachments_client
    ON wabi_client_attachments(client_id, created_at);

CREATE TABLE IF NOT EXISTS wabi_resources (
    resource_uuid TEXT PRIMARY KEY
        CHECK (
            length(resource_uuid) = 36
            AND substr(resource_uuid, 9, 1) = '-'
            AND substr(resource_uuid, 14, 1) = '-'
            AND substr(resource_uuid, 19, 1) = '-'
            AND substr(resource_uuid, 24, 1) = '-'
            AND substr(resource_uuid, 15, 1) = '4'
            AND lower(substr(resource_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    resource_type TEXT NOT NULL CHECK (resource_type IN (
        'doctor', 'stylist', 'technician', 'consultation_room',
        'surgery_room', 'salon_chair', 'medical_device', 'rental_item'
    )),
    working_hours_json TEXT NOT NULL
        CHECK (json_valid(working_hours_json)
               AND json_type(working_hours_json) = 'array'),
    hourly_cost_rate_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (hourly_cost_rate_minor_units >= 0),
    currency_code TEXT NOT NULL DEFAULT 'USD'
        CHECK (length(currency_code) = 3
               AND currency_code = upper(currency_code)),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1))
);

CREATE INDEX IF NOT EXISTS idx_wabi_resources_type_active
    ON wabi_resources(resource_type, is_active, name);

CREATE TABLE IF NOT EXISTS wabi_service_blueprints (
    service_uuid TEXT PRIMARY KEY
        CHECK (
            length(service_uuid) = 36
            AND substr(service_uuid, 9, 1) = '-'
            AND substr(service_uuid, 14, 1) = '-'
            AND substr(service_uuid, 19, 1) = '-'
            AND substr(service_uuid, 24, 1) = '-'
            AND substr(service_uuid, 15, 1) = '4'
            AND lower(substr(service_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    base_price_minor_units INTEGER NOT NULL CHECK (base_price_minor_units > 0),
    tax_category TEXT NOT NULL CHECK (length(trim(tax_category)) BETWEEN 1 AND 64),
    currency_code TEXT NOT NULL DEFAULT 'USD'
        CHECK (length(currency_code) = 3
               AND currency_code = upper(currency_code)),
    stages_dag_json TEXT NOT NULL
        CHECK (json_valid(stages_dag_json)
               AND json_type(stages_dag_json) = 'object'),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_wabi_service_blueprints_active
    ON wabi_service_blueprints(is_active, name);

CREATE TABLE IF NOT EXISTS wabi_appointments (
    appointment_uuid TEXT PRIMARY KEY
        CHECK (
            length(appointment_uuid) = 36
            AND substr(appointment_uuid, 9, 1) = '-'
            AND substr(appointment_uuid, 14, 1) = '-'
            AND substr(appointment_uuid, 19, 1) = '-'
            AND substr(appointment_uuid, 24, 1) = '-'
            AND substr(appointment_uuid, 15, 1) = '4'
            AND lower(substr(appointment_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    client_uuid TEXT NOT NULL REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    service_uuid TEXT NOT NULL REFERENCES wabi_service_blueprints(service_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    booking_reference TEXT NOT NULL UNIQUE,
    status_state_machine TEXT NOT NULL DEFAULT 'booked'
        CHECK (status_state_machine IN (
            'booked', 'confirmed', 'arrived', 'in_progress',
            'completed_pending_payment', 'settled', 'cancelled', 'no_show'
        )),
    deposit_required_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (deposit_required_minor_units >= 0),
    deposit_paid_minor_units INTEGER NOT NULL DEFAULT 0
        CHECK (deposit_paid_minor_units >= 0
               AND deposit_paid_minor_units <= deposit_required_minor_units),
    no_show_probability REAL NOT NULL DEFAULT 0.1
        CHECK (no_show_probability >= 0.0 AND no_show_probability <= 1.0),
    cryptographic_receipt_signature BLOB NOT NULL
        CHECK (length(cryptographic_receipt_signature) = 64),
    receipt_payload BLOB NOT NULL,
    created_by_user TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    start_epoch_ms INTEGER NOT NULL CHECK (start_epoch_ms >= 0),
    end_epoch_ms INTEGER NOT NULL CHECK (end_epoch_ms > start_epoch_ms)
);

CREATE INDEX IF NOT EXISTS idx_wabi_appointments_resource_window
    ON wabi_appointments(status_state_machine, start_epoch_ms, end_epoch_ms);
CREATE INDEX IF NOT EXISTS idx_wabi_appointments_client
    ON wabi_appointments(client_uuid, start_epoch_ms DESC);

CREATE TABLE IF NOT EXISTS wabi_appointment_receipts (
    receipt_uuid TEXT PRIMARY KEY
        CHECK (
            length(receipt_uuid) = 36
            AND substr(receipt_uuid, 9, 1) = '-'
            AND substr(receipt_uuid, 14, 1) = '-'
            AND substr(receipt_uuid, 19, 1) = '-'
            AND substr(receipt_uuid, 24, 1) = '-'
            AND substr(receipt_uuid, 15, 1) = '4'
            AND lower(substr(receipt_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    appointment_uuid TEXT NOT NULL REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    receipt_payload BLOB NOT NULL,
    receipt_signature BLOB NOT NULL CHECK (length(receipt_signature) = 64),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE INDEX IF NOT EXISTS idx_wabi_appointment_receipts_parent
    ON wabi_appointment_receipts(appointment_uuid, created_at_epoch_ms);

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_receipts_no_update
BEFORE UPDATE ON wabi_appointment_receipts
BEGIN
    SELECT RAISE(ABORT, 'appointment receipts are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_receipts_no_delete
BEFORE DELETE ON wabi_appointment_receipts
BEGIN
    SELECT RAISE(ABORT, 'appointment receipts are immutable');
END;

CREATE TABLE IF NOT EXISTS wabi_appointment_segments (
    segment_uuid TEXT PRIMARY KEY
        CHECK (
            length(segment_uuid) = 36
            AND substr(segment_uuid, 9, 1) = '-'
            AND substr(segment_uuid, 14, 1) = '-'
            AND substr(segment_uuid, 19, 1) = '-'
            AND substr(segment_uuid, 24, 1) = '-'
            AND substr(segment_uuid, 15, 1) = '4'
            AND lower(substr(segment_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    appointment_uuid TEXT NOT NULL
        REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    stage_id TEXT NOT NULL,
    stage_index INTEGER NOT NULL CHECK (stage_index >= 0),
    start_epoch_ms INTEGER NOT NULL CHECK (start_epoch_ms >= 0),
    end_epoch_ms INTEGER NOT NULL CHECK (end_epoch_ms > start_epoch_ms),
    cleanup_buffer_ms INTEGER NOT NULL DEFAULT 0 CHECK (cleanup_buffer_ms >= 0),
    assigned_staff_uuid TEXT REFERENCES wabi_resources(resource_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    assigned_room_uuid TEXT REFERENCES wabi_resources(resource_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    assigned_equipment_uuid TEXT REFERENCES wabi_resources(resource_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    UNIQUE (appointment_uuid, stage_id)
);

CREATE INDEX IF NOT EXISTS idx_wabi_appointment_segments_staff_time
    ON wabi_appointment_segments(assigned_staff_uuid, start_epoch_ms, end_epoch_ms);
CREATE INDEX IF NOT EXISTS idx_wabi_appointment_segments_room_time
    ON wabi_appointment_segments(assigned_room_uuid, start_epoch_ms, end_epoch_ms);
CREATE INDEX IF NOT EXISTS idx_wabi_appointment_segments_equipment_time
    ON wabi_appointment_segments(assigned_equipment_uuid, start_epoch_ms, end_epoch_ms);
CREATE INDEX IF NOT EXISTS idx_wabi_appointment_segments_parent
    ON wabi_appointment_segments(appointment_uuid, stage_index);

CREATE TABLE IF NOT EXISTS wabi_appointment_ledger_entries (
    ledger_entry_uuid TEXT PRIMARY KEY
        CHECK (
            length(ledger_entry_uuid) = 36
            AND substr(ledger_entry_uuid, 9, 1) = '-'
            AND substr(ledger_entry_uuid, 14, 1) = '-'
            AND substr(ledger_entry_uuid, 19, 1) = '-'
            AND substr(ledger_entry_uuid, 24, 1) = '-'
            AND substr(ledger_entry_uuid, 15, 1) = '4'
            AND lower(substr(ledger_entry_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    appointment_uuid TEXT NOT NULL REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    entry_kind TEXT NOT NULL CHECK (entry_kind IN (
        'service_charge', 'deposit_received', 'payment_received', 'refund'
    )),
    amount_minor_units INTEGER NOT NULL CHECK (amount_minor_units > 0),
    currency_code TEXT NOT NULL CHECK (length(currency_code) = 3),
    created_by_user TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    previous_entry_hash BLOB,
    entry_hash BLOB NOT NULL CHECK (length(entry_hash) = 32),
    entry_signature BLOB NOT NULL CHECK (length(entry_signature) = 64)
);

CREATE INDEX IF NOT EXISTS idx_wabi_appointment_ledger_parent
    ON wabi_appointment_ledger_entries(appointment_uuid, created_at);

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_ledger_chain
BEFORE INSERT ON wabi_appointment_ledger_entries
WHEN NEW.previous_entry_hash IS NOT (
    SELECT entry_hash FROM wabi_appointment_ledger_entries
    WHERE appointment_uuid = NEW.appointment_uuid
    ORDER BY rowid DESC LIMIT 1
)
BEGIN
    SELECT RAISE(ABORT, 'appointment ledger hash chain is out of sequence');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_ledger_no_update
BEFORE UPDATE ON wabi_appointment_ledger_entries
BEGIN
    SELECT RAISE(ABORT, 'appointment ledger entries are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_ledger_no_delete
BEFORE DELETE ON wabi_appointment_ledger_entries
BEGIN
    SELECT RAISE(ABORT, 'appointment ledger entries are immutable');
END;

CREATE TABLE IF NOT EXISTS wabi_appointment_transitions (
    transition_uuid TEXT PRIMARY KEY
        CHECK (
            length(transition_uuid) = 36
            AND substr(transition_uuid, 9, 1) = '-'
            AND substr(transition_uuid, 14, 1) = '-'
            AND substr(transition_uuid, 19, 1) = '-'
            AND substr(transition_uuid, 24, 1) = '-'
            AND substr(transition_uuid, 15, 1) = '4'
            AND lower(substr(transition_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    appointment_uuid TEXT NOT NULL REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    previous_state TEXT NOT NULL,
    next_state TEXT NOT NULL,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    occurred_at_epoch_ms INTEGER NOT NULL CHECK (occurred_at_epoch_ms >= 0),
    ledger_entry_uuid TEXT REFERENCES wabi_appointment_ledger_entries(ledger_entry_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    transition_signature BLOB NOT NULL CHECK (length(transition_signature) = 64)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_transitions_no_update
BEFORE UPDATE ON wabi_appointment_transitions
BEGIN
    SELECT RAISE(ABORT, 'appointment transitions are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_transitions_no_delete
BEFORE DELETE ON wabi_appointment_transitions
BEGIN
    SELECT RAISE(ABORT, 'appointment transitions are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointments_state_requires_transition
BEFORE UPDATE OF status_state_machine ON wabi_appointments
WHEN NEW.status_state_machine <> OLD.status_state_machine
 AND NOT EXISTS (
    SELECT 1 FROM wabi_appointment_transitions
    WHERE appointment_uuid = OLD.appointment_uuid
      AND previous_state = OLD.status_state_machine
      AND next_state = NEW.status_state_machine
 )
BEGIN
    SELECT RAISE(ABORT, 'appointment state change requires a signed transition');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointments_completion_requires_charge
BEFORE UPDATE OF status_state_machine ON wabi_appointments
WHEN NEW.status_state_machine = 'completed_pending_payment'
 AND OLD.status_state_machine = 'in_progress'
 AND NOT EXISTS (
    SELECT 1 FROM wabi_appointment_ledger_entries
    WHERE appointment_uuid = OLD.appointment_uuid
      AND entry_kind = 'service_charge'
 )
BEGIN
    SELECT RAISE(ABORT, 'completion requires a service-charge ledger entry');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointments_settlement_requires_payment
BEFORE UPDATE OF status_state_machine ON wabi_appointments
WHEN NEW.status_state_machine = 'settled'
 AND NOT EXISTS (
    SELECT 1 FROM wabi_appointment_ledger_entries
    WHERE appointment_uuid = OLD.appointment_uuid
      AND entry_kind = 'payment_received'
 )
BEGIN
    SELECT RAISE(ABORT, 'settlement requires a payment ledger entry');
END;

CREATE TABLE IF NOT EXISTS wabi_appointment_reschedule_events (
    reschedule_uuid TEXT PRIMARY KEY
        CHECK (
            length(reschedule_uuid) = 36
            AND substr(reschedule_uuid, 9, 1) = '-'
            AND substr(reschedule_uuid, 14, 1) = '-'
            AND substr(reschedule_uuid, 19, 1) = '-'
            AND substr(reschedule_uuid, 24, 1) = '-'
            AND substr(reschedule_uuid, 15, 1) = '4'
            AND lower(substr(reschedule_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    appointment_uuid TEXT NOT NULL REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    previous_start_epoch_ms INTEGER NOT NULL CHECK (previous_start_epoch_ms >= 0),
    next_start_epoch_ms INTEGER NOT NULL CHECK (next_start_epoch_ms >= 0),
    occurred_at_epoch_ms INTEGER NOT NULL CHECK (occurred_at_epoch_ms >= 0),
    event_signature BLOB NOT NULL CHECK (length(event_signature) = 64)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_reschedules_no_update
BEFORE UPDATE ON wabi_appointment_reschedule_events
BEGIN
    SELECT RAISE(ABORT, 'appointment reschedule history is immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointment_reschedules_no_delete
BEFORE DELETE ON wabi_appointment_reschedule_events
BEGIN
    SELECT RAISE(ABORT, 'appointment reschedule history is immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_appointments_no_delete
BEFORE DELETE ON wabi_appointments
BEGIN
    SELECT RAISE(ABORT, 'appointments cannot be deleted; cancel them instead');
END;

CREATE TABLE IF NOT EXISTS wabi_walkin_queue (
    queue_uuid TEXT PRIMARY KEY
        CHECK (
            length(queue_uuid) = 36
            AND substr(queue_uuid, 9, 1) = '-'
            AND substr(queue_uuid, 14, 1) = '-'
            AND substr(queue_uuid, 19, 1) = '-'
            AND substr(queue_uuid, 24, 1) = '-'
            AND substr(queue_uuid, 15, 1) = '4'
            AND lower(substr(queue_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    client_uuid TEXT NOT NULL REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    priority_score REAL NOT NULL DEFAULT 0,
    arrival_epoch_ms INTEGER NOT NULL CHECK (arrival_epoch_ms >= 0),
    estimated_service_duration_ms INTEGER NOT NULL
        CHECK (estimated_service_duration_ms > 0),
    assigned_ticket_number INTEGER NOT NULL UNIQUE
        CHECK (assigned_ticket_number > 0),
    current_stage TEXT NOT NULL DEFAULT 'waiting'
        CHECK (current_stage IN ('waiting', 'called', 'in_service', 'completed', 'left')),
    service_started_epoch_ms INTEGER
        CHECK (service_started_epoch_ms IS NULL OR service_started_epoch_ms >= 0),
    service_resource_uuid TEXT REFERENCES wabi_resources(resource_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_wabi_walkin_queue_priority
    ON wabi_walkin_queue(current_stage, priority_score DESC, arrival_epoch_ms);

CREATE TABLE IF NOT EXISTS wabi_product_categories (
    category_uuid TEXT PRIMARY KEY
        CHECK (
            length(category_uuid) = 36
            AND substr(category_uuid, 15, 1) = '4'
            AND lower(substr(category_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    name TEXT NOT NULL UNIQUE CHECK (length(trim(name)) BETWEEN 1 AND 120),
    parent_category_uuid TEXT REFERENCES wabi_product_categories(category_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS wabi_suppliers (
    supplier_uuid TEXT PRIMARY KEY
        CHECK (
            length(supplier_uuid) = 36
            AND substr(supplier_uuid, 15, 1) = '4'
            AND lower(substr(supplier_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    supplier_code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    legal_name TEXT NOT NULL DEFAULT '' CHECK (length(legal_name) <= 240),
    tax_registration_number BLOB,
    domain_category TEXT NOT NULL DEFAULT 'Retail_Wholesaler'
        CHECK (domain_category IN ('Pharmaceutical_Distributor', 'Cosmetic_Laboratory',
            'Retail_Wholesaler', 'Medical_Equipment_Vendor')),
    payment_terms_days INTEGER NOT NULL DEFAULT 0 CHECK (payment_terms_days BETWEEN 0 AND 365),
    credit_limit_micros INTEGER NOT NULL DEFAULT 0 CHECK (credit_limit_micros >= 0),
    lead_time_mean_days_micros INTEGER NOT NULL DEFAULT 0 CHECK (lead_time_mean_days_micros >= 0),
    lead_time_std_dev_days_micros INTEGER NOT NULL DEFAULT 0 CHECK (lead_time_std_dev_days_micros >= 0),
    ahp_composite_score_micros INTEGER NOT NULL DEFAULT 0
        CHECK (ahp_composite_score_micros BETWEEN 0 AND 1000000),
    bank_details_encrypted BLOB,
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1))
);

CREATE TABLE IF NOT EXISTS wabi_warehouses (
    warehouse_uuid TEXT PRIMARY KEY
        CHECK (
            length(warehouse_uuid) = 36
            AND substr(warehouse_uuid, 15, 1) = '4'
            AND lower(substr(warehouse_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    warehouse_code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1))
);

CREATE TABLE IF NOT EXISTS wabi_products (
    product_uuid TEXT PRIMARY KEY
        CHECK (
            length(product_uuid) = 36
            AND substr(product_uuid, 15, 1) = '4'
            AND lower(substr(product_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    sku TEXT NOT NULL UNIQUE CHECK (length(trim(sku)) BETWEEN 1 AND 80),
    gs1_gtin TEXT UNIQUE
        CHECK (gs1_gtin IS NULL OR (length(gs1_gtin) = 14 AND gs1_gtin NOT GLOB '*[^0-9]*')),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 200),
    category_uuid TEXT REFERENCES wabi_product_categories(category_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    item_nature TEXT NOT NULL CHECK (item_nature IN (
        'retail_good', 'service_consumable', 'dual_use',
        'medical_controlled', 'kit_bundle'
    )),
    base_unit_of_measure TEXT NOT NULL CHECK (base_unit_of_measure IN (
        'piece', 'gram', 'milliliter', 'milligram', 'international_unit'
    )),
    conversion_matrix_json TEXT NOT NULL DEFAULT '[]'
        CHECK (json_valid(conversion_matrix_json) AND json_type(conversion_matrix_json) = 'array'),
    tax_rate_micros INTEGER NOT NULL DEFAULT 0
        CHECK (tax_rate_micros BETWEEN 0 AND 1000000),
    minimum_margin_micros INTEGER NOT NULL DEFAULT 0
        CHECK (minimum_margin_micros BETWEEN 0 AND 1000000),
    on_hand_qty_micros INTEGER NOT NULL DEFAULT 0 CHECK (on_hand_qty_micros >= 0),
    moving_average_cost_micros INTEGER NOT NULL DEFAULT 0
        CHECK (moving_average_cost_micros >= 0),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at_epoch_ms INTEGER NOT NULL DEFAULT 0 CHECK (created_at_epoch_ms >= 0),
    updated_at_epoch_ms INTEGER NOT NULL DEFAULT 0 CHECK (updated_at_epoch_ms >= 0)
);

CREATE INDEX IF NOT EXISTS idx_wabi_products_name_active
    ON wabi_products(is_active, name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_wabi_products_category
    ON wabi_products(category_uuid, is_active);

CREATE TABLE IF NOT EXISTS wabi_inventory_batches (
    batch_uuid TEXT PRIMARY KEY
        CHECK (
            length(batch_uuid) = 36
            AND substr(batch_uuid, 15, 1) = '4'
            AND lower(substr(batch_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    product_uuid TEXT NOT NULL REFERENCES wabi_products(product_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    warehouse_uuid TEXT NOT NULL REFERENCES wabi_warehouses(warehouse_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    supplier_uuid TEXT REFERENCES wabi_suppliers(supplier_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    lot_number TEXT NOT NULL CHECK (length(trim(lot_number)) BETWEEN 1 AND 120),
    manufacture_epoch INTEGER CHECK (manufacture_epoch IS NULL OR manufacture_epoch >= 0),
    expiry_epoch INTEGER CHECK (expiry_epoch IS NULL OR expiry_epoch >= 0),
    initial_qty_micros INTEGER NOT NULL CHECK (initial_qty_micros >= 0),
    remaining_qty_micros INTEGER NOT NULL CHECK (remaining_qty_micros >= 0),
    unit_acquisition_cost_micros INTEGER NOT NULL
        CHECK (unit_acquisition_cost_micros >= 0),
    landed_cost_allocation_micros INTEGER NOT NULL DEFAULT 0
        CHECK (landed_cost_allocation_micros >= 0),
    quarantine_status TEXT NOT NULL DEFAULT 'released'
        CHECK (quarantine_status IN ('released', 'quarantined', 'recalled')),
    received_at_epoch_ms INTEGER NOT NULL CHECK (received_at_epoch_ms >= 0)
);

CREATE INDEX IF NOT EXISTS idx_wabi_inventory_batches_fefo
    ON wabi_inventory_batches(product_uuid, warehouse_uuid, quarantine_status, expiry_epoch);
CREATE INDEX IF NOT EXISTS idx_wabi_inventory_batches_fifo
    ON wabi_inventory_batches(product_uuid, warehouse_uuid, quarantine_status, received_at_epoch_ms);

CREATE TRIGGER IF NOT EXISTS trg_wabi_medical_batch_requires_expiry
BEFORE INSERT ON wabi_inventory_batches
WHEN NEW.expiry_epoch IS NULL
 AND (SELECT item_nature FROM wabi_products WHERE product_uuid = NEW.product_uuid)
     IN ('service_consumable', 'medical_controlled')
BEGIN
    SELECT RAISE(ABORT, 'regulated and consumable batches require an expiry date');
END;

CREATE TABLE IF NOT EXISTS wabi_service_bom (
    bom_uuid TEXT PRIMARY KEY
        CHECK (
            length(bom_uuid) = 36
            AND substr(bom_uuid, 15, 1) = '4'
            AND lower(substr(bom_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    service_uuid TEXT NOT NULL REFERENCES wabi_service_blueprints(service_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    product_uuid TEXT NOT NULL REFERENCES wabi_products(product_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    standard_consumption_qty_micros INTEGER NOT NULL
        CHECK (standard_consumption_qty_micros > 0),
    waste_tolerance_percentage_micros INTEGER NOT NULL DEFAULT 0
        CHECK (waste_tolerance_percentage_micros BETWEEN 0 AND 1000000),
    is_mandatory INTEGER NOT NULL DEFAULT 1 CHECK (is_mandatory IN (0, 1)),
    UNIQUE (service_uuid, product_uuid)
);

CREATE INDEX IF NOT EXISTS idx_wabi_service_bom_service
    ON wabi_service_bom(service_uuid, is_mandatory);

CREATE TABLE IF NOT EXISTS wabi_stock_movements (
    movement_uuid TEXT PRIMARY KEY
        CHECK (
            length(movement_uuid) = 36
            AND substr(movement_uuid, 15, 1) = '4'
            AND lower(substr(movement_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    sequence_id INTEGER NOT NULL UNIQUE CHECK (sequence_id > 0),
    product_uuid TEXT NOT NULL REFERENCES wabi_products(product_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    batch_uuid TEXT NOT NULL REFERENCES wabi_inventory_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    movement_type TEXT NOT NULL CHECK (movement_type IN (
        'purchase_receipt', 'sale_deduction', 'service_backbar_consumption',
        'return_in', 'return_out', 'shrinkage_adjustment', 'transfer'
    )),
    delta_qty_micros INTEGER NOT NULL CHECK (delta_qty_micros != 0),
    moving_average_cost_snapshot_micros INTEGER NOT NULL
        CHECK (moving_average_cost_snapshot_micros >= 0),
    reference_document_uuid TEXT,
    performed_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    timestamp_epoch_ms INTEGER NOT NULL CHECK (timestamp_epoch_ms >= 0),
    previous_movement_hash BLOB
        CHECK (previous_movement_hash IS NULL OR length(previous_movement_hash) = 32),
    cryptographic_row_mac BLOB NOT NULL CHECK (length(cryptographic_row_mac) = 32)
);

CREATE INDEX IF NOT EXISTS idx_wabi_stock_movements_product_sequence
    ON wabi_stock_movements(product_uuid, sequence_id);
CREATE INDEX IF NOT EXISTS idx_wabi_stock_movements_batch_sequence
    ON wabi_stock_movements(batch_uuid, sequence_id);
CREATE INDEX IF NOT EXISTS idx_wabi_stock_movements_reference
    ON wabi_stock_movements(reference_document_uuid, movement_type);

CREATE TRIGGER IF NOT EXISTS trg_wabi_stock_movements_no_update
BEFORE UPDATE ON wabi_stock_movements
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Ledger Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_stock_movements_no_delete
BEFORE DELETE ON wabi_stock_movements
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Ledger Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_purchase_orders (
    purchase_order_uuid TEXT PRIMARY KEY
        CHECK (
            length(purchase_order_uuid) = 36
            AND substr(purchase_order_uuid, 15, 1) = '4'
            AND lower(substr(purchase_order_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    supplier_uuid TEXT REFERENCES wabi_suppliers(supplier_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    po_number TEXT NOT NULL DEFAULT '',
    status_fsm TEXT NOT NULL DEFAULT 'Draft' CHECK (status_fsm IN
        ('Draft', 'Approved_Sent', 'Partially_Received', 'Closed_Matched', 'Disputed_Hold')),
    expected_delivery_epoch INTEGER CHECK (expected_delivery_epoch IS NULL OR expected_delivery_epoch >= 0),
    subtotal_micros INTEGER NOT NULL DEFAULT 0 CHECK (subtotal_micros >= 0),
    tax_micros INTEGER NOT NULL DEFAULT 0 CHECK (tax_micros >= 0),
    shipping_landed_estimate_micros INTEGER NOT NULL DEFAULT 0
        CHECK (shipping_landed_estimate_micros >= 0),
    total_micros INTEGER NOT NULL DEFAULT 0 CHECK (total_micros >= 0),
    approval_ed25519_sig BLOB,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'submitted', 'received', 'cancelled')),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    created_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS wabi_purchase_order_lines (
    purchase_order_uuid TEXT NOT NULL REFERENCES wabi_purchase_orders(purchase_order_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    product_uuid TEXT NOT NULL REFERENCES wabi_products(product_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    suggested_qty_micros INTEGER NOT NULL CHECK (suggested_qty_micros > 0),
    unit_price_micros INTEGER NOT NULL DEFAULT 0 CHECK (unit_price_micros >= 0),
    reorder_point_qty_micros INTEGER NOT NULL CHECK (reorder_point_qty_micros >= 0),
    forecast_mean_daily_demand_micros INTEGER NOT NULL
        CHECK (forecast_mean_daily_demand_micros >= 0),
    forecast_safety_stock_qty_micros INTEGER NOT NULL
        CHECK (forecast_safety_stock_qty_micros >= 0),
    PRIMARY KEY (purchase_order_uuid, product_uuid)
);

CREATE TABLE IF NOT EXISTS wabi_stocktakes (
    stocktake_uuid TEXT PRIMARY KEY
        CHECK (
            length(stocktake_uuid) = 36
            AND substr(stocktake_uuid, 15, 1) = '4'
            AND lower(substr(stocktake_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    warehouse_uuid TEXT NOT NULL REFERENCES wabi_warehouses(warehouse_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    status TEXT NOT NULL DEFAULT 'counting' CHECK (status IN ('counting', 'finalized')),
    created_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    finalized_at_epoch_ms INTEGER
        CHECK (finalized_at_epoch_ms IS NULL OR finalized_at_epoch_ms >= created_at_epoch_ms)
);

CREATE TABLE IF NOT EXISTS wabi_stocktake_lines (
    stocktake_uuid TEXT NOT NULL REFERENCES wabi_stocktakes(stocktake_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    batch_uuid TEXT NOT NULL REFERENCES wabi_inventory_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    snapshot_qty_micros INTEGER NOT NULL CHECK (snapshot_qty_micros >= 0),
    counted_qty_micros INTEGER CHECK (counted_qty_micros IS NULL OR counted_qty_micros >= 0),
    PRIMARY KEY (stocktake_uuid, batch_uuid)
);

CREATE TABLE IF NOT EXISTS wabi_inventory_forensic_alerts (
    alert_uuid TEXT PRIMARY KEY
        CHECK (
            length(alert_uuid) = 36
            AND substr(alert_uuid, 15, 1) = '4'
            AND lower(substr(alert_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    detection_key TEXT NOT NULL UNIQUE,
    nonce BLOB NOT NULL CHECK (length(nonce) = 12),
    encrypted_payload BLOB NOT NULL,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    acknowledged_by_user_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_inventory_alerts_no_delete
BEFORE DELETE ON wabi_inventory_forensic_alerts
BEGIN
    SELECT RAISE(ABORT, 'inventory forensic alerts are immutable');
END;

CREATE TABLE IF NOT EXISTS wabi_inventory_forecasts (
    forecast_uuid TEXT PRIMARY KEY
        CHECK (
            length(forecast_uuid) = 36
            AND substr(forecast_uuid, 15, 1) = '4'
            AND lower(substr(forecast_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    product_uuid TEXT NOT NULL REFERENCES wabi_products(product_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    mean_daily_demand_micros INTEGER NOT NULL CHECK (mean_daily_demand_micros >= 0),
    daily_demand_std_dev_micros INTEGER NOT NULL
        CHECK (daily_demand_std_dev_micros >= 0),
    safety_stock_micros INTEGER NOT NULL CHECK (safety_stock_micros >= 0),
    reorder_point_micros INTEGER NOT NULL CHECK (reorder_point_micros >= 0),
    economic_order_qty_micros INTEGER NOT NULL CHECK (economic_order_qty_micros >= 0),
    z_score REAL NOT NULL,
    created_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE INDEX IF NOT EXISTS idx_wabi_inventory_forecasts_product_date
    ON wabi_inventory_forecasts(product_uuid, created_at_epoch_ms DESC);

CREATE TRIGGER IF NOT EXISTS trg_wabi_stocktake_lines_only_while_counting
BEFORE UPDATE ON wabi_stocktake_lines
WHEN (SELECT status FROM wabi_stocktakes WHERE stocktake_uuid = OLD.stocktake_uuid) != 'counting'
BEGIN
    SELECT RAISE(ABORT, 'finalized stocktake lines are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_stocktake_lines_no_delete
BEFORE DELETE ON wabi_stocktake_lines
BEGIN
    SELECT RAISE(ABORT, 'stocktake audit lines are immutable');
END;

CREATE TABLE IF NOT EXISTS wabi_pos_registers (
    register_id TEXT PRIMARY KEY
        CHECK (
            length(register_id) = 36
            AND substr(register_id, 15, 1) = '4'
            AND lower(substr(register_id, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    register_name TEXT NOT NULL CHECK (length(trim(register_name)) BETWEEN 1 AND 120),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_pos_fiscal_config (
    singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    seller_name TEXT NOT NULL CHECK (length(trim(seller_name)) BETWEEN 1 AND 160),
    tax_registration_number TEXT NOT NULL
        CHECK (length(trim(tax_registration_number)) BETWEEN 1 AND 80),
    currency_code TEXT NOT NULL CHECK (
        length(currency_code) = 3 AND currency_code = upper(currency_code)
    ),
    updated_at_epoch_ms INTEGER NOT NULL CHECK (updated_at_epoch_ms >= 0),
    updated_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS wabi_fiscal_public_keys (
    public_key_fingerprint TEXT PRIMARY KEY CHECK (length(public_key_fingerprint) = 64),
    public_key_sec1 BLOB NOT NULL CHECK (length(public_key_sec1) = 65),
    registered_at_epoch_ms INTEGER NOT NULL CHECK (registered_at_epoch_ms >= 0),
    registered_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS wabi_pos_sessions (
    session_uuid TEXT PRIMARY KEY
        CHECK (
            length(session_uuid) = 36
            AND substr(session_uuid, 15, 1) = '4'
            AND lower(substr(session_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    register_id TEXT NOT NULL REFERENCES wabi_pos_registers(register_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    opened_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    closed_by_user_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    open_epoch_ms INTEGER NOT NULL CHECK (open_epoch_ms >= 0),
    close_epoch_ms INTEGER CHECK (close_epoch_ms IS NULL OR close_epoch_ms >= open_epoch_ms),
    opening_float_micros INTEGER NOT NULL CHECK (opening_float_micros >= 0),
    expected_cash_micros INTEGER NOT NULL CHECK (expected_cash_micros >= 0),
    declared_blind_cash_micros INTEGER CHECK (
        declared_blind_cash_micros IS NULL OR declared_blind_cash_micros >= 0
    ),
    variance_micros INTEGER,
    denomination_breakdown_json TEXT CHECK (
        denomination_breakdown_json IS NULL
        OR (json_valid(denomination_breakdown_json)
            AND json_type(denomination_breakdown_json) = 'array')
    ),
    session_mac BLOB NOT NULL CHECK (length(session_mac) = 32),
    UNIQUE (register_id, close_epoch_ms),
    CHECK (
        (close_epoch_ms IS NULL AND closed_by_user_uuid IS NULL
            AND declared_blind_cash_micros IS NULL AND variance_micros IS NULL)
        OR
        (close_epoch_ms IS NOT NULL AND closed_by_user_uuid IS NOT NULL
            AND declared_blind_cash_micros IS NOT NULL AND variance_micros IS NOT NULL
            AND denomination_breakdown_json IS NOT NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_wabi_pos_one_open_session_per_register
    ON wabi_pos_sessions(register_id) WHERE close_epoch_ms IS NULL;

CREATE TABLE IF NOT EXISTS wabi_pos_parked_carts (
    cart_uuid TEXT PRIMARY KEY
        CHECK (
            length(cart_uuid) = 36
            AND substr(cart_uuid, 15, 1) = '4'
            AND lower(substr(cart_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    session_uuid TEXT NOT NULL REFERENCES wabi_pos_sessions(session_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    parked_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    cart_json TEXT NOT NULL CHECK (
        json_valid(cart_json) AND json_type(cart_json) = 'object'
    ),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    updated_at_epoch_ms INTEGER NOT NULL CHECK (updated_at_epoch_ms >= created_at_epoch_ms),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1))
);

CREATE INDEX IF NOT EXISTS idx_wabi_pos_parked_carts_active
    ON wabi_pos_parked_carts(session_uuid, is_active, updated_at_epoch_ms DESC);

CREATE TABLE IF NOT EXISTS wabi_invoices (
    invoice_uuid TEXT PRIMARY KEY
        CHECK (
            length(invoice_uuid) = 36
            AND substr(invoice_uuid, 15, 1) = '4'
            AND lower(substr(invoice_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    monotonic_sequence_number INTEGER NOT NULL UNIQUE CHECK (monotonic_sequence_number > 0),
    invoice_number_formatted TEXT NOT NULL UNIQUE,
    invoice_type TEXT NOT NULL CHECK (invoice_type IN (
        'standard_tax', 'simplified_receipt', 'credit_note_return',
        'debit_note', 'proforma_treatment_plan'
    )),
    currency_code TEXT NOT NULL CHECK (
        length(currency_code) = 3 AND currency_code = upper(currency_code)
    ),
    seller_name TEXT NOT NULL CHECK (length(trim(seller_name)) BETWEEN 1 AND 160),
    tax_registration_number TEXT NOT NULL
        CHECK (length(trim(tax_registration_number)) BETWEEN 1 AND 80),
    client_uuid TEXT REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    appointment_uuid TEXT REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    session_uuid TEXT NOT NULL REFERENCES wabi_pos_sessions(session_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    gross_subtotal_micros INTEGER NOT NULL CHECK (gross_subtotal_micros >= 0),
    total_discount_micros INTEGER NOT NULL CHECK (total_discount_micros >= 0),
    net_taxable_micros INTEGER NOT NULL CHECK (net_taxable_micros >= 0),
    total_tax_micros INTEGER NOT NULL CHECK (total_tax_micros >= 0),
    grand_total_micros INTEGER NOT NULL CHECK (grand_total_micros >= 0),
    amount_paid_micros INTEGER NOT NULL CHECK (amount_paid_micros >= 0),
    balance_due_micros INTEGER NOT NULL CHECK (balance_due_micros >= 0),
    previous_invoice_hash BLOB NOT NULL CHECK (length(previous_invoice_hash) = 32),
    fiscal_hash BLOB NOT NULL UNIQUE CHECK (length(fiscal_hash) = 32),
    canonical_payload BLOB NOT NULL CHECK (length(canonical_payload) > 0),
    ecdsa_cryptographic_stamp BLOB NOT NULL CHECK (length(ecdsa_cryptographic_stamp) BETWEEN 64 AND 80),
    public_key_fingerprint TEXT NOT NULL REFERENCES wabi_fiscal_public_keys(public_key_fingerprint)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    tlv_qr_base64 TEXT NOT NULL,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    CHECK (amount_paid_micros + balance_due_micros = grand_total_micros)
);

CREATE INDEX IF NOT EXISTS idx_wabi_invoices_session_sequence
    ON wabi_invoices(session_uuid, monotonic_sequence_number);
CREATE INDEX IF NOT EXISTS idx_wabi_invoices_client_date
    ON wabi_invoices(client_uuid, created_at_epoch_ms DESC);

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoices_sequence_chain
BEFORE INSERT ON wabi_invoices
WHEN NEW.monotonic_sequence_number !=
        (SELECT COALESCE(MAX(monotonic_sequence_number), 0) + 1 FROM wabi_invoices)
  OR (
        EXISTS (SELECT 1 FROM wabi_invoices)
        AND NEW.previous_invoice_hash IS NOT
            (SELECT fiscal_hash FROM wabi_invoices
             ORDER BY monotonic_sequence_number DESC LIMIT 1)
  )
BEGIN
    SELECT RAISE(ABORT, 'Invalid fiscal invoice chain sequence');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoices_no_update
BEFORE UPDATE ON wabi_invoices
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Invoice Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoices_no_delete
BEFORE DELETE ON wabi_invoices
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Invoice Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_invoice_lines (
    line_uuid TEXT PRIMARY KEY
        CHECK (
            length(line_uuid) = 36
            AND substr(line_uuid, 15, 1) = '4'
            AND lower(substr(line_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    line_index INTEGER NOT NULL CHECK (line_index >= 0),
    item_nature TEXT NOT NULL CHECK (item_nature IN (
        'retail_product', 'clinical_procedure', 'salon_service',
        'prepaid_package', 'gift_card_issue'
    )),
    reference_item_uuid TEXT,
    warehouse_uuid TEXT REFERENCES wabi_warehouses(warehouse_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    depleted_batch_uuid TEXT REFERENCES wabi_inventory_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    primary_staff_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    assistant_staff_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    staff_split_ratio_micros INTEGER NOT NULL DEFAULT 1000000
        CHECK (staff_split_ratio_micros BETWEEN 0 AND 1000000),
    quantity_micros INTEGER NOT NULL CHECK (quantity_micros > 0),
    unit_price_micros INTEGER NOT NULL CHECK (unit_price_micros >= 0),
    line_discount_micros INTEGER NOT NULL CHECK (line_discount_micros >= 0),
    allocated_header_discount_micros INTEGER NOT NULL CHECK (allocated_header_discount_micros >= 0),
    tax_rate_micros INTEGER NOT NULL CHECK (tax_rate_micros BETWEEN 0 AND 1000000),
    tax_amount_micros INTEGER NOT NULL CHECK (tax_amount_micros >= 0),
    line_net_total_micros INTEGER NOT NULL CHECK (line_net_total_micros >= 0),
    historical_cogs_micros INTEGER NOT NULL DEFAULT 0 CHECK (historical_cogs_micros >= 0),
    UNIQUE (invoice_uuid, line_index)
);

CREATE TABLE IF NOT EXISTS wabi_invoice_line_batches (
    line_uuid TEXT NOT NULL REFERENCES wabi_invoice_lines(line_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    batch_uuid TEXT NOT NULL REFERENCES wabi_inventory_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    quantity_micros INTEGER NOT NULL CHECK (quantity_micros > 0),
    historical_cogs_micros INTEGER NOT NULL CHECK (historical_cogs_micros >= 0),
    PRIMARY KEY (line_uuid, batch_uuid)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_lines_no_update
BEFORE UPDATE ON wabi_invoice_lines
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Invoice Line Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_lines_no_delete
BEFORE DELETE ON wabi_invoice_lines
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Invoice Line Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_line_batches_no_update
BEFORE UPDATE ON wabi_invoice_line_batches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Batch Allocation Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_line_batches_no_delete
BEFORE DELETE ON wabi_invoice_line_batches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Batch Allocation Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_invoice_parties (
    invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    party_index INTEGER NOT NULL CHECK (party_index >= 0),
    party_kind TEXT NOT NULL CHECK (party_kind IN ('client', 'insurer', 'third_party')),
    party_uuid TEXT,
    responsibility_micros INTEGER NOT NULL CHECK (responsibility_micros >= 0),
    PRIMARY KEY (invoice_uuid, party_index)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_parties_no_update
BEFORE UPDATE ON wabi_invoice_parties
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Payer Allocation Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_invoice_parties_no_delete
BEFORE DELETE ON wabi_invoice_parties
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Payer Allocation Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_payments (
    payment_uuid TEXT PRIMARY KEY
        CHECK (
            length(payment_uuid) = 36
            AND substr(payment_uuid, 15, 1) = '4'
            AND lower(substr(payment_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    session_uuid TEXT NOT NULL REFERENCES wabi_pos_sessions(session_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    tender_type TEXT NOT NULL CHECK (tender_type IN (
        'cash', 'emv_card', 'instant_transfer', 'loyalty_redemption',
        'store_credit', 'insurance_claim', 'split_installment'
    )),
    payment_direction TEXT NOT NULL CHECK (payment_direction IN ('incoming', 'refund', 'claim')),
    amount_in_base_currency_micros INTEGER NOT NULL CHECK (amount_in_base_currency_micros > 0),
    cash_change_micros INTEGER NOT NULL DEFAULT 0 CHECK (cash_change_micros >= 0),
    foreign_currency_code TEXT CHECK (
        foreign_currency_code IS NULL
        OR (length(foreign_currency_code) = 3 AND foreign_currency_code = upper(foreign_currency_code))
    ),
    foreign_amount_micros INTEGER CHECK (foreign_amount_micros IS NULL OR foreign_amount_micros > 0),
    exchange_rate_micros INTEGER CHECK (exchange_rate_micros IS NULL OR exchange_rate_micros > 0),
    external_terminal_rrn TEXT,
    timestamp_epoch_ms INTEGER NOT NULL CHECK (timestamp_epoch_ms >= 0),
    payment_mac BLOB NOT NULL CHECK (length(payment_mac) = 32),
    CHECK (
        (foreign_currency_code IS NULL AND foreign_amount_micros IS NULL AND exchange_rate_micros IS NULL)
        OR (foreign_currency_code IS NOT NULL AND foreign_amount_micros IS NOT NULL AND exchange_rate_micros IS NOT NULL)
    ),
    CHECK (tender_type = 'cash' OR cash_change_micros = 0),
    CHECK (payment_direction != 'claim' OR tender_type = 'insurance_claim'),
    CHECK (payment_direction != 'refund' OR tender_type != 'insurance_claim')
);

CREATE INDEX IF NOT EXISTS idx_wabi_payments_invoice_date
    ON wabi_payments(invoice_uuid, timestamp_epoch_ms);
CREATE INDEX IF NOT EXISTS idx_wabi_payments_session_tender
    ON wabi_payments(session_uuid, tender_type, payment_direction);

CREATE TRIGGER IF NOT EXISTS trg_wabi_payments_no_update
BEFORE UPDATE ON wabi_payments
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Payment Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_payments_no_delete
BEFORE DELETE ON wabi_payments
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Payment Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_installment_schedules (
    schedule_uuid TEXT PRIMARY KEY
        CHECK (
            length(schedule_uuid) = 36
            AND substr(schedule_uuid, 15, 1) = '4'
            AND lower(substr(schedule_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    client_uuid TEXT NOT NULL REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    installment_number INTEGER NOT NULL CHECK (installment_number > 0),
    due_epoch_ms INTEGER NOT NULL CHECK (due_epoch_ms >= 0),
    principal_micros INTEGER NOT NULL CHECK (principal_micros >= 0),
    markup_fee_micros INTEGER NOT NULL CHECK (markup_fee_micros >= 0),
    paid_micros INTEGER NOT NULL DEFAULT 0 CHECK (paid_micros >= 0),
    penalty_micros INTEGER NOT NULL DEFAULT 0 CHECK (penalty_micros >= 0),
    status_enum TEXT NOT NULL DEFAULT 'pending'
        CHECK (status_enum IN ('pending', 'partially_paid', 'paid', 'overdue', 'waived')),
    UNIQUE (invoice_uuid, installment_number)
);

CREATE INDEX IF NOT EXISTS idx_wabi_installments_client_due
    ON wabi_installment_schedules(client_uuid, status_enum, due_epoch_ms);

CREATE TABLE IF NOT EXISTS wabi_cash_drawer_pulses (
    invoice_uuid TEXT PRIMARY KEY REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    register_id TEXT NOT NULL REFERENCES wabi_pos_registers(register_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    claimed_at_epoch_ms INTEGER NOT NULL CHECK (claimed_at_epoch_ms >= 0),
    pulse_mac BLOB NOT NULL CHECK (length(pulse_mac) = 32)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_cash_drawer_pulses_no_update
BEFORE UPDATE ON wabi_cash_drawer_pulses
BEGIN
    SELECT RAISE(ABORT, 'Immutable Cash Drawer Dispatch Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_cash_drawer_pulses_no_delete
BEFORE DELETE ON wabi_cash_drawer_pulses
BEGIN
    SELECT RAISE(ABORT, 'Immutable Cash Drawer Dispatch Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_fiscal_public_keys_no_update
BEFORE UPDATE ON wabi_fiscal_public_keys
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Public Key Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_fiscal_public_keys_no_delete
BEFORE DELETE ON wabi_fiscal_public_keys
BEGIN
    SELECT RAISE(ABORT, 'Immutable Fiscal Public Key Violation');
END;

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 524288 | 1048576
WHERE role_name = 'retail_manager';

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask
    | 524288 | 1048576 | 2097152 | 4194304 | 8388608 | 16777216
WHERE role_name = 'accountant';

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask
    | 524288 | 1048576 | 2097152 | 4194304
WHERE role_name = 'finance_approver';

UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask | 33554432
WHERE role_name IN ('accountant', 'finance_approver');
UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask
    | 33554432 | 67108864 | 134217728 | 1073741824 | 2147483648
WHERE role_name IN ('clinic_practitioner', 'salon_stylist');
UPDATE wabi_roles
SET permissions_bitmask = permissions_bitmask
    | 33554432 | 67108864 | 134217728 | 268435456
    | 536870912 | 1073741824 | 2147483648
WHERE role_name = 'retail_manager';

CREATE TABLE IF NOT EXISTS wabi_chart_of_accounts (
    account_uuid TEXT PRIMARY KEY
        CHECK (
            length(account_uuid) = 36
            AND substr(account_uuid, 15, 1) = '4'
            AND lower(substr(account_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    account_code TEXT NOT NULL UNIQUE,
    parent_uuid TEXT REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    account_class TEXT NOT NULL CHECK (account_class IN (
        'asset', 'liability', 'equity', 'revenue', 'cost_of_goods_sold',
        'operating_expense', 'other_income_expense'
    )),
    normal_balance TEXT NOT NULL CHECK (normal_balance IN ('debit', 'credit')),
    cash_flow_category TEXT NOT NULL DEFAULT 'unclassified' CHECK (cash_flow_category IN (
        'cash', 'operating', 'investing', 'financing', 'unclassified'
    )),
    nested_set_left INTEGER NOT NULL CHECK (nested_set_left >= 1),
    nested_set_right INTEGER NOT NULL CHECK (nested_set_right > nested_set_left),
    depth_level INTEGER NOT NULL CHECK (depth_level >= 0),
    is_system_control_account INTEGER NOT NULL DEFAULT 0 CHECK (is_system_control_account IN (0, 1)),
    allow_manual_journals INTEGER NOT NULL DEFAULT 1 CHECK (allow_manual_journals IN (0, 1)),
    cached_balance_micros INTEGER NOT NULL DEFAULT 0,
    CHECK (cash_flow_category != 'cash'
        OR (account_class = 'asset' AND normal_balance = 'debit'))
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_accounts_cash_flow_category_insert
BEFORE INSERT ON wabi_chart_of_accounts
WHEN NEW.cash_flow_category = 'cash'
 AND (NEW.account_class != 'asset' OR NEW.normal_balance != 'debit')
BEGIN
    SELECT RAISE(ABORT, 'Cash-flow accounts must be debit-balance assets');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_accounts_cash_flow_category_update
BEFORE UPDATE OF cash_flow_category, account_class, normal_balance ON wabi_chart_of_accounts
WHEN NEW.cash_flow_category = 'cash'
 AND (NEW.account_class != 'asset' OR NEW.normal_balance != 'debit')
BEGIN
    SELECT RAISE(ABORT, 'Cash-flow accounts must be debit-balance assets');
END;

CREATE INDEX IF NOT EXISTS idx_wabi_accounts_parent
    ON wabi_chart_of_accounts(parent_uuid, nested_set_left);
CREATE INDEX IF NOT EXISTS idx_wabi_accounts_nested_set
    ON wabi_chart_of_accounts(nested_set_left, nested_set_right);
CREATE INDEX IF NOT EXISTS idx_wabi_accounts_cash_flow_category
    ON wabi_chart_of_accounts(cash_flow_category, account_uuid);

INSERT OR IGNORE INTO wabi_chart_of_accounts (
    account_uuid, account_code, parent_uuid, name, account_class,
    normal_balance, nested_set_left, nested_set_right, depth_level,
    is_system_control_account, allow_manual_journals
) VALUES
    ('00000000-0000-4000-8000-000000001000', '1000', NULL, 'Assets', 'asset', 'debit', 1, 16, 0, 0, 0),
    ('00000000-0000-4000-8000-000000001110', '1110', '00000000-0000-4000-8000-000000001000', 'Cash', 'asset', 'debit', 2, 3, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001120', '1120', '00000000-0000-4000-8000-000000001000', 'Bank and Card Clearing', 'asset', 'debit', 4, 5, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001130', '1130', '00000000-0000-4000-8000-000000001000', 'Accounts Receivable', 'asset', 'debit', 6, 7, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001200', '1200', '00000000-0000-4000-8000-000000001000', 'Inventory', 'asset', 'debit', 8, 9, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001210', '1210', '00000000-0000-4000-8000-000000001000', 'Input Tax Recoverable', 'asset', 'debit', 10, 11, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001500', '1500', '00000000-0000-4000-8000-000000001000', 'Fixed Assets', 'asset', 'debit', 12, 13, 1, 1, 0),
    ('00000000-0000-4000-8000-000000001590', '1590', '00000000-0000-4000-8000-000000001000', 'Accumulated Depreciation', 'asset', 'credit', 14, 15, 1, 1, 0),
    ('00000000-0000-4000-8000-000000002000', '2000', NULL, 'Liabilities', 'liability', 'credit', 17, 28, 0, 0, 0),
    ('00000000-0000-4000-8000-000000002100', '2100', '00000000-0000-4000-8000-000000002000', 'Accounts Payable', 'liability', 'credit', 18, 19, 1, 1, 0),
    ('00000000-0000-4000-8000-000000002110', '2110', '00000000-0000-4000-8000-000000002000', 'Output Tax Payable', 'liability', 'credit', 20, 21, 1, 1, 0),
    ('00000000-0000-4000-8000-000000002120', '2120', '00000000-0000-4000-8000-000000002000', 'Withholding Tax Payable', 'liability', 'credit', 22, 23, 1, 1, 0),
    ('00000000-0000-4000-8000-000000002230', '2230', '00000000-0000-4000-8000-000000002000', 'Customer Refund Payable', 'liability', 'credit', 24, 25, 1, 1, 0),
    ('00000000-0000-4000-8000-000000002400', '2400', '00000000-0000-4000-8000-000000002000', 'Accrued Expenses', 'liability', 'credit', 26, 27, 1, 0, 1),
    ('00000000-0000-4000-8000-000000003000', '3000', NULL, 'Equity', 'equity', 'credit', 29, 30, 0, 0, 0),
    ('00000000-0000-4000-8000-000000004000', '4000', NULL, 'Revenue', 'revenue', 'credit', 31, 34, 0, 0, 0),
    ('00000000-0000-4000-8000-000000004100', '4100', '00000000-0000-4000-8000-000000004000', 'Sales and Service Revenue', 'revenue', 'credit', 32, 33, 1, 1, 0),
    ('00000000-0000-4000-8000-000000005000', '5000', NULL, 'Cost of Goods Sold', 'cost_of_goods_sold', 'debit', 35, 38, 0, 0, 0),
    ('00000000-0000-4000-8000-000000005100', '5100', '00000000-0000-4000-8000-000000005000', 'Inventory COGS', 'cost_of_goods_sold', 'debit', 36, 37, 1, 1, 0),
    ('00000000-0000-4000-8000-000000006000', '6000', NULL, 'Operating Expenses', 'operating_expense', 'debit', 39, 42, 0, 0, 0),
    ('00000000-0000-4000-8000-000000006100', '6100', '00000000-0000-4000-8000-000000006000', 'General Operating Expense', 'operating_expense', 'debit', 40, 41, 1, 0, 1),
    ('00000000-0000-4000-8000-000000007000', '7000', NULL, 'Other Income and Expense', 'other_income_expense', 'credit', 43, 44, 0, 0, 1);

UPDATE wabi_chart_of_accounts SET cash_flow_category = 'cash'
WHERE account_code IN ('1110', '1120') AND cash_flow_category = 'unclassified';
UPDATE wabi_chart_of_accounts SET cash_flow_category = 'operating'
WHERE account_code IN ('4100', '5100', '6100', '7000')
  AND cash_flow_category = 'unclassified';
UPDATE wabi_chart_of_accounts SET cash_flow_category = 'operating'
WHERE account_code IN ('1130', '1200', '1210', '2100', '2110', '2120', '2230', '2400')
  AND cash_flow_category = 'unclassified';
UPDATE wabi_chart_of_accounts SET cash_flow_category = 'investing'
WHERE account_code IN ('1500', '1590') AND cash_flow_category = 'unclassified';
UPDATE wabi_chart_of_accounts SET cash_flow_category = 'financing'
WHERE account_code = '3000' AND cash_flow_category = 'unclassified';

INSERT OR IGNORE INTO wabi_chart_of_accounts (
    account_uuid, account_code, parent_uuid, name, account_class,
    normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
    is_system_control_account, allow_manual_journals, cached_balance_micros
)
SELECT '00000000-0000-4000-8000-000000002150', '2150', NULL,
       'Unearned Package Revenue', 'liability', 'credit', 'operating',
       COALESCE(MAX(nested_set_right), 0) + 1,
       COALESCE(MAX(nested_set_right), 0) + 2, 0, 1, 0, 0
FROM wabi_chart_of_accounts;
INSERT OR IGNORE INTO wabi_chart_of_accounts (
    account_uuid, account_code, parent_uuid, name, account_class,
    normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
    is_system_control_account, allow_manual_journals, cached_balance_micros
)
SELECT '00000000-0000-4000-8000-000000002160', '2160', NULL,
       'Gift Card Liability', 'liability', 'credit', 'operating',
       COALESCE(MAX(nested_set_right), 0) + 1,
       COALESCE(MAX(nested_set_right), 0) + 2, 0, 1, 0, 0
FROM wabi_chart_of_accounts;
INSERT OR IGNORE INTO wabi_chart_of_accounts (
    account_uuid, account_code, parent_uuid, name, account_class,
    normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
    is_system_control_account, allow_manual_journals, cached_balance_micros
)
SELECT '00000000-0000-4000-8000-000000002170', '2170', NULL,
       'Loyalty Rewards Liability', 'liability', 'credit', 'operating',
       COALESCE(MAX(nested_set_right), 0) + 1,
       COALESCE(MAX(nested_set_right), 0) + 2, 0, 1, 0, 0
FROM wabi_chart_of_accounts;
INSERT OR IGNORE INTO wabi_chart_of_accounts (
    account_uuid, account_code, parent_uuid, name, account_class,
    normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
    is_system_control_account, allow_manual_journals, cached_balance_micros
)
SELECT '00000000-0000-4000-8000-000000004150', '4150', NULL,
       'Earned Package Revenue', 'revenue', 'credit', 'operating',
       COALESCE(MAX(nested_set_right), 0) + 1,
       COALESCE(MAX(nested_set_right), 0) + 2, 0, 1, 0, 0
FROM wabi_chart_of_accounts;

CREATE TABLE IF NOT EXISTS wabi_cost_centers (
    cost_center_uuid TEXT PRIMARY KEY
        CHECK (
            length(cost_center_uuid) = 36
            AND substr(cost_center_uuid, 15, 1) = '4'
            AND lower(substr(cost_center_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    domain_dimension TEXT NOT NULL CHECK (domain_dimension IN (
        'store_department', 'clinic_specialty_wing', 'salon_chair_zone', 'shared_overhead'
    )),
    floor_area_sqm_micros INTEGER NOT NULL DEFAULT 0 CHECK (floor_area_sqm_micros >= 0),
    headcount INTEGER NOT NULL DEFAULT 0 CHECK (headcount >= 0),
    created_by_user_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS wabi_accounting_periods (
    accounting_period_id TEXT PRIMARY KEY,
    start_epoch INTEGER NOT NULL,
    end_epoch INTEGER NOT NULL CHECK (end_epoch >= start_epoch),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'sealed')),
    merkle_frontier BLOB NOT NULL DEFAULT X'5b5d',
    signed_merkle_root BLOB CHECK (signed_merkle_root IS NULL OR length(signed_merkle_root) = 32),
    merkle_root_signature BLOB,
    public_key_fingerprint TEXT,
    sealed_by_user_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    sealed_at_epoch_ms INTEGER,
    CHECK (
        (status = 'open' AND signed_merkle_root IS NULL AND merkle_root_signature IS NULL
            AND public_key_fingerprint IS NULL AND sealed_by_user_uuid IS NULL AND sealed_at_epoch_ms IS NULL)
        OR
        (status = 'sealed' AND signed_merkle_root IS NOT NULL AND merkle_root_signature IS NOT NULL
            AND public_key_fingerprint IS NOT NULL AND sealed_by_user_uuid IS NOT NULL
            AND sealed_at_epoch_ms IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS wabi_journal_headers (
    journal_uuid TEXT PRIMARY KEY
        CHECK (
            length(journal_uuid) = 36
            AND substr(journal_uuid, 15, 1) = '4'
            AND lower(substr(journal_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    monotonic_entry_number INTEGER NOT NULL UNIQUE CHECK (monotonic_entry_number > 0),
    accounting_period_id TEXT NOT NULL REFERENCES wabi_accounting_periods(accounting_period_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    transaction_date_epoch INTEGER NOT NULL CHECK (transaction_date_epoch >= 0),
    posted_timestamp_ms INTEGER NOT NULL CHECK (posted_timestamp_ms >= 0),
    source_module TEXT NOT NULL CHECK (source_module IN (
        'pos_settlement', 'inventory_cogs_backflush', 'expense_voucher', 'vendor_bill',
        'insurance_reimbursement', 'asset_depreciation', 'payroll_accrual',
        'reversal_entry', 'manual_adjustment', 'package_deferred_revenue',
        'package_revenue_recognition', 'package_refund', 'voucher_issue', 'loyalty_accrual'
    )),
    source_document_uuid TEXT NOT NULL,
    narration TEXT NOT NULL CHECK (length(trim(narration)) BETWEEN 1 AND 512),
    is_reversal INTEGER NOT NULL DEFAULT 0 CHECK (is_reversal IN (0, 1)),
    reversed_journal_uuid TEXT REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    merkle_leaf_hash BLOB NOT NULL CHECK (length(merkle_leaf_hash) = 32),
    merkle_root_snapshot BLOB NOT NULL CHECK (length(merkle_root_snapshot) = 32),
    UNIQUE (source_module, source_document_uuid),
    CHECK ((is_reversal = 1 AND reversed_journal_uuid IS NOT NULL)
        OR (is_reversal = 0 AND reversed_journal_uuid IS NULL))
);

CREATE TABLE IF NOT EXISTS wabi_journal_lines (
    line_uuid TEXT PRIMARY KEY
        CHECK (
            length(line_uuid) = 36
            AND substr(line_uuid, 15, 1) = '4'
            AND lower(substr(line_uuid, 20, 1)) IN ('8', '9', 'a', 'b')
        ),
    journal_uuid TEXT NOT NULL REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
    line_number INTEGER NOT NULL CHECK (line_number > 0),
    account_uuid TEXT NOT NULL REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    cost_center_uuid TEXT REFERENCES wabi_cost_centers(cost_center_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    party_uuid TEXT,
    debit_micros INTEGER NOT NULL DEFAULT 0 CHECK (debit_micros >= 0),
    credit_micros INTEGER NOT NULL DEFAULT 0 CHECK (credit_micros >= 0),
    tax_jurisdiction_code TEXT,
    bank_reconciliation_batch_uuid TEXT REFERENCES wabi_bank_reconciliation_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    CHECK ((debit_micros > 0 AND credit_micros = 0)
        OR (debit_micros = 0 AND credit_micros > 0)),
    UNIQUE (journal_uuid, line_number)
);

CREATE INDEX IF NOT EXISTS idx_wabi_journal_lines_account
    ON wabi_journal_lines(account_uuid, journal_uuid);
CREATE INDEX IF NOT EXISTS idx_wabi_journal_lines_cost_center
    ON wabi_journal_lines(cost_center_uuid, journal_uuid);
CREATE INDEX IF NOT EXISTS idx_wabi_journal_headers_period_sequence
    ON wabi_journal_headers(accounting_period_id, monotonic_entry_number);
CREATE UNIQUE INDEX IF NOT EXISTS idx_wabi_journal_single_reversal
    ON wabi_journal_headers(reversed_journal_uuid)
    WHERE reversed_journal_uuid IS NOT NULL;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_header_validate
BEFORE INSERT ON wabi_journal_headers
BEGIN
    SELECT CASE WHEN COALESCE((
        SELECT status FROM wabi_accounting_periods
        WHERE accounting_period_id = NEW.accounting_period_id
    ), '') != 'open'
        THEN RAISE(ABORT, 'Accounting period is not open') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM wabi_accounting_periods
        WHERE accounting_period_id = NEW.accounting_period_id
          AND NEW.transaction_date_epoch BETWEEN start_epoch AND end_epoch
    )
        THEN RAISE(ABORT, 'Journal date is outside its accounting period') END;
    SELECT CASE WHEN (
        SELECT COUNT(*) FROM wabi_journal_lines WHERE journal_uuid = NEW.journal_uuid
    ) < 2
        THEN RAISE(ABORT, 'Journal requires at least two lines') END;
    SELECT CASE WHEN (
        SELECT COALESCE(SUM(debit_micros), 0) - COALESCE(SUM(credit_micros), 0)
        FROM wabi_journal_lines WHERE journal_uuid = NEW.journal_uuid
    ) != 0
        THEN RAISE(ABORT, 'Journal must balance') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM wabi_journal_lines
        WHERE journal_uuid = NEW.journal_uuid AND account_uuid IS NULL
    )
        THEN RAISE(ABORT, 'Journal line account is required') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_lines_stage_before_header
BEFORE INSERT ON wabi_journal_lines
WHEN EXISTS (
    SELECT 1 FROM wabi_journal_headers WHERE journal_uuid = NEW.journal_uuid
)
BEGIN
    SELECT RAISE(ABORT, 'Journal lines must be staged before header commit');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_headers_no_update
BEFORE UPDATE ON wabi_journal_headers
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Journal Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_headers_no_delete
BEFORE DELETE ON wabi_journal_headers
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Journal Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_lines_no_update
BEFORE UPDATE ON wabi_journal_lines
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Journal Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_journal_lines_no_delete
BEFORE DELETE ON wabi_journal_lines
BEGIN
    SELECT RAISE(ABORT, 'Immutable Forensic Journal Violation');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_accounting_periods_seal_once
BEFORE UPDATE ON wabi_accounting_periods
WHEN OLD.status = 'sealed'
  OR NEW.status NOT IN ('open', 'sealed')
  OR NEW.accounting_period_id IS NOT OLD.accounting_period_id
  OR NEW.start_epoch IS NOT OLD.start_epoch
  OR NEW.end_epoch IS NOT OLD.end_epoch
BEGIN
    SELECT RAISE(ABORT, 'Accounting period is immutable after sealing');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_accounting_periods_no_sealed_delete
BEFORE DELETE ON wabi_accounting_periods
WHEN OLD.status = 'sealed'
BEGIN
    SELECT RAISE(ABORT, 'Sealed accounting period cannot be deleted');
END;

CREATE TABLE IF NOT EXISTS wabi_accounting_signing_keys (
    public_key_fingerprint TEXT PRIMARY KEY,
    public_key_sec1 BLOB NOT NULL,
    registered_at_epoch_ms INTEGER NOT NULL CHECK (registered_at_epoch_ms >= 0),
    registered_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_accounting_signing_keys_no_update
BEFORE UPDATE ON wabi_accounting_signing_keys
BEGIN
    SELECT RAISE(ABORT, 'Immutable Accounting Signing Key Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_accounting_signing_keys_no_delete
BEFORE DELETE ON wabi_accounting_signing_keys
BEGIN
    SELECT RAISE(ABORT, 'Immutable Accounting Signing Key Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_expense_vouchers (
    expense_uuid TEXT PRIMARY KEY,
    vendor_uuid TEXT NOT NULL,
    vendor_tax_id TEXT,
    external_invoice_number TEXT NOT NULL,
    normalized_invoice_number TEXT NOT NULL,
    expense_category_account_uuid TEXT NOT NULL REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    cost_center_uuid TEXT REFERENCES wabi_cost_centers(cost_center_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    transaction_date_epoch INTEGER NOT NULL CHECK (transaction_date_epoch >= 0),
    net_amount_micros INTEGER NOT NULL CHECK (net_amount_micros > 0),
    tax_amount_micros INTEGER NOT NULL CHECK (tax_amount_micros >= 0),
    withholding_tax_micros INTEGER NOT NULL CHECK (withholding_tax_micros >= 0),
    total_amount_micros INTEGER NOT NULL CHECK (total_amount_micros > 0),
    payment_method TEXT NOT NULL,
    due_date_epoch INTEGER NOT NULL CHECK (due_date_epoch >= 0),
    recurrence_cron_expression TEXT,
    encrypted_receipt_blob BLOB NOT NULL,
    receipt_sha3_256 BLOB NOT NULL CHECK (length(receipt_sha3_256) = 32),
    receipt_perceptual_hash BLOB NOT NULL CHECK (length(receipt_perceptual_hash) = 8),
    status TEXT NOT NULL CHECK (status IN (
        'pending_approval', 'approved', 'posted', 'partially_paid', 'paid', 'rejected'
    )),
    submitted_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    approved_by_user_uuid TEXT REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    approved_at_epoch_ms INTEGER,
    approval_cryptographic_sig BLOB,
    approval_public_key_fingerprint TEXT,
    journal_uuid TEXT REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    CHECK (total_amount_micros = net_amount_micros + tax_amount_micros - withholding_tax_micros),
    CHECK (
        (status IN ('pending_approval', 'rejected') AND approved_by_user_uuid IS NULL)
        OR (status NOT IN ('pending_approval', 'rejected') AND approved_by_user_uuid IS NOT NULL)
    ),
    CHECK (
        (approval_cryptographic_sig IS NULL AND approval_public_key_fingerprint IS NULL)
        OR (approval_cryptographic_sig IS NOT NULL AND approval_public_key_fingerprint IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_wabi_expense_vendor_invoice_date
    ON wabi_expense_vouchers(vendor_uuid, normalized_invoice_number, total_amount_micros, transaction_date_epoch);
CREATE INDEX IF NOT EXISTS idx_wabi_expense_status_due
    ON wabi_expense_vouchers(status, due_date_epoch);

CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_voucher_submission_immutable
BEFORE UPDATE ON wabi_expense_vouchers
WHEN NEW.vendor_uuid IS NOT OLD.vendor_uuid
  OR NEW.vendor_tax_id IS NOT OLD.vendor_tax_id
  OR NEW.external_invoice_number IS NOT OLD.external_invoice_number
  OR NEW.normalized_invoice_number IS NOT OLD.normalized_invoice_number
  OR NEW.expense_category_account_uuid IS NOT OLD.expense_category_account_uuid
  OR NEW.cost_center_uuid IS NOT OLD.cost_center_uuid
  OR NEW.transaction_date_epoch IS NOT OLD.transaction_date_epoch
  OR NEW.net_amount_micros IS NOT OLD.net_amount_micros
  OR NEW.tax_amount_micros IS NOT OLD.tax_amount_micros
  OR NEW.withholding_tax_micros IS NOT OLD.withholding_tax_micros
  OR NEW.total_amount_micros IS NOT OLD.total_amount_micros
  OR NEW.payment_method IS NOT OLD.payment_method
  OR NEW.due_date_epoch IS NOT OLD.due_date_epoch
  OR NEW.recurrence_cron_expression IS NOT OLD.recurrence_cron_expression
  OR NEW.encrypted_receipt_blob IS NOT OLD.encrypted_receipt_blob
  OR NEW.receipt_sha3_256 IS NOT OLD.receipt_sha3_256
  OR NEW.receipt_perceptual_hash IS NOT OLD.receipt_perceptual_hash
  OR NEW.submitted_by_user_uuid IS NOT OLD.submitted_by_user_uuid
  OR NEW.created_at_epoch_ms IS NOT OLD.created_at_epoch_ms
BEGIN
    SELECT RAISE(ABORT, 'Expense submission details are immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_voucher_status_transition
BEFORE UPDATE OF status ON wabi_expense_vouchers
WHEN NEW.status != OLD.status
 AND NOT (
    (OLD.status = 'pending_approval' AND NEW.status IN ('approved', 'rejected'))
    OR (OLD.status = 'approved' AND NEW.status = 'posted')
    OR (OLD.status = 'posted' AND NEW.status IN ('partially_paid', 'paid'))
    OR (OLD.status = 'partially_paid' AND NEW.status = 'paid')
 )
BEGIN
    SELECT RAISE(ABORT, 'Invalid expense voucher state transition');
END;

CREATE TABLE IF NOT EXISTS wabi_expense_events (
    event_uuid TEXT PRIMARY KEY,
    expense_uuid TEXT NOT NULL REFERENCES wabi_expense_vouchers(expense_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    action TEXT NOT NULL,
    timestamp_epoch_ms INTEGER NOT NULL CHECK (timestamp_epoch_ms >= 0),
    signature_blob BLOB,
    event_mac BLOB NOT NULL CHECK (length(event_mac) = 32)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_events_no_update
BEFORE UPDATE ON wabi_expense_events
BEGIN
    SELECT RAISE(ABORT, 'Immutable Expense Audit Event Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_events_no_delete
BEFORE DELETE ON wabi_expense_events
BEGIN
    SELECT RAISE(ABORT, 'Immutable Expense Audit Event Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_expense_payments (
    payment_uuid TEXT PRIMARY KEY,
    expense_uuid TEXT NOT NULL REFERENCES wabi_expense_vouchers(expense_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    vendor_uuid TEXT NOT NULL,
    amount_micros INTEGER NOT NULL CHECK (amount_micros > 0),
    payment_epoch INTEGER NOT NULL CHECK (payment_epoch >= 0),
    journal_uuid TEXT NOT NULL REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    recorded_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);
CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_payments_no_update
BEFORE UPDATE ON wabi_expense_payments
BEGIN
    SELECT RAISE(ABORT, 'Immutable Expense Payment Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_expense_payments_no_delete
BEFORE DELETE ON wabi_expense_payments
BEGIN
    SELECT RAISE(ABORT, 'Immutable Expense Payment Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_fixed_assets (
    asset_uuid TEXT PRIMARY KEY,
    asset_tag TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    serial_number TEXT,
    assigned_resource_uuid TEXT,
    acquisition_date_epoch INTEGER NOT NULL CHECK (acquisition_date_epoch >= 0),
    acquisition_cost_micros INTEGER NOT NULL CHECK (acquisition_cost_micros > 0),
    salvage_value_micros INTEGER NOT NULL CHECK (salvage_value_micros >= 0),
    useful_life_months INTEGER NOT NULL CHECK (useful_life_months BETWEEN 1 AND 1200),
    depreciation_method TEXT NOT NULL CHECK (depreciation_method IN (
        'straight_line', 'double_declining_balance', 'sum_of_years_digits', 'units_of_production'
    )),
    total_capacity_units INTEGER CHECK (total_capacity_units IS NULL OR total_capacity_units > 0),
    accumulated_units_produced INTEGER NOT NULL DEFAULT 0 CHECK (accumulated_units_produced >= 0),
    accumulated_depreciation_micros INTEGER NOT NULL DEFAULT 0 CHECK (accumulated_depreciation_micros >= 0),
    net_book_value_micros INTEGER NOT NULL CHECK (net_book_value_micros >= 0),
    depreciation_expense_account_uuid TEXT NOT NULL REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    accumulated_depreciation_account_uuid TEXT NOT NULL REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    cost_center_uuid TEXT REFERENCES wabi_cost_centers(cost_center_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    acquisition_journal_uuid TEXT REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    status_enum TEXT NOT NULL CHECK (status_enum IN ('active', 'fully_depreciated', 'disposed')),
    CHECK (salvage_value_micros <= acquisition_cost_micros),
    CHECK (net_book_value_micros = acquisition_cost_micros - accumulated_depreciation_micros),
    CHECK (depreciation_method != 'units_of_production' OR total_capacity_units IS NOT NULL)
);

CREATE TABLE IF NOT EXISTS wabi_asset_depreciation (
    depreciation_uuid TEXT PRIMARY KEY,
    asset_uuid TEXT NOT NULL REFERENCES wabi_fixed_assets(asset_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    accounting_period_id TEXT NOT NULL REFERENCES wabi_accounting_periods(accounting_period_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    units_produced INTEGER NOT NULL CHECK (units_produced >= 0),
    depreciation_micros INTEGER NOT NULL CHECK (depreciation_micros > 0),
    journal_uuid TEXT NOT NULL REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    posted_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    posted_at_epoch_ms INTEGER NOT NULL CHECK (posted_at_epoch_ms >= 0),
    UNIQUE (asset_uuid, accounting_period_id)
);
CREATE TRIGGER IF NOT EXISTS trg_wabi_asset_depreciation_no_update
BEFORE UPDATE ON wabi_asset_depreciation
BEGIN
    SELECT RAISE(ABORT, 'Immutable Asset Depreciation Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_asset_depreciation_no_delete
BEFORE DELETE ON wabi_asset_depreciation
BEGIN
    SELECT RAISE(ABORT, 'Immutable Asset Depreciation Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_bank_reconciliation_batches (
    batch_uuid TEXT PRIMARY KEY,
    bank_account_uuid TEXT NOT NULL REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    statement_reference TEXT NOT NULL,
    statement_net_micros INTEGER NOT NULL CHECK (statement_net_micros >= 0),
    fee_rate_micros INTEGER NOT NULL CHECK (fee_rate_micros BETWEEN 0 AND 999999),
    tolerance_micros INTEGER NOT NULL CHECK (tolerance_micros >= 0),
    created_by_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_bank_reconciliation_matches (
    batch_uuid TEXT NOT NULL REFERENCES wabi_bank_reconciliation_batches(batch_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    line_uuid TEXT NOT NULL UNIQUE REFERENCES wabi_journal_lines(line_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    matched_amount_micros INTEGER NOT NULL CHECK (matched_amount_micros > 0),
    PRIMARY KEY (batch_uuid, line_uuid)
);
CREATE TRIGGER IF NOT EXISTS trg_wabi_bank_reconciliation_batches_no_update
BEFORE UPDATE ON wabi_bank_reconciliation_batches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Bank Reconciliation Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_bank_reconciliation_batches_no_delete
BEFORE DELETE ON wabi_bank_reconciliation_batches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Bank Reconciliation Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_bank_reconciliation_matches_no_update
BEFORE UPDATE ON wabi_bank_reconciliation_matches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Bank Match Violation');
END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_bank_reconciliation_matches_no_delete
BEFORE DELETE ON wabi_bank_reconciliation_matches
BEGIN
    SELECT RAISE(ABORT, 'Immutable Bank Match Violation');
END;

CREATE TABLE IF NOT EXISTS wabi_package_blueprints (
    package_uuid TEXT PRIMARY KEY
        CHECK (length(package_uuid) = 36),
    code TEXT NOT NULL UNIQUE CHECK (length(trim(code)) BETWEEN 1 AND 32),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    domain_type TEXT NOT NULL CHECK (domain_type IN (
        'clinic_treatment_course', 'salon_bridal_bundle', 'store_subscription_box'
    )),
    standalone_gross_total_micros INTEGER NOT NULL
        CHECK (standalone_gross_total_micros > 0),
    bundle_selling_price_micros INTEGER NOT NULL
        CHECK (bundle_selling_price_micros > 0
               AND bundle_selling_price_micros <= standalone_gross_total_micros),
    validity_duration_days INTEGER NOT NULL CHECK (validity_duration_days BETWEEN 1 AND 36500),
    allow_partial_refund INTEGER NOT NULL DEFAULT 0 CHECK (allow_partial_refund IN (0, 1)),
    forfeiture_breakage_account_uuid TEXT REFERENCES wabi_chart_of_accounts(account_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at_epoch_ms INTEGER NOT NULL DEFAULT 0 CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_package_blueprint_items (
    item_uuid TEXT PRIMARY KEY CHECK (length(item_uuid) = 36),
    package_uuid TEXT NOT NULL REFERENCES wabi_package_blueprints(package_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    target_service_or_product_uuid TEXT NOT NULL CHECK (length(target_service_or_product_uuid) = 36),
    total_sessions_or_units_qty INTEGER NOT NULL CHECK (total_sessions_or_units_qty BETWEEN 1 AND 1000000),
    standalone_unit_price_micros INTEGER NOT NULL CHECK (standalone_unit_price_micros >= 0),
    allocated_total_value_micros INTEGER NOT NULL CHECK (allocated_total_value_micros >= 0),
    proportional_allocated_unit_value_micros INTEGER NOT NULL
        CHECK (proportional_allocated_unit_value_micros >= 0),
    UNIQUE (package_uuid, target_service_or_product_uuid)
);

CREATE TABLE IF NOT EXISTS wabi_client_package_wallets (
    wallet_uuid TEXT PRIMARY KEY CHECK (length(wallet_uuid) = 36),
    client_uuid TEXT NOT NULL REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    package_uuid TEXT NOT NULL REFERENCES wabi_package_blueprints(package_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    source_invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    purchase_epoch_ms INTEGER NOT NULL CHECK (purchase_epoch_ms >= 0),
    expiry_epoch_ms INTEGER NOT NULL CHECK (expiry_epoch_ms > purchase_epoch_ms),
    initial_deferred_liability_micros INTEGER NOT NULL CHECK (initial_deferred_liability_micros > 0),
    remaining_deferred_liability_micros INTEGER NOT NULL
        CHECK (remaining_deferred_liability_micros >= 0
               AND remaining_deferred_liability_micros <= initial_deferred_liability_micros),
    status TEXT NOT NULL CHECK (status IN ('active', 'redeemed', 'cancelled', 'expired')),
    state_ratchet_counter INTEGER NOT NULL DEFAULT 0 CHECK (state_ratchet_counter >= 0),
    wallet_blake3_state_mac BLOB NOT NULL CHECK (length(wallet_blake3_state_mac) = 32),
    UNIQUE (source_invoice_uuid, package_uuid)
);

CREATE INDEX IF NOT EXISTS idx_wabi_package_wallets_client
    ON wabi_client_package_wallets(client_uuid, purchase_epoch_ms DESC);

CREATE TABLE IF NOT EXISTS wabi_client_package_balances (
    balance_uuid TEXT PRIMARY KEY CHECK (length(balance_uuid) = 36),
    wallet_uuid TEXT NOT NULL REFERENCES wabi_client_package_wallets(wallet_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    target_service_or_product_uuid TEXT NOT NULL CHECK (length(target_service_or_product_uuid) = 36),
    initial_units INTEGER NOT NULL CHECK (initial_units > 0),
    consumed_units INTEGER NOT NULL DEFAULT 0 CHECK (consumed_units >= 0),
    remaining_units INTEGER NOT NULL CHECK (remaining_units >= 0),
    allocated_total_value_micros INTEGER NOT NULL CHECK (allocated_total_value_micros >= 0),
    allocated_recognition_per_unit_micros INTEGER NOT NULL
        CHECK (allocated_recognition_per_unit_micros >= 0),
    standalone_unit_price_micros INTEGER NOT NULL CHECK (standalone_unit_price_micros >= 0),
    CHECK (initial_units = consumed_units + remaining_units),
    UNIQUE (wallet_uuid, target_service_or_product_uuid)
);

CREATE TABLE IF NOT EXISTS wabi_client_package_wallet_state_events (
    wallet_uuid TEXT NOT NULL REFERENCES wabi_client_package_wallets(wallet_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    ratchet_counter INTEGER NOT NULL CHECK (ratchet_counter > 0),
    previous_state_mac BLOB NOT NULL CHECK (length(previous_state_mac) = 32),
    remaining_liability_micros INTEGER NOT NULL CHECK (remaining_liability_micros >= 0),
    remaining_units_json BLOB NOT NULL CHECK (length(remaining_units_json) > 0),
    state_mac BLOB NOT NULL CHECK (length(state_mac) = 32),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    PRIMARY KEY (wallet_uuid, ratchet_counter)
);

CREATE TABLE IF NOT EXISTS wabi_package_redemption_log (
    redemption_uuid TEXT PRIMARY KEY CHECK (length(redemption_uuid) = 36),
    wallet_uuid TEXT NOT NULL REFERENCES wabi_client_package_wallets(wallet_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    balance_uuid TEXT NOT NULL REFERENCES wabi_client_package_balances(balance_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    appointment_uuid TEXT REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    pos_invoice_uuid TEXT REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    redeemed_by_staff_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    units_burned INTEGER NOT NULL CHECK (units_burned > 0),
    recognized_revenue_micros INTEGER NOT NULL CHECK (recognized_revenue_micros >= 0),
    posted_gl_journal_uuid TEXT REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    client_totp_or_signature_proof TEXT NOT NULL
        CHECK (length(client_totp_or_signature_proof) BETWEEN 1 AND 2048),
    timestamp_epoch_ms INTEGER NOT NULL CHECK (timestamp_epoch_ms >= 0),
    previous_redemption_hash BLOB NOT NULL CHECK (length(previous_redemption_hash) = 32),
    redemption_hash BLOB NOT NULL CHECK (length(redemption_hash) = 32)
);
CREATE INDEX IF NOT EXISTS idx_wabi_package_redemptions_wallet
    ON wabi_package_redemption_log(wallet_uuid, timestamp_epoch_ms);

CREATE TABLE IF NOT EXISTS wabi_package_commission_accrual_outbox (
    redemption_uuid TEXT PRIMARY KEY REFERENCES wabi_package_redemption_log(redemption_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    appointment_uuid TEXT NOT NULL REFERENCES wabi_appointments(appointment_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    provider_staff_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    recognized_revenue_basis_micros INTEGER NOT NULL CHECK (recognized_revenue_basis_micros > 0),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    consumed_at_epoch_ms INTEGER CHECK (consumed_at_epoch_ms IS NULL OR consumed_at_epoch_ms >= created_at_epoch_ms)
);
CREATE INDEX IF NOT EXISTS idx_wabi_package_commission_outbox_pending
    ON wabi_package_commission_accrual_outbox(consumed_at_epoch_ms, created_at_epoch_ms);

CREATE TABLE IF NOT EXISTS wabi_package_cancellations (
    cancellation_uuid TEXT PRIMARY KEY CHECK (length(cancellation_uuid) = 36),
    wallet_uuid TEXT NOT NULL UNIQUE REFERENCES wabi_client_package_wallets(wallet_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    source_invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    refund_micros INTEGER NOT NULL CHECK (refund_micros >= 0),
    forfeited_breakage_micros INTEGER NOT NULL CHECK (forfeited_breakage_micros >= 0),
    admin_fee_micros INTEGER NOT NULL CHECK (admin_fee_micros >= 0),
    posted_gl_journal_uuid TEXT REFERENCES wabi_journal_headers(journal_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_cryptographic_vouchers (
    voucher_uuid TEXT PRIMARY KEY CHECK (length(voucher_uuid) = 36),
    voucher_type TEXT NOT NULL CHECK (voucher_type IN (
        'gift_card', 'store_credit_note', 'promotional_coupon'
    )),
    serial_blind_index BLOB NOT NULL UNIQUE CHECK (length(serial_blind_index) = 32),
    serial_encrypted BLOB NOT NULL CHECK (length(serial_encrypted) >= 40),
    initial_value_micros INTEGER NOT NULL CHECK (initial_value_micros > 0),
    remaining_balance_micros INTEGER NOT NULL
        CHECK (remaining_balance_micros >= 0 AND remaining_balance_micros <= initial_value_micros),
    issue_epoch_ms INTEGER NOT NULL CHECK (issue_epoch_ms >= 0),
    expiry_epoch_ms INTEGER CHECK (expiry_epoch_ms IS NULL OR expiry_epoch_ms > issue_epoch_ms),
    issued_by_invoice_uuid TEXT REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    row_mac BLOB NOT NULL CHECK (length(row_mac) = 32),
    status TEXT NOT NULL CHECK (status IN ('active', 'redeemed', 'expired', 'cancelled'))
);
CREATE INDEX IF NOT EXISTS idx_wabi_vouchers_status_expiry
    ON wabi_cryptographic_vouchers(status, expiry_epoch_ms);

CREATE TABLE IF NOT EXISTS wabi_voucher_state_events (
    event_uuid TEXT PRIMARY KEY CHECK (length(event_uuid) = 36),
    voucher_uuid TEXT NOT NULL REFERENCES wabi_cryptographic_vouchers(voucher_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    event_counter INTEGER NOT NULL CHECK (event_counter > 0),
    previous_balance_micros INTEGER NOT NULL CHECK (previous_balance_micros >= 0),
    new_balance_micros INTEGER NOT NULL CHECK (new_balance_micros >= 0),
    invoice_uuid TEXT REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    previous_event_mac BLOB NOT NULL CHECK (length(previous_event_mac) = 32),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    event_mac BLOB NOT NULL CHECK (length(event_mac) = 32),
    UNIQUE (voucher_uuid, event_counter)
);
CREATE INDEX IF NOT EXISTS idx_wabi_voucher_events
    ON wabi_voucher_state_events(voucher_uuid, event_counter);

CREATE TABLE IF NOT EXISTS wabi_promotion_rules (
    promo_uuid TEXT PRIMARY KEY CHECK (length(promo_uuid) = 36),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
    promo_nature TEXT NOT NULL CHECK (promo_nature IN (
        'bogo_free', 'mix_and_match_bundle', 'tiered_volume_bracket',
        'off_peak_yield_multiplier', 'client_rfm_tier_exclusive'
    )),
    conditions_ast_json TEXT NOT NULL
        CHECK (json_valid(conditions_ast_json) AND json_type(conditions_ast_json) = 'object'),
    reward_formula_json TEXT NOT NULL
        CHECK (json_valid(reward_formula_json) AND json_type(reward_formula_json) = 'object'),
    priority_weight INTEGER NOT NULL DEFAULT 0,
    exclusivity_group_id TEXT,
    enforce_margin_floor INTEGER NOT NULL DEFAULT 1 CHECK (enforce_margin_floor IN (0, 1)),
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_association_rules_cache (
    rule_uuid TEXT PRIMARY KEY CHECK (length(rule_uuid) = 36),
    antecedent_uuids_json TEXT NOT NULL
        CHECK (json_valid(antecedent_uuids_json) AND json_type(antecedent_uuids_json) = 'array'),
    consequent_uuids_json TEXT NOT NULL
        CHECK (json_valid(consequent_uuids_json) AND json_type(consequent_uuids_json) = 'array'),
    support_ratio REAL NOT NULL CHECK (support_ratio BETWEEN 0.0 AND 1.0),
    confidence_ratio REAL NOT NULL CHECK (confidence_ratio BETWEEN 0.0 AND 1.0),
    lift_score REAL NOT NULL CHECK (lift_score >= 0.0),
    conviction_score REAL NOT NULL CHECK (conviction_score >= 0.0),
    last_trained_epoch_ms INTEGER NOT NULL CHECK (last_trained_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_loyalty_wallets (
    client_uuid TEXT PRIMARY KEY REFERENCES wabi_clients(client_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    points_balance INTEGER NOT NULL DEFAULT 0 CHECK (points_balance >= 0),
    state_ratchet_counter INTEGER NOT NULL DEFAULT 0 CHECK (state_ratchet_counter >= 0),
    wallet_blake3_state_mac BLOB NOT NULL CHECK (length(wallet_blake3_state_mac) = 32),
    updated_at_epoch_ms INTEGER NOT NULL CHECK (updated_at_epoch_ms >= 0)
);

CREATE TABLE IF NOT EXISTS wabi_loyalty_events (
    event_uuid TEXT PRIMARY KEY CHECK (length(event_uuid) = 36),
    client_uuid TEXT NOT NULL REFERENCES wabi_loyalty_wallets(client_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    event_counter INTEGER NOT NULL CHECK (event_counter > 0),
    points_delta INTEGER NOT NULL CHECK (points_delta != 0),
    points_balance_after INTEGER NOT NULL CHECK (points_balance_after >= 0),
    value_micros INTEGER NOT NULL CHECK (value_micros >= 0),
    invoice_uuid TEXT REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    actor_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    previous_event_mac BLOB NOT NULL CHECK (length(previous_event_mac) = 32),
    event_mac BLOB NOT NULL CHECK (length(event_mac) = 32),
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    UNIQUE (client_uuid, event_counter)
);

CREATE TRIGGER IF NOT EXISTS trg_wabi_package_redemption_no_update
BEFORE UPDATE ON wabi_package_redemption_log
BEGIN SELECT RAISE(ABORT, 'Immutable Package Redemption Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_package_redemption_no_delete
BEFORE DELETE ON wabi_package_redemption_log
BEGIN SELECT RAISE(ABORT, 'Immutable Package Redemption Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_wallet_events_no_update
BEFORE UPDATE ON wabi_client_package_wallet_state_events
BEGIN SELECT RAISE(ABORT, 'Immutable Wallet Event Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_wallet_events_no_delete
BEFORE DELETE ON wabi_client_package_wallet_state_events
BEGIN SELECT RAISE(ABORT, 'Immutable Wallet Event Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_voucher_events_no_update
BEFORE UPDATE ON wabi_voucher_state_events
BEGIN SELECT RAISE(ABORT, 'Immutable Voucher Event Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_voucher_events_no_delete
BEFORE DELETE ON wabi_voucher_state_events
BEGIN SELECT RAISE(ABORT, 'Immutable Voucher Event Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_loyalty_events_no_update
BEFORE UPDATE ON wabi_loyalty_events
BEGIN SELECT RAISE(ABORT, 'Immutable Loyalty Event Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_loyalty_events_no_delete
BEFORE DELETE ON wabi_loyalty_events
BEGIN SELECT RAISE(ABORT, 'Immutable Loyalty Event Violation'); END;

CREATE TABLE IF NOT EXISTS wabi_three_way_match_records (
    match_uuid TEXT PRIMARY KEY,
    po_uuid TEXT NOT NULL REFERENCES wabi_purchase_orders(purchase_order_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    goods_receipt_movement_uuid TEXT NOT NULL REFERENCES wabi_stock_movements(movement_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    vendor_bill_expense_uuid TEXT NOT NULL REFERENCES wabi_expense_vouchers(expense_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    po_unit_price_micros INTEGER NOT NULL CHECK (po_unit_price_micros >= 0),
    billed_unit_price_micros INTEGER NOT NULL CHECK (billed_unit_price_micros >= 0),
    price_variance_micros INTEGER NOT NULL,
    ordered_qty_micros INTEGER NOT NULL CHECK (ordered_qty_micros > 0),
    received_qty_micros INTEGER NOT NULL CHECK (received_qty_micros >= 0),
    billed_qty_micros INTEGER NOT NULL CHECK (billed_qty_micros >= 0),
    qty_variance_micros INTEGER NOT NULL,
    match_status TEXT NOT NULL CHECK (match_status IN
        ('Exact_Match', 'Within_Tolerance_Auto_Approved', 'Exception_Quarantined')),
    resolved_by_owner_sig BLOB,
    created_at_epoch_ms INTEGER NOT NULL CHECK (created_at_epoch_ms >= 0),
    UNIQUE (po_uuid, goods_receipt_movement_uuid, vendor_bill_expense_uuid)
);

CREATE TABLE IF NOT EXISTS wabi_olap_daily_rollups (
    rollup_date_int INTEGER NOT NULL CHECK (rollup_date_int BETWEEN 19700101 AND 99991231),
    business_dimension TEXT NOT NULL CHECK (business_dimension IN
        ('Store_Retail', 'Clinic_Medical', 'Salon_Beauty')),
    revenue_gross_micros INTEGER NOT NULL,
    revenue_net_micros INTEGER NOT NULL,
    cogs_product_micros INTEGER NOT NULL,
    cogs_backbar_bom_micros INTEGER NOT NULL,
    direct_commission_micros INTEGER NOT NULL,
    allocated_overhead_micros INTEGER NOT NULL,
    net_operating_income_micros INTEGER NOT NULL,
    active_client_count INTEGER NOT NULL CHECK (active_client_count >= 0),
    new_client_count INTEGER NOT NULL CHECK (new_client_count >= 0),
    rollup_blake3_mac BLOB NOT NULL CHECK (length(rollup_blake3_mac) = 32),
    PRIMARY KEY (rollup_date_int, business_dimension)
);

CREATE TABLE IF NOT EXISTS wabi_dlp_security_events (
    event_uuid TEXT PRIMARY KEY,
    user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    event_nature TEXT NOT NULL CHECK (event_nature IN
        ('Bulk_PII_Decryption_Spike', 'Canary_Honeytoken_Triggered',
         'Watermarked_Export_Generated', 'Unauthorized_Query_Blocked')),
    risk_score_micros INTEGER NOT NULL CHECK (risk_score_micros BETWEEN 0 AND 1000000),
    query_fingerprint_hash BLOB NOT NULL CHECK (length(query_fingerprint_hash) = 32),
    timestamp_epoch_ms INTEGER NOT NULL CHECK (timestamp_epoch_ms >= 0),
    event_mac BLOB NOT NULL CHECK (length(event_mac) = 32)
);

CREATE TABLE IF NOT EXISTS wabi_dlp_canary_clients (
    client_uuid_hmac BLOB PRIMARY KEY CHECK (length(client_uuid_hmac) = 32),
    registered_at_epoch_ms INTEGER NOT NULL CHECK (registered_at_epoch_ms >= 0),
    row_mac BLOB NOT NULL CHECK (length(row_mac) = 32)
);

CREATE TABLE IF NOT EXISTS wabi_staff_commission_accruals (
    accrual_uuid TEXT PRIMARY KEY,
    invoice_uuid TEXT NOT NULL REFERENCES wabi_invoices(invoice_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    invoice_line_uuid TEXT NOT NULL REFERENCES wabi_invoice_lines(line_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    staff_user_uuid TEXT NOT NULL REFERENCES wabi_users(user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    amount_micros INTEGER NOT NULL CHECK (amount_micros != 0),
    accrued_at_epoch_ms INTEGER NOT NULL CHECK (accrued_at_epoch_ms >= 0),
    reverses_accrual_uuid TEXT REFERENCES wabi_staff_commission_accruals(accrual_uuid)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    row_mac BLOB NOT NULL CHECK (length(row_mac) = 32),
    UNIQUE (invoice_line_uuid, staff_user_uuid, reverses_accrual_uuid)
);

CREATE INDEX IF NOT EXISTS idx_wabi_three_way_match_status
    ON wabi_three_way_match_records(match_status, created_at_epoch_ms DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_wabi_purchase_orders_po_number
    ON wabi_purchase_orders(po_number) WHERE po_number <> '';
CREATE INDEX IF NOT EXISTS idx_wabi_olap_rollups_date
    ON wabi_olap_daily_rollups(rollup_date_int DESC, business_dimension);
CREATE INDEX IF NOT EXISTS idx_wabi_dlp_events_user_time
    ON wabi_dlp_security_events(user_uuid, timestamp_epoch_ms DESC);
CREATE INDEX IF NOT EXISTS idx_wabi_staff_commission_accrual_date
    ON wabi_staff_commission_accruals(accrued_at_epoch_ms, staff_user_uuid);
CREATE UNIQUE INDEX IF NOT EXISTS idx_wabi_staff_commission_single_reversal
    ON wabi_staff_commission_accruals(reverses_accrual_uuid)
    WHERE reverses_accrual_uuid IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_wabi_staff_commission_once_per_line
    ON wabi_staff_commission_accruals(invoice_line_uuid, staff_user_uuid)
    WHERE reverses_accrual_uuid IS NULL;

CREATE TRIGGER IF NOT EXISTS trg_wabi_dlp_events_no_update
BEFORE UPDATE ON wabi_dlp_security_events
BEGIN SELECT RAISE(ABORT, 'Immutable DLP Audit Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_dlp_events_no_delete
BEFORE DELETE ON wabi_dlp_security_events
BEGIN SELECT RAISE(ABORT, 'Immutable DLP Audit Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_dlp_canaries_no_update
BEFORE UPDATE ON wabi_dlp_canary_clients
BEGIN SELECT RAISE(ABORT, 'Immutable DLP Canary Registry Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_dlp_canaries_no_delete
BEFORE DELETE ON wabi_dlp_canary_clients
BEGIN SELECT RAISE(ABORT, 'Immutable DLP Canary Registry Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_staff_commissions_no_update
BEFORE UPDATE ON wabi_staff_commission_accruals
BEGIN SELECT RAISE(ABORT, 'Immutable Commission Accrual Violation'); END;
CREATE TRIGGER IF NOT EXISTS trg_wabi_staff_commissions_no_delete
BEFORE DELETE ON wabi_staff_commission_accruals
BEGIN SELECT RAISE(ABORT, 'Immutable Commission Accrual Violation'); END;
