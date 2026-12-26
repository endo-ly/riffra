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
    Gate,
    Limiter,
    Utility,
    TransientShaper,
    Filter,
    Delay,
    Phaser,
    Flanger,
    Tremolo,
    Clipper,
    Saturator(SaturatorMode),
    Bitcrusher,
    Reverb(ReverbMode),
    Chorus,
}

/// Detection and gain law of the native compressor.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CompressorMode {
    Clean,
    Character,
}

/// Saturation law of the native saturator.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SaturatorMode {
    Tape,
    Drive,
    Wavefold,
}

/// Room law of the native reverb.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReverbMode {
    Plate,
    Room,
    Ambient,
}

/// Failure of a textual native effect identity.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InternalEffectTypeParseError {
    /// The kind is not registered in the catalog.
    #[error(
        "unknown native effect type '{kind}' (expected one of {})",
        InternalEffectCatalog::kind_names()
    )]
    UnknownKind { kind: String },
    /// A mode was named for a kind whose catalog has no modes.
    #[error("native effect '{kind}' has no modes")]
    UnsupportedMode { kind: String },
    /// The mode is not registered for its kind.
    #[error("unknown {kind} mode '{mode}'")]
    UnknownMode { kind: String, mode: String },
}

impl InternalEffectType {
    /// Resolves the catalog identity named by a kind and an optional mode.
    ///
    /// An omitted mode selects the first catalog entry of the kind, which is its
    /// default mode.
    ///
    /// # Errors
    ///
    /// Returns [`InternalEffectTypeParseError::UnknownKind`] for a kind that is
    /// not in the catalog, [`InternalEffectTypeParseError::UnsupportedMode`] for
    /// a mode given to a kind without modes, and
    /// [`InternalEffectTypeParseError::UnknownMode`] for an unregistered mode.
    pub fn from_kind_and_mode(
        kind: &str,
        mode: Option<&str>,
    ) -> Result<Self, InternalEffectTypeParseError> {
        let mut unknown_mode = None;
        for spec in &InternalEffectCatalog::catalog().specs {
            let effect_type = spec.effect_type;
            if effect_type.kind_name() != kind {
                continue;
            }
            match (effect_type.mode_name(), mode) {
                (None, Some(_)) => {
                    return Err(InternalEffectTypeParseError::UnsupportedMode {
                        kind: kind.to_owned(),
                    });
                }
                (None, None) => return Ok(effect_type),
                (Some(_), None) => return Ok(effect_type),
                (Some(catalog_mode), Some(requested)) => {
                    if catalog_mode == requested {
                        return Ok(effect_type);
                    }
                    unknown_mode = Some(requested.to_owned());
                }
            }
        }
        match unknown_mode {
            Some(mode) => Err(InternalEffectTypeParseError::UnknownMode {
                kind: kind.to_owned(),
                mode,
            }),
            None => Err(InternalEffectTypeParseError::UnknownKind {
                kind: kind.to_owned(),
            }),
        }
    }

    /// Stable `snake_case` name of the catalog family.
    pub fn kind_name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Compressor(_) => "compressor",
            Self::Gate => "gate",
            Self::Limiter => "limiter",
            Self::Utility => "utility",
            Self::TransientShaper => "transient_shaper",
            Self::Filter => "filter",
            Self::Delay => "delay",
            Self::Phaser => "phaser",
            Self::Flanger => "flanger",
            Self::Tremolo => "tremolo",
            Self::Clipper => "clipper",
            Self::Saturator(_) => "saturator",
            Self::Bitcrusher => "bitcrusher",
            Self::Reverb(_) => "reverb",
            Self::Chorus => "chorus",
        }
    }

    /// Stable `snake_case` name of the mode, or `None` for a kind without modes.
    pub fn mode_name(self) -> Option<&'static str> {
        match self {
            Self::Compressor(CompressorMode::Clean) => Some("clean"),
            Self::Compressor(CompressorMode::Character) => Some("character"),
            Self::Saturator(SaturatorMode::Tape) => Some("tape"),
            Self::Saturator(SaturatorMode::Drive) => Some("drive"),
            Self::Saturator(SaturatorMode::Wavefold) => Some("wavefold"),
            Self::Reverb(ReverbMode::Plate) => Some("plate"),
            Self::Reverb(ReverbMode::Room) => Some("room"),
            Self::Reverb(ReverbMode::Ambient) => Some("ambient"),
            Self::Eq
            | Self::Gate
            | Self::Limiter
            | Self::Utility
            | Self::TransientShaper
            | Self::Filter
            | Self::Delay
            | Self::Phaser
            | Self::Flanger
            | Self::Tremolo
            | Self::Clipper
            | Self::Bitcrusher
            | Self::Chorus => None,
        }
    }

    /// Stable textual identity used in change labels and engine diagnostics.
    pub fn identifier(self) -> &'static str {
        match self {
            Self::Compressor(CompressorMode::Clean) => "compressor:clean",
            Self::Compressor(CompressorMode::Character) => "compressor:character",
            Self::Saturator(SaturatorMode::Tape) => "saturator:tape",
            Self::Saturator(SaturatorMode::Drive) => "saturator:drive",
            Self::Saturator(SaturatorMode::Wavefold) => "saturator:wavefold",
            Self::Reverb(ReverbMode::Plate) => "reverb:plate",
            Self::Reverb(ReverbMode::Room) => "reverb:room",
            Self::Reverb(ReverbMode::Ambient) => "reverb:ambient",
            Self::Eq
            | Self::Gate
            | Self::Limiter
            | Self::Utility
            | Self::TransientShaper
            | Self::Filter
            | Self::Delay
            | Self::Phaser
            | Self::Flanger
            | Self::Tremolo
            | Self::Clipper
            | Self::Bitcrusher
            | Self::Chorus => self.kind_name(),
        }
    }

    /// Whether two effect types share one parameter family.
    pub fn same_kind(self, other: Self) -> bool {
        self.kind_name() == other.kind_name()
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
    Degrees,
    Bits,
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
    /// Whether the engine publishes a gain reduction meter for the effect.
    pub reports_gain_reduction: bool,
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

    /// Describes a parameter ID the effect does not have, with the IDs it has.
    pub fn unknown_parameter(&self, parameter_id: &str) -> String {
        let ids = self
            .parameters
            .iter()
            .map(|parameter| parameter.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "effect '{}' has no parameter '{parameter_id}'; expected one of {ids}",
            self.display_name
        )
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
    /// Physical value of every label, in label order. Empty when the choices
    /// carry no numeric meaning, so the engine never hand-codes a table that
    /// the catalog already owns.
    pub choice_values: &'static [f64],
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
            let parameter = spec
                .parameter(parameter_id)
                .ok_or_else(|| spec.unknown_parameter(parameter_id))?;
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
    specs: [InternalEffectSpec; 21],
}

static CATALOG: LazyLock<InternalEffectCatalog> = LazyLock::new(InternalEffectCatalog::build);

impl InternalEffectCatalog {
    /// Returns the parameter contract of one native effect.
    pub fn spec(effect_type: InternalEffectType) -> &'static InternalEffectSpec {
        Self::catalog()
            .specs
            .iter()
            .find(|spec| spec.effect_type == effect_type)
            .expect("every catalog identity is registered")
    }

    /// Whether one effect type accepts an auxiliary sidechain input.
    pub fn supports_sidechain(effect_type: InternalEffectType) -> bool {
        Self::spec(effect_type).supports_sidechain
    }

    /// Returns the default display name of one effect type.
    pub fn display_name(effect_type: InternalEffectType) -> &'static str {
        Self::spec(effect_type).display_name
    }

    /// Comma separated list of the registered family names, for parse
    /// diagnostics.
    fn kind_names() -> String {
        let mut names = Vec::new();
        for spec in &Self::catalog().specs {
            let name = spec.effect_type.kind_name();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.join(", ")
    }

    /// Returns the parameter contract of every native effect.
    pub fn specs() -> &'static [InternalEffectSpec] {
        &Self::catalog().specs
    }

    fn catalog() -> &'static Self {
        &CATALOG
    }

    fn build() -> Self {
        Self {
            specs: [
                InternalEffectSpec {
                    effect_type: InternalEffectType::Eq,
                    display_name: "EQ",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: eq_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Compressor(CompressorMode::Clean),
                    display_name: "Compressor",
                    supports_sidechain: true,
                    reports_gain_reduction: true,
                    parameters: compressor_clean_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Compressor(CompressorMode::Character),
                    display_name: "Compressor",
                    supports_sidechain: false,
                    reports_gain_reduction: true,
                    parameters: compressor_character_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Gate,
                    display_name: "Gate",
                    supports_sidechain: true,
                    reports_gain_reduction: true,
                    parameters: gate_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Limiter,
                    display_name: "Limiter",
                    supports_sidechain: false,
                    reports_gain_reduction: true,
                    parameters: limiter_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Utility,
                    display_name: "Utility",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: utility_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::TransientShaper,
                    display_name: "Transient Shaper",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: transient_shaper_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Filter,
                    display_name: "Filter",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: filter_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Delay,
                    display_name: "Delay",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: delay_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Phaser,
                    display_name: "Phaser",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: phaser_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Flanger,
                    display_name: "Flanger",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: flanger_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Tremolo,
                    display_name: "Tremolo",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: tremolo_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Clipper,
                    display_name: "Clipper",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: clipper_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Saturator(SaturatorMode::Tape),
                    display_name: "Saturator",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: saturator_tape_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Saturator(SaturatorMode::Drive),
                    display_name: "Saturator",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: saturator_drive_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Saturator(SaturatorMode::Wavefold),
                    display_name: "Saturator",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: saturator_wavefold_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Bitcrusher,
                    display_name: "Bitcrusher",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: bitcrusher_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Reverb(ReverbMode::Plate),
                    display_name: "Reverb",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: reverb_plate_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Reverb(ReverbMode::Room),
                    display_name: "Reverb",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: reverb_room_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Reverb(ReverbMode::Ambient),
                    display_name: "Reverb",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: reverb_ambient_parameters(),
                },
                InternalEffectSpec {
                    effect_type: InternalEffectType::Chorus,
                    display_name: "Chorus",
                    supports_sidechain: false,
                    reports_gain_reduction: false,
                    parameters: chorus_parameters(),
                },
            ],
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
        choice_values: &[],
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
        choice_values: &[],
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
    choice_with_values(id, name, choices, &[], default, automatable)
}

fn choice_with_values(
    id: &str,
    name: &str,
    choices: &'static [&'static str],
    choice_values: &'static [f64],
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
        choice_values,
        automatable,
    }
}

const BAND_TYPES: &[&str] = &["bell", "low_shelf", "high_shelf"];
const SLOPES: &[&str] = &["12", "24"];
const SLOPE_VALUES: &[f64] = &[12.0, 24.0];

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
        choice_with_values("hpf_slope", "HPF Slope", SLOPES, SLOPE_VALUES, "24", false),
        boolean("lpf_enabled", "LPF Enabled", false, false),
        number(
            "lpf_hz",
            "LPF Frequency",
            ParameterUnit::Hz,
            (1_000.0, 20_000.0),
            18_000.0,
            ParameterCurve::Log2,
        ),
        choice_with_values("lpf_slope", "LPF Slope", SLOPES, SLOPE_VALUES, "24", false),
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

/// Parameters of the filter in front of a level detector.
fn sidechain_filter_parameters() -> [InternalParameterSpec; 3] {
    [
        choice(
            "sc_mode",
            "Sidechain Filter",
            &["high_pass", "band_pass"],
            "high_pass",
            false,
        ),
        number(
            "sc_freq_hz",
            "Sidechain Frequency",
            ParameterUnit::Hz,
            (20.0, 16_000.0),
            20.0,
            ParameterCurve::Log2,
        ),
        number(
            "sc_q",
            "Sidechain Q",
            ParameterUnit::Q,
            (0.2, 16.0),
            std::f64::consts::FRAC_1_SQRT_2,
            ParameterCurve::Log2,
        ),
    ]
}

fn compressor_clean_parameters() -> Vec<InternalParameterSpec> {
    let mut parameters = vec![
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
    ];
    parameters.extend(sidechain_filter_parameters());
    parameters.extend([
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
    ]);
    parameters
}

fn gate_parameters() -> Vec<InternalParameterSpec> {
    let mut parameters = vec![
        number(
            "threshold_db",
            "Threshold",
            ParameterUnit::Db,
            (-80.0, 0.0),
            -40.0,
            ParameterCurve::Linear,
        ),
        number(
            "hysteresis_db",
            "Hysteresis",
            ParameterUnit::Db,
            (0.0, 24.0),
            6.0,
            ParameterCurve::Linear,
        ),
        number(
            "range_db",
            "Range",
            ParameterUnit::Db,
            (0.0, 80.0),
            80.0,
            ParameterCurve::Linear,
        ),
        number(
            "ratio",
            "Ratio",
            ParameterUnit::Ratio,
            (1.0, 20.0),
            10.0,
            ParameterCurve::Log2,
        ),
        number(
            "attack_ms",
            "Attack",
            ParameterUnit::Ms,
            (0.05, 100.0),
            1.0,
            ParameterCurve::Log2,
        ),
        number(
            "hold_ms",
            "Hold",
            ParameterUnit::Ms,
            (0.0, 500.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "release_ms",
            "Release",
            ParameterUnit::Ms,
            (5.0, 4_000.0),
            150.0,
            ParameterCurve::Log2,
        ),
    ];
    parameters.extend(sidechain_filter_parameters());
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

fn limiter_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "boost_db",
            "Boost",
            ParameterUnit::Db,
            (0.0, 24.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "ceiling_db",
            "Ceiling",
            ParameterUnit::Db,
            (-12.0, 0.0),
            -1.0,
            ParameterCurve::Linear,
        ),
        number(
            "release_ms",
            "Release",
            ParameterUnit::Ms,
            (10.0, 1_000.0),
            100.0,
            ParameterCurve::Log2,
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

fn transient_shaper_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "attack",
            "Attack",
            ParameterUnit::Percent,
            (-100.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "sustain",
            "Sustain",
            ParameterUnit::Percent,
            (-100.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "attack_speed_ms",
            "Attack Speed",
            ParameterUnit::Ms,
            (5.0, 50.0),
            15.0,
            ParameterCurve::Log2,
        ),
        number(
            "sustain_release_ms",
            "Sustain Release",
            ParameterUnit::Ms,
            (80.0, 1_000.0),
            350.0,
            ParameterCurve::Log2,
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

fn filter_parameters() -> Vec<InternalParameterSpec> {
    vec![
        choice(
            "filter_type",
            "Type",
            &["low_pass", "band_pass", "high_pass"],
            "low_pass",
            false,
        ),
        choice_with_values("slope", "Slope", SLOPES, SLOPE_VALUES, "24", false),
        number(
            "cutoff_hz",
            "Cutoff",
            ParameterUnit::Hz,
            (20.0, 20_000.0),
            1_000.0,
            ParameterCurve::Log2,
        ),
        number(
            "resonance",
            "Resonance",
            ParameterUnit::Percent,
            (0.0, 100.0),
            15.0,
            ParameterCurve::Linear,
        ),
        number(
            "drive_db",
            "Drive",
            ParameterUnit::Db,
            (0.0, 24.0),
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

const DELAY_NOTE_DIVISIONS: &[&str] = &[
    "1/1", "1/2d", "1/2", "1/2t", "1/4d", "1/4", "1/4t", "1/8d", "1/8", "1/8t", "1/16d", "1/16",
    "1/16t", "1/32",
];
const DELAY_NOTE_DIVISION_BEATS: &[f64] = &[
    4.0,
    3.0,
    2.0,
    4.0 / 3.0,
    1.5,
    1.0,
    2.0 / 3.0,
    0.75,
    0.5,
    1.0 / 3.0,
    0.375,
    0.25,
    1.0 / 6.0,
    0.125,
];

fn delay_parameters() -> Vec<InternalParameterSpec> {
    vec![
        choice(
            "routing",
            "Routing",
            &["stereo", "ping_pong"],
            "stereo",
            false,
        ),
        boolean("sync", "Sync", true, false),
        choice_with_values(
            "note_division",
            "Note Division",
            DELAY_NOTE_DIVISIONS,
            DELAY_NOTE_DIVISION_BEATS,
            "1/8",
            false,
        ),
        number(
            "time_ms",
            "Time",
            ParameterUnit::Ms,
            (1.0, 2_000.0),
            250.0,
            ParameterCurve::Log2,
        ),
        number(
            "stereo_offset_ms",
            "Stereo Offset",
            ParameterUnit::Ms,
            (-50.0, 50.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "feedback",
            "Feedback",
            ParameterUnit::Percent,
            (0.0, 95.0),
            35.0,
            ParameterCurve::Linear,
        ),
        number(
            "hp_hz",
            "Loop HPF",
            ParameterUnit::Hz,
            (20.0, 2_000.0),
            120.0,
            ParameterCurve::Log2,
        ),
        number(
            "lp_hz",
            "Loop LPF",
            ParameterUnit::Hz,
            (500.0, 20_000.0),
            6_000.0,
            ParameterCurve::Log2,
        ),
        number(
            "ducking",
            "Ducking",
            ParameterUnit::Percent,
            (0.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            30.0,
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

const LFO_NOTE_DIVISIONS: &[&str] = &[
    "4/1", "2/1", "1/1", "1/2d", "1/2", "1/2t", "1/4d", "1/4", "1/4t", "1/8d", "1/8", "1/16",
];
const LFO_NOTE_DIVISION_BEATS: &[f64] = &[
    16.0,
    8.0,
    4.0,
    3.0,
    2.0,
    4.0 / 3.0,
    1.5,
    1.0,
    2.0 / 3.0,
    0.75,
    0.5,
    0.25,
];

const PHASER_STAGES: &[&str] = &["2", "4", "6", "8", "12"];
const PHASER_STAGE_COUNTS: &[f64] = &[2.0, 4.0, 6.0, 8.0, 12.0];

fn phaser_parameters() -> Vec<InternalParameterSpec> {
    vec![
        choice_with_values(
            "stages",
            "Stages",
            PHASER_STAGES,
            PHASER_STAGE_COUNTS,
            "6",
            false,
        ),
        boolean("sync", "Sync", false, false),
        number(
            "rate_hz",
            "Rate",
            ParameterUnit::Hz,
            (0.05, 10.0),
            0.4,
            ParameterCurve::Log2,
        ),
        choice_with_values(
            "note_division",
            "Note Division",
            LFO_NOTE_DIVISIONS,
            LFO_NOTE_DIVISION_BEATS,
            "1/1",
            false,
        ),
        number(
            "depth",
            "Depth",
            ParameterUnit::Percent,
            (0.0, 100.0),
            65.0,
            ParameterCurve::Linear,
        ),
        number(
            "center_hz",
            "Center",
            ParameterUnit::Hz,
            (100.0, 6_000.0),
            800.0,
            ParameterCurve::Log2,
        ),
        number(
            "feedback",
            "Feedback",
            ParameterUnit::Percent,
            (-90.0, 90.0),
            35.0,
            ParameterCurve::Linear,
        ),
        number(
            "stereo_phase_deg",
            "Stereo Phase",
            ParameterUnit::Degrees,
            (0.0, 180.0),
            90.0,
            ParameterCurve::Linear,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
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

fn flanger_parameters() -> Vec<InternalParameterSpec> {
    vec![
        boolean("sync", "Sync", false, false),
        number(
            "rate_hz",
            "Rate",
            ParameterUnit::Hz,
            (0.05, 10.0),
            0.3,
            ParameterCurve::Log2,
        ),
        choice_with_values(
            "note_division",
            "Note Division",
            LFO_NOTE_DIVISIONS,
            LFO_NOTE_DIVISION_BEATS,
            "2/1",
            false,
        ),
        number(
            "delay_ms",
            "Delay",
            ParameterUnit::Ms,
            (0.3, 15.0),
            2.5,
            ParameterCurve::Log2,
        ),
        number(
            "depth",
            "Depth",
            ParameterUnit::Percent,
            (0.0, 100.0),
            60.0,
            ParameterCurve::Linear,
        ),
        number(
            "feedback",
            "Feedback",
            ParameterUnit::Percent,
            (-90.0, 90.0),
            40.0,
            ParameterCurve::Linear,
        ),
        number(
            "stereo_phase_deg",
            "Stereo Phase",
            ParameterUnit::Degrees,
            (0.0, 180.0),
            90.0,
            ParameterCurve::Linear,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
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

fn tremolo_parameters() -> Vec<InternalParameterSpec> {
    vec![
        boolean("sync", "Sync", false, false),
        number(
            "rate_hz",
            "Rate",
            ParameterUnit::Hz,
            (0.05, 20.0),
            4.0,
            ParameterCurve::Log2,
        ),
        choice_with_values(
            "note_division",
            "Note Division",
            LFO_NOTE_DIVISIONS,
            LFO_NOTE_DIVISION_BEATS,
            "1/8",
            false,
        ),
        number(
            "depth",
            "Depth",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "stereo_phase_deg",
            "Stereo Phase",
            ParameterUnit::Degrees,
            (0.0, 180.0),
            0.0,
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

const CLIPPER_OUTPUT_MODES: &[&str] = &["normal", "gain_matched", "overshoot"];

const CLIPPER_STAGES: &[&str] = &["1", "2", "3", "4", "5", "6"];

const CLIPPER_STAGE_COUNTS: &[f64] = &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

fn clipper_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "boost_db",
            "Boost",
            ParameterUnit::Db,
            (0.0, 18.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "ceiling_db",
            "Ceiling",
            ParameterUnit::Db,
            (-12.0, 0.0),
            -0.5,
            ParameterCurve::Linear,
        ),
        choice(
            "output_mode",
            "Output Mode",
            CLIPPER_OUTPUT_MODES,
            "normal",
            false,
        ),
        choice_with_values(
            "stages",
            "Stages",
            CLIPPER_STAGES,
            CLIPPER_STAGE_COUNTS,
            "1",
            false,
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

fn saturator_tape_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "drive_db",
            "Drive",
            ParameterUnit::Db,
            (-12.0, 12.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "tilt",
            "Tilt",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "shape",
            "Shape",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "flutter",
            "Flutter",
            ParameterUnit::Percent,
            (0.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "flutter_speed",
            "Flutter Speed",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "bias",
            "Bias",
            ParameterUnit::Percent,
            (-100.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "head_bump",
            "Head Bump",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "head_bump_hz",
            "Head Bump Frequency",
            ParameterUnit::Hz,
            (25.0, 200.0),
            68.75,
            ParameterCurve::Log2,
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

fn saturator_drive_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "drive",
            "Drive",
            ParameterUnit::Percent,
            (0.0, 100.0),
            30.0,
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

const WAVEFOLD_STAGES: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8"];
const WAVEFOLD_STAGE_VALUES: &[f64] = &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];

fn saturator_wavefold_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "drive_db",
            "Drive",
            ParameterUnit::Db,
            (0.0, 20.0),
            0.0,
            ParameterCurve::Linear,
        ),
        choice_with_values(
            "stages",
            "Stages",
            WAVEFOLD_STAGES,
            WAVEFOLD_STAGE_VALUES,
            "0",
            false,
        ),
        number(
            "threshold",
            "Threshold",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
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

fn compressor_character_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "pressure",
            "Pressure",
            ParameterUnit::Percent,
            (0.0, 100.0),
            35.0,
            ParameterCurve::Linear,
        ),
        number(
            "speed",
            "Speed",
            ParameterUnit::Percent,
            (0.0, 100.0),
            25.0,
            ParameterCurve::Linear,
        ),
        number(
            "hold",
            "Hold",
            ParameterUnit::Percent,
            (0.0, 100.0),
            100.0,
            ParameterCurve::Linear,
        ),
        number(
            "punch",
            "Punch",
            ParameterUnit::Percent,
            (-100.0, 100.0),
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

fn bitcrusher_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "rate_hz",
            "Rate",
            ParameterUnit::Hz,
            (50.0, 44100.0),
            44100.0,
            ParameterCurve::Log2,
        ),
        number(
            "bits",
            "Bits",
            ParameterUnit::Bits,
            (1.0, 16.0),
            16.0,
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

fn reverb_plate_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "pre_delay_ms",
            "Pre-Delay",
            ParameterUnit::Ms,
            (0.0, 250.0),
            15.0,
            ParameterCurve::Linear,
        ),
        number(
            "decay",
            "Decay",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "hp_hz",
            "HPF",
            ParameterUnit::Hz,
            (20.0, 2000.0),
            120.0,
            ParameterCurve::Log2,
        ),
        number(
            "lp_hz",
            "LPF",
            ParameterUnit::Hz,
            (500.0, 20000.0),
            8000.0,
            ParameterCurve::Log2,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            25.0,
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

fn reverb_room_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "pre_delay_ms",
            "Pre-Delay",
            ParameterUnit::Ms,
            (0.0, 250.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "decay",
            "Decay",
            ParameterUnit::Percent,
            (0.0, 100.0),
            30.0,
            ParameterCurve::Linear,
        ),
        number(
            "damping",
            "Damping",
            ParameterUnit::Percent,
            (0.0, 100.0),
            40.0,
            ParameterCurve::Linear,
        ),
        InternalParameterSpec {
            automatable: false,
            ..number(
                "distance",
                "Distance",
                ParameterUnit::Percent,
                (0.0, 100.0),
                40.0,
                ParameterCurve::Linear,
            )
        },
        number(
            "early_level",
            "Early Level",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "hp_hz",
            "HPF",
            ParameterUnit::Hz,
            (20.0, 2000.0),
            100.0,
            ParameterCurve::Log2,
        ),
        number(
            "lp_hz",
            "LPF",
            ParameterUnit::Hz,
            (500.0, 20000.0),
            12000.0,
            ParameterCurve::Log2,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            20.0,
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

fn reverb_ambient_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "pre_delay_ms",
            "Pre-Delay",
            ParameterUnit::Ms,
            (0.0, 250.0),
            20.0,
            ParameterCurve::Linear,
        ),
        number(
            "decay",
            "Decay",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        boolean("freeze", "Freeze", false, true),
        number(
            "brightness",
            "Brightness",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "detune",
            "Detune",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
            ParameterCurve::Linear,
        ),
        number(
            "lofi",
            "Lo-Fi",
            ParameterUnit::Percent,
            (0.0, 100.0),
            0.0,
            ParameterCurve::Linear,
        ),
        number(
            "size",
            "Size",
            ParameterUnit::Percent,
            (0.0, 100.0),
            80.0,
            ParameterCurve::Linear,
        ),
        number(
            "hp_hz",
            "HPF",
            ParameterUnit::Hz,
            (20.0, 2000.0),
            120.0,
            ParameterCurve::Log2,
        ),
        number(
            "lp_hz",
            "LPF",
            ParameterUnit::Hz,
            (500.0, 20000.0),
            8000.0,
            ParameterCurve::Log2,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            30.0,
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

fn chorus_parameters() -> Vec<InternalParameterSpec> {
    vec![
        number(
            "rate_hz",
            "Rate",
            ParameterUnit::Hz,
            (0.05, 5.0),
            0.4,
            ParameterCurve::Log2,
        ),
        number(
            "depth_ms",
            "Depth",
            ParameterUnit::Ms,
            (0.5, 15.0),
            3.5,
            ParameterCurve::Log2,
        ),
        number(
            "mix",
            "Mix",
            ParameterUnit::Percent,
            (0.0, 100.0),
            50.0,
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
                "sc_mode",
                "sc_freq_hz",
                "sc_q",
                "makeup_db",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Gate),
            [
                "threshold_db",
                "hysteresis_db",
                "range_db",
                "ratio",
                "attack_ms",
                "hold_ms",
                "release_ms",
                "sc_mode",
                "sc_freq_hz",
                "sc_q",
                "output_db"
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Limiter),
            ["boost_db", "ceiling_db", "release_ms"]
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
        assert_eq!(
            ids(InternalEffectType::TransientShaper),
            [
                "attack",
                "sustain",
                "attack_speed_ms",
                "sustain_release_ms",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Filter),
            [
                "filter_type",
                "slope",
                "cutoff_hz",
                "resonance",
                "drive_db",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Delay),
            [
                "routing",
                "sync",
                "note_division",
                "time_ms",
                "stereo_offset_ms",
                "feedback",
                "hp_hz",
                "lp_hz",
                "ducking",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Phaser),
            [
                "stages",
                "sync",
                "rate_hz",
                "note_division",
                "depth",
                "center_hz",
                "feedback",
                "stereo_phase_deg",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Flanger),
            [
                "sync",
                "rate_hz",
                "note_division",
                "delay_ms",
                "depth",
                "feedback",
                "stereo_phase_deg",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Compressor(CompressorMode::Character)),
            ["pressure", "speed", "hold", "punch", "mix", "output_db"]
        );
        assert_eq!(
            ids(InternalEffectType::Tremolo),
            [
                "sync",
                "rate_hz",
                "note_division",
                "depth",
                "stereo_phase_deg",
                "output_db"
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Clipper),
            [
                "boost_db",
                "ceiling_db",
                "output_mode",
                "stages",
                "mix",
                "output_db"
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Saturator(SaturatorMode::Tape)),
            [
                "drive_db",
                "tilt",
                "shape",
                "flutter",
                "flutter_speed",
                "bias",
                "head_bump",
                "head_bump_hz",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Saturator(SaturatorMode::Drive)),
            ["drive", "mix", "output_db"]
        );
        assert_eq!(
            ids(InternalEffectType::Saturator(SaturatorMode::Wavefold)),
            ["drive_db", "stages", "threshold", "mix", "output_db"]
        );
        assert_eq!(
            ids(InternalEffectType::Bitcrusher),
            ["rate_hz", "bits", "mix", "output_db"]
        );
        assert_eq!(
            ids(InternalEffectType::Reverb(ReverbMode::Plate)),
            [
                "pre_delay_ms",
                "decay",
                "hp_hz",
                "lp_hz",
                "mix",
                "output_db"
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Reverb(ReverbMode::Room)),
            [
                "pre_delay_ms",
                "decay",
                "damping",
                "distance",
                "early_level",
                "hp_hz",
                "lp_hz",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Reverb(ReverbMode::Ambient)),
            [
                "pre_delay_ms",
                "decay",
                "freeze",
                "brightness",
                "detune",
                "lofi",
                "size",
                "hp_hz",
                "lp_hz",
                "mix",
                "output_db",
            ]
        );
        assert_eq!(
            ids(InternalEffectType::Chorus),
            ["rate_hz", "depth_ms", "mix", "output_db"]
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
                    assert!(
                        parameter.choice_values.is_empty()
                            || parameter.choice_values.len() == parameter.choices.len(),
                        "{}: '{}' declares a value for only some labels",
                        spec.display_name,
                        parameter.id
                    );
                } else {
                    assert!(
                        parameter.choice_values.is_empty(),
                        "{}: '{}' is not discrete",
                        spec.display_name,
                        parameter.id
                    );
                }
                assert!(
                    parameter
                        .choice_values
                        .iter()
                        .all(|value| value.is_finite()),
                    "{}: '{}' has a non-finite choice value",
                    spec.display_name,
                    parameter.id
                );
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
                InternalEffectType::Compressor(CompressorMode::Character),
                InternalEffectType::Gate,
                InternalEffectType::Limiter,
                InternalEffectType::Utility,
                InternalEffectType::TransientShaper,
                InternalEffectType::Filter,
                InternalEffectType::Delay,
                InternalEffectType::Phaser,
                InternalEffectType::Flanger,
                InternalEffectType::Tremolo,
                InternalEffectType::Clipper,
                InternalEffectType::Saturator(SaturatorMode::Tape),
                InternalEffectType::Saturator(SaturatorMode::Drive),
                InternalEffectType::Saturator(SaturatorMode::Wavefold),
                InternalEffectType::Bitcrusher,
                InternalEffectType::Reverb(ReverbMode::Plate),
                InternalEffectType::Reverb(ReverbMode::Room),
                InternalEffectType::Reverb(ReverbMode::Ambient),
                InternalEffectType::Chorus,
            ]
        );
        assert_eq!(parameter_ids(InternalEffectType::Eq).len(), 32);
        assert_eq!(
            parameter_ids(InternalEffectType::Compressor(CompressorMode::Clean)).len(),
            12
        );
        assert_eq!(parameter_ids(InternalEffectType::Utility).len(), 7);
        assert_eq!(parameter_ids(InternalEffectType::TransientShaper).len(), 6);
        assert_eq!(parameter_ids(InternalEffectType::Filter).len(), 7);
        assert_eq!(parameter_ids(InternalEffectType::Delay).len(), 11);
        assert_eq!(parameter_ids(InternalEffectType::Phaser).len(), 10);
        assert_eq!(parameter_ids(InternalEffectType::Flanger).len(), 9);
        for effect_type in [
            InternalEffectType::Compressor(CompressorMode::Clean),
            InternalEffectType::Gate,
        ] {
            assert!(InternalEffectCatalog::supports_sidechain(effect_type));
        }
        for effect_type in [
            InternalEffectType::Eq,
            InternalEffectType::Compressor(CompressorMode::Character),
            InternalEffectType::Limiter,
            InternalEffectType::Utility,
            InternalEffectType::TransientShaper,
            InternalEffectType::Filter,
            InternalEffectType::Delay,
            InternalEffectType::Phaser,
            InternalEffectType::Flanger,
            InternalEffectType::Tremolo,
            InternalEffectType::Clipper,
            InternalEffectType::Saturator(SaturatorMode::Tape),
            InternalEffectType::Saturator(SaturatorMode::Drive),
            InternalEffectType::Saturator(SaturatorMode::Wavefold),
            InternalEffectType::Bitcrusher,
            InternalEffectType::Reverb(ReverbMode::Plate),
            InternalEffectType::Reverb(ReverbMode::Room),
            InternalEffectType::Reverb(ReverbMode::Ambient),
            InternalEffectType::Chorus,
        ] {
            assert!(!InternalEffectCatalog::supports_sidechain(effect_type));
        }
        assert_eq!(
            InternalEffectCatalog::display_name(InternalEffectType::Eq),
            "EQ"
        );
        for (effect_type, name) in [
            (InternalEffectType::TransientShaper, "Transient Shaper"),
            (InternalEffectType::Filter, "Filter"),
            (InternalEffectType::Delay, "Delay"),
            (InternalEffectType::Phaser, "Phaser"),
            (InternalEffectType::Flanger, "Flanger"),
            (InternalEffectType::Clipper, "Clipper"),
            (
                InternalEffectType::Saturator(SaturatorMode::Tape),
                "Saturator",
            ),
            (InternalEffectType::Bitcrusher, "Bitcrusher"),
            (InternalEffectType::Reverb(ReverbMode::Plate), "Reverb"),
            (InternalEffectType::Chorus, "Chorus"),
        ] {
            assert_eq!(InternalEffectCatalog::display_name(effect_type), name);
        }
    }

    #[test]
    fn effect_types_resolve_from_their_kind_and_mode_names() {
        // Arrange / Act / Assert
        for spec in InternalEffectCatalog::specs() {
            let effect_type = spec.effect_type;
            assert_eq!(
                InternalEffectType::from_kind_and_mode(
                    effect_type.kind_name(),
                    effect_type.mode_name()
                ),
                Ok(effect_type)
            );
            let kind = effect_type.kind_name();
            let expected = match effect_type.mode_name() {
                Some(mode) => format!("{kind}:{mode}"),
                None => kind.to_owned(),
            };
            assert_eq!(effect_type.identifier(), expected);
        }
        assert_eq!(
            InternalEffectType::from_kind_and_mode("compressor", None),
            Ok(InternalEffectType::Compressor(CompressorMode::Clean))
        );
        assert_eq!(
            InternalEffectType::from_kind_and_mode("saturator", None),
            Ok(InternalEffectType::Saturator(SaturatorMode::Tape))
        );
        assert_eq!(
            InternalEffectType::from_kind_and_mode("reverb", None),
            Ok(InternalEffectType::Reverb(ReverbMode::Plate))
        );
    }

    #[test]
    fn effect_type_parsing_reports_which_part_is_unregistered() {
        // Act
        let unknown_kind = InternalEffectType::from_kind_and_mode("distortion", None).unwrap_err();
        let unsupported_mode =
            InternalEffectType::from_kind_and_mode("delay", Some("clean")).unwrap_err();
        let unknown_mode =
            InternalEffectType::from_kind_and_mode("compressor", Some("glue")).unwrap_err();

        // Assert
        let message = unknown_kind.to_string();
        for kind in [
            "eq",
            "compressor",
            "gate",
            "limiter",
            "utility",
            "transient_shaper",
            "filter",
            "delay",
            "phaser",
            "flanger",
            "tremolo",
            "clipper",
            "saturator",
            "bitcrusher",
            "reverb",
            "chorus",
        ] {
            assert!(message.contains(kind), "{message}");
        }
        assert_eq!(
            unsupported_mode.to_string(),
            "native effect 'delay' has no modes"
        );
        assert_eq!(unknown_mode.to_string(), "unknown compressor mode 'glue'");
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
        let delay = InternalEffectType::Delay;
        let phaser = InternalEffectType::Phaser;

        assert!(eq.same_kind(eq));
        assert!(comp.same_kind(comp));
        assert!(util.same_kind(util));
        assert!(delay.same_kind(delay));
        assert!(!eq.same_kind(util));
        assert!(!eq.same_kind(comp));
        assert!(!util.same_kind(comp));
        assert!(!delay.same_kind(phaser));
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
enum class InternalEffectKind {
    eq,
    compressor,
    gate,
    limiter,
    utility,
    transient_shaper,
    filter,
    delay,
    phaser,
    flanger,
    tremolo,
    clipper,
    saturator,
    bitcrusher,
    reverb,
    chorus,
};

/// Mode of a mode-carrying family; `none` for a family without modes.
enum class InternalEffectMode { none, clean, character, tape, drive, wavefold, plate, room, ambient };

/// Catalog identity of one internal effect. A mode selects a catalog whose
/// parameters differ from its siblings.
struct InternalEffectType final {
    InternalEffectKind kind = InternalEffectKind::eq;
    InternalEffectMode mode = InternalEffectMode::none;
    bool operator==(const InternalEffectType&) const = default;
};

/// Physical unit of one parameter.
enum class ParameterUnit { hz, db, ms, percent, ratio, q, discrete, boolean, degrees, bits };

/// Mapping between a physical value and the 0..=1 automation value.
enum class ParameterCurve { linear, log2, discrete };

/// Contract of one catalog parameter. `defaultValue` is the execution projection
/// value: physical for numbers, 0 or 1 for booleans, and the label index for
/// discrete parameters. Labels are the display contract of riffra-core and are
/// not carried into the engine. `choiceValues` is the physical value of every
/// label in the same order, empty when the labels carry no numeric meaning.
struct InternalParameterSpec final {
    std::string_view id;
    std::string_view name;
    ParameterUnit unit = ParameterUnit::discrete;
    double minimum = 0.0;
    double maximum = 0.0;
    double defaultValue = 0.0;
    ParameterCurve curve = ParameterCurve::linear;
    std::size_t choiceCount = 0;
    std::span<const double> choiceValues{};
    bool automatable = false;
};

"#;

    const CATALOG: &str = r#"/// One internal effect with its parameter table in projection index order.
struct InternalEffectSpec final {
    InternalEffectType type;
    std::string_view identifier;
    std::string_view displayName;
    bool supportsSidechain = false;
    bool reportsGainReduction = false;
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
            InternalEffectType::Compressor(_) => "InternalEffectKind::compressor",
            InternalEffectType::Gate => "InternalEffectKind::gate",
            InternalEffectType::Limiter => "InternalEffectKind::limiter",
            InternalEffectType::Utility => "InternalEffectKind::utility",
            InternalEffectType::TransientShaper => "InternalEffectKind::transient_shaper",
            InternalEffectType::Filter => "InternalEffectKind::filter",
            InternalEffectType::Delay => "InternalEffectKind::delay",
            InternalEffectType::Phaser => "InternalEffectKind::phaser",
            InternalEffectType::Flanger => "InternalEffectKind::flanger",
            InternalEffectType::Tremolo => "InternalEffectKind::tremolo",
            InternalEffectType::Clipper => "InternalEffectKind::clipper",
            InternalEffectType::Saturator(_) => "InternalEffectKind::saturator",
            InternalEffectType::Bitcrusher => "InternalEffectKind::bitcrusher",
            InternalEffectType::Reverb(_) => "InternalEffectKind::reverb",
            InternalEffectType::Chorus => "InternalEffectKind::chorus",
        }
    }

    fn mode(effect_type: InternalEffectType) -> &'static str {
        match effect_type {
            InternalEffectType::Compressor(CompressorMode::Clean) => "InternalEffectMode::clean",
            InternalEffectType::Compressor(CompressorMode::Character) => {
                "InternalEffectMode::character"
            }
            InternalEffectType::Saturator(SaturatorMode::Tape) => "InternalEffectMode::tape",
            InternalEffectType::Saturator(SaturatorMode::Drive) => "InternalEffectMode::drive",
            InternalEffectType::Saturator(SaturatorMode::Wavefold) => {
                "InternalEffectMode::wavefold"
            }
            InternalEffectType::Reverb(ReverbMode::Plate) => "InternalEffectMode::plate",
            InternalEffectType::Reverb(ReverbMode::Room) => "InternalEffectMode::room",
            InternalEffectType::Reverb(ReverbMode::Ambient) => "InternalEffectMode::ambient",
            InternalEffectType::Eq
            | InternalEffectType::Gate
            | InternalEffectType::Limiter
            | InternalEffectType::Utility
            | InternalEffectType::TransientShaper
            | InternalEffectType::Filter
            | InternalEffectType::Delay
            | InternalEffectType::Phaser
            | InternalEffectType::Flanger
            | InternalEffectType::Tremolo
            | InternalEffectType::Clipper
            | InternalEffectType::Bitcrusher
            | InternalEffectType::Chorus => "InternalEffectMode::none",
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
            ParameterUnit::Degrees => "ParameterUnit::degrees",
            ParameterUnit::Bits => "ParameterUnit::bits",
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

    fn array_name(effect_type: InternalEffectType) -> String {
        format!("{}Parameters", array_prefix(effect_type))
    }

    /// Prefix of the parameter and choice-value tables of one effect, in lower
    /// camel case.
    fn array_prefix(effect_type: InternalEffectType) -> &'static str {
        match effect_type {
            InternalEffectType::Eq => "eq",
            InternalEffectType::Compressor(CompressorMode::Clean) => "compressorClean",
            InternalEffectType::Compressor(CompressorMode::Character) => "compressorCharacter",
            InternalEffectType::Gate => "gate",
            InternalEffectType::Limiter => "limiter",
            InternalEffectType::Utility => "utility",
            InternalEffectType::TransientShaper => "transientShaper",
            InternalEffectType::Filter => "filter",
            InternalEffectType::Delay => "delay",
            InternalEffectType::Phaser => "phaser",
            InternalEffectType::Flanger => "flanger",
            InternalEffectType::Tremolo => "tremolo",
            InternalEffectType::Clipper => "clipper",
            InternalEffectType::Saturator(SaturatorMode::Tape) => "saturatorTape",
            InternalEffectType::Saturator(SaturatorMode::Drive) => "saturatorDrive",
            InternalEffectType::Saturator(SaturatorMode::Wavefold) => "saturatorWavefold",
            InternalEffectType::Bitcrusher => "bitcrusher",
            InternalEffectType::Reverb(ReverbMode::Plate) => "reverbPlate",
            InternalEffectType::Reverb(ReverbMode::Room) => "reverbRoom",
            InternalEffectType::Reverb(ReverbMode::Ambient) => "reverbAmbient",
            InternalEffectType::Chorus => "chorus",
        }
    }

    fn choice_values_name(effect_type: InternalEffectType, parameter_id: &str) -> String {
        let mut name = String::from(array_prefix(effect_type));
        for part in parameter_id.split('_') {
            let mut characters = part.chars();
            if let Some(first) = characters.next() {
                name.extend(first.to_uppercase());
                name.push_str(characters.as_str());
            }
        }
        name.push_str("ChoiceValues");
        name
    }

    fn choice_values_reference(
        effect_type: InternalEffectType,
        parameter: &InternalParameterSpec,
    ) -> String {
        if parameter.choice_values.is_empty() {
            return "{}".to_owned();
        }
        choice_values_name(effect_type, &parameter.id)
    }

    /// Renders the native catalog header from the Rust catalog.
    pub(super) fn header() -> String {
        let specs = InternalEffectCatalog::specs();
        let mut header = String::from(PREAMBLE);
        for spec in specs {
            for parameter in &spec.parameters {
                if parameter.choice_values.is_empty() {
                    continue;
                }
                header.push_str(&format!(
                    "/// {} {} in label order.\ninline constexpr std::array<double, {}> {} {{{{{}}}}};\n",
                    spec.display_name,
                    parameter.name,
                    parameter.choice_values.len(),
                    choice_values_name(spec.effect_type, &parameter.id),
                    parameter
                        .choice_values
                        .iter()
                        .map(|value| format!("{value:?}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            header.push_str(&format!(
                "/// {} parameters in projection index order.\ninline constexpr std::array<InternalParameterSpec, {}> {} {{{{\n",
                spec.display_name,
                spec.parameters.len(),
                array_name(spec.effect_type)
            ));
            for parameter in &spec.parameters {
                header.push_str(&format!(
                    "    {{\"{}\", \"{}\", {}, {:?}, {:?}, {:?}, {}, {}, {}, {}}},\n",
                    parameter.id,
                    parameter.name,
                    unit(parameter.unit),
                    parameter.minimum,
                    parameter.maximum,
                    default_value(parameter),
                    curve(parameter.curve),
                    parameter.choices.len(),
                    choice_values_reference(spec.effect_type, parameter),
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
                "    {{{{{}, {}}}, \"{}\", \"{}\", {}, {}, {}}},\n",
                kind(spec.effect_type),
                mode(spec.effect_type),
                spec.effect_type.identifier(),
                spec.display_name,
                spec.supports_sidechain,
                spec.reports_gain_reduction,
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
