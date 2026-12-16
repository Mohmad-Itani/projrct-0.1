use thiserror::Error;

const EPSILON: f64 = 1.0e-9;

#[derive(Debug, Error, PartialEq)]
pub enum VerticalMathError {
    #[error("input is outside its valid range")]
    InvalidInput,
    #[error("barcode check digit is invalid")]
    InvalidBarcode,
    #[error("calculation exceeds the supported integer range")]
    Overflow,
    #[error("the patch test is not eligible for chemical service")]
    PatchTestNotEligible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedMeasure {
    WeightGrams(u16),
    PriceMinorUnits(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VariableMeasureBarcode {
    pub prefix: u8,
    pub plu: u32,
    pub measure: EmbeddedMeasure,
}

pub fn body_surface_area_m2(height_cm: f64, weight_kg: f64) -> Result<f64, VerticalMathError> {
    if !height_cm.is_finite() || !weight_kg.is_finite() || height_cm <= 0.0 || weight_kg <= 0.0 {
        return Err(VerticalMathError::InvalidInput);
    }
    let bsa = (height_cm * weight_kg / 3600.0).sqrt();
    if bsa.is_finite() {
        Ok(bsa)
    } else {
        Err(VerticalMathError::InvalidInput)
    }
}

pub fn cockcroft_gault_crcl_ml_min(
    age_years: u8,
    weight_kg: f64,
    serum_creatinine_mg_dl: f64,
    female_factor: bool,
) -> Result<f64, VerticalMathError> {
    if age_years == 0
        || age_years > 120
        || !weight_kg.is_finite()
        || weight_kg <= 0.0
        || !serum_creatinine_mg_dl.is_finite()
        || serum_creatinine_mg_dl <= 0.0
    {
        return Err(VerticalMathError::InvalidInput);
    }
    let sex_factor = if female_factor { 0.85 } else { 1.0 };
    let crcl = (140.0 - f64::from(age_years)) * weight_kg
        / (72.0 * serum_creatinine_mg_dl)
        * sex_factor;
    if crcl.is_finite() {
        Ok(crcl)
    } else {
        Err(VerticalMathError::InvalidInput)
    }
}

pub fn valid_fdi_tooth_number(tooth_number: u8) -> bool {
    let quadrant = tooth_number / 10;
    let position = tooth_number % 10;
    (1..=4).contains(&quadrant) && (1..=8).contains(&position)
}

pub fn validate_dental_surface_mask(tooth_number: u8, surface_mask: u8) -> Result<(), VerticalMathError> {
    if !valid_fdi_tooth_number(tooth_number) || surface_mask == 0 || surface_mask & !0b1_1111 != 0 {
        return Err(VerticalMathError::InvalidInput);
    }
    Ok(())
}

pub fn barycentric_point(
    vertices: [[f64; 3]; 3],
    coordinates: [f64; 3],
) -> Result<[f64; 3], VerticalMathError> {
    if vertices.iter().flatten().any(|value| !value.is_finite())
        || coordinates.iter().any(|value| !value.is_finite() || *value < -EPSILON || *value > 1.0 + EPSILON)
        || (coordinates.iter().sum::<f64>() - 1.0).abs() > EPSILON
    {
        return Err(VerticalMathError::InvalidInput);
    }
    let mut point = [0.0; 3];
    for (vertex, weight) in vertices.iter().zip(coordinates) {
        for axis in 0..3 {
            point[axis] += vertex[axis] * weight;
        }
    }
    if point.iter().all(|coordinate| coordinate.is_finite()) {
        Ok(point)
    } else {
        Err(VerticalMathError::InvalidInput)
    }
}

pub fn cie76_delta_e(left: [f64; 3], right: [f64; 3]) -> Result<f64, VerticalMathError> {
    if left.iter().chain(right.iter()).any(|value| !value.is_finite())
        || !(0.0..=100.0).contains(&left[0])
        || !(0.0..=100.0).contains(&right[0])
    {
        return Err(VerticalMathError::InvalidInput);
    }
    let distance = left
        .iter()
        .zip(right)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
        .sqrt();
    if distance.is_finite() {
        Ok(distance)
    } else {
        Err(VerticalMathError::InvalidInput)
    }
}

pub fn patch_test_eligible(
    now_epoch_ms: i64,
    tested_at_epoch_ms: i64,
    outcome_negative: bool,
) -> Result<(), VerticalMathError> {
    const REQUIRED_INTERVAL_MS: i64 = 48 * 60 * 60 * 1000;
    if now_epoch_ms < 0 || tested_at_epoch_ms < 0 {
        return Err(VerticalMathError::InvalidInput);
    }
    if !outcome_negative
        || now_epoch_ms < tested_at_epoch_ms
        || now_epoch_ms - tested_at_epoch_ms < REQUIRED_INTERVAL_MS
    {
        return Err(VerticalMathError::PatchTestNotEligible);
    }
    Ok(())
}

pub fn parse_variable_measure_ean13(
    barcode: &str,
    is_weight_label: bool,
) -> Result<VariableMeasureBarcode, VerticalMathError> {
    if barcode.len() != 13 || !barcode.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(VerticalMathError::InvalidBarcode);
    }
    let digits: Vec<u8> = barcode.bytes().map(|byte| byte - b'0').collect();
    let prefix = digits[0] * 10 + digits[1];
    if !(20..=29).contains(&prefix) {
        return Err(VerticalMathError::InvalidBarcode);
    }

    let ean_sum: u16 = digits[..12]
        .iter()
        .enumerate()
        .map(|(index, digit)| u16::from(*digit) * if index % 2 == 0 { 1 } else { 3 })
        .sum();
    if ((10 - ean_sum % 10) % 10) as u8 != digits[12] {
        return Err(VerticalMathError::InvalidBarcode);
    }

    let value_digits = &digits[8..12];
    let internal_sum: u16 = value_digits
        .iter()
        .zip([5_u16, 2, 5, 2])
        .map(|(digit, weight)| u16::from(*digit) * weight)
        .sum();
    if ((10 - internal_sum % 10) % 10) as u8 != digits[7] {
        return Err(VerticalMathError::InvalidBarcode);
    }

    let plu = digits[2..7]
        .iter()
        .fold(0_u32, |value, digit| value * 10 + u32::from(*digit));
    let measure_value = value_digits
        .iter()
        .fold(0_u16, |value, digit| value * 10 + u16::from(*digit));
    let measure = if is_weight_label {
        EmbeddedMeasure::WeightGrams(measure_value)
    } else {
        EmbeddedMeasure::PriceMinorUnits(measure_value)
    };
    Ok(VariableMeasureBarcode { prefix, plu, measure })
}

pub fn quantity_micros_from_embedded_price(
    embedded_price_minor_units: u16,
    unit_price_micros: i64,
) -> Result<i64, VerticalMathError> {
    if embedded_price_minor_units == 0 || unit_price_micros <= 0 {
        return Err(VerticalMathError::InvalidInput);
    }
    let price_micros = i128::from(embedded_price_minor_units) * 10_000;
    let quantity_micros = price_micros * 1_000_000 / i128::from(unit_price_micros);
    i64::try_from(quantity_micros).map_err(|_| VerticalMathError::Overflow)
}

pub fn gmroi(
    gross_margin_percent: f64,
    cogs_micros: i64,
    average_inventory_cost_micros: i64,
) -> Result<f64, VerticalMathError> {
    if !gross_margin_percent.is_finite()
        || !(0.0..100.0).contains(&gross_margin_percent)
        || cogs_micros < 0
        || average_inventory_cost_micros <= 0
    {
        return Err(VerticalMathError::InvalidInput);
    }
    let gross_profit_to_cogs = gross_margin_percent / (100.0 - gross_margin_percent);
    Ok(gross_profit_to_cogs * cogs_micros as f64 / average_inventory_cost_micros as f64)
}

pub fn revenue_per_shelf_cm(revenue_micros: i64, shelf_length_cm_micros: i64) -> Result<f64, VerticalMathError> {
    if revenue_micros < 0 || shelf_length_cm_micros <= 0 {
        return Err(VerticalMathError::InvalidInput);
    }
    Ok(revenue_micros as f64 / shelf_length_cm_micros as f64)
}

#[cfg(test)]
mod tests {
    use super::{
        barycentric_point, body_surface_area_m2, cie76_delta_e,
        cockcroft_gault_crcl_ml_min, gmroi, parse_variable_measure_ean13,
        patch_test_eligible, validate_dental_surface_mask, EmbeddedMeasure,
        VerticalMathError,
    };

    #[test]
    fn computes_bsa_and_renal_function_with_expected_units() {
        assert!((body_surface_area_m2(180.0, 80.0).unwrap() - 2.0).abs() < 0.001);
        assert!((cockcroft_gault_crcl_ml_min(40, 70.0, 1.0, true).unwrap() - 82.6388889).abs() < 0.001);
    }

    #[test]
    fn validates_fdi_tooth_surface_masks() {
        assert!(validate_dental_surface_mask(11, 0b1_1111).is_ok());
        assert_eq!(validate_dental_surface_mask(19, 1), Err(VerticalMathError::InvalidInput));
        assert_eq!(validate_dental_surface_mask(21, 0b10_0000), Err(VerticalMathError::InvalidInput));
    }

    #[test]
    fn maps_barycentric_coordinates_and_color_distance() {
        let point = barycentric_point([[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 3.0, 0.0]], [0.5, 0.25, 0.25]).unwrap();
        assert_eq!(point, [0.75, 0.75, 0.0]);
        assert!((cie76_delta_e([50.0, 2.0, 3.0], [50.0, 5.0, 7.0]).unwrap() - 5.0).abs() < 1.0e-9);
    }

    #[test]
    fn patch_test_requires_negative_outcome_and_full_48_hours() {
        assert_eq!(patch_test_eligible(172_799_999, 0, true), Err(VerticalMathError::PatchTestNotEligible));
        assert!(patch_test_eligible(172_800_000, 0, true).is_ok());
        assert_eq!(patch_test_eligible(172_800_000, 0, false), Err(VerticalMathError::PatchTestNotEligible));
    }

    #[test]
    fn parses_variable_measure_ean13_and_rejects_bad_checksums() {
        let parsed = parse_variable_measure_ean13("2001234201230", true).unwrap();
        assert_eq!(parsed.prefix, 20);
        assert_eq!(parsed.plu, 1234);
        assert_eq!(parsed.measure, EmbeddedMeasure::WeightGrams(123));
        assert_eq!(parse_variable_measure_ean13("2001234201231", true), Err(VerticalMathError::InvalidBarcode));
    }

    #[test]
    fn computes_gmroi_from_margin_and_inventory_cost() {
        assert!((gmroi(40.0, 600, 200).unwrap() - 2.0).abs() < 1.0e-9);
    }
}