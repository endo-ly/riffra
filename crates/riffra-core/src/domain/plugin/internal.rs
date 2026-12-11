//! Native effect identities, their physical parameter values, and the catalog
//! that defines every parameter contract.
//!
//! The catalog is the single source of truth for internal effect parameters.
//! The native engine's `src/effects/InternalEffectCatalog.h` is generated from
//! it, and the freshness test beside this module keeps both definitions
//! identical.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use ts_rs::TS;

/// Catalog identity of a native effect.
///
/// A mode identifies a catalog whose parameter set differs from its siblings,
/// so changing it replaces the runtime processor and resets the parameters to
/// the defaults of the new catalog.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(tag = "kind", content = "mode", rename_all = "snake_case")]
pub enum InternalEffectType {
    Eq,
    Compressor(CompressorMode),
    Utility,
}

/// Detection and gain law of the native compressor.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CompressorMode {
    Clean,
}

impl InternalEffectType {
    /// Stable textual identity used in change labels and engine diagnostics.
    pub fn identifier(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Compressor(CompressorMode::Clean) => "compressor:clean",
            Self::Utility => "utility",
        }
    }

    /// Whether two effect types share one parameter family.
    pub fn same_kind(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Eq, Self::Eq)
                | (Self::Compressor(_), Self::Compressor(_))
                | (Self::Utility, Self::Utility)
        )
    }
}

/// One persisted physical parameter value.
///
/// Discrete parameters persist their label rather than an index so that adding
/// a choice never reinterprets an existing Project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum InternalParamValue {
    Number(f64),
    Bool(bool),
    Choice(String),
}

/// A native effect inserted in a channel effect chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InternalEffect {
    pub effect_type: InternalEffectType,
    /// Stable parameter ID → physical value. Omitted parameters keep the
    /// catalog default.
    pub params: BTreeMap<String, InternalParamValue>,
}

/// Physical unit of one catalog parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParameterUnit {
    Hz,
    Db,
    Ms,
    Percent,
    Ratio,
    Q,
    Discrete,
    Bool,
}

impl ParameterUnit {
    /// Whether the unit carries a discrete value rather than a physical one.
    pub fn is_discrete(self) -> bool {
        matches!(self, Self::Bool | Self::Discrete)
    }
}

/// Mapping between a physical value and the `0.0..=1.0` automation value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParameterCurve {
    Linear,
    Log2,
    Discrete,
}

/// The parameter contract of one native effect.
#[derive(Clone, Debug, PartialEq)]
pub struct InternalEffectSpec {
    pub effect_type: InternalEffectType,
    /// Display name used when an effect is added without an explicit name.
    pub display_name: &'static str,
    /// Whether the effect accepts an auxiliary sidechain input.
    pub supports_sidechain: bool,
    /// Parameters in projection index order.
    pub parameters: Vec<InternalParameterSpec>,
}

impl InternalEffectSpec {
    /// Returns one parameter by its stable ID.
    pub fn parameter(&self, parameter_id: &str) -> Option<&InternalParameterSpec> {
        self.parameters
            .iter()
            .find(|parameter| parameter.id == parameter_id)
    }
}

/// The parameter contract of one catalog parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct InternalParameterSpec {
    /// Stable `snake_case` ID that persists in Projects and Score files.
    pub id: String,
    /// User-facing parameter name.
    pub name: String,
    pub unit: ParameterUnit,
    pub minimum: f64,
    pub maximum: f64,
    pub default: InternalParamValue,
    pub curve: ParameterCurve,
    /// Registered labels of a discrete parameter; empty for other units.
    pub choices: &'static [&'static str],
    /// Whether the parameter can carry an automation lane.
    pub automatable: bool,
}

impl InternalParameterSpec {
    /// Returns the index of a registered discrete label.
    pub fn choice_index(&self, label: &str) -> Option<usize> {
        self.choices.iter().position(|choice| *choice == label)
    }

    /// Converts a physical value to the `0.0..=1.0` automation value.
    ///
    /// Returns `None` when the value does not belong to this parameter or falls
    /// outside its declared range.
    pub fn to_normalized(&self, value: &InternalParamValue) -> Option<f64> {
        match (self.unit, value) {
            (ParameterUnit::Bool, InternalParamValue::Bool(value)) => {
                Some(f64::from(u8::from(*value)))
            }
            (ParameterUnit::Discrete, InternalParamValue::Choice(label)) => {
                let index = self.choice_index(label)?;
                Some(index as f64 / self.last_choice_index() as f64)
            }
            (ParameterUnit::Bool | ParameterUnit::Discrete, _) => None,
            (_, InternalParamValue::Number(number))
                if number.is_finite() && (self.minimum..=self.maximum).contains(number) =>
            {
                Some(self.normalized_number(*number))
            }
            _ => None,
        }
    }

    /// Converts a `0.0..=1.0` automation value to a physical value.
    pub fn from_normalized(&self, normalized: f64) -> InternalParamValue {
        let normalized = if normalized.is_finite() {
            normalized.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self.unit {
            ParameterUnit::Bool => InternalParamValue::Bool(normalized >= 0.5),
            ParameterUnit::Discrete => InternalParamValue::Choice(
                self.choices[(normalized * self.last_choice_index() as f64).round() as usize]
                    .to_owned(),
            ),
            _ => InternalParamValue::Number(match self.curve {
                ParameterCurve::Log2 => {
                    self.minimum * (self.maximum / self.minimum).powf(normalized)
                }
                _ => self.minimum + normalized * (self.maximum - self.minimum),
            }),
        }
    }

    fn normalized_number(&self, value: f64) -> f64 {
        match self.curve {
            ParameterCurve::Log2 => {
                (value / self.minimum).log2() / (self.maximum / self.minimum).log2()
            }
            _ => (value - self.minimum) / (self.maximum - self.minimum),
        }
    }

    fn last_choice_index(&self) -> usize {
        self.choices.len().saturating_sub(1)
    }

    fn validate_value(&self, value: &InternalParamValue) -> Result<(), String> {
        match self.unit {
            ParameterUnit::Bool => match value {
                InternalParamValue::Bool(_) => Ok(()),
                _ => Err(format!("parameter '{}' requires a boolean", self.id)),
            },
            ParameterUnit::Discrete => match value {
                InternalParamValue::Choice(label) if self.choice_index(label).is_some() => Ok(()),
                InternalParamValue::Choice(label) => Err(format!(
                    "parameter '{}' has no registered choice '{label}'",
                    self.id
                )),
                _ => Err(format!(
                    "parameter '{}' requires one of the registered labels",
                    self.id
                )),
            },
            _ => match value {
                InternalParamValue::Number(number) if !number.is_finite() => {
                    Err(format!("parameter '{}' requires a finite number", self.id))
                }
                InternalParamValue::Number(number)
                    if !(self.minimum..=self.maximum).contains(number) =>
                {
                    Err(format!(
                        "parameter '{}' requires a number in {}..={}",
                        self.id, self.minimum, self.maximum
                    ))
                }
                InternalParamValue::Number(_) => Ok(()),
                _ => Err(format!("parameter '{}' requires a number", self.id)),
            },
        }
    }

    /// Numeric value carried by the execution projection: numbers keep their
    /// physical value, booleans become `0` or `1`, and labels become their
    /// catalog index.
    fn projection_value(&self, value: &InternalParamValue) -> f64 {
        match value {
            InternalParamValue::Number(number) => *number,
            InternalParamValue::Bool(value) => f64::from(u8::from(*value)),
            InternalParamValue::Choice(label) => self
                .choice_index(label)
                .expect("canonical discrete label was validated against the catalog")
                as f64,
        }
    }
}

impl InternalEffect {
    /// Creates an effect that keeps every catalog default.
    pub fn new(effect_type: InternalEffectType) -> Self {
        Self {
            effect_type,
            params: BTreeMap::new(),
        }
    }

    /// Validates every explicit parameter against the catalog of this effect type.
    ///
    /// # Errors
    ///
    /// Returns a description for an unknown parameter ID, a mismatched value
    /// kind, a non-finite number, a number outside its range, or an
    /// unregistered discrete label.
    pub fn validate_and_normalize(&mut self) -> Result<(), String> {
        let spec = InternalEffectCatalog::spec(self.effect_type);
        for (parameter_id, value) in &self.params {
            let parameter = spec.parameter(parameter_id).ok_or_else(|| {
                format!(
                    "effect '{}' has no parameter '{parameter_id}'",
                    spec.display_name
                )
            })?;
            parameter.validate_value(value)?;
        }
        Ok(())
    }

    /// Returns the execution projection values in catalog index order: physical
    /// numbers, `0.0`/`1.0` for booleans, and label indices for discrete choices.
    pub fn projection_values(&self) -> Vec<f64> {
        InternalEffectCatalog::spec(self.effect_type)
            .parameters
            .iter()
            .map(|parameter| {
                parameter
                    .projection_value(self.params.get(&parameter.id).unwrap_or(&parameter.default))
            })
            .collect()
    }
}

/// The parameter tables of every native effect.
pub struct InternalEffectCatalog {
    eq: InternalEffectSpec,
    compressor_clean: InternalEffectSpec,
    utility: InternalEffectSpec,
}

static CATALOG: LazyLock<InternalEffectCatalog> = LazyLock::new(InternalEffectCatalog::build);

impl InternalEffectCatalog {
    /// Returns the parameter contract of one native effect.
    pub fn spec(effect_type: InternalEffectType) -> &'static InternalEffectSpec {
        let catalog = Self::catalog();
        match effect_type {
            InternalEffectType::Eq => &catalog.eq,
            InternalEffectType::Compressor(CompressorMode::Clean) => &catalog.compressor_clean,
            InternalEffectType::Utility => &catalog.utility,
        }
    }

    /// Returns every registered effect type with its parameter contract.
    #[cfg(test)]
    pub(crate) fn specs() -> [&'static InternalEffectSpec; 3] {
        let catalog = Self::catalog();
        [&catalog.eq, &catalog.compressor_clean, &catalog.utility]
    }

    /// Whether one effect type accepts an auxiliary sidechain input.
    pub fn supports_sidechain(effect_type: InternalEffectType) -> bool {
        Self::spec(effect_type).supports_sidechain
    }

    /// Returns the default display name of one effect type.
    pub fn display_name(effect_type: InternalEffectType) -> &'static str {
        Self::spec(effect_type).display_name
    }

    fn catalog() -> &'static Self {
        &CATALOG
    }

    fn build() -> Self {
        Self {
            eq: InternalEffectSpec {
                effect_type: InternalEffectType::Eq,
                display_name: "EQ",
                supports_sidechain: false,
                parameters: eq_parameters(),
            },
            compressor_clean: InternalEffectSpec {
                effect_type: InternalEffectType::Compressor(CompressorMode::Clean),
                display_name: "Compressor",
                supports_sidechain: true,
                parameters: compressor_clean_parameters(),
            },
            utility: InternalEffectSpec {
                effect_type: InternalEffectType::Utility,
                display_name: "Utility",
                supports_sidechain: false,
                parameters: utility_parameters(),
            },
        }
    }
}

fn number(
    id: &str,
    name: &str,
    unit: ParameterUnit,
    (minimum, maximum): (f64, f64),
    default: f64,
    curve: ParameterCurve,
) -> InternalParameterSpec {
    InternalParameterSpec {
        id: id.to_owned(),
        name: name.to_owned(),
        unit,
        minimum,
        maximum,
        default: InternalParamValue::Number(default),
        curve,
        choices: &[],
        automatable: true,
    }
}

fn boolean(id: &str, name: &str, default: bool, automatable: bool) -> InternalParameterSpec {
    InternalParameterSpec {
        id: id.to_owned(),
        name: name.to_owned(),
        unit: ParameterUnit::Bool,
        minimum: 0.0,
        maximum: 1.0,
        default: InternalParamValue::Bool(default),
        curve: ParameterCurve::Discrete,
        choices: &[],
        automatable,
    }
}

fn choice(
    id: &str,
    name: &str,
    choices: &'static [&'static str],
    default: &str,
    automatable: bool,
) -> InternalParameterSpec {
    InternalParameterSpec {
        id: id.to_owned(),
        name: name.to_owned(),
        unit: ParameterUnit::Discrete,
        minimum: 0.0,
        maximum: (choices.len() - 1) as f64,
        default: InternalParamValue::Choice(default.to_owned()),
        curve: ParameterCurve::Discrete,
        choices,
        automatable,
    }
}

const BAND_TYPES: &[&str] = &["bell", "low_shelf", "high_shelf"];
const SLOPES: &[&str] = &["12", "24"];

fn eq_parameters() -> Vec<InternalParameterSpec> {
    let mut parameters = vec![
        boolean("hpf_enabled", "HPF Enabled", false, false),
        number(
            "hpf_hz",
            "HPF Frequency",
            ParameterUnit::Hz,
            (20.0, 1_000.0),
            80.0,
            ParameterCurve::Log2,
        ),
        choice("hpf_slope", "HPF Slope", SLOPES, "24", false),
        boolean("lpf_enabled", "LPF Enabled", false, false),
        number(
            "lpf_hz",
            "LPF Frequency",
            ParameterUnit::Hz,
            (1_000.0, 20_000.0),
            18_000.0,
            ParameterCurve::Log2,
        ),
        choice("lpf_slope", "LPF Slope", SLOPES, "24", false),
    ];
    let bands = [
        ("low_shelf", 100.0, 0.71),
        ("bell", 300.0, 1.0),
        ("bell", 1_000.0, 1.0),
        ("bell", 3_500.0, 1.0),
        ("high_shelf", 10_000.0, 0.71),
    ];
    for (index, (band_type, hz, q)) in bands.into_iter().enumerate() {
        let band = index + 1;
        let label = |part: &str| format!("Band {band} {part}");
        parameters.extend([
            boolean(
                &format!("band{band}_enabled"),
                &label("Enabled"),
                true,
                true,
            ),
            choice(
                &format!("band{band}_type"),
                &label("Type"),
                BAND_TYPES,
                band_type,
                false,
            ),
            number(
                &format!("band{band}_hz"),
                &label("Frequency"),
                ParameterUnit::Hz,
                (20.0, 20_000.0),
                hz,
                ParameterCurve::Log2,
            ),
            number(
                &format!("band{band}_gain_db"),
                &label("Gain"),
                ParameterUnit::Db,
                (-24.0, 24.0),
                0.0,
                ParameterCurve::Linear,
            ),
            number(
                &format!("band{band}_q"),
                &label("Q"),
                ParameterUnit::Q,
                (0.2, 16.0),
                q,
                ParameterCurve::Log2,
            ),
        ]);
    }
    parameters.push(number(
        "output_db",
        "Output",
        ParameterUnit::Db,
        (-24.0, 24.0),
        0.0,
        ParameterCurve::Linear,
    ));
    parameters
}

fn compressor_clean_parameters() -> Vec<InternalParameterSpec> {
    vec![
        choice("detector", "Detector", &["peak", "rms"], "peak", false),
        number(
            "threshold_db",
            "Threshold",
            ParameterUnit::Db,
            (-60.0, 0.0),
            -18.0,
            ParameterCurve::Linear,
        ),
        number(
            "ratio",
            "Ratio",
            ParameterUnit::Ratio,
            (1.0, 20.0),
            2.0,
            ParameterCurve::Log2,
        ),
        number(
            "attack_ms",
            "Attack",
            ParameterUnit::Ms,
            (0.1, 200.0),
            10.0,
            ParameterCurve::Log2,
        ),
        number(
            "release_ms",
            "Release",
            ParameterUnit::Ms,
            (5.0, 2_000.0),
            100.0,
            ParameterCurve::Log2,
        ),
        number(
            "knee_db",
            "Knee",
            ParameterUnit::Db,
            (0.0, 24.0),
            6.0,
            ParameterCurve::Linear,
        ),
        number(
            "sc_hpf_hz",
            "Sidechain HPF",
            ParameterUnit::Hz,
            (20.0, 500.0),
            20.0,
            ParameterCurve::Log2,
        ),
        number(
            "makeup_db",
            "Makeup",
            ParameterUnit::Db,
            (-12.0, 24.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            100.0,
            ParameterCurve::Linear,
        ),
        number(
            "output_db",
            "Output",
            ParameterUnit::Db,
            (-24.0, 24.0),
            0.0,
            ParameterCurve::Linear,
        ),
    ]
}

fn utility_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "input_db",
            "Input",
            ParameterUnit::Db,
            (-24.0, 24.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "width",
            "Width",
            ParameterUnit::Percent,
            (0.0, 200.0),
            100.0,
            ParameterCurve::Linear,
        ),
        boolean("mono_bass_enabled", "Mono Bass", false, false),
        number(
            "mono_below_hz",
            "Mono Below",
            ParameterUnit::Hz,
            (20.0, 500.0),
            120.0,
            ParameterCurve::Log2,
        ),
        boolean("invert_left", "Invert Left", false, false),
        boolean("invert_right", "Invert Right", false, false),
        number(
            "output_db",
            "Output",
            ParameterUnit::Db,
            (-24.0, 24.0),
            0.0,
            ParameterCurve::Linear,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parameter_ids(effect_type: InternalEffectType) -> Vec<&'static str> {
        let spec = InternalEffectCatalog::spec(effect_type);
        spec.parameters
            .iter()
            .map(|parameter| parameter.id.as_str())
            .collect()
    }

    #[test]
    fn catalog_tables_keep_their_projection_order() {
        // Arrange
        let band = |number: u8| {
            [
                format!("band{number}_enabled"),
                format!("band{number}_type"),
                format!("band{number}_hz"),
                format!("band{number}_gain_db"),
                format!("band{number}_q"),
            ]
        };
        let mut eq = vec![
            "hpf_enabled".to_owned(),
            "hpf_hz".to_owned(),
            "hpf_slope".to_owned(),
            "lpf_enabled".to_owned(),
            "lpf_hz".to_owned(),
            "lpf_slope".to_owned(),
        ];
        for number in 1..=5 {
            eq.extend(band(number));
        }
        eq.push("output_db".to_owned());

        // Act
        let ids = |effect_type| {
            InternalEffectCatalog::spec(effect_type)
                .parameters
                .iter()
                .map(|parameter| parameter.id.clone())
                .collect::<Vec<_>>()
        };

        // Assert
        assert_eq!(ids(InternalEffectType::Eq), eq);
        assert_eq!(
            ids(InternalEffectType::Compressor(CompressorMode::Clean)),
            [
                "detector",
                "threshold_db",
                "ratio",
                "attack_ms",
                "release_ms",
                "knee_db",
                "sc_hpf_hz",
                "makeup_db",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Utility),
            [
                "input_db",
                "width",
                "mono_bass_enabled",
                "mono_below_hz",
                "invert_left",
                "invert_right",
                "output_db",
            ]
        );
    }

    #[test]
    fn catalog_parameters_declare_consistent_ranges_curves_and_defaults() {
        // Arrange
        let mut effect_types = Vec::new();

        // Act
        for spec in InternalEffectCatalog::specs() {
            effect_types.push(spec.effect_type);
            let mut parameter_ids = std::collections::HashSet::new();
            for parameter in &spec.parameters {
                assert!(
                    parameter_ids.insert(parameter.id.as_str()),
                    "{}: duplicated parameter '{}'",
                    spec.display_name,
                    parameter.id
                );
                assert!(
                    parameter.minimum < parameter.maximum,
                    "{}: '{}' requires a growing range",
                    spec.display_name,
                    parameter.id
                );
                match parameter.unit {
                    ParameterUnit::Bool | ParameterUnit::Discrete => {
                        assert_eq!(
                            parameter.curve,
                            ParameterCurve::Discrete,
                            "{}: '{}' is a discrete value",
                            spec.display_name,
                            parameter.id
                        );
                    }
                    _ => assert!(
                        parameter.minimum > 0.0 || parameter.curve == ParameterCurve::Linear,
                        "{}: '{}' cannot map zero to a log curve",
                        spec.display_name,
                        parameter.id
                    ),
                }
                if parameter.unit == ParameterUnit::Discrete {
                    assert!(
                        parameter.choices.len() >= 2,
                        "{}: '{}' requires at least two labels",
                        spec.display_name,
                        parameter.id
                    );
                }
                assert!(
                    parameter.validate_value(&parameter.default).is_ok(),
                    "{}: '{}' has an invalid default",
                    spec.display_name,
                    parameter.id
                );
            }
        }

        // Assert
        assert_eq!(
            effect_types,
            [
                InternalEffectType::Eq,
                InternalEffectType::Compressor(CompressorMode::Clean),
                InternalEffectType::Utility,
            ]
        );
        assert_eq!(parameter_ids(InternalEffectType::Eq).len(), 32);
        assert_eq!(
            parameter_ids(InternalEffectType::Compressor(CompressorMode::Clean)).len(),
            10
        );
        assert_eq!(parameter_ids(InternalEffectType::Utility).len(), 7);
        assert!(InternalEffectCatalog::supports_sidechain(
            InternalEffectType::Compressor(CompressorMode::Clean)
        ));
        assert!(!InternalEffectCatalog::supports_sidechain(
            InternalEffectType::Eq
        ));
        assert!(!InternalEffectCatalog::supports_sidechain(
            InternalEffectType::Utility
        ));
        assert_eq!(
            InternalEffectCatalog::display_name(InternalEffectType::Eq),
            "EQ"
        );
    }

    #[test]
    fn normalized_values_round_trip_every_default() {
        // Arrange / Act / Assert
        for spec in InternalEffectCatalog::specs() {
            for parameter in &spec.parameters {
                let normalized = parameter.to_normalized(&parameter.default).unwrap();
                let restored = parameter.from_normalized(normalized);
                match (&parameter.default, &restored) {
                    (InternalParamValue::Number(expected), InternalParamValue::Number(actual)) => {
                        let tolerance = expected.abs().max(1.0) * 1e-9;
                        assert!(
                            (expected - actual).abs() <= tolerance,
                            "{}: '{}' restored {actual} instead of {expected}",
                            spec.display_name,
                            parameter.id
                        );
                    }
                    (expected, actual) => assert_eq!(
                        expected, actual,
                        "{}: '{}' did not round trip",
                        spec.display_name, parameter.id
                    ),
                }
                assert!((0.0..=1.0).contains(&normalized));
            }
        }
    }

    #[test]
    fn physical_values_map_onto_the_declared_endpoints() {
        // Arrange
        let eq = InternalEffectCatalog::spec(InternalEffectType::Eq);
        let hpf = eq.parameter("hpf_hz").unwrap();
        let band_type = eq.parameter("band1_type").unwrap();
        let enabled = eq.parameter("hpf_enabled").unwrap();

        // Act / Assert
        assert_eq!(
            hpf.to_normalized(&InternalParamValue::Number(20.0)),
            Some(0.0)
        );
        assert_eq!(
            hpf.to_normalized(&InternalParamValue::Number(1_000.0)),
            Some(1.0)
        );
        assert_eq!(
            band_type.to_normalized(&InternalParamValue::Choice("bell".into())),
            Some(0.0)
        );
        assert_eq!(
            band_type.to_normalized(&InternalParamValue::Choice("high_shelf".into())),
            Some(1.0)
        );
        assert_eq!(
            enabled.to_normalized(&InternalParamValue::Bool(true)),
            Some(1.0)
        );
        assert_eq!(hpf.from_normalized(0.0), InternalParamValue::Number(20.0));
        assert_eq!(
            hpf.from_normalized(4.0),
            InternalParamValue::Number(1_000.0)
        );
    }

    #[test]
    fn effects_reject_values_outside_their_catalog() {
        // Arrange
        let mut effect = InternalEffect::new(InternalEffectType::Utility);
        effect
            .params
            .insert("width".into(), InternalParamValue::Number(120.0));
        effect
            .params
            .insert("mono_bass_enabled".into(), InternalParamValue::Bool(true));

        // Act / Assert
        assert!(effect.validate_and_normalize().is_ok());
        for (parameter_id, value) in [
            ("unknown", InternalParamValue::Number(0.0)),
            ("width", InternalParamValue::Number(f64::NAN)),
            ("width", InternalParamValue::Number(201.0)),
            ("width", InternalParamValue::Bool(true)),
            ("mono_bass_enabled", InternalParamValue::Number(1.0)),
            ("mono_below_hz", InternalParamValue::Choice("wide".into())),
        ] {
            let mut candidate = effect.clone();
            candidate.params.insert(parameter_id.into(), value);
            assert!(
                candidate.validate_and_normalize().is_err(),
                "{parameter_id} was accepted"
            );
        }
    }

    #[test]
    fn projection_values_follow_the_catalog_and_report_explicit_parameters() {
        // Arrange
        let mut effect = InternalEffect::new(InternalEffectType::Eq);
        effect
            .params
            .insert("hpf_enabled".into(), InternalParamValue::Bool(true));
        effect.params.insert(
            "band1_type".into(),
            InternalParamValue::Choice("high_shelf".into()),
        );

        // Act
        let values = effect.projection_values();

        // Assert
        assert_eq!(values.len(), 32);
        assert_eq!(values[0], 1.0);
        assert_eq!(values[1], 80.0);
        assert_eq!(values[7], 2.0);
        assert_eq!(values[31], 0.0);
    }

    #[test]
    fn effects_share_a_kind_only_within_their_catalog_family() {
        let eq = InternalEffectType::Eq;
        let comp = InternalEffectType::Compressor(CompressorMode::Clean);
        let util = InternalEffectType::Utility;

        assert!(eq.same_kind(eq));
        assert!(comp.same_kind(comp));
        assert!(util.same_kind(util));
        assert!(!eq.same_kind(util));
        assert!(!eq.same_kind(comp));
        assert!(!util.same_kind(comp));
    }
}

#[cfg(test)]
mod generated {
    use super::*;
    use std::path::PathBuf;

    const PREAMBLE: &str = r#"// Generated from the riffra-core internal effect catalog.
#pragma once

#include <array>
#include <cstddef>
#include <span>
#include <string_view>

namespace riffra::effects {

// The tables below wrap at their own width so that regenerating them never
// depends on the formatter version.
// clang-format off

/// Family of one internal effect.
enum class InternalEffectKind { eq, compressor, utility };

/// Detection and gain law of the compressor.
enum class CompressorMode { clean };

/// Catalog identity of one internal effect. A mode selects a catalog whose
/// parameters differ from its siblings.
struct InternalEffectType final {
    InternalEffectKind kind = InternalEffectKind::eq;
    CompressorMode mode = CompressorMode::clean;
    bool operator==(const InternalEffectType&) const = default;
};

/// Physical unit of one parameter.
enum class ParameterUnit { hz, db, ms, percent, ratio, q, discrete, boolean };

/// Mapping between a physical value and the 0..=1 automation value.
enum class ParameterCurve { linear, log2, discrete };

/// Contract of one catalog parameter. `defaultValue` is the execution projection
/// value: physical for numbers, 0 or 1 for booleans, and the label index for
/// discrete parameters. Labels are the display contract of riffra-core and are
/// not carried into the engine.
struct InternalParameterSpec final {
    std::string_view id;
    std::string_view name;
    ParameterUnit unit = ParameterUnit::discrete;
    double minimum = 0.0;
    double maximum = 0.0;
    double defaultValue = 0.0;
    ParameterCurve curve = ParameterCurve::linear;
    std::size_t choiceCount = 0;
    bool automatable = false;
};

"#;

    const CATALOG: &str = r#"/// One internal effect with its parameter table in projection index order.
struct InternalEffectSpec final {
    InternalEffectType type;
    std::string_view displayName;
    bool supportsSidechain = false;
    std::span<const InternalParameterSpec> parameters;
};

"#;

    const LOOKUP: &str = r#"
/// Returns the catalog entry of one effect identity, or `nullptr` when the
/// identity is not registered.
inline const InternalEffectSpec* findInternalEffectSpec(const InternalEffectType& type) noexcept {
    for (const auto& spec : internalEffectCatalog)
        if (spec.type == type) return &spec;
    return nullptr;
}

// clang-format on

}  // namespace riffra::effects
"#;

    fn header_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../native/audio-engine/src/effects/InternalEffectCatalog.h")
    }

    fn kind(effect_type: InternalEffectType) -> &'static str {
        match effect_type {
            InternalEffectType::Eq => "InternalEffectKind::eq",
            InternalEffectType::Compressor(CompressorMode::Clean) => {
                "InternalEffectKind::compressor"
            }
            InternalEffectType::Utility => "InternalEffectKind::utility",
        }
    }

    fn unit(unit: ParameterUnit) -> &'static str {
        match unit {
            ParameterUnit::Hz => "ParameterUnit::hz",
            ParameterUnit::Db => "ParameterUnit::db",
            ParameterUnit::Ms => "ParameterUnit::ms",
            ParameterUnit::Percent => "ParameterUnit::percent",
            ParameterUnit::Ratio => "ParameterUnit::ratio",
            ParameterUnit::Q => "ParameterUnit::q",
            ParameterUnit::Discrete => "ParameterUnit::discrete",
            ParameterUnit::Bool => "ParameterUnit::boolean",
        }
    }

    fn curve(curve: ParameterCurve) -> &'static str {
        match curve {
            ParameterCurve::Linear => "ParameterCurve::linear",
            ParameterCurve::Log2 => "ParameterCurve::log2",
            ParameterCurve::Discrete => "ParameterCurve::discrete",
        }
    }

    fn default_value(parameter: &InternalParameterSpec) -> f64 {
        match &parameter.default {
            InternalParamValue::Number(number) => *number,
            InternalParamValue::Bool(value) => f64::from(u8::from(*value)),
            InternalParamValue::Choice(label) => parameter.choice_index(label).unwrap() as f64,
        }
    }

    fn array_name(effect_type: InternalEffectType) -> &'static str {
        match effect_type {
            InternalEffectType::Eq => "eqParameters",
            InternalEffectType::Compressor(_) => "compressorCleanParameters",
            InternalEffectType::Utility => "utilityParameters",
        }
    }

    /// Renders the native catalog header from the Rust catalog.
    pub(super) fn header() -> String {
        let specs = InternalEffectCatalog::specs();
        let mut header = String::from(PREAMBLE);
        for spec in specs {
            header.push_str(&format!(
                "/// {} parameters in projection index order.\ninline constexpr std::array<InternalParameterSpec, {}> {} {{{{\n",
                spec.display_name,
                spec.parameters.len(),
                array_name(spec.effect_type)
            ));
            for parameter in &spec.parameters {
                header.push_str(&format!(
                    "    {{\"{}\", \"{}\", {}, {:?}, {:?}, {:?}, {}, {}, {}}},\n",
                    parameter.id,
                    parameter.name,
                    unit(parameter.unit),
                    parameter.minimum,
                    parameter.maximum,
                    default_value(parameter),
                    curve(parameter.curve),
                    parameter.choices.len(),
                    parameter.automatable
                ));
            }
            header.push_str("}};\n\n");
        }
        header.push_str(CATALOG);
        header.push_str(&format!(
            "inline constexpr std::array<InternalEffectSpec, {}> internalEffectCatalog{{{{\n",
            specs.len()
        ));
        for spec in specs {
            header.push_str(&format!(
                "    {{{{{}, CompressorMode::clean}}, \"{}\", {}, {}}},\n",
                kind(spec.effect_type),
                spec.display_name,
                spec.supports_sidechain,
                array_name(spec.effect_type)
            ));
        }
        header.push_str("}};\n");
        header.push_str(LOOKUP);
        header
    }

    /// Rewrites the header instead of failing when
    /// `RIFFRA_UPDATE_INTERNAL_EFFECT_CATALOG=1` is set.
    #[test]
    fn native_catalog_header_is_current() {
        // Arrange
        let path = header_path();
        let expected = header();

        // Act
        if std::env::var("RIFFRA_UPDATE_INTERNAL_EFFECT_CATALOG").as_deref() == Ok("1") {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} is unreadable: {error}", path.display()));

        // Assert
        assert_eq!(actual, expected, "{} is stale", path.display());
    }
}
