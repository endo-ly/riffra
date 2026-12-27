//! Responsibility-scoped views over the native audio supervisor.
//!
//! Projection commands stay inside the engine crate; callers in upper layers
//! use these handles for ephemeral controls, read-only queries, and lifecycle
//! operations.

use super::AudioSupervisor;
use super::error::NativeAudioResult;
use super::output::OutputBlockQueue;
use super::recovery::RuntimeRestartHandler;
use crate::execution::RigProjection;
use crate::model::CapturedPluginState;
use riffra_api::output::{
    AudioDeviceProbe, AudioStatus, DeviceChannels, DeviceInspection, DeviceParameterInfo,
    InstrumentPreviewDefinition,
};
use riffra_api::params::AudioDriverConfig;
use riffra_core::{AudioTakeVariant, DeviceId, TrackId};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Non-persistent realtime controls that never change canonical state.
pub struct EphemeralAudioControl<'a> {
    supervisor: &'a AudioSupervisor,
}

/// Side-effect-free reads of the live native runtime.
pub struct AudioQuery<'a> {
    supervisor: &'a AudioSupervisor,
}

/// Audio-device safety, startup, and shutdown controls.
pub struct AudioLifecycle<'a> {
    supervisor: &'a AudioSupervisor,
}

impl AudioSupervisor {
    pub fn ephemeral(&self) -> EphemeralAudioControl<'_> {
        EphemeralAudioControl { supervisor: self }
    }

    pub fn query(&self) -> AudioQuery<'_> {
        AudioQuery { supervisor: self }
    }

    pub fn lifecycle(&self) -> AudioLifecycle<'_> {
        AudioLifecycle { supervisor: self }
    }
}

impl EphemeralAudioControl<'_> {
    pub fn play_timeline(&self) -> NativeAudioResult<()> {
        self.supervisor.play_timeline()
    }

    pub fn pause_timeline(&self) -> NativeAudioResult<()> {
        self.supervisor.pause_timeline()
    }

    pub fn set_transport_starting(&self) -> NativeAudioResult<()> {
        self.supervisor.set_transport_starting()
    }

    pub fn stop_timeline(&self) -> NativeAudioResult<()> {
        self.supervisor.stop_timeline()
    }

    pub fn seek_timeline(&self, tick: u64) -> NativeAudioResult<()> {
        self.supervisor.seek_timeline(tick)
    }

    /// Opens the native output tap and optionally silences the audio device.
    pub fn open_output_tap(
        &self,
        silence_device: bool,
        queue: Arc<OutputBlockQueue>,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor.open_output_tap(silence_device, queue)
    }

    /// Closes the native output tap and restores audio device output.
    pub fn close_output_tap(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.close_output_tap()
    }

    pub fn enable_midi_listening(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.enable_midi_listening()
    }

    pub fn disable_midi_listening(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.disable_midi_listening()
    }

    pub fn set_live_midi_target(&self, track_id: Option<&TrackId>) -> NativeAudioResult<()> {
        self.supervisor.set_live_midi_target(track_id)
    }

    pub fn send_track_midi(&self, track_id: &TrackId, bytes: &[u8]) -> NativeAudioResult<()> {
        self.supervisor.send_track_midi(track_id, bytes)
    }

    pub fn panic_track_midi(&self, track_id: &TrackId) -> NativeAudioResult<()> {
        self.supervisor.panic_track_midi(track_id)
    }

    pub fn preview_master_gain_db(&self, gain_db: f64) -> NativeAudioResult<()> {
        self.supervisor.preview_master_gain_db(gain_db)
    }

    pub fn preview_internal_effect_params(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f64>,
    ) -> NativeAudioResult<()> {
        self.supervisor
            .preview_internal_effect_params(owner, device_id, parameter_values)
    }

    pub fn preview_device_parameter(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_index: u32,
        value: f32,
    ) -> NativeAudioResult<()> {
        self.supervisor
            .preview_device_parameter(owner, device_id, parameter_index, value)
    }

    pub fn preview_channel_mix(
        &self,
        owner: &riffra_core::EffectOwner,
        gain_db: Option<f64>,
        pan: Option<f64>,
    ) -> NativeAudioResult<()> {
        self.supervisor.preview_channel_mix(owner, gain_db, pan)
    }

    pub fn preview_send_level(&self, send_id: &str, level_db: f64) -> NativeAudioResult<()> {
        self.supervisor.preview_send_level(send_id, level_db)
    }

    pub fn preview_automation_value(
        &self,
        target: &riffra_core::AutomationTarget,
        value: Option<f64>,
        preview_token: u64,
    ) -> NativeAudioResult<()> {
        self.supervisor
            .preview_automation_value(target, value, preview_token)
    }

    pub fn preview_sample(
        &self,
        path: &Path,
        start_ms: u64,
        end_ms: Option<u64>,
        looped: bool,
        gain: f32,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor
            .preview_sample(path, start_ms, end_ms, looped, gain)
    }

    pub fn preview_instrument(
        &self,
        definition_json: &str,
        definition_base_dir: &Path,
        preview: &InstrumentPreviewDefinition,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor
            .preview_instrument(definition_json, definition_base_dir, preview)
    }

    pub fn stop_preview(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.stop_preview()
    }

    pub fn stop_instrument_preview(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.stop_instrument_preview()
    }

    pub fn open_plugin_audition(
        &self,
        path: &Path,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor.open_plugin_audition(path, window_anchor)
    }

    pub fn open_plugin_editor(
        &self,
        project_id: &str,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<()> {
        self.supervisor
            .open_plugin_editor(project_id, owner, device_id, window_anchor)
    }

    pub fn close_editor_before_project_switch(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.supervisor.close_editor_before_project_switch(timeout)
    }

    pub fn open_rig_editor(
        &self,
        device_id: &DeviceId,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<()> {
        self.supervisor.open_rig_editor(device_id, window_anchor)
    }

    pub fn close_rig_editor(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.supervisor.close_rig_editor(timeout)
    }

    pub fn start_arrange_recording(
        &self,
        directory: &Path,
        count_in_beats: u8,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor
            .start_arrange_recording(directory, count_in_beats)
    }

    pub fn stop_arrange_recording(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.stop_arrange_recording()
    }

    pub fn begin_recording_finalization(&self, directory: &Path) -> NativeAudioResult<()> {
        self.supervisor.begin_recording_finalization(directory)
    }

    pub fn finish_recording_finalization(&self) {
        self.supervisor.finish_recording_finalization()
    }

    pub fn wait_for_recording_completion(&self, directory: &Path) -> NativeAudioResult<()> {
        self.supervisor.wait_for_recording_completion(directory)
    }

    pub fn start_take_comparison(
        &self,
        raw_path: &Path,
        processed_path: &Path,
        raw_start_frame: u64,
        raw_end_frame: u64,
        processed_start_frame: u64,
        processed_end_frame: u64,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor.start_take_comparison(
            raw_path,
            processed_path,
            raw_start_frame,
            raw_end_frame,
            processed_start_frame,
            processed_end_frame,
        )
    }

    pub fn switch_take_comparison_variant(
        &self,
        variant: AudioTakeVariant,
    ) -> NativeAudioResult<AudioStatus> {
        self.supervisor.switch_take_comparison_variant(variant)
    }

    pub fn stop_take_comparison(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.stop_take_comparison()
    }
}

impl AudioQuery<'_> {
    pub fn status(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.status()
    }

    pub fn refresh_status(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.refresh_status()
    }

    pub fn overlay_diagnostics(&self, status: &mut AudioStatus) {
        self.supervisor.overlay_diagnostics(status);
    }

    pub fn runtime_generation(&self) -> u64 {
        self.supervisor.runtime_generation()
    }

    pub fn audio_environment_revision(&self) -> u64 {
        self.supervisor.audio_environment_revision()
    }

    pub fn quarantined_plugin_paths(&self) -> Vec<String> {
        self.supervisor.quarantined_plugin_paths()
    }

    pub fn probe_devices(
        &self,
        timeout: Duration,
        refresh: bool,
    ) -> Result<AudioDeviceProbe, String> {
        self.supervisor.probe_devices(timeout, refresh)
    }

    pub fn probe_device_channels(
        &self,
        driver: &str,
        input_device: &str,
        output_device: &str,
        timeout: Duration,
    ) -> Result<DeviceChannels, String> {
        self.supervisor
            .probe_device_channels(driver, input_device, output_device, timeout)
    }

    pub fn inspect_device(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<DeviceInspection> {
        self.supervisor.inspect_device(owner, device_id)
    }

    pub fn list_device_parameters(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<Vec<DeviceParameterInfo>> {
        self.supervisor.list_device_parameters(owner, device_id)
    }

    pub fn device_parameter_value_for_text(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_id: &str,
        display: &str,
        nearest: bool,
    ) -> NativeAudioResult<f64> {
        self.supervisor.device_parameter_value_for_text(
            owner,
            device_id,
            parameter_id,
            display,
            nearest,
        )
    }

    pub fn device_parameter_display_value(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_index: u32,
        value: f32,
    ) -> NativeAudioResult<String> {
        self.supervisor
            .device_parameter_display_value(owner, device_id, parameter_index, value)
    }

    pub fn list_plugin_programs(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<super::PluginPrograms> {
        self.supervisor.list_plugin_programs(owner, device_id)
    }

    pub fn get_plugin_state(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<CapturedPluginState> {
        self.supervisor.get_plugin_state(owner, device_id)
    }
}

impl AudioLifecycle<'_> {
    pub fn record_projection_duration(&self, duration_ms: u64) {
        self.supervisor.record_projection_duration(duration_ms);
    }

    pub fn startup_completed(&self) -> bool {
        self.supervisor.startup_completed()
    }

    pub fn startup_finished(&self) -> bool {
        self.supervisor.startup_finished()
    }

    pub fn mark_startup_pending(&self) {
        self.supervisor.mark_startup_pending();
    }

    pub fn sidecar_is_ready(&self) -> bool {
        self.supervisor.sidecar_is_ready()
    }

    pub fn emit_status(&self) {
        self.supervisor.emit_status();
    }

    pub fn advance_audio_environment(&self) -> u64 {
        self.supervisor.advance_audio_environment()
    }

    pub fn set_audio_driver(
        &self,
        config: &AudioDriverConfig,
    ) -> NativeAudioResult<super::AudioDeviceReopenOutcome> {
        self.supervisor.set_audio_driver(config)
    }

    pub fn recover_audio_device(&self) -> NativeAudioResult<super::AudioDeviceReopenOutcome> {
        self.supervisor.recover_audio_device()
    }

    pub fn set_emergency_mute_from_user(&self, muted: bool) -> NativeAudioResult<AudioStatus> {
        self.supervisor.set_emergency_mute_from_user(muted)
    }

    pub fn reset_feedback_protection(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.reset_feedback_protection()
    }

    pub fn reset_output_overload(&self) -> NativeAudioResult<AudioStatus> {
        self.supervisor.reset_output_overload()
    }

    pub fn set_engine_transition_mute(&self, active: bool) -> NativeAudioResult<AudioStatus> {
        self.supervisor.set_engine_transition_mute(active)
    }

    pub fn set_restart_preferences(
        &self,
        preferences: crate::preferences::AudioPreferences,
    ) -> NativeAudioResult<()> {
        self.supervisor.set_restart_preferences(preferences)
    }

    pub fn set_runtime_restart_handler(
        &self,
        handler: RuntimeRestartHandler,
    ) -> NativeAudioResult<()> {
        self.supervisor.set_runtime_restart_handler(handler)
    }

    pub fn wait_for_next_generation(
        &self,
        generation: u64,
        timeout: Duration,
    ) -> NativeAudioResult<u64> {
        self.supervisor
            .wait_for_next_generation(generation, timeout)
    }

    pub fn force_shutdown(&self) {
        self.supervisor.force_shutdown();
    }

    pub fn cancel_waits_for_shutdown(&self) {
        self.supervisor.cancel_waits_for_shutdown();
    }

    pub fn ensure_running_and_reproject(&self, starting_message: &str) -> NativeAudioResult<()> {
        self.supervisor
            .ensure_running_and_reproject(starting_message)
    }

    pub fn close_editor_before_shutdown(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.supervisor.close_editor_before_shutdown(timeout)
    }

    pub fn close_rig_before_shutdown(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.supervisor.close_rig_before_shutdown(timeout)
    }

    pub fn stop_timeline_before_shutdown(&self) -> NativeAudioResult<()> {
        self.supervisor.stop_timeline_before_shutdown()
    }
}

/// Projection-only rig commands exposed outside the supervisor.
pub trait RigProjectionDriver: Send + Sync + 'static {
    fn open_rig(&self, projection: &RigProjection) -> NativeAudioResult<()>;
    fn close_rig(&self) -> NativeAudioResult<()>;
}

impl RigProjectionDriver for AudioSupervisor {
    fn open_rig(&self, projection: &RigProjection) -> NativeAudioResult<()> {
        AudioSupervisor::open_rig(self, projection)
    }

    fn close_rig(&self) -> NativeAudioResult<()> {
        AudioSupervisor::close_rig(self)
    }
}
