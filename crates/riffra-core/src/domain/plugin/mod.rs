//! Canonical effect chains and the devices they hold.
//!
//! A channel processes its signal through an ordered list of [`EffectDevice`]s.
//! Each effect is either a native effect defined by [`InternalEffectCatalog`]
//! or an external VST3 plugin that persists its own state.

mod internal;

pub use internal::{
    CompressorMode, InternalEffect, InternalEffectCatalog, InternalEffectSpec, InternalEffectType,
    InternalEffectTypeParseError, InternalParamValue, InternalParameterSpec, ParameterCurve,
    ParameterUnit, ReverbMode, SaturatorMode,
};

use crate::domain::ids::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use ts_rs::TS;

const MAX_CHANNEL_EFFECTS: usize = 256;

/// The persisted state of one VST3 plugin, shared by effects and VST3
/// instruments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Vst3Plugin {
    pub path: String,
    /// Stable VST3 component identifier inside the bundle, when the catalog
    /// selected one. `None` is a single-component or uncatalogued plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_identifier: Option<String>,
    pub parameter_values: Vec<f32>,
    /// Opaque plugin state. Shared so that a Session clone does not copy
    /// the state of every device; a sampler's state is megabytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub state_data: Option<Arc<str>>,
    /// Selected program index projected to the native plugin instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub program_index: Option<u32>,
    /// Whether the user disabled this plugin after it was found missing.
    pub disabled_placeholder: bool,
}

/// One effect in a channel's signal chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EffectDevice {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub source: EffectDeviceSource,
}

/// The implementation source of a channel effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", deny_unknown_fields, rename_all = "camelCase")]
#[ts(rename_all_fields = "camelCase")]
pub enum EffectDeviceSource {
    /// A native effect executed by Riffra's built-in DSP.
    Internal(InternalEffect),
    /// An external VST3 effect and its persisted plugin state.
    Vst3(Vst3Plugin),
}

/// A canonical instrument or effect borrowed from its owning channel.
pub enum DeviceRef<'a> {
    Instrument(&'a crate::TrackInstrument),
    Effect(&'a EffectDevice),
}

impl<'a> DeviceRef<'a> {
    /// Returns the persisted VST3 state of a VST3 instrument or effect.
    ///
    /// Devices that Riffra executes itself have no VST3 state, so callers that
    /// must tell them apart use [`Self::effect`].
    pub fn plugin(&self) -> Option<&'a Vst3Plugin> {
        match self {
            Self::Instrument(instrument) => (*instrument).as_vst3(),
            Self::Effect(effect) => (*effect).as_vst3(),
        }
    }

    /// Returns the borrowed channel effect when this device is one.
    pub fn effect(&self) -> Option<&'a EffectDevice> {
        match self {
            Self::Effect(effect) => Some(*effect),
            Self::Instrument(_) => None,
        }
    }

    /// Returns the native effect when this device is a native effect.
    pub fn internal_effect(&self) -> Option<&'a InternalEffect> {
        self.effect().and_then(EffectDevice::as_internal)
    }

    /// Whether the owning channel bypasses this device.
    pub fn bypassed(&self) -> bool {
        match self {
            Self::Instrument(instrument) => instrument.bypassed,
            Self::Effect(effect) => effect.bypassed,
        }
    }
}

impl Vst3Plugin {
    /// Creates the state of a newly inserted plugin.
    pub fn new(path: String) -> Self {
        Self {
            path,
            plugin_identifier: None,
            parameter_values: Vec::new(),
            state_data: None,
            program_index: None,
            disabled_placeholder: false,
        }
    }

    /// Validates the plugin path and normalizes parameter values.
    ///
    /// # Errors
    ///
    /// Returns a description when the plugin path is empty.
    pub(crate) fn validate_and_normalize(&mut self) -> Result<(), String> {
        if self.path.trim().is_empty() {
            return Err("VST3 plugin path must not be empty".into());
        }
        self.path = self.path.trim().to_owned();
        self.plugin_identifier = self
            .plugin_identifier
            .take()
            .map(|identifier| identifier.trim().to_owned())
            .filter(|identifier| !identifier.is_empty());
        for value in &mut self.parameter_values {
            *value = if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        Ok(())
    }
}

impl EffectDevice {
    /// Creates an enabled effect for a VST3 plugin path.
    ///
    /// # Errors
    ///
    /// Returns a description when the id, name, or plugin path is empty.
    pub fn new(id: DeviceId, name: String, path: String) -> Result<Self, String> {
        Self::new_with_identifier(id, name, path, None)
    }

    /// Creates an enabled effect for one VST3 component of a plugin bundle.
    ///
    /// # Errors
    ///
    /// Returns a description when the id, name, or plugin path is empty.
    pub fn new_with_identifier(
        id: DeviceId,
        name: String,
        path: String,
        plugin_identifier: Option<String>,
    ) -> Result<Self, String> {
        let mut plugin = Vst3Plugin::new(path);
        plugin.plugin_identifier = plugin_identifier;
        let mut device = Self {
            id,
            name,
            bypassed: false,
            source: EffectDeviceSource::Vst3(plugin),
        };
        device.validate_and_normalize()?;
        Ok(device)
    }

    /// Creates an enabled native effect.
    ///
    /// # Errors
    ///
    /// Returns a description when the id or name is empty, or when a parameter
    /// does not belong to the effect catalog.
    pub fn internal(id: DeviceId, name: String, effect: InternalEffect) -> Result<Self, String> {
        let mut device = Self {
            id,
            name,
            bypassed: false,
            source: EffectDeviceSource::Internal(effect),
        };
        device.validate_and_normalize()?;
        Ok(device)
    }

    /// Returns the VST3 plugin state when this is an external effect.
    pub fn as_vst3(&self) -> Option<&Vst3Plugin> {
        match &self.source {
            EffectDeviceSource::Vst3(plugin) => Some(plugin),
            EffectDeviceSource::Internal(_) => None,
        }
    }

    /// Returns the mutable VST3 plugin state when this is an external effect.
    pub fn as_vst3_mut(&mut self) -> Option<&mut Vst3Plugin> {
        match &mut self.source {
            EffectDeviceSource::Vst3(plugin) => Some(plugin),
            EffectDeviceSource::Internal(_) => None,
        }
    }

    /// Returns the native effect when this is an internal effect.
    pub fn as_internal(&self) -> Option<&InternalEffect> {
        match &self.source {
            EffectDeviceSource::Internal(effect) => Some(effect),
            EffectDeviceSource::Vst3(_) => None,
        }
    }

    /// Returns the mutable native effect when this is an internal effect.
    pub fn as_internal_mut(&mut self) -> Option<&mut InternalEffect> {
        match &mut self.source {
            EffectDeviceSource::Internal(effect) => Some(effect),
            EffectDeviceSource::Vst3(_) => None,
        }
    }

    fn validate_and_normalize(&mut self) -> Result<(), String> {
        if self.id.as_str().trim().is_empty() || self.name.trim().is_empty() {
            return Err("Effect devices require non-empty ids and names.".into());
        }
        self.id.validate().map_err(|error| error.to_string())?;
        self.name = self.name.trim().to_owned();
        match &mut self.source {
            EffectDeviceSource::Vst3(plugin) => plugin.validate_and_normalize(),
            EffectDeviceSource::Internal(effect) => effect.validate_and_normalize(),
        }
    }

    /// Sets whether this effect plays.
    pub(crate) fn set_bypassed(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
    }
}

/// Replaces a plugin's persisted state with the state a native editor
/// captured.
///
/// # Errors
///
/// Returns a description for a non-finite parameter value.
pub(crate) fn apply_plugin_state(
    plugin: &mut Vst3Plugin,
    parameter_values: Vec<f32>,
    state_data: Option<String>,
) -> Result<(), String> {
    if parameter_values.iter().any(|value| !value.is_finite()) {
        return Err("a plugin editor returned a non-finite parameter value".into());
    }
    plugin.parameter_values = parameter_values
        .into_iter()
        .map(|value| value.clamp(0.0, 1.0))
        .collect();
    plugin.state_data = state_data.filter(|value| !value.is_empty()).map(Arc::from);
    Ok(())
}

/// Replaces one channel effect with the state a native editor captured.
///
/// # Errors
///
/// Returns a description for an unknown device, a native effect, or a
/// non-finite parameter.
pub(crate) fn apply_effect_state(
    effects: &mut [EffectDevice],
    device_id: &DeviceId,
    parameter_values: Vec<f32>,
    state_data: Option<String>,
    program_index: Option<u32>,
    bypassed: bool,
) -> Result<(), String> {
    let device = find_effect_mut(effects, device_id)?;
    let plugin = device
        .as_vst3_mut()
        .ok_or("native effects do not expose VST3 plugin state")?;
    apply_plugin_state(plugin, parameter_values, state_data)?;
    plugin.program_index = program_index;
    device.set_bypassed(bypassed);
    Ok(())
}

/// Applies parameter and mode updates to one native effect in a channel chain.
pub(crate) fn update_internal_effect(
    effects: &mut [EffectDevice],
    device_id: &DeviceId,
    effect_type: Option<InternalEffectType>,
    params: std::collections::BTreeMap<String, InternalParamValue>,
) -> Result<(), String> {
    let internal = find_effect_mut(effects, device_id)?
        .as_internal_mut()
        .ok_or("VST3 effects keep their parameters in the plugin")?;
    if let Some(effect_type) = effect_type
        && effect_type != internal.effect_type
    {
        if !internal.effect_type.same_kind(effect_type) {
            return Err("native effect type cannot change its catalog family".into());
        }
        internal.params.clear();
        internal.effect_type = effect_type;
    }
    internal.params.extend(params);
    internal.validate_and_normalize()
}

/// Returns one effect of a channel chain.
pub(crate) fn find_effect_mut<'a>(
    effects: &'a mut [EffectDevice],
    device_id: &DeviceId,
) -> Result<&'a mut EffectDevice, String> {
    effects
        .iter_mut()
        .find(|device| device.id == *device_id)
        .ok_or_else(|| "channel effect is not registered".to_owned())
}

/// Appends one effect to a channel chain.
pub(crate) fn push_effect(
    effects: &mut Vec<EffectDevice>,
    device: EffectDevice,
) -> Result<(), String> {
    if effects.len() >= MAX_CHANNEL_EFFECTS {
        return Err(format!(
            "A channel cannot contain more than {MAX_CHANNEL_EFFECTS} effects."
        ));
    }
    if effects.iter().any(|existing| existing.id == device.id) {
        return Err(format!("Effect device id '{}' is duplicated.", device.id));
    }
    effects.push(device);
    Ok(())
}

/// Removes one effect from a channel chain.
pub(crate) fn remove_effect(
    effects: &mut Vec<EffectDevice>,
    device_id: &DeviceId,
) -> Result<(), String> {
    let before = effects.len();
    effects.retain(|device| device.id != *device_id);
    if before == effects.len() {
        return Err("channel effect is not registered".into());
    }
    Ok(())
}

/// Replaces a channel effect order with every current effect exactly once.
pub(crate) fn reorder_effects(
    effects: &mut Vec<EffectDevice>,
    ordered_device_ids: &[DeviceId],
) -> Result<(), String> {
    let unique_ids = ordered_device_ids.iter().collect::<HashSet<_>>();
    if ordered_device_ids.len() != effects.len()
        || unique_ids.len() != ordered_device_ids.len()
        || ordered_device_ids
            .iter()
            .any(|id| !effects.iter().any(|device| &device.id == id))
    {
        return Err("effect order must contain every channel effect exactly once".into());
    }
    let mut reordered = Vec::with_capacity(effects.len());
    for id in ordered_device_ids {
        let index = effects
            .iter()
            .position(|device| device.id == *id)
            .expect("the order was checked against the chain");
        reordered.push(effects.remove(index));
    }
    *effects = reordered;
    Ok(())
}

/// Sets one channel effect's bypass state.
pub(crate) fn set_effect_bypassed(
    effects: &mut [EffectDevice],
    device_id: &DeviceId,
    bypassed: bool,
) -> Result<(), String> {
    find_effect_mut(effects, device_id)?.set_bypassed(bypassed);
    Ok(())
}

/// Validates and normalizes one channel effect chain.
pub(crate) fn validate_and_normalize_effects(effects: &mut [EffectDevice]) -> Result<(), String> {
    if effects.len() > MAX_CHANNEL_EFFECTS {
        return Err(format!(
            "A channel cannot contain more than {MAX_CHANNEL_EFFECTS} effects."
        ));
    }
    let mut device_ids = HashSet::with_capacity(effects.len());
    for device in effects {
        device.validate_and_normalize()?;
        if !device_ids.insert(device.id.clone()) {
            return Err(format!("Effect device id '{}' is duplicated.", device.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::device_id;

    fn effect(id: &str) -> EffectDevice {
        EffectDevice::new(device_id(id), "Delay".into(), "C:/Delay.vst3".into()).unwrap()
    }

    #[test]
    fn plugin_values_are_clamped_during_normalization() {
        // Arrange
        let mut plugin = Vst3Plugin {
            parameter_values: vec![-1.0, 0.5, 2.0, f32::NAN],
            ..Vst3Plugin::new(" C:/Delay.vst3 ".into())
        };

        // Act
        plugin.validate_and_normalize().unwrap();

        // Assert
        assert_eq!(plugin.path, "C:/Delay.vst3");
        assert_eq!(plugin.parameter_values, [0.0, 0.5, 1.0, 0.0]);
    }

    #[test]
    fn effects_reject_missing_path_and_duplicates() {
        // Arrange
        let cases = [
            vec![EffectDevice {
                source: EffectDeviceSource::Vst3(Vst3Plugin::new(" ".into())),
                ..effect("device:1")
            }],
            vec![effect("device:1"), effect("device:1")],
        ];

        for mut effects in cases {
            // Act
            let result = validate_and_normalize_effects(&mut effects);

            // Assert
            assert!(result.is_err());
        }
    }

    #[test]
    fn effect_sources_round_trip_with_their_tag() {
        // Arrange
        let vst3 = effect("device:vst3");
        let mut native = EffectDevice::internal(
            device_id("device:eq"),
            "EQ".into(),
            InternalEffect::new(InternalEffectType::Eq),
        )
        .unwrap();
        native
            .as_internal_mut()
            .unwrap()
            .params
            .insert("output_db".into(), InternalParamValue::Number(-3.0));

        // Act
        let encoded = serde_json::to_value(&native).unwrap();
        let decoded = serde_json::from_value::<EffectDevice>(encoded.clone()).unwrap();

        // Assert
        assert_eq!(
            encoded,
            serde_json::json!({
                "id": "device:eq",
                "name": "EQ",
                "bypassed": false,
                "source": {
                    "type": "internal",
                    "effectType": {"kind": "eq"},
                    "params": {"output_db": -3.0},
                },
            })
        );
        assert_eq!(decoded, native);
        assert_eq!(
            serde_json::to_value(&vst3).unwrap()["source"]["type"],
            "vst3"
        );
        assert!(vst3.as_internal().is_none());
        assert!(native.as_vst3().is_none());
    }

    #[test]
    fn native_effects_are_validated_against_their_catalog() {
        // Arrange
        let params = [("ratio".to_owned(), InternalParamValue::Number(4.0))].into();

        // Act
        let accepted = EffectDevice::internal(
            device_id("device:comp"),
            "Compressor".into(),
            InternalEffect {
                effect_type: InternalEffectType::Compressor(CompressorMode::Clean),
                params,
            },
        );
        let rejected = EffectDevice::internal(
            device_id("device:util"),
            "Utility".into(),
            InternalEffect {
                effect_type: InternalEffectType::Utility,
                params: [("ratio".to_owned(), InternalParamValue::Number(4.0))].into(),
            },
        );

        // Assert
        assert!(accepted.is_ok());
        assert!(rejected.unwrap_err().contains("has no parameter 'ratio'"));
    }
}
