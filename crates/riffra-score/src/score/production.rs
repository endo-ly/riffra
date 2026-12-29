use std::collections::{BTreeMap, BTreeSet};

use riffra_core::{
    InternalEffect, InternalEffectCatalog, InternalEffectType, InternalEffectTypeParseError,
    InternalParamValue, KeySwitchMode, ParameterUnit,
};
use serde_json::{Map, Value};

use super::{Error, Result, array, fields, integer, number, object, string};
use riffra_api::output::PluginStatePatchOperation;

pub(crate) mod automation;
pub(crate) mod mix;

#[derive(Debug, Clone)]
pub struct SourceSpec {
    pub vst3: Vst3Spec,
    pub(crate) velocity: Option<Vec<(u8, u8)>>,
    pub(crate) articulations: BTreeMap<String, ArticulationControl>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ArticulationControl {
    KeySwitch { note: u8, mode: KeySwitchMode },
    Controller { number: u8, value: u8, reset: u8 },
}

#[derive(Debug, Clone)]
pub struct Vst3Spec {
    pub plugin: String,
    pub(crate) identifier: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) patch: Vec<PluginStatePatchOperation>,
    pub(crate) params: BTreeMap<String, ParameterValue>,
}

/// A Score parameter or automation value before its target decides its type.
///
/// A VST3 target reads `Number` as a normalized value and `Text` as display
/// text. A native effect reads all three as physical values.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ParameterValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

/// The declaration of one channel effect: an external VST3 or a native effect.
#[derive(Debug, Clone)]
pub enum EffectSource {
    Vst3(Vst3Spec),
    Native(NativeSpec),
}

/// A native effect declared by its catalog identity and physical parameters.
#[derive(Debug, Clone)]
pub struct NativeSpec {
    pub effect_type: InternalEffectType,
    pub(crate) params: BTreeMap<String, InternalParamValue>,
}

#[derive(Debug, Clone)]
pub struct EffectSpec {
    pub(crate) id: String,
    pub source: EffectSource,
    pub(crate) bypassed: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct KitSpec {
    pub(crate) source: SourceSpec,
    pub(crate) effects: Vec<EffectSpec>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Bar {
    Number(usize),
    Last,
}

#[derive(Debug, Clone)]
pub(crate) struct Position {
    pub(crate) bar: Bar,
    pub(crate) offset: num_rational::BigRational,
}

#[derive(Debug, Clone)]
pub struct AudioClipSpec {
    pub id: String,
    pub(crate) instrument: String,
    pub(crate) file: String,
    pub(crate) at: Position,
    pub(crate) offset_seconds: f64,
    pub(crate) duration_seconds: Option<f64>,
    pub(crate) gain_db: f64,
    pub(crate) pan: f64,
    pub(crate) fade_in_seconds: f64,
    pub(crate) fade_out_seconds: f64,
}

fn position(value: &Value, path: &str) -> Result<Position> {
    fields(value, &["bar", "step", "offset_quarters"], path)?;
    if value.get("step").is_some() && value.get("offset_quarters").is_some() {
        return Err(Error::new(
            path,
            "step and offset_quarters are mutually exclusive",
        ));
    }
    let bar = super::required(value, "bar", path)?;
    let bar = if bar == "last" {
        Bar::Last
    } else {
        let n = usize::try_from(integer(bar, &format!("{path}.bar"))?)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::new(format!("{path}.bar"), "bar must be positive"))?;
        Bar::Number(n)
    };
    let offset = if let Some(offset) = value.get("offset_quarters") {
        super::time::rational(offset, &format!("{path}.offset_quarters"))?
    } else {
        let step = super::optional_int(value, "step", 1, path)?;
        if step < 1 {
            return Err(Error::new(format!("{path}.step"), "step must be positive"));
        }
        super::q(step - 1, 4)
    };
    if offset < super::q(0, 1) {
        return Err(Error::new(path, "position must be nonnegative"));
    }
    Ok(Position { bar, offset })
}

pub(super) fn parse_audio_clips(value: &Value, path: &str) -> Result<Vec<AudioClipSpec>> {
    let mut ids = BTreeSet::new();
    let mut clips = Vec::new();
    for (index, value) in array(value, path)?.iter().enumerate() {
        let p = format!("{path}[{index}]");
        fields(
            value,
            &[
                "id",
                "instrument",
                "file",
                "at",
                "offset_seconds",
                "duration_seconds",
                "gain_db",
                "pan",
                "fade_in_seconds",
                "fade_out_seconds",
            ],
            &p,
        )?;
        let required_string = |key| {
            optional_string(value, key, &p)?
                .ok_or_else(|| Error::new(format!("{p}.{key}"), "required field is missing"))
        };
        let id = required_string("id")?;
        if !ids.insert(id.clone()) {
            return Err(Error::new(
                format!("{p}.id"),
                "audio clip id must be unique in its section",
            ));
        }
        let instrument = required_string("instrument")?;
        let file = required_string("file")?;
        let at = position(super::required(value, "at", &p)?, &format!("{p}.at"))?;
        let offset_seconds = super::optional_number(value, "offset_seconds", 0.0, &p)?;
        let duration_seconds = value
            .get("duration_seconds")
            .map(|v| number(v, &format!("{p}.duration_seconds")))
            .transpose()?;
        let gain_db = super::optional_number(value, "gain_db", 0.0, &p)?;
        let pan = super::optional_number(value, "pan", 0.0, &p)?;
        let fade_in_seconds = super::optional_number(value, "fade_in_seconds", 0.0, &p)?;
        let fade_out_seconds = super::optional_number(value, "fade_out_seconds", 0.0, &p)?;
        for (key, value) in [
            ("offset_seconds", offset_seconds),
            ("fade_in_seconds", fade_in_seconds),
            ("fade_out_seconds", fade_out_seconds),
        ] {
            if value < 0.0 {
                return Err(Error::new(
                    format!("{p}.{key}"),
                    "expected a nonnegative duration",
                ));
            }
        }
        if duration_seconds.is_some_and(|v| v <= 0.0) {
            return Err(Error::new(
                format!("{p}.duration_seconds"),
                "duration must be positive",
            ));
        }
        if duration_seconds.is_some_and(|v| fade_in_seconds > v || fade_out_seconds > v) {
            return Err(Error::new(&p, "fade must not exceed duration"));
        }
        if !(-90.0..=24.0).contains(&gain_db) {
            return Err(Error::new(
                format!("{p}.gain_db"),
                "expected gain -90..24 dB",
            ));
        }
        if !(-1.0..=1.0).contains(&pan) {
            return Err(Error::new(format!("{p}.pan"), "expected pan -1..1"));
        }
        clips.push(AudioClipSpec {
            id,
            instrument,
            file,
            at,
            offset_seconds,
            duration_seconds,
            gain_db,
            pan,
            fade_in_seconds,
            fade_out_seconds,
        });
    }
    Ok(clips)
}

pub(super) fn parse_kits(value: &Value) -> Result<BTreeMap<String, KitSpec>> {
    let mut kits = BTreeMap::new();
    for (id, value) in object(value, "kits")? {
        let path = format!("kits.{id}");
        if id.is_empty() {
            return Err(Error::new(path, "kit id must not be empty"));
        }
        fields(value, &["source", "effects"], &path)?;
        let source = parse_source(
            super::required(value, "source", &path)?,
            &format!("{path}.source"),
        )?;
        let effects = value
            .get("effects")
            .map(|v| parse_effects(v, &format!("{path}.effects")))
            .transpose()?
            .unwrap_or_default();
        kits.insert(id.clone(), KitSpec { source, effects });
    }
    Ok(kits)
}

pub(super) fn parse_effects(value: &Value, path: &str) -> Result<Vec<EffectSpec>> {
    let mut ids = BTreeSet::new();
    let mut effects = Vec::new();
    for (index, value) in array(value, path)?.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        fields(value, &["id", "vst3", "native", "bypassed"], &item_path)?;
        let id = super::text_field(value, "id", &item_path)?;
        if id.is_empty() || !ids.insert(id.to_owned()) {
            return Err(Error::new(
                format!("{item_path}.id"),
                "effect id must be nonempty and unique in its chain",
            ));
        }
        if !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(Error::new(
                format!("{item_path}.id"),
                "effect id may contain only ASCII letters, digits, _, and -",
            ));
        }
        let source = match (value.get("vst3"), value.get("native")) {
            (Some(vst3), None) => {
                EffectSource::Vst3(parse_vst3(vst3, &format!("{item_path}.vst3"))?)
            }
            (None, Some(native)) => {
                EffectSource::Native(parse_native(native, &format!("{item_path}.native"))?)
            }
            _ => {
                return Err(Error::new(
                    &item_path,
                    "effect must declare exactly one of vst3 or native",
                ));
            }
        };
        let bypassed = value
            .get("bypassed")
            .map(|v| {
                v.as_bool().ok_or_else(|| {
                    Error::new(format!("{item_path}.bypassed"), "expected a boolean")
                })
            })
            .transpose()?;
        effects.push(EffectSpec {
            id: id.to_owned(),
            source,
            bypassed,
        });
    }
    Ok(effects)
}

/// Parses one native effect declaration against its catalog entry.
fn parse_native(value: &Value, path: &str) -> Result<NativeSpec> {
    fields(value, &["type", "mode", "params"], path)?;
    let kind = super::text_field(value, "type", path)?;
    let mode = optional_string(value, "mode", path)?;
    let effect_type =
        InternalEffectType::from_kind_and_mode(kind, mode.as_deref()).map_err(|error| {
            let field = match error {
                InternalEffectTypeParseError::UnknownKind { .. } => "type",
                _ => "mode",
            };
            Error::new(format!("{path}.{field}"), error.to_string())
        })?;
    let spec = InternalEffectCatalog::spec(effect_type);
    let mut params = BTreeMap::new();
    if let Some(values) = value.get("params") {
        for (id, value) in object(values, &format!("{path}.params"))? {
            let param_path = format!("{path}.params.{id}");
            let parameter = spec
                .parameter(id)
                .ok_or_else(|| Error::new(&param_path, spec.unknown_parameter(id)))?;
            let parsed = match parameter.unit {
                ParameterUnit::Bool => InternalParamValue::Bool(
                    value
                        .as_bool()
                        .ok_or_else(|| Error::new(&param_path, "expected a boolean"))?,
                ),
                ParameterUnit::Discrete => {
                    let label = match value {
                        Value::String(label) => label.clone(),
                        Value::Number(number) => {
                            discrete_label(number.as_f64().ok_or_else(|| {
                                Error::new(&param_path, "expected a discrete label")
                            })?)
                        }
                        _ => {
                            return Err(Error::new(&param_path, "expected a discrete label"));
                        }
                    };
                    if parameter.choice_index(&label).is_none() {
                        return Err(Error::new(
                            param_path,
                            format!("expected one of {}", parameter.choices.join(", ")),
                        ));
                    }
                    InternalParamValue::Choice(label)
                }
                _ => {
                    let value = number(value, &param_path)?;
                    if value < parameter.minimum || value > parameter.maximum {
                        return Err(Error::new(
                            param_path,
                            format!(
                                "value {value} is outside {}..={}",
                                parameter.minimum, parameter.maximum
                            ),
                        ));
                    }
                    InternalParamValue::Number(value)
                }
            };
            params.insert(id.clone(), parsed);
        }
    }
    let mut effect = InternalEffect {
        effect_type,
        params,
    };
    effect
        .validate_and_normalize()
        .map_err(|message| Error::new(format!("{path}.params"), message))?;
    Ok(NativeSpec {
        effect_type,
        params: effect.params,
    })
}

/// Formats a YAML number as the label a discrete parameter registers, so that
/// `hpf_slope: 24` names the `"24"` choice instead of an index.
pub(crate) fn discrete_label(number: f64) -> String {
    if number.fract() == 0.0 {
        format!("{number:.0}")
    } else {
        number.to_string()
    }
}

/// Drops the floating-point noise of a value, keeping ten significant digits.
pub(crate) fn rounded(value: f64) -> f64 {
    format!("{value:.9e}")
        .parse()
        .expect("a formatted number parses")
}

/// Renders one persisted physical value as Score YAML.
pub fn param_value_json(value: &InternalParamValue) -> Value {
    match value {
        InternalParamValue::Number(number) => Value::from(rounded(*number)),
        InternalParamValue::Bool(value) => Value::Bool(*value),
        InternalParamValue::Choice(label) => Value::String(label.clone()),
    }
}

/// Renders a native effect declaration as Score YAML, omitting the parameters
/// that keep their catalog default.
pub fn native_spec_json(
    effect_type: InternalEffectType,
    params: &BTreeMap<String, InternalParamValue>,
) -> Value {
    let catalog = InternalEffectCatalog::spec(effect_type);
    let mut declaration = Map::new();
    declaration.insert("type".into(), Value::String(effect_type.kind_name().into()));
    if let Some(mode) = effect_type.mode_name() {
        declaration.insert("mode".into(), Value::String(mode.into()));
    }
    let params = params
        .iter()
        .filter(|(id, value)| {
            catalog
                .parameter(id)
                .is_none_or(|parameter| parameter.default != **value)
        })
        .map(|(id, value)| (id.clone(), param_value_json(value)))
        .collect::<Map<_, _>>();
    if !params.is_empty() {
        declaration.insert("params".into(), Value::Object(params));
    }
    Value::Object(declaration)
}

fn optional_string(value: &Value, key: &str, path: &str) -> Result<Option<String>> {
    value
        .get(key)
        .map(|value| {
            let path = format!("{path}.{key}");
            let text = string(value, &path)?;
            if text.is_empty() {
                return Err(Error::new(path, "expected a nonempty string"));
            }
            Ok(text.to_owned())
        })
        .transpose()
}

pub(super) fn parse_source(value: &Value, path: &str) -> Result<SourceSpec> {
    if value.get("voisona").is_some() {
        let mut error = Error::new(
            format!("{path}.voisona"),
            "source voisona is not implemented by Riffra",
        );
        error.kind = Some("notImplemented");
        return Err(error);
    }
    fields(value, &["vst3", "velocity", "articulations"], path)?;
    let vst3 = parse_vst3(
        super::required(value, "vst3", path)?,
        &format!("{path}.vst3"),
    )?;
    let velocity = value
        .get("velocity")
        .map(|v| parse_velocity(v, &format!("{path}.velocity")))
        .transpose()?;
    let articulations = value
        .get("articulations")
        .map(|v| parse_articulations(v, &format!("{path}.articulations")))
        .transpose()?
        .unwrap_or_default();
    Ok(SourceSpec {
        vst3,
        velocity,
        articulations,
    })
}

fn parse_articulations(value: &Value, path: &str) -> Result<BTreeMap<String, ArticulationControl>> {
    let mut articulations = BTreeMap::new();
    for (name, definition) in object(value, path)? {
        let definition_path = format!("{path}.{name}");
        if name.is_empty() {
            return Err(Error::new(
                &definition_path,
                "articulation name must not be empty",
            ));
        }
        fields(definition, &["keyswitch", "mode", "cc"], &definition_path)?;
        let control = match (definition.get("keyswitch"), definition.get("cc")) {
            (Some(note), None) => {
                let note = integer(note, &format!("{definition_path}.keyswitch"))?;
                let note = u8::try_from(note)
                    .ok()
                    .filter(|note| *note <= 127)
                    .ok_or_else(|| {
                        Error::new(
                            format!("{definition_path}.keyswitch"),
                            "expected MIDI note 0..127",
                        )
                    })?;
                let mode = super::text_field(definition, "mode", &definition_path)?;
                let mode = match mode {
                    "hold" => KeySwitchMode::Hold,
                    "latch" => KeySwitchMode::Latch,
                    _ => {
                        return Err(Error::new(
                            format!("{definition_path}.mode"),
                            "expected hold or latch",
                        ));
                    }
                };
                ArticulationControl::KeySwitch { note, mode }
            }
            (None, Some(controller)) => {
                if definition.get("mode").is_some() {
                    return Err(Error::new(
                        format!("{definition_path}.mode"),
                        "mode applies only to a key switch",
                    ));
                }
                let controller_path = format!("{definition_path}.cc");
                fields(controller, &["number", "value", "reset"], &controller_path)?;
                let mut values = [0_u8; 3];
                for (index, key) in ["number", "value", "reset"].into_iter().enumerate() {
                    let value = integer(
                        super::required(controller, key, &controller_path)?,
                        &format!("{controller_path}.{key}"),
                    )?;
                    values[index] = u8::try_from(value)
                        .ok()
                        .filter(|value| *value <= 127)
                        .ok_or_else(|| {
                            Error::new(
                                format!("{controller_path}.{key}"),
                                "expected MIDI value 0..127",
                            )
                        })?;
                }
                ArticulationControl::Controller {
                    number: values[0],
                    value: values[1],
                    reset: values[2],
                }
            }
            _ => {
                return Err(Error::new(
                    &definition_path,
                    "expected exactly one of keyswitch or cc",
                ));
            }
        };
        if name == "default"
            && !matches!(
                control,
                ArticulationControl::KeySwitch {
                    mode: KeySwitchMode::Latch,
                    ..
                }
            )
        {
            return Err(Error::new(
                &definition_path,
                "default must be a latch key switch",
            ));
        }
        articulations.insert(name.clone(), control);
    }
    let default = articulations.get("default");
    if articulations.values().any(|control| {
        matches!(
            control,
            ArticulationControl::KeySwitch {
                mode: KeySwitchMode::Latch,
                ..
            }
        )
    }) && default.is_none()
    {
        return Err(Error::new(
            path,
            "latch articulations require a default articulation",
        ));
    }
    Ok(articulations)
}

fn parse_vst3(value: &Value, path: &str) -> Result<Vst3Spec> {
    fields(
        value,
        &["plugin", "identifier", "state", "patch", "params"],
        path,
    )?;
    let plugin = optional_string(value, "plugin", path)?
        .ok_or_else(|| Error::new(format!("{path}.plugin"), "required field is missing"))?;
    let identifier = optional_string(value, "identifier", path)?;
    let state = optional_string(value, "state", path)?;
    let mut patch = Vec::new();
    if let Some(operations) = value.get("patch") {
        for (index, operation) in array(operations, &format!("{path}.patch"))?
            .iter()
            .enumerate()
        {
            patch.push(serde_json::from_value(operation.clone()).map_err(|error| {
                Error::new(format!("{path}.patch[{index}]"), error.to_string())
            })?);
        }
    }
    if state.is_none() && !patch.is_empty() {
        return Err(Error::new(format!("{path}.patch"), "patch requires state"));
    }
    let mut params = BTreeMap::new();
    if let Some(values) = value.get("params") {
        for (key, value) in object(values, &format!("{path}.params"))? {
            let param_path = format!("{path}.params.{key}");
            if key.is_empty() {
                return Err(Error::new(param_path, "parameter name must not be empty"));
            }
            let parameter = if value.is_object() {
                fields(value, &["display"], &param_path)?;
                ParameterValue::Text(super::text_field(value, "display", &param_path)?.to_owned())
            } else if let Some(normalized) = value.as_f64() {
                if !(0.0..=1.0).contains(&normalized) {
                    return Err(Error::new(param_path, "expected normalized value 0..1"));
                }
                ParameterValue::Number(normalized)
            } else {
                return Err(Error::new(
                    param_path,
                    "expected normalized value 0..1 or a display value",
                ));
            };
            params.insert(key.clone(), parameter);
        }
    }
    Ok(Vst3Spec {
        plugin,
        identifier,
        state,
        patch,
        params,
    })
}

fn parse_velocity(value: &Value, path: &str) -> Result<Vec<(u8, u8)>> {
    let mut points = Vec::new();
    for (index, point) in array(value, path)?.iter().enumerate() {
        let point_path = format!("{path}[{index}]");
        let pair = array(point, &point_path)?;
        if pair.len() != 2 {
            return Err(Error::new(
                point_path,
                "expected an input and output velocity",
            ));
        }
        let mut values = [0_u8; 2];
        for (i, item) in pair.iter().enumerate() {
            let item_path = format!("{point_path}[{i}]");
            values[i] = u8::try_from(integer(item, &item_path)?)
                .ok()
                .filter(|v| (1..=127).contains(v))
                .ok_or_else(|| Error::new(item_path, "expected velocity 1..127"))?;
        }
        if points.last().is_some_and(|(input, _)| *input >= values[0]) {
            return Err(Error::new(point_path, "input velocities must increase"));
        }
        points.push((values[0], values[1]));
    }
    if points.len() < 2
        || points.first().map(|p| p.0) != Some(1)
        || points.last().map(|p| p.0) != Some(127)
    {
        return Err(Error::new(
            path,
            "velocity map must start at 1 and end at 127",
        ));
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{CompressorMode, ReverbMode, SaturatorMode};
    use serde_json::json;

    #[test]
    fn source_values_are_typed_and_invalid_fields_are_located() {
        let value = json!({
            "vst3": {"plugin":"synth", "params": {"Mix": 0.5, "Mode": {"display": "Wide"}}},
            "velocity": [[1, 18], [64, 68], [127, 120]],
            "articulations": {
                "default": {"keyswitch": 24, "mode": "latch"},
                "mute": {"keyswitch": 26, "mode": "latch"},
                "harmonic": {"cc": {"number": 68, "value": 127, "reset": 0}}
            }
        });
        let source = parse_source(&value, "instruments.bass.source").unwrap();
        assert_eq!(source.velocity.unwrap()[1], (64, 68));
        assert!(matches!(
            source.articulations["harmonic"],
            ArticulationControl::Controller {
                number: 68,
                value: 127,
                reset: 0
            }
        ));
        let params = source.vst3.params;
        assert!(matches!(params["Mix"], ParameterValue::Number(0.5)));
        assert!(matches!(&params["Mode"], ParameterValue::Text(value) if value == "Wide"));

        for (replacement, path) in [
            (json!({"use":"bass"}), "instruments.bass.source.use"),
            (json!({"vst3":{}}), "instruments.bass.source.vst3.plugin"),
            (
                json!({"vst3":{"plugin":"synth", "params":{"Mix":1.2}}}),
                "instruments.bass.source.vst3.params.Mix",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "velocity":[[1, 1], [1, 2], [127, 127]]}),
                "instruments.bass.source.velocity[1]",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "unexpected":true}),
                "instruments.bass.source.unexpected",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "articulations":{"mute":{"keyswitch":24,"mode":"latch"}}}),
                "instruments.bass.source.articulations",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "articulations":{"default":{"keyswitch":24,"mode":"hold"}}}),
                "instruments.bass.source.articulations.default",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "articulations":{"mute":{"cc":{"number":1,"value":128,"reset":0}}}}),
                "instruments.bass.source.articulations.mute.cc.value",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "articulations":{"mute":{"keyswitch":24,"mode":"toggle"}}}),
                "instruments.bass.source.articulations.mute.mode",
            ),
            (
                json!({"vst3":{"plugin":"synth"}, "articulations":{"mute":{"keyswitch":24,"mode":"hold","cc":{"number":1,"value":1,"reset":0}}}}),
                "instruments.bass.source.articulations.mute",
            ),
        ] {
            assert_eq!(
                parse_source(&replacement, "instruments.bass.source")
                    .unwrap_err()
                    .path,
                path
            );
        }
    }

    #[test]
    fn effects_require_unique_ids_and_resolvable_sources() {
        let effects = json!([
            {"id":"eq", "vst3":{"plugin":"Equalizer"}},
            {"id":"compressor", "vst3":{"plugin":"Compressor"}, "bypassed":true}
        ]);
        let parsed = parse_effects(&effects, "instruments.bass.effects").unwrap();
        assert_eq!(parsed[0].id, "eq");
        assert!(matches!(
            &parsed[1].source,
            EffectSource::Vst3(vst3) if vst3.plugin == "Compressor"
        ));
        assert_eq!(parsed[1].bypassed, Some(true));

        for id in ["eq", "eq.low", "eq:low", "音色"] {
            let effects =
                json!([{"id":"eq", "vst3":{"plugin":"a"}}, {"id":id, "vst3":{"plugin":"b"}}]);
            assert_eq!(
                parse_effects(&effects, "effects").unwrap_err().path,
                "effects[1].id"
            );
        }
        let obsolete = json!([{"id":"eq", "use":"eq"}]);
        assert_eq!(
            parse_effects(&obsolete, "effects").unwrap_err().path,
            "effects[0].use"
        );
        for effect in [
            json!({"id":"eq"}),
            json!({"id":"eq", "vst3":{"plugin":"a"}, "native":{"type":"eq"}}),
        ] {
            assert_eq!(
                parse_effects(&json!([effect]), "effects").unwrap_err().path,
                "effects[0]"
            );
        }
    }

    #[test]
    fn native_effects_resolve_their_catalog_type_mode_and_discrete_labels() {
        // Arrange
        let effects = json!([
            {"id":"vocal-eq", "native":{"type":"eq", "params":{
                "hpf_enabled":true, "hpf_slope":24, "band5_type":"high_shelf", "band2_gain_db":-2.5
            }}},
            {"id":"vocal-comp", "native":{"type":"compressor", "params":{"ratio":3.5}}},
            {"id":"bass-util", "native":{"type":"utility"}, "bypassed":true},
            {"id":"bus-tape", "native":{"type":"saturator", "params":{"drive_db":3.0}}},
            {"id":"vocal-plate", "native":{"type":"reverb", "params":{"decay":45.0}}},
            {"id":"drum-glue", "native":{"type":"compressor", "mode":"character", "params":{"pressure":45.0}}},
        ]);

        // Act
        let parsed = parse_effects(&effects, "effects").unwrap();

        // Assert
        let EffectSource::Native(eq) = &parsed[0].source else {
            panic!("eq must be a native effect")
        };
        assert_eq!(eq.effect_type, InternalEffectType::Eq);
        assert_eq!(
            eq.params["hpf_slope"],
            InternalParamValue::Choice("24".into()),
            "a numeric discrete value names its label"
        );
        assert_eq!(
            eq.params["band5_type"],
            InternalParamValue::Choice("high_shelf".into())
        );
        assert_eq!(eq.params["band2_gain_db"], InternalParamValue::Number(-2.5));
        assert_eq!(eq.params["hpf_enabled"], InternalParamValue::Bool(true));
        let EffectSource::Native(compressor) = &parsed[1].source else {
            panic!("compressor must be a native effect")
        };
        assert_eq!(
            compressor.effect_type,
            InternalEffectType::Compressor(CompressorMode::Clean),
            "the default mode is clean"
        );
        let EffectSource::Native(utility) = &parsed[2].source else {
            panic!("utility must be a native effect")
        };
        assert_eq!(utility.effect_type, InternalEffectType::Utility);
        assert_eq!(parsed[2].bypassed, Some(true));
        let EffectSource::Native(saturator) = &parsed[3].source else {
            panic!("saturator must be a native effect")
        };
        assert_eq!(
            saturator.effect_type,
            InternalEffectType::Saturator(SaturatorMode::Tape),
            "the default mode is tape"
        );
        assert_eq!(
            saturator.params["drive_db"],
            InternalParamValue::Number(3.0)
        );
        let EffectSource::Native(reverb) = &parsed[4].source else {
            panic!("reverb must be a native effect")
        };
        assert_eq!(
            reverb.effect_type,
            InternalEffectType::Reverb(ReverbMode::Plate),
            "the default mode is plate"
        );
        let EffectSource::Native(character) = &parsed[5].source else {
            panic!("compressor must be a native effect")
        };
        assert_eq!(
            character.effect_type,
            InternalEffectType::Compressor(CompressorMode::Character)
        );
        assert_eq!(
            character.params["pressure"],
            InternalParamValue::Number(45.0),
            "the character catalog owns its own parameters"
        );
    }

    #[test]
    fn native_effects_reject_unregistered_types_modes_and_parameters() {
        for (native, path) in [
            (
                json!({"type":"eq", "mode":"clean"}),
                "effects[0].native.mode",
            ),
            (
                json!({"type":"utility", "mode":"clean"}),
                "effects[0].native.mode",
            ),
            (
                json!({"type":"compressor", "mode":"glue"}),
                "effects[0].native.mode",
            ),
            (json!({"type":"distortion"}), "effects[0].native.type"),
            (
                json!({"type":"eq", "params":{"ratio":2.0}}),
                "effects[0].native.params.ratio",
            ),
            (
                json!({"type":"eq", "params":{"hpf_slope":12.5}}),
                "effects[0].native.params.hpf_slope",
            ),
            (
                json!({"type":"eq", "params":{"hpf_slope":"36"}}),
                "effects[0].native.params.hpf_slope",
            ),
            (
                json!({"type":"eq", "params":{"output_db":30}}),
                "effects[0].native.params.output_db",
            ),
            (
                json!({"type":"utility", "params":{"width":true}}),
                "effects[0].native.params.width",
            ),
        ] {
            // Act
            let result = parse_effects(&json!([{"id":"fx", "native":native}]), "effects");

            // Assert
            assert_eq!(result.unwrap_err().path, path);
        }
    }
}
