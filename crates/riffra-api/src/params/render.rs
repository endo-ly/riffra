//! Params of render settings commands.

use riffra_core::LoudnessMastering;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Partial update for the render settings `render.settings.get` returns:
/// mixdown fields belong to the song and render conditions belong to the work state.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderSettingsPatch {
    pub musical_end_tick: Option<u64>,
    pub tail_seconds: Option<f64>,
    pub fade_out_seconds: Option<f64>,
    /// `null` clears the mastering targets.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "riffra_core::application::deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<LoudnessMastering>")]
    pub mastering: Option<Option<LoudnessMastering>>,
    /// `null` restores the default sample rate.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "riffra_core::application::deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>")]
    pub sample_rate: Option<Option<u32>>,
    /// `null` restores the default block size.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "riffra_core::application::deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>")]
    pub block_size: Option<Option<u32>>,
}
