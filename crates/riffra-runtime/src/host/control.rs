use super::lifecycle::default_plugin_root;
use super::project::{self, RenderSong};
use super::*;
use riffra_api::output::{
    ArrangementMutationResult, ArrangementProjectionOutcome, DeviceCapabilities, DeviceInspection,
    DeviceParameterInfo, HostInfo, HostStatus, InstrumentPreviewDefinition, PluginPresetInfo,
    PluginStateSnapshot,
};
use riffra_api::{
    CanonicalAccess, CanonicalCommand, CommandScope, ControlCommand, ControlOutput, RuntimeCommand,
};
use riffra_catalog::instrument::{BuiltInInstrumentCatalog, UserInstrumentStore};
use riffra_catalog::plugins::state_document;
use riffra_engine::RuntimePluginState;

/// A dispatched command that only reads the published Project snapshot.
pub(super) struct ReadContext<'a>(&'a riffra_host::open_project::ProjectSnapshot);

impl<'a> ReadContext<'a> {
    pub(super) fn new(snapshot: &'a riffra_host::open_project::ProjectSnapshot) -> Self {
        Self(snapshot)
    }

    pub(super) fn snapshot(&self) -> &'a riffra_host::open_project::ProjectSnapshot {
        self.0
    }
}

/// A dispatched command that already holds the Project write lock.
pub(super) struct ImmediateWriteContext<'w, 'a> {
    writer: &'w mut riffra_host::open_project::ProjectWriter<'a>,
}

impl<'w, 'a> ImmediateWriteContext<'w, 'a> {
    pub(super) fn new(writer: &'w mut riffra_host::open_project::ProjectWriter<'a>) -> Self {
        Self { writer }
    }

    pub(super) fn writer(&mut self) -> &mut riffra_host::open_project::ProjectWriter<'a> {
        self.writer
    }
}

/// A long-running command that may write only after reacquiring the Project
/// write lock and confirming the snapshot it was prepared from is current.
pub(super) struct StagedWriteContext<'a> {
    state: &'a HostState,
    expected: CanonicalState,
    source: riffra_core::CommitSource,
    writer: Option<riffra_host::open_project::ProjectWriter<'a>>,
}

impl<'a> StagedWriteContext<'a> {
    pub(super) fn new(
        state: &'a HostState,
        expected: CanonicalState,
        source: riffra_core::CommitSource,
    ) -> Self {
        Self {
            state,
            expected,
            source,
            writer: None,
        }
    }

    pub(super) fn reacquire_writer(
        &mut self,
    ) -> Result<&mut riffra_host::open_project::ProjectWriter<'a>, ProtocolError> {
        if self.writer.is_none() {
            let writer = self.state.project.write(self.source.clone());
            let current = writer.project().core.canonical_state();
            if current.project_id != self.expected.project_id {
                return Err(ProtocolError::project_conflict(
                    &self.expected.project_id,
                    &current.project_id,
                ));
            }
            if current.sequence != self.expected.sequence {
                return Err(ProtocolError::conflict(
                    self.expected.sequence,
                    current.sequence,
                ));
            }
            self.writer = Some(writer);
        }
        self.writer.as_mut().ok_or_else(|| {
            ProtocolError::new(ErrorCode::CommandFailed, "project writer is unavailable")
        })
    }
}

impl HostState {
    fn failure(request_id: String, error: ProtocolError) -> ControlResponse {
        ControlResponse::failure(request_id, None, error)
    }

    pub(super) fn session_context<'a>(
        &'a self,
        writer: Option<riffra_host::open_project::ProjectWriter<'a>>,
        snapshot: CanonicalState,
        publish: &'a dyn Fn(
            &riffra_host::open_project::ProjectWriter<'_>,
            riffra_host::open_project::Committed<()>,
        ) -> ArrangementMutationResult,
        source: &riffra_core::CommitSource,
    ) -> Result<SessionContext<'a>, ProtocolError> {
        let storage = match writer.as_ref() {
            Some(writer) => writer.project().storage.clone(),
            None => self
                .project_store
                .project_files(&snapshot.project_id)
                .map_err(|error| command_error(error.to_string()))?,
        };
        Ok(SessionContext {
            project: &self.project,
            snapshot,
            writer,
            source: source.clone(),
            audio: &self.audio,
            runtime: self.runtime.as_ref(),
            plugin_observations: Arc::clone(&self.plugin_observations),
            storage,
            data_root: &self.data_root,
            library_db: self.library_db.clone(),
            built_in_instruments: self.built_in_instruments.as_ref(),
            safe_mode: self.safe_mode,
            publish,
        })
    }

    /// Waits for the runtime projection matching `current` before a native
    /// device read, so the read cannot observe a graph that is being replaced.
    /// Callers must not hold the Project writer: the wait lasts until the
    /// native graph is loaded. States outside the projection lifecycle (Safe
    /// Mode, a runtime that never projected this key) read the live native
    /// graph directly.
    fn wait_for_device_projection(&self, current: &CanonicalState) -> Result<(), ProtocolError> {
        context::wait_for_projection_key(
            self.runtime.as_ref(),
            current.sequence,
            current.session.arrangement.revision,
        )
        .map_err(runtime_error)
    }

    fn reset_plugin_observations_for_history(
        &self,
        context: &mut SessionContext<'_>,
    ) -> Result<(), ProtocolError> {
        self.discard_pending_plugin_observations()?;
        context
            .reset_plugin_observations()
            .map_err(|error| command_error(error.to_string()))
    }

    pub(crate) fn dispatch_request(self: &Arc<Self>, request: ControlRequest) -> ControlResponse {
        if let Err(error) = request.validate() {
            return Self::failure(request.request_id, error);
        }
        let ControlRequest {
            request_id,
            origin,
            command,
            expected_project_id,
            timeout_profile: _,
            mut params,
        } = request;
        crate::dispatcher::resolve_score_names(
            &mut params,
            &self.project.read().canonical.session.arrangement,
        );
        let command = match ControlCommand::decode(&command, params) {
            Ok(command) => command,
            Err(error) => return Self::failure(request_id, error.into()),
        };
        match self.dispatch_command(command, origin, expected_project_id.as_deref()) {
            Ok((output, sequence)) => ControlResponse::success(request_id, sequence, output.into()),
            Err(error) => Self::failure(request_id, error),
        }
    }

    /// Executes one already decoded command against the live Project.
    pub(crate) fn dispatch_command(
        self: &Arc<Self>,
        command: ControlCommand,
        origin: RequestOrigin,
        expected_project_id: Option<&str>,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        let _lifecycle = self.lifecycle.enter()?;
        let source = crate::dispatcher::request_commit_source(origin, command.name());
        let scope = command.policy().scope;
        let command = match command {
            ControlCommand::Canonical(command)
                if command.access() == CanonicalAccess::Read
                    && !crate::dispatcher::canonical_read_requires_project_writer(&command) =>
            {
                let snapshot = self.project.read();
                crate::dispatcher::validate_project_precondition(
                    scope,
                    expected_project_id,
                    &snapshot.canonical.project_id,
                )?;
                return self.dispatch_read_canonical(command, ReadContext::new(&snapshot));
            }
            command => command,
        };
        let access = match &command {
            ControlCommand::Canonical(command) => Some(command.access()),
            _ => None,
        };
        let read_requires_project_writer = matches!(
            &command,
            ControlCommand::Canonical(command)
                if crate::dispatcher::canonical_read_requires_project_writer(command)
        );
        let mut writer = if scope
            == (CommandScope::Project {
                long_running: false,
            })
            && (access != Some(CanonicalAccess::Read) || read_requires_project_writer)
        {
            Some(self.project.write(source.clone()))
        } else {
            None
        };
        let snapshot = self.project.read();
        let current = &snapshot.canonical;
        crate::dispatcher::validate_project_precondition(
            scope,
            expected_project_id,
            &current.project_id,
        )?;
        match command {
            ControlCommand::Canonical(command) => {
                let access = command.access();
                self.dispatch_canonical(command, access, current, writer, &source)
            }
            ControlCommand::Project(command) if matches!(scope, CommandScope::Host) => {
                project::dispatch_read(self, ReadContext::new(&snapshot), command)
            }
            ControlCommand::Project(command)
                if matches!(scope, CommandScope::Project { long_running: true }) =>
            {
                project::dispatch_staged(self, command, current, &source)
            }
            ControlCommand::Project(command) => {
                let writer = writer.as_mut().ok_or_else(|| {
                    command_error("the project mutation requires the Project writer")
                })?;
                project::dispatch(self, ImmediateWriteContext::new(writer), command, current)
            }
            ControlCommand::Runtime(command) => {
                let reads_audio_status = matches!(
                    command,
                    RuntimeCommand::AudioStatus(_) | RuntimeCommand::RecordStatus(_)
                );
                let (output, sequence) =
                    self.dispatch_runtime(command, current, writer, &source)?;
                if !reads_audio_status {
                    self.publish_audio_status(&output);
                }
                Ok((output, sequence))
            }
        }
    }

    /// Reports the audio status a command changed through the Host events, which
    /// are the only source clients apply it from.
    fn publish_audio_status(&self, output: &ControlOutput) {
        if let ControlOutput::AudioStatus(status) = output {
            self.events.emit(HostEvent::AudioStatus(status.clone()));
        } else if matches!(output, ControlOutput::RecordingStop(_)) {
            // Recording finalization runs beside this command and may already
            // have published a newer status than the one the stop returned.
            self.audio.lifecycle().emit_status();
        }
    }

    /// Executes a canonical command, using the live implementations that
    /// prepare runtime resources before committing.
    fn dispatch_canonical(
        &self,
        command: CanonicalCommand,
        access: CanonicalAccess,
        current: &CanonicalState,
        writer: Option<riffra_host::open_project::ProjectWriter<'_>>,
        source: &riffra_core::CommitSource,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        if access == CanonicalAccess::Read {
            let snapshot = self.project.read();
            return self.dispatch_read_canonical(command, ReadContext::new(&snapshot));
        }
        let publish = |_: &riffra_host::open_project::ProjectWriter<'_>,
                       committed: riffra_host::open_project::Committed<()>| {
            self.finalize_commit(committed, PublishOptions::RUNTIME).0
        };
        let mut context = self.session_context(writer, current.clone(), &publish, source)?;
        let mutation = match command {
            CanonicalCommand::TrackAudioInputSet(params) => session_adapter::set_track_audio_input(
                &mut context,
                &params.track_id,
                Some(params.channel_index),
            ),
            CanonicalCommand::TrackAudioInputClear(params) => {
                session_adapter::set_track_audio_input(&mut context, &params.track_id, None)
            }
            CanonicalCommand::TrackMidiInputSet(params) => session_adapter::set_track_midi_input(
                &mut context,
                &params.track_id,
                riffra_core::MidiInputRoute {
                    device_id: params.device_id,
                    channel: params.channel,
                },
            ),
            CanonicalCommand::TrackMidiInputClear(params) => session_adapter::set_track_midi_input(
                &mut context,
                &params.track_id,
                riffra_core::MidiInputRoute::default(),
            ),
            CanonicalCommand::InstrumentMidiSet(params) => context
                .commit(|mut app| app.set_track_instrument_midi(&params.track_id, params.settings))
                .map(|committed| committed.0),
            CanonicalCommand::InstrumentVst3Set(params) => {
                let (path, plugin_identifier) = if params.plugin_id.is_some() {
                    let (_, path, identifier) = riffra_catalog::plugins::selected_plugin(
                        &self.data_root,
                        params.plugin_path.as_deref(),
                        params.plugin_id.as_deref(),
                        riffra_api::output::PluginRole::Instrument,
                    )
                    .map_err(super::control::command_error)?;
                    (path, identifier)
                } else {
                    (
                        riffra_catalog::plugins::selected_plugin_path(
                            &self.data_root,
                            params.plugin_path.as_deref(),
                            None,
                            riffra_api::output::PluginRole::Instrument,
                        )
                        .map_err(super::control::command_error)?,
                        None,
                    )
                };
                // A plugin edit prepares its graph in place of the audition.
                self.end_audition();
                session_adapter::set_track_vst3_instrument(
                    &mut context,
                    &params.track_id,
                    &path.to_string_lossy(),
                    plugin_identifier,
                )
            }
            CanonicalCommand::InstrumentClear(params) => {
                session_adapter::clear_track_instrument(&mut context, &params.track_id)
            }
            CanonicalCommand::EffectAdd(params) => match params.native {
                Some(spec) => {
                    if params.plugin_path.is_some() || params.plugin_id.is_some() {
                        return Err(super::control::command_error(
                            "select exactly one of native, pluginPath, or pluginId",
                        ));
                    }
                    // A plugin edit prepares its graph in place of the audition.
                    self.end_audition();
                    session_adapter::add_internal_effect(&mut context, &params.owner, spec)
                }
                None => {
                    let (path, plugin_identifier) = if params.plugin_id.is_some() {
                        let (_, path, identifier) = riffra_catalog::plugins::selected_plugin(
                            &self.data_root,
                            params.plugin_path.as_deref(),
                            params.plugin_id.as_deref(),
                            riffra_api::output::PluginRole::Effect,
                        )
                        .map_err(super::control::command_error)?;
                        (path, identifier)
                    } else {
                        (
                            riffra_catalog::plugins::selected_plugin_path(
                                &self.data_root,
                                params.plugin_path.as_deref(),
                                None,
                                riffra_api::output::PluginRole::Effect,
                            )
                            .map_err(super::control::command_error)?,
                            None,
                        )
                    };
                    // A plugin edit prepares its graph in place of the audition.
                    self.end_audition();
                    session_adapter::add_effect(
                        &mut context,
                        &params.owner,
                        &path.to_string_lossy(),
                        plugin_identifier,
                    )
                }
            },
            CanonicalCommand::InternalEffectSet(params) => {
                session_adapter::set_internal_effect(&mut context, params)
            }
            CanonicalCommand::EffectRemove(params) => {
                session_adapter::remove_effect(&mut context, &params.owner, &params.device_id)
            }
            CanonicalCommand::EffectReorder(params) => {
                session_adapter::reorder_effects(&mut context, &params.owner, &params.device_ids)
            }
            CanonicalCommand::DeviceBypass(params) => session_adapter::set_device_bypassed(
                &mut context,
                &params.owner,
                &params.device_id,
                params.bypassed,
            ),
            CanonicalCommand::DeviceParameterSet(params) => {
                let result = session_adapter::set_device_parameter(
                    &mut context,
                    &params.owner,
                    &params.device_id,
                    params.parameter_index,
                    params.value,
                    params.display,
                    params.nearest,
                )
                .map_err(|error| error.protocol_error())?;
                let sequence = result.mutation.canonical.sequence;
                return Ok((ControlOutput::DeviceParameterMutation(result), sequence));
            }
            CanonicalCommand::MissingRelink(params) => {
                let asset_id =
                    riffra_core::AssetId::from_normalized(&params.asset_id).map_err(|error| {
                        ProtocolError::new(ErrorCode::InvalidRequest, error.to_string())
                    })?;
                session_adapter::relink_missing_dependency(&mut context, asset_id, &params.new_path)
            }
            CanonicalCommand::MissingDisablePlugin(params) => {
                session_adapter::disable_missing_plugin(&mut context, &params.device_id)
            }
            CanonicalCommand::MissingReplacePlugin(params) => {
                // A plugin edit prepares its graph in place of the audition.
                self.end_audition();
                session_adapter::replace_missing_track_plugin(
                    &mut context,
                    &params.device_id,
                    &params.new_path,
                )
            }
            CanonicalCommand::Undo(_) => {
                self.reset_plugin_observations_for_history(&mut context)?;
                session_adapter::undo(&mut context)
            }
            CanonicalCommand::Redo(_) => {
                self.reset_plugin_observations_for_history(&mut context)?;
                session_adapter::redo(&mut context)
            }
            CanonicalCommand::HistoryRestore(params) => {
                self.reset_plugin_observations_for_history(&mut context)?;
                session_adapter::restore(&mut context, params.revision)
            }
            command @ (CanonicalCommand::MixBusAdd(_)
            | CanonicalCommand::MixBusUpdate(_)
            | CanonicalCommand::MixBusRemove(_)
            | CanonicalCommand::TrackOutputSet(_)
            | CanonicalCommand::SendAdd(_)
            | CanonicalCommand::SendUpdate(_)
            | CanonicalCommand::SendRemove(_)
            | CanonicalCommand::SidechainSendAdd(_)
            | CanonicalCommand::SidechainSendUpdate(_)
            | CanonicalCommand::SidechainSendRemove(_)
            | CanonicalCommand::SessionApply(_)
            | CanonicalCommand::SessionSettingsUpdate(_)
            | CanonicalCommand::MasterGainSet(_)
            | CanonicalCommand::TrackAdd(_)
            | CanonicalCommand::TrackUpdate(_)
            | CanonicalCommand::TrackRemove(_)
            | CanonicalCommand::TrackDuplicate(_)
            | CanonicalCommand::TrackReorder(_)
            | CanonicalCommand::MarkerAdd(_)
            | CanonicalCommand::MarkerUpdate(_)
            | CanonicalCommand::MarkerRemove(_)
            | CanonicalCommand::TimebaseUpdate(_)
            | CanonicalCommand::MixdownSet(_)
            | CanonicalCommand::TrackExternalAudioInputSet(_)
            | CanonicalCommand::TrackExternalAudioInputClear(_)
            | CanonicalCommand::InstrumentEventAdd(_)
            | CanonicalCommand::InstrumentEventSet(_)
            | CanonicalCommand::InstrumentEventUpdate(_)
            | CanonicalCommand::InstrumentEventRemove(_)
            | CanonicalCommand::TimebaseSetMap(_)
            | CanonicalCommand::LoopRangeSet(_)
            | CanonicalCommand::PunchRangeSet(_)
            | CanonicalCommand::AutomationSet(_)
            | CanonicalCommand::AutomationClear(_)
            | CanonicalCommand::AudioClipAddAsset(_)
            | CanonicalCommand::AudioClipUpdate(_)
            | CanonicalCommand::AudioClipMove(_)
            | CanonicalCommand::AudioClipTrim(_)
            | CanonicalCommand::AudioClipSplit(_)
            | CanonicalCommand::AudioClipDuplicate(_)
            | CanonicalCommand::AudioClipMerge(_)
            | CanonicalCommand::AudioClipCrossfade(_)
            | CanonicalCommand::MidiClipCreate(_)
            | CanonicalCommand::MidiClipAddAsset(_)
            | CanonicalCommand::MidiClipUpdate(_)
            | CanonicalCommand::MidiClipMove(_)
            | CanonicalCommand::MidiClipTrim(_)
            | CanonicalCommand::MidiClipMerge(_)
            | CanonicalCommand::MidiClipSplit(_)
            | CanonicalCommand::MidiClipDuplicate(_)
            | CanonicalCommand::MidiNoteAdd(_)
            | CanonicalCommand::MidiNoteInsert(_)
            | CanonicalCommand::MidiNoteUpdate(_)
            | CanonicalCommand::MidiNoteUpdateMany(_)
            | CanonicalCommand::MidiNoteRemoveMany(_)
            | CanonicalCommand::MidiNoteClear(_)
            | CanonicalCommand::MidiNoteQuantize(_)
            | CanonicalCommand::MidiNoteTransform(_)
            | CanonicalCommand::MidiNoteDuplicate(_)
            | CanonicalCommand::ClipRemove(_)
            | CanonicalCommand::ClipPaste(_)
            | CanonicalCommand::MusicMidiClipCreate(_)
            | CanonicalCommand::MusicMidiClipResize(_)
            | CanonicalCommand::MusicNoteInsert(_)
            | CanonicalCommand::MusicNoteUpdate(_)
            | CanonicalCommand::MusicNoteRemove(_)
            | CanonicalCommand::MusicNoteTransform(_)
            | CanonicalCommand::MusicHarmonyInsert(_)
            | CanonicalCommand::MusicHarmonyUpdate(_)
            | CanonicalCommand::MusicHarmonyRemove(_)
            | CanonicalCommand::MusicHarmonyRealize(_)
            | CanonicalCommand::MusicPhraseInsert(_)
            | CanonicalCommand::MusicRegionAdd(_)
            | CanonicalCommand::MusicRegionUpdate(_)
            | CanonicalCommand::MusicRegionRemove(_)
            | CanonicalCommand::InstrumentTrackCreate(_)
            | CanonicalCommand::InstrumentApply(_)
            | CanonicalCommand::PluginStateImport(_)) => {
                return self.dispatch_shared_canonical(command, access, &mut context);
            }
            _ => unreachable!("canonical read commands are routed before edit dispatch"),
        }
        .map_err(|error| error.protocol_error())?;
        Ok(mutation_output(mutation))
    }

    /// Executes a canonical command through the shared dispatcher and
    /// projects the committed state.
    fn dispatch_shared_canonical(
        &self,
        command: CanonicalCommand,
        access: CanonicalAccess,
        context: &mut SessionContext<'_>,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        let dispatcher = HostDispatcher::borrowed(
            &self.project,
            &self.project_store,
            &self.data_root,
            &self.binaries.engine,
            &self.binaries.sonalloy,
            &self.built_in_instruments,
            &self.showcase_resources_root,
        )
        .with_audio(&self.audio);
        let snapshot = context.snapshot.clone();
        let writer = context
            .reacquire_writer()
            .map_err(|error| error.protocol_error())?;
        let current_sequence = snapshot.sequence;
        let (result, committed) = dispatcher
            .execute_canonical(writer, command, access, &snapshot)
            .map_err(|error| error.protocol_error())?;
        if result.sequence <= current_sequence {
            return Ok((result.output, result.sequence));
        }
        let committed_canonical = committed.snapshot.canonical.clone();
        let plugin_changed = !super::observations::changed_timeline_devices(
            &snapshot.session,
            &committed_canonical.session,
        )
        .is_empty();
        let (mut mutation, ()) = self.finalize_commit(committed, PublishOptions::RUNTIME);
        if plugin_changed {
            context.release_writer();
            context::wait_for_projection_key(
                self.runtime.as_ref(),
                committed_canonical.sequence,
                committed_canonical.session.arrangement.revision,
            )
            .map_err(runtime_error)?;
        }
        match result.output {
            ControlOutput::BatchMutation(mut batch) => {
                batch.projection = Some(mutation.projection);
                Ok((
                    ControlOutput::BatchMutation(batch),
                    mutation.canonical.sequence,
                ))
            }
            ControlOutput::ArrangementMutation(committed) => {
                mutation.created_entity_ids = committed.created_entity_ids;
                Ok(mutation_output(mutation))
            }
            output => Ok((output, mutation.canonical.sequence)),
        }
    }

    fn dispatch_read_canonical(
        &self,
        command: CanonicalCommand,
        context: ReadContext<'_>,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        let snapshot = context.snapshot();
        let dispatcher = HostDispatcher::borrowed(
            &self.project,
            &self.project_store,
            &self.data_root,
            &self.binaries.engine,
            &self.binaries.sonalloy,
            &self.built_in_instruments,
            &self.showcase_resources_root,
        )
        .with_audio(&self.audio);
        let result = dispatcher
            .execute_read_canonical(command, snapshot)
            .map_err(|error| error.protocol_error())?;
        Ok((result.output, result.sequence))
    }

    /// Returns the state the live plugin reports. Only devices that hold a
    /// resident instance can be read.
    fn live_plugin_state(
        &self,
        current: &CanonicalState,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
    ) -> Result<PluginStateSnapshot, ProtocolError> {
        let plugin_path = canonical_plugin_device(current, owner, device_id)?
            .path
            .clone();
        self.wait_for_device_projection(current)?;
        let state = self
            .audio
            .query()
            .get_plugin_state(owner, device_id)
            .map_err(audio_error)?;
        plugin_state_snapshot(&self.data_root, &plugin_path, state.state)
    }

    fn dispatch_runtime(
        self: &Arc<Self>,
        command: RuntimeCommand,
        current: &CanonicalState,
        mut writer: Option<riffra_host::open_project::ProjectWriter<'_>>,
        source: &riffra_core::CommitSource,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        let mut sequence = current.sequence;
        let publish = |_: &riffra_host::open_project::ProjectWriter<'_>,
                       committed: riffra_host::open_project::Committed<()>| {
            self.finalize_commit(committed, PublishOptions::RUNTIME).0
        };
        let output = match command {
            RuntimeCommand::HostStatus(_) => ControlOutput::HostStatus(HostStatus {
                instance_id: self.identity().instance_id.clone(),
                pid: self.identity().pid,
                safe_mode: self.safe_mode,
                data_root: self.data_root.to_string_lossy().into_owned(),
                runtime_generation: self.audio.query().runtime_generation(),
                rendering: self.jobs.rendering(),
                recording: self.recording_active().map_err(audio_error)?,
            }),
            RuntimeCommand::HostInfo(_) => ControlOutput::HostInfo(HostInfo {
                instance_id: self.identity().instance_id.clone(),
                pid: self.identity().pid,
                data_root: self.data_root.to_string_lossy().into_owned(),
                project_name: current.session.project_name.clone(),
                safe_mode: self.safe_mode,
                runtime_state: self.audio.query().status().map_err(audio_error)?.state,
            }),
            RuntimeCommand::HostBootstrap(_) => ControlOutput::HostBootstrap(Box::new(
                self.bootstrap()
                    .map_err(|error| command_error(error.to_string()))?,
            )),
            RuntimeCommand::HostShutdown(_) => {
                self.shutdown_requested.store(true, Ordering::Release);
                self.lifecycle.request_shutdown();
                ControlOutput::Ok(())
            }

            RuntimeCommand::AuditionStart(params) => {
                let writer = writer
                    .take()
                    .ok_or_else(|| command_error("the audition requires the Project writer"))?;
                let (status, sequence) =
                    self.start_audition(params, current.clone(), writer, source, &publish)?;
                return Ok((ControlOutput::AuditionStatus(status), sequence));
            }
            RuntimeCommand::AuditionStop(_) => {
                self.end_audition();
                ControlOutput::AuditionStatus(self.audition_status())
            }

            RuntimeCommand::RuntimeProjectionGet(_) => {
                ControlOutput::RuntimeProjection(self.runtime.status())
            }
            RuntimeCommand::RuntimeProjectionRetry(_) => {
                let target = self
                    .canonical()
                    .map_err(|error| command_error(error.to_string()))?;
                let project_id = self.project.read().canonical.project_id.clone();
                if self.safe_mode {
                    return Err(runtime_unavailable(
                        "Safe Mode keeps runtime projection offline",
                    ));
                }
                self.end_audition();
                self.run_audio_transition(|state| {
                    project::apply_project_runtime_transition(state, &target, &project_id)
                })?;
                return Ok((
                    ControlOutput::RuntimeProjection(self.runtime.status()),
                    target.sequence,
                ));
            }
            RuntimeCommand::TransportPlay(_) => {
                self.ensure_transport_online()?;
                let outcome = self
                    .runtime
                    .request_play_when_ready(riffra_core::ProjectionKey {
                        sequence: current.sequence,
                        session_revision: current.session.arrangement.revision,
                    })
                    .map_err(runtime_error)?;
                if outcome == riffra_engine::runtime::PlayStart::Stalled {
                    // Nothing in flight can produce the requested key anymore;
                    // only a canonical resubmission returns the runtime to a
                    // playable graph.
                    context::project_committed(current.clone(), self);
                }
                ControlOutput::Ok(())
            }
            RuntimeCommand::TransportPause(_) => {
                self.ensure_transport_online()?;
                self.runtime.pause().map_err(runtime_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::TransportStop(_) => {
                self.ensure_transport_online()?;
                self.runtime.stop().map_err(runtime_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::TransportGoToStart(_) => {
                self.ensure_transport_online()?;
                self.runtime
                    .stop_and_seek_to_start(|| {
                        self.audio
                            .ephemeral()
                            .seek_timeline(0)
                            .map_err(RuntimeError::from)
                    })
                    .map_err(runtime_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::TransportSeek(params) => {
                self.ensure_transport_online()?;
                self.audio
                    .ephemeral()
                    .seek_timeline(params.tick)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::AutomationPreview(params) => {
                self.ensure_transport_online()?;
                self.audio
                    .ephemeral()
                    .preview_automation_value(&params.target, params.value, params.preview_token)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::InternalEffectPreview(params) => {
                let Some((_, effect)) = crate::dispatcher::internal_effect_device(
                    &current.session.arrangement,
                    &params.owner,
                    &params.device_id,
                )
                .map_err(command_error)?
                else {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "effect.native.preview targets a native effect; VST3 effects preview through device.parameter.preview",
                    ));
                };
                let spec = riffra_core::InternalEffectCatalog::spec(effect.effect_type);
                let expected = spec.parameters.len();
                if params.parameter_values.len() != expected {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        format!(
                            "effect.native.preview requires {expected} finite parameter values in catalog order"
                        ),
                    ));
                }
                for (parameter, &value) in spec.parameters.iter().zip(&params.parameter_values) {
                    if !value.is_finite() {
                        return Err(ProtocolError::new(
                            ErrorCode::InvalidRequest,
                            format!("preview value for '{}' must be finite", parameter.id),
                        ));
                    }
                    let valid = match parameter.unit {
                        riffra_core::ParameterUnit::Bool => value == 0.0 || value == 1.0,
                        riffra_core::ParameterUnit::Discrete => {
                            value.fract() == 0.0
                                && value >= 0.0
                                && (value as usize) < parameter.choices.len()
                        }
                        _ => value >= parameter.minimum && value <= parameter.maximum,
                    };
                    if !valid {
                        return Err(ProtocolError::new(
                            ErrorCode::InvalidRequest,
                            format!(
                                "preview value {value} for '{}' is outside its catalog range",
                                parameter.id
                            ),
                        ));
                    }
                }
                // Safe Mode keeps the audio engine offline; the preview is
                // transient and leaves no canonical state behind.
                if !self.safe_mode {
                    self.audio
                        .ephemeral()
                        .preview_internal_effect_params(
                            &params.owner,
                            &params.device_id,
                            params.parameter_values,
                        )
                        .map_err(audio_error)?;
                }
                ControlOutput::Ok(())
            }
            RuntimeCommand::DeviceParameterPreview(params) => {
                if !params.value.is_finite() {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "plugin parameter value must be finite.",
                    ));
                }
                ensure_live_device(current, &params.owner, &params.device_id)?;
                if !self.safe_mode {
                    self.audio
                        .ephemeral()
                        .preview_device_parameter(
                            &params.owner,
                            &params.device_id,
                            params.parameter_index,
                            params.value,
                        )
                        .map_err(audio_error)?;
                }
                ControlOutput::Ok(())
            }
            RuntimeCommand::MasterGainPreview(params) => {
                if !params.gain_db.is_finite() {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "master gain must be finite",
                    ));
                }
                self.audio
                    .ephemeral()
                    .preview_master_gain_db(params.gain_db)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::SendLevelPreview(params) => {
                self.audio
                    .ephemeral()
                    .preview_send_level(params.send_id.as_str(), params.level_db)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::SidechainSendLevelPreview(params) => {
                self.audio
                    .ephemeral()
                    .preview_send_level(params.sidechain_send_id.as_str(), params.level_db)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::ChannelMixPreview(params) => {
                if params.gain_db.is_none() && params.pan.is_none() {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "at least one of gainDb or pan is required",
                    ));
                }
                if params.gain_db.is_some_and(|value| !value.is_finite())
                    || params.pan.is_some_and(|value| !value.is_finite())
                {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "track mix values must be finite",
                    ));
                }
                self.audio
                    .ephemeral()
                    .preview_channel_mix(&params.owner, params.gain_db, params.pan)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }

            RuntimeCommand::AudioStatus(_) => audio_status(self.audio.query().status())?,
            RuntimeCommand::AudioDiagnostics(params) => {
                ControlOutput::AudioDiagnostics(self.audio_diagnostics(params.debug)?)
            }
            RuntimeCommand::AudioProbe(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable(
                        "Safe Mode keeps audio device probing offline",
                    ));
                }
                ControlOutput::AudioProbe(
                    self.audio
                        .query()
                        .probe_devices(std::time::Duration::from_secs(10), params.refresh)
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::AudioChannelsProbe(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable(
                        "Safe Mode keeps audio channel probing offline",
                    ));
                }
                ControlOutput::DeviceChannels(
                    self.audio
                        .query()
                        .probe_device_channels(
                            &params.driver,
                            &params.input_device,
                            &params.output_device,
                            std::time::Duration::from_secs(10),
                        )
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::AudioRecover(_) => {
                self.ensure_external_devices_online()?;
                ControlOutput::AudioStatus(Box::new(
                    self.recover_audio_device()
                        .map_err(|error| command_error(error.to_string()))?,
                ))
            }
            RuntimeCommand::AudioStartupRetry(_) => {
                self.ensure_external_devices_online()?;
                ControlOutput::AudioStatus(Box::new(
                    self.retry_runtime_startup()
                        .map_err(|error| command_error(error.to_string()))?,
                ))
            }
            RuntimeCommand::AudioDriverGet(_) => ControlOutput::AudioDriver(
                self.audio_preferences
                    .lock()
                    .map_err(|_| command_error("audio preferences lock was poisoned"))?
                    .as_driver_config(),
            ),
            RuntimeCommand::AudioDriverSet(config) => {
                self.ensure_external_devices_online()?;
                ControlOutput::AudioStatus(Box::new(self.set_audio_driver(config)?))
            }
            RuntimeCommand::EmergencyMute(params) => audio_status(
                self.audio
                    .lifecycle()
                    .set_emergency_mute_from_user(params.muted),
            )?,
            RuntimeCommand::FeedbackProtectionReset(_) => {
                audio_status(self.audio.lifecycle().reset_feedback_protection())?
            }
            RuntimeCommand::OutputOverloadReset(_) => {
                audio_status(self.audio.lifecycle().reset_output_overload())?
            }
            RuntimeCommand::AssetPreview(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable("Safe Mode blocks live sample preview"));
                }
                let asset_id =
                    riffra_core::AssetId::from_normalized(&params.asset_id).map_err(|error| {
                        ProtocolError::new(ErrorCode::InvalidRequest, error.to_string())
                    })?;
                ControlOutput::AudioStatus(Box::new(
                    crate::asset::application::preview_asset(
                        &AssetPreviewContext {
                            audio: &self.audio,
                            library_db: &self.library_db,
                            safe_mode: false,
                        },
                        asset_id,
                        AssetPreviewOptions {
                            start_ms: params.start_ms,
                            end_ms: params.end_ms,
                            looped: params.looped,
                            gain: params.gain,
                        },
                    )
                    .map_err(command_error)?,
                ))
            }
            RuntimeCommand::AssetPreviewStop(_) => {
                audio_status(self.audio.ephemeral().stop_preview())?
            }
            RuntimeCommand::InstrumentPreview(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable("Safe Mode blocks instrument preview"));
                }
                let preview = resolve_instrument_preview(
                    &self.data_root,
                    &self.binaries.sonalloy,
                    self.built_in_instruments.as_ref(),
                    &params.instrument_id,
                )?;
                audio_status(self.audio.ephemeral().preview_instrument(
                    &preview.definition_json,
                    &preview.definition_base_dir,
                    &preview.preview,
                ))?
            }
            RuntimeCommand::InstrumentPreviewStop(_) => {
                audio_status(self.audio.ephemeral().stop_instrument_preview())?
            }
            RuntimeCommand::PluginAuditionOpen(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable("Safe Mode blocks VST3 loading"));
                }
                let (_, path, _) = riffra_catalog::plugins::validated_catalog_plugin(
                    &self.data_root,
                    std::path::Path::new(&params.plugin_path),
                )
                .map_err(command_error)?;
                audio_status(
                    self.audio
                        .ephemeral()
                        .open_plugin_audition(&path, params.window_anchor),
                )?
            }

            RuntimeCommand::RigList(_) => ControlOutput::RigState(self.rig_state()?),
            RuntimeCommand::RigCreate(params) => self.create_rig(params)?,
            RuntimeCommand::RigUpdate(params) => self.update_rig(params)?,
            RuntimeCommand::RigDuplicate(params) => self.duplicate_rig(params)?,
            RuntimeCommand::RigDelete(params) => self.delete_rig(params)?,
            RuntimeCommand::RigEffectAdd(params) => self.add_rig_effect(params)?,
            RuntimeCommand::RigEffectRemove(params) => self.remove_rig_effect(params)?,
            RuntimeCommand::RigEffectMove(params) => self.move_rig_effect(params)?,
            RuntimeCommand::RigEffectUpdate(params) => self.update_rig_effect(params)?,
            RuntimeCommand::RigEffectNativeSet(params) => self.set_rig_internal_effect(params)?,
            RuntimeCommand::RigEffectParameterList(params) => {
                self.list_rig_effect_parameters(params)?
            }
            RuntimeCommand::RigStart(params) => self.start_rig(params)?,
            RuntimeCommand::RigStop(_) => self.stop_rig()?,
            RuntimeCommand::RigEditorOpen(params) => self.open_rig_editor(params)?,

            RuntimeCommand::MidiListeningEnable(_) => {
                if self.safe_mode {
                    return Err(runtime_unavailable(
                        "Safe Mode blocks MIDI input; offline MIDI remains available",
                    ));
                }
                audio_status(self.audio.ephemeral().enable_midi_listening())?
            }
            RuntimeCommand::MidiListeningDisable(_) => {
                audio_status(self.audio.ephemeral().disable_midi_listening())?
            }
            RuntimeCommand::MidiSend(params) => {
                self.ensure_midi_output_online()?;
                self.audio
                    .ephemeral()
                    .send_track_midi(&params.track_id, &params.bytes)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::MidiTargetSet(params) => {
                self.audio
                    .ephemeral()
                    .set_live_midi_target(params.track_id.as_ref())
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::MidiPanic(params) => {
                self.ensure_midi_output_online()?;
                self.audio
                    .ephemeral()
                    .panic_track_midi(&params.track_id)
                    .map_err(audio_error)?;
                ControlOutput::Ok(())
            }

            RuntimeCommand::PluginCatalogList(_) => {
                ControlOutput::Plugins(plugins::load(&self.data_root).map_err(|error| {
                    command_error(format!("plugin catalog could not be loaded: {error}"))
                })?)
            }
            RuntimeCommand::PluginCatalogRealtime(params) => ControlOutput::Plugin(
                plugins::set_realtime(&self.data_root, &params.plugin_id, params.warm_up_seconds)
                    .map_err(command_error)?,
            ),
            RuntimeCommand::PluginCatalogOwnScore(params) => ControlOutput::Plugin(
                plugins::set_own_score(&self.data_root, &params.plugin_id, params.plays_own_score)
                    .map_err(command_error)?,
            ),
            RuntimeCommand::PluginScan(params) => {
                self.ensure_plugin_discovery_online()?;
                let root = params
                    .path
                    .map(PathBuf::from)
                    .unwrap_or_else(default_plugin_root);
                ControlOutput::PluginScan(
                    self.scan_plugins(root)
                        .map_err(|error| command_error(format!("plugin scan failed: {error}")))?,
                )
            }
            RuntimeCommand::PluginScanStart(params) => {
                self.ensure_plugin_discovery_online()?;
                let root = params
                    .path
                    .map(PathBuf::from)
                    .unwrap_or_else(default_plugin_root);
                ControlOutput::Job(Some(self.start_plugin_scan(root).map_err(|error| {
                    command_error(format!("plugin scan could not start: {error}"))
                })?))
            }
            RuntimeCommand::PluginEditorOpen(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                session_adapter::open_plugin_editor(
                    &mut context,
                    &params.owner,
                    &params.device_id,
                    params.window_anchor,
                )
                .map_err(|error| error.protocol_error())?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::DeviceInspect(params) => {
                match canonical_device_inspection(current, &params.owner, &params.device_id)? {
                    Some(inspection) => ControlOutput::DeviceInspection(inspection),
                    None => {
                        ensure_live_device(current, &params.owner, &params.device_id)?;
                        self.wait_for_device_projection(current)?;
                        ControlOutput::DeviceInspection(
                            self.audio
                                .query()
                                .inspect_device(&params.owner, &params.device_id)
                                .map_err(audio_error)?,
                        )
                    }
                }
            }
            RuntimeCommand::DeviceParameterList(params) => {
                match canonical_internal_parameters(current, &params.owner, &params.device_id)? {
                    Some(parameters) => ControlOutput::DeviceParameters(parameters),
                    None => {
                        ensure_live_device(current, &params.owner, &params.device_id)?;
                        self.wait_for_device_projection(current)?;
                        ControlOutput::DeviceParameters(
                            self.audio
                                .query()
                                .list_device_parameters(&params.owner, &params.device_id)
                                .map_err(audio_error)?,
                        )
                    }
                }
            }
            RuntimeCommand::DeviceParameterGet(params) => {
                let internal =
                    canonical_internal_parameters(current, &params.owner, &params.device_id)?;
                let parameters = match internal {
                    Some(parameters) => parameters,
                    None => {
                        ensure_live_device(current, &params.owner, &params.device_id)?;
                        self.wait_for_device_projection(current)?;
                        self.audio
                            .query()
                            .list_device_parameters(&params.owner, &params.device_id)
                            .map_err(audio_error)?
                    }
                };
                ControlOutput::DeviceParameter(
                    parameters
                        .into_iter()
                        .find(|parameter| parameter.index == params.parameter_index)
                        .ok_or_else(|| {
                            command_error(format!(
                                "plugin parameter is not registered: {}",
                                params.parameter_index
                            ))
                        })?,
                )
            }
            RuntimeCommand::DeviceParameterFormat(params) => {
                let display_value = match crate::dispatcher::internal_effect_device(
                    &current.session.arrangement,
                    &params.owner,
                    &params.device_id,
                )
                .map_err(command_error)?
                {
                    Some((_, effect)) => crate::dispatcher::internal_parameter_display(
                        effect,
                        params.parameter_index,
                        params.value,
                    )
                    .map_err(command_error)?,
                    None => {
                        ensure_live_device(current, &params.owner, &params.device_id)?;
                        self.wait_for_device_projection(current)?;
                        self.audio
                            .query()
                            .device_parameter_display_value(
                                &params.owner,
                                &params.device_id,
                                params.parameter_index,
                                params.value,
                            )
                            .map_err(audio_error)?
                    }
                };
                ControlOutput::DeviceParameterText(display_value)
            }
            RuntimeCommand::PluginPresetList(params) => {
                ensure_live_device(current, &params.owner, &params.device_id)?;
                self.wait_for_device_projection(current)?;
                let presets = self
                    .audio
                    .query()
                    .list_plugin_programs(&params.owner, &params.device_id)
                    .map_err(audio_error)?
                    .presets;
                if presets.is_empty() {
                    return Err(command_error(
                        "plugin does not expose host-visible programs",
                    ));
                }
                ControlOutput::PluginPresets(presets)
            }
            RuntimeCommand::PluginPresetGet(params) => {
                ensure_live_device(current, &params.owner, &params.device_id)?;
                self.wait_for_device_projection(current)?;
                let programs = self
                    .audio
                    .query()
                    .list_plugin_programs(&params.owner, &params.device_id)
                    .map_err(audio_error)?;
                let current_index = programs.current_index.ok_or_else(|| {
                    command_error("plugin does not expose a current host-visible program")
                })?;
                ControlOutput::PluginPreset(
                    programs
                        .presets
                        .into_iter()
                        .find(|preset| preset.index == current_index)
                        .ok_or_else(|| command_error("plugin current program is not registered"))?,
                )
            }
            RuntimeCommand::PluginPresetSet(params) => {
                if params.preset.is_some() == params.preset_index.is_some() {
                    return Err(ProtocolError::new(
                        ErrorCode::InvalidRequest,
                        "exactly one of preset or presetIndex is required",
                    ));
                }
                ensure_live_device(current, &params.owner, &params.device_id)?;
                self.wait_for_device_projection(current)?;
                let programs = self
                    .audio
                    .query()
                    .list_plugin_programs(&params.owner, &params.device_id)
                    .map_err(audio_error)?;
                let program_index = resolve_plugin_preset(
                    &programs.presets,
                    params.preset.as_deref(),
                    params.preset_index,
                )?;
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                let (program_mutation, _) = context
                    .commit_and_wait_projection(|mut app| {
                        app.set_plugin_program(&params.owner, &params.device_id, program_index)
                    })
                    .map_err(|error| error.protocol_error())?;
                drop(context);
                let captured = self
                    .audio
                    .query()
                    .get_plugin_state(&params.owner, &params.device_id)
                    .map_err(audio_error)?;
                let writer = self.project.write(source.clone());
                let converged = self.converge_plugin_program(
                    writer,
                    &current.project_id,
                    &params.owner,
                    &params.device_id,
                    program_mutation,
                    captured,
                )?;
                return Ok(mutation_output(converged));
            }
            RuntimeCommand::PluginStateGet(params) => {
                let state = self.live_plugin_state(current, &params.owner, &params.device_id)?;
                ControlOutput::PluginState(state)
            }
            RuntimeCommand::PluginStateSet(params) => {
                let plugin = canonical_plugin_device(current, &params.owner, &params.device_id)?;
                let plugin_path = plugin.path.clone();
                let plugin =
                    riffra_catalog::plugins::validated_entry_at_path(&self.data_root, &plugin_path)
                        .map_err(command_error)?;
                riffra_catalog::plugins::validate_plugin_state(&params.state, &plugin)
                    .map_err(crate::protocol::plugin_state_error)?;
                let next = plugin_state_value(&params.state);
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                let (mutation, _) = context
                    .commit_and_wait_projection(|mut app| {
                        app.replace_plugin_state(
                            &params.owner,
                            &params.device_id,
                            next.parameter_values,
                            next.state_data,
                        )
                    })
                    .map_err(|error| error.protocol_error())?;
                return Ok(mutation_output(mutation));
            }
            RuntimeCommand::PluginStateInspect(params) => {
                let state = self.live_plugin_state(current, &params.owner, &params.device_id)?;
                ControlOutput::PluginStateInspection(
                    state_document::inspect(state.state_data.as_deref())
                        .map_err(crate::protocol::plugin_state_document_error)?,
                )
            }
            RuntimeCommand::PluginStateRead(params) => {
                let state = self.live_plugin_state(current, &params.owner, &params.device_id)?;
                ControlOutput::PluginStateRead(
                    state_document::read(
                        state.state_data.as_deref(),
                        params.path.as_deref().unwrap_or_default(),
                        params.xml_path.as_deref(),
                    )
                    .map_err(crate::protocol::plugin_state_document_error)?,
                )
            }
            RuntimeCommand::PluginStatePatch(params) => {
                let plugin = canonical_plugin_device(current, &params.owner, &params.device_id)?;
                let state_data = Some(
                    state_document::patch(plugin.state_data.as_deref(), &params.operations)
                        .map_err(crate::protocol::plugin_state_document_error)?,
                );
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                let (mutation, _) = context
                    .commit_and_wait_projection(|mut app| {
                        app.replace_plugin_state(
                            &params.owner,
                            &params.device_id,
                            Vec::new(),
                            state_data,
                        )
                    })
                    .map_err(|error| error.protocol_error())?;
                return Ok(mutation_output(mutation));
            }
            RuntimeCommand::MissingList(_) => ControlOutput::Missing(
                missing::collect_missing(&self.library_db, &current.session)
                    .map_err(command_error)?,
            ),

            RuntimeCommand::RecordStart(params) => {
                if self.safe_mode {
                    return Err(runtime_unavailable(
                        "Safe Mode keeps recording input offline",
                    ));
                }
                self.end_audition();
                let context = self.recording_context()?;
                ControlOutput::AudioStatus(Box::new(
                    match params.recording_session_id.as_ref() {
                        Some(id) => recording::record_another_take(&context, id),
                        None => recording::start_recording(&context),
                    }
                    .map_err(command_error)?,
                ))
            }
            RuntimeCommand::RecordStop(_) => {
                let context = self.recording_context()?;
                let result = recording::stop_recording(&context).map_err(command_error)?;
                let stopped_sequence = result.canonical.sequence;
                return Ok((
                    ControlOutput::RecordingStop(Box::new(result)),
                    stopped_sequence,
                ));
            }
            RuntimeCommand::RecordStatus(_) => {
                let status = if self.safe_mode {
                    self.audio.query().status().map_err(audio_error)?
                } else {
                    self.recording_context()?
                        .audio
                        .query()
                        .refresh_status()
                        .map_err(audio_error)?
                };
                ControlOutput::AudioStatus(Box::new(status))
            }
            RuntimeCommand::RecordList(params) => {
                let context = self.recording_context()?;
                ControlOutput::Recordings(
                    recording::list_recordings(&context, params.query.as_deref())
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::RecordRename(params) => {
                let context = self.recording_context()?;
                ControlOutput::RecordingId(
                    recording::rename_recording(&context, &params.id, &params.new_name)
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::RecordArchive(params) => {
                let context = self.recording_context()?;
                ControlOutput::RecordingId(
                    recording::archive_recording(&context, &params.id).map_err(command_error)?,
                )
            }
            RuntimeCommand::RecordPromote(params) => {
                let context = self.recording_context()?;
                ControlOutput::RecordingId(
                    recording::promote_recording(&context, &params.id).map_err(command_error)?,
                )
            }
            RuntimeCommand::RecordTag(params) => {
                let context = self.recording_context()?;
                ControlOutput::LibraryAsset(
                    recording::tag_recording(&context, &params.id, params.tag, params.note)
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::RecordDelete(params) => {
                let context = self.recording_context()?;
                recording::delete_recording(&context, &params.id).map_err(command_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::RecordDuplicates(_) => {
                let context = self.recording_context()?;
                ControlOutput::RecordingDuplicates(
                    recording::detect_duplicate_recordings(&context).map_err(command_error)?,
                )
            }
            RuntimeCommand::TakeActivate(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                return adapter_mutation(session_adapter::activate_take(
                    &mut context,
                    &params.session_id,
                    &params.take_id,
                ));
            }
            RuntimeCommand::TakePlaceSeparateClip(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                return adapter_mutation(session_adapter::place_take_as_separate_clip(
                    &mut context,
                    &params.take_id,
                ));
            }
            RuntimeCommand::TakeVariantSet(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                return adapter_mutation(session_adapter::set_audio_clip_take_variant(
                    &mut context,
                    &params.clip_id,
                    params.variant,
                ));
            }
            RuntimeCommand::TakeComparisonStart(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                ControlOutput::AudioStatus(Box::new(
                    session_adapter::start_take_comparison(&mut context, &params.take_id)
                        .map_err(|error| error.protocol_error())?,
                ))
            }
            RuntimeCommand::TakeComparisonSwitch(params) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                ControlOutput::AudioStatus(Box::new(
                    session_adapter::switch_take_comparison_variant(&mut context, params.variant)
                        .map_err(|error| error.protocol_error())?,
                ))
            }
            RuntimeCommand::TakeComparisonStop(_) => {
                let mut context =
                    self.session_context(writer.take(), current.clone(), &publish, source)?;
                ControlOutput::AudioStatus(Box::new(
                    session_adapter::stop_take_comparison(&mut context)
                        .map_err(|error| error.protocol_error())?,
                ))
            }
            RuntimeCommand::RenderStart(params) => {
                let (song, params) =
                    self.prepare_render(current, params.allow_stale_score, params)?;
                sequence = song.canonical.sequence;
                ControlOutput::Job(Some(self.start_render(song, params.options)?))
            }
            RuntimeCommand::RenderStems(params) => {
                let (song, params) =
                    self.prepare_render(current, params.allow_stale_score, params)?;
                sequence = song.canonical.sequence;
                ControlOutput::Job(Some(self.start_render_stems(song, params)?))
            }
            RuntimeCommand::RenderRemix(params) => {
                let (song, params) =
                    self.prepare_render(current, params.allow_stale_score, params)?;
                sequence = song.canonical.sequence;
                ControlOutput::Job(Some(self.start_render_remix(song, params)?))
            }
            RuntimeCommand::RenderCapture(params) => {
                let (song, params) =
                    self.prepare_render(current, params.allow_stale_score, params)?;
                sequence = song.canonical.sequence;
                ControlOutput::Job(Some(self.start_render_capture(song, params)?))
            }
            RuntimeCommand::RenderExport(params) => ControlOutput::RenderExport(
                render::export_render(&self.data_root, &params.render_id, &params.output_path)
                    .map_err(command_error)?,
            ),
            RuntimeCommand::RenderList(_) => ControlOutput::RenderList(
                render::list_renders(&self.library_db).map_err(command_error)?,
            ),
            RuntimeCommand::RenderDelete(params) => {
                let _render_access = self.jobs.lock_render_access().map_err(command_error)?;
                ControlOutput::RenderDelete(
                    render::delete_render(
                        &self.library_db,
                        &self.project_store,
                        &current.project_id,
                        &current.session,
                        |render_id| self.jobs.render_deletion_blockers(render_id),
                        &params.render_id,
                    )
                    .map_err(command_error)?,
                )
            }
            RuntimeCommand::JobGet(params) => ControlOutput::Job(
                self.jobs
                    .status(&params.id)
                    .map(jobs::to_background_status)
                    .transpose()
                    .map_err(command_error)?,
            ),
            RuntimeCommand::JobCancel(params) => ControlOutput::Job(
                self.jobs
                    .cancel(&params.id)
                    .map(jobs::to_background_status)
                    .transpose()
                    .map_err(command_error)?,
            ),
            RuntimeCommand::AnalysisMeasure(params) => {
                ControlOutput::Job(Some(self.start_analysis_measure(params)?))
            }
            RuntimeCommand::AnalysisLevels(params) => {
                ControlOutput::Job(Some(self.start_analysis_levels(params)?))
            }
            RuntimeCommand::AnalysisInspect(params) => {
                let path = if let Some(asset_id) = params.asset_id {
                    let id = riffra_core::AssetId::from_normalized(&asset_id).map_err(|error| {
                        ProtocolError::new(ErrorCode::InvalidRequest, error.to_string())
                    })?;
                    PathBuf::from(
                        riffra_host::resolve_content_location(&self.library_db, &id)
                            .map_err(command_error)?
                            .ok_or_else(|| {
                                command_error(format!("asset is not available: {id}"))
                            })?,
                    )
                } else {
                    params.path.map(PathBuf::from).ok_or_else(|| {
                        ProtocolError::new(
                            ErrorCode::InvalidRequest,
                            "analysis requires assetId or path",
                        )
                    })?
                };
                ControlOutput::Analysis(analysis::analyze(&path).map_err(command_error)?)
            }

            RuntimeCommand::LibrarySearch(params) => ControlOutput::Library(
                library::search(&self.library_db, &params.query).map_err(command_error)?,
            ),
            RuntimeCommand::LibraryAssetUpdate(params) => ControlOutput::LibraryAsset(
                library::update_metadata(&self.library_db, &params.id, params.tag, params.note)
                    .map_err(command_error)?,
            ),
            RuntimeCommand::LibraryRelated(params) => ControlOutput::Library(
                library::related(&self.library_db, &params.id).map_err(command_error)?,
            ),
            RuntimeCommand::LibraryInstrumentList(_) => ControlOutput::InstrumentLibrary(
                library::instruments::list(&self.library_db, self.built_in_instruments.as_ref())
                    .map_err(command_error)?,
            ),
            RuntimeCommand::LibraryInstrumentFavoriteSet(params) => {
                ControlOutput::InstrumentLibraryItem(
                    library::instruments::set_favorite(
                        &self.library_db,
                        self.built_in_instruments.as_ref(),
                        &params.instrument_id,
                        params.favorite,
                    )
                    .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentCategoryList(_) => {
                ControlOutput::InstrumentCategories(library::instruments::categories(
                    self.built_in_instruments.as_ref(),
                ))
            }
            RuntimeCommand::LibraryInstrumentCategorySet(params) => {
                ControlOutput::InstrumentLibraryItem(
                    library::instruments::set_category_override(
                        &self.library_db,
                        self.built_in_instruments.as_ref(),
                        &params.instrument_id,
                        params.category,
                    )
                    .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentTagsSet(params) => {
                ControlOutput::InstrumentLibraryItem(
                    library::instruments::set_user_tags(
                        &self.library_db,
                        self.built_in_instruments.as_ref(),
                        &params.instrument_id,
                        params.tags,
                    )
                    .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentCollectionList(_) => {
                ControlOutput::InstrumentCollections(
                    library::instruments::list_collections(&self.library_db)
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentCollectionCreate(params) => {
                ControlOutput::InstrumentCollection(
                    library::instruments::create_collection(&self.library_db, params.name)
                        .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentCollectionRename(params) => {
                ControlOutput::InstrumentCollection(
                    library::instruments::rename_collection(
                        &self.library_db,
                        params.id,
                        params.name,
                    )
                    .map_err(command_error)?,
                )
            }
            RuntimeCommand::LibraryInstrumentCollectionDelete(params) => {
                library::instruments::delete_collection(&self.library_db, params.id)
                    .map_err(command_error)?;
                ControlOutput::Ok(())
            }
            RuntimeCommand::LibraryInstrumentCollectionMembershipSet(params) => {
                ControlOutput::InstrumentLibraryItem(
                    library::instruments::set_collection_membership(
                        &self.library_db,
                        self.built_in_instruments.as_ref(),
                        params.collection_id,
                        &params.instrument_id,
                        params.included,
                    )
                    .map_err(command_error)?,
                )
            }
        };
        Ok((output, sequence))
    }

    fn ensure_transport_online(&self) -> Result<(), ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable(
                "Safe Mode keeps transport playback offline",
            ));
        }
        Ok(())
    }

    fn ensure_external_devices_online(&self) -> Result<(), ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable(
                "Safe Mode keeps external audio devices isolated",
            ));
        }
        Ok(())
    }

    fn ensure_midi_output_online(&self) -> Result<(), ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable("Safe Mode keeps MIDI output offline"));
        }
        Ok(())
    }

    fn ensure_plugin_discovery_online(&self) -> Result<(), ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable(
                "Safe Mode blocks VST3 discovery and load validation",
            ));
        }
        Ok(())
    }

    fn recording_context(self: &Arc<Self>) -> Result<RecordingContext, ProtocolError> {
        let snapshot = self.project.read();
        Ok(RecordingContext {
            host: Arc::clone(self),
            audio: self.audio.clone(),
            runtime: Arc::clone(&self.runtime),
            storage: self
                .project_store
                .project_files(&snapshot.canonical.project_id)
                .map_err(|error| command_error(error.to_string()))?,
            data_root: self.data_root.clone(),
            events: Arc::clone(&self.events),
            jobs: self.jobs.clone(),
            safe_mode: self.safe_mode,
        })
    }

    /// Fixes the song a render plays and resolves the Score names the request
    /// uses against it.
    fn prepare_render<P: serde::Serialize + serde::de::DeserializeOwned>(
        &self,
        current: &CanonicalState,
        allow_stale_score: bool,
        params: P,
    ) -> Result<(RenderSong, P), ProtocolError> {
        let song = project::ensure_score_reflected(self, &current.project_id, allow_stale_score)?;
        let encoding = |error: serde_json::Error| command_error(error.to_string());
        let mut params = serde_json::to_value(params).map_err(encoding)?;
        crate::dispatcher::resolve_score_names(&mut params, &song.canonical.session.arrangement);
        Ok((song, serde_json::from_value(params).map_err(encoding)?))
    }

    fn start_render(
        &self,
        song: RenderSong,
        options: Option<RenderOptions>,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let RenderSong {
            canonical: current,
            warnings: song_warnings,
        } = song;
        let session = current.session;
        let work = current.work;
        let project_id = current.project_id;
        let source_revision = current.history.head.number;
        let options = options.unwrap_or_default();
        let data_root = self.data_root.clone();
        let library_db = self.library_db.clone();
        let built_in_instruments = Arc::clone(&self.built_in_instruments);
        let worker = self.render_worker.clone();
        let instrument_cache = self.instrument_cache.clone();
        let jobs = self.jobs.clone();
        let (id, status) = jobs.start(JobKind::Render);
        let Some(cancelled) = jobs.cancellation_flag(&id) else {
            return Err(command_error("render job could not be registered"));
        };
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        jobs.spawn_worker(&id, "riffra-render-job", move || {
            worker_jobs.set_running(&job_id, "Rendering the canonical arrangement.");
            match render::render_timeline_with_project_cancellation(
                &worker,
                render::TimelineRenderContext {
                    library_db: library_db.clone(),
                    built_in_instruments: built_in_instruments.as_ref(),
                    instrument_cache: &instrument_cache,
                    session: &session,
                    work: &work,
                    project_id: Some(&project_id),
                    source_revision: Some(source_revision),
                    created_at_ms: riffra_core::now_ms(),
                    options,
                    scope: None,
                    song_warnings,
                },
                cancelled.as_ref(),
                |p, m| worker_jobs.set_progress(&job_id, p, m),
            ) {
                Ok(pending) => match serde_json::to_value(&pending.result) {
                    Ok(value) => {
                        let mut output = pending.output;
                        worker_jobs.complete_if_not_cancelled(
                            &job_id,
                            value,
                            render::completion_message("render", &pending.result.pacing),
                            move || output.commit(),
                        );
                    }
                    Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error.to_string()),
                },
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        })
        .map_err(|error| {
            jobs.fail(&id, error.clone());
            command_error(format!("render job could not start: {error}"))
        })?;
        jobs::to_background_status(status).map_err(command_error)
    }

    fn start_analysis_levels(
        &self,
        params: riffra_api::params::AnalysisLevelsParams,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let jobs = self.jobs.clone();
        let render_access = jobs.lock_render_access().map_err(command_error)?;
        let render_id = params.render_id.clone();
        let plan = analysis::levels::prepare(&self.data_root, params)
            .map_err(|error| ProtocolError::new(ErrorCode::InvalidRequest, error))?;
        let (id, status) = jobs.start_analysis_levels(render_id);
        drop(render_access);
        let cancelled = jobs
            .cancellation_flag(&id)
            .ok_or_else(|| command_error("analysis job could not be registered"))?;
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        let data_root = self.data_root.clone();
        if let Err(error) = jobs.spawn_worker(&id, "riffra-analysis-levels-job", move || {
            worker_jobs.set_running(&job_id, "Measuring saved Render levels.");
            match analysis::levels::measure(plan, &cancelled, |p, m| {
                worker_jobs.set_progress(&job_id, p, m)
            })
            .and_then(|result| jobs::serialize_result(&result))
            {
                Ok(value) => worker_jobs.complete(&job_id, value, "Render levels measured."),
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        }) {
            jobs.fail(&id, error.clone());
            return Err(command_error(error));
        }
        jobs::to_background_status(status).map_err(command_error)
    }

    fn start_analysis_measure(
        &self,
        params: riffra_api::params::AnalysisMeasureParams,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let jobs = self.jobs.clone();
        let render_access = params
            .render_id
            .as_ref()
            .map(|_| jobs.lock_render_access())
            .transpose()
            .map_err(command_error)?;
        let sources =
            analysis::measurement_sources(&self.data_root, &params).map_err(command_error)?;
        let (id, status) = jobs.start_analysis_measure(params.render_id.clone());
        drop(render_access);
        let cancelled = jobs
            .cancellation_flag(&id)
            .ok_or_else(|| command_error("analysis job could not be registered"))?;
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        let data_root = self.data_root.clone();
        if let Err(error) = jobs.spawn_worker(&id, "riffra-analysis-measure-job", move || {
            worker_jobs.set_running(&job_id, "Measuring existing WAV files.");
            match analysis::measure_sources(sources, params, &cancelled, |p, m| {
                worker_jobs.set_progress(&job_id, p, m)
            })
            .and_then(|result| jobs::serialize_result(&result))
            {
                Ok(value) => worker_jobs.complete(&job_id, value, "WAV measurements completed."),
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        }) {
            jobs.fail(&id, error.clone());
            return Err(command_error(error));
        }
        jobs::to_background_status(status).map_err(command_error)
    }

    fn start_render_remix(
        &self,
        song: RenderSong,
        params: riffra_api::params::RenderRemixParams,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let RenderSong {
            canonical: current,
            warnings: song_warnings,
        } = song;
        let jobs = self.jobs.clone();
        let render_access = jobs.lock_render_access().map_err(command_error)?;
        let prepared =
            render::prepare_remix(&self.data_root, &current.session, &current.work, &params)
                .map_err(|error| ProtocolError::new(ErrorCode::InvalidRequest, error))?;
        let (id, status) = jobs.start(JobKind::Render);
        drop(render_access);
        let Some(cancelled) = jobs.cancellation_flag(&id) else {
            return Err(command_error("remix job could not be registered"));
        };
        let data_root = self.data_root.clone();
        let library_db = self.library_db.clone();
        let built_in_instruments = Arc::clone(&self.built_in_instruments);
        let worker = self.render_worker.clone();
        let instrument_cache = self.instrument_cache.clone();
        let project_id = current.project_id;
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        jobs.spawn_worker(&id, "riffra-render-remix-job", move || {
            worker_jobs.set_running(&job_id, "Rendering the mix from stems.");
            match render::render_remix_with_cancellation(
                &worker,
                render::RemixRenderRequest {
                    prepared: &prepared,
                    library_db: &library_db,
                    built_in_instruments: built_in_instruments.as_ref(),
                    instrument_cache: &instrument_cache,
                    project_id: &project_id,
                    created_at_ms: riffra_core::now_ms(),
                    song_warnings,
                },
                cancelled.as_ref(),
                |p, m| worker_jobs.set_progress(&job_id, p, m),
            ) {
                Ok(pending) => match serde_json::to_value(&pending.result) {
                    Ok(value) => {
                        let mut output = pending.output;
                        worker_jobs.complete_if_not_cancelled(
                            &job_id,
                            value,
                            render::completion_message("remix", &pending.result.pacing),
                            move || output.commit(),
                        );
                    }
                    Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error.to_string()),
                },
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        })
        .map_err(|error| {
            jobs.fail(&id, error.clone());
            command_error(format!("remix job could not start: {error}"))
        })?;
        jobs::to_background_status(status).map_err(command_error)
    }

    fn start_render_capture(
        &self,
        song: RenderSong,
        params: riffra_api::params::RenderCaptureParams,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let RenderSong {
            canonical: current,
            warnings: song_warnings,
        } = song;
        render::validate_capture_params(&current.session, &current.work, &params)
            .map_err(|error| ProtocolError::new(ErrorCode::InvalidRequest, error))?;
        let data_root = self.data_root.clone();
        let library_db = self.library_db.clone();
        let built_in_instruments = Arc::clone(&self.built_in_instruments);
        let worker = self.render_worker.clone();
        let instrument_cache = self.instrument_cache.clone();
        let jobs = self.jobs.clone();
        let (id, status) = jobs.start(JobKind::RenderCapture);
        let Some(cancelled) = jobs.cancellation_flag(&id) else {
            return Err(command_error("capture job could not be registered"));
        };
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        jobs.spawn_worker(&id, "riffra-render-capture-job", move || {
            worker_jobs.set_running(&job_id, "Capturing canonical arrangement outputs.");
            match render::render_capture_with_cancellation(
                &worker,
                render::CaptureRenderContext {
                    library_db: library_db.clone(),
                    built_in_instruments: built_in_instruments.as_ref(),
                    instrument_cache: &instrument_cache,
                    session: &current.session,
                    work: &current.work,
                    project_id: &current.project_id,
                    source_revision: current.history.head.number,
                    created_at_ms: riffra_core::now_ms(),
                    params,
                    song_warnings,
                },
                cancelled.as_ref(),
                |p, m| worker_jobs.set_progress(&job_id, p, m),
            ) {
                Ok(pending) => match jobs::serialize_result(&pending.result) {
                    Ok(value) => {
                        let mut output = pending.output;
                        worker_jobs.complete_if_not_cancelled(
                            &job_id,
                            value,
                            render::completion_message("capture", &pending.result.pacing),
                            move || output.commit(),
                        );
                    }
                    Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
                },
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        })
        .map_err(|error| {
            jobs.fail(&id, error.clone());
            command_error(format!("capture job could not start: {error}"))
        })?;
        jobs::to_background_status(status).map_err(command_error)
    }

    fn start_render_stems(
        &self,
        song: RenderSong,
        params: riffra_api::params::RenderStemsParams,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let RenderSong {
            canonical: current,
            warnings: song_warnings,
        } = song;
        let selection =
            render::select_stem_tracks(&current.session, params.all_tracks, &params.track_ids)
                .map_err(command_error)?;
        let data_root = self.data_root.clone();
        let library_db = self.library_db.clone();
        let built_in_instruments = Arc::clone(&self.built_in_instruments);
        let worker = self.render_worker.clone();
        let instrument_cache = self.instrument_cache.clone();
        let jobs = self.jobs.clone();
        let (id, status) = jobs.start(JobKind::RenderStems);
        let Some(cancelled) = jobs.cancellation_flag(&id) else {
            return Err(command_error("render stems job could not be registered"));
        };
        let job_id = id.clone();
        let worker_jobs = jobs.clone();
        jobs.spawn_worker(&id, "riffra-render-stems-job", move || {
            worker_jobs.set_running(
                &job_id,
                "Rendering aligned stems for the canonical arrangement.",
            );
            match render::render_stems_with_cancellation(
                &worker,
                render::StemRenderContext {
                    library_db: library_db.clone(),
                    built_in_instruments: built_in_instruments.as_ref(),
                    instrument_cache: &instrument_cache,
                    session: &current.session,
                    work: &current.work,
                    project_id: &current.project_id,
                    source_revision: current.history.head.number,
                    created_at_ms: riffra_core::now_ms(),
                    selection,
                    range: params.range,
                    output_directory: params.output_directory,
                    song_warnings,
                },
                cancelled.as_ref(),
                |p, m| worker_jobs.set_progress(&job_id, p, m),
            ) {
                Ok(pending) => match jobs::serialize_result(&pending.result) {
                    Ok(value) => {
                        let mut output = pending.output;
                        worker_jobs.complete_if_not_cancelled(
                            &job_id,
                            value,
                            render::completion_message("stem render", &pending.result.pacing),
                            move || output.commit(),
                        );
                    }
                    Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
                },
                Err(error) => jobs::fail(&worker_jobs, &data_root, &job_id, error),
            }
        })
        .map_err(|error| {
            jobs.fail(&id, error.clone());
            command_error(format!("render stems job could not start: {error}"))
        })?;
        jobs::to_background_status(status).map_err(command_error)
    }

    pub(crate) fn finalize_commit<T>(
        &self,
        committed: riffra_host::open_project::Committed<T>,
        options: PublishOptions,
    ) -> (ArrangementMutationResult, T) {
        self.finalize_commit_inner(committed, options, None)
    }

    pub(super) fn converge_plugin_program(
        &self,
        writer: riffra_host::open_project::ProjectWriter<'_>,
        project_id: &str,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
        program_mutation: ArrangementMutationResult,
        captured: riffra_engine::CapturedPluginState,
    ) -> Result<ArrangementMutationResult, ProtocolError> {
        let program_head = program_mutation.canonical.history.head.number;
        let program_revision = program_mutation.canonical.session.arrangement.revision;
        let current_canonical = writer.project().core.canonical_state();
        let generation = self.runtime_generation();
        let device_changed = self
            .plugin_observations
            .timeline_observation_stale(owner, device_id, program_revision, generation)
            .map_err(|error| command_error(error.to_string()))?;
        if current_canonical.project_id != project_id || device_changed {
            return Ok(program_mutation);
        }
        let convergence_source = riffra_core::CommitSource {
            replace_head: Some(program_head),
            ..writer.source().clone()
        };
        let owner = owner.clone();
        let device_id = device_id.clone();
        let edit_token = captured.edit_token;
        let publish = |_: &riffra_host::open_project::ProjectWriter<'_>,
                       committed: riffra_host::open_project::Committed<()>| {
            self.finalize_plugin_observation_commit(
                committed,
                PublishOptions::RUNTIME,
                owner.clone(),
                device_id.clone(),
                edit_token,
            )
            .0
        };
        let mut context = self.session_context(
            Some(writer),
            current_canonical,
            &publish,
            &convergence_source,
        )?;
        let (converged, _) = context
            .commit_and_wait_projection(|mut app| {
                app.converge_plugin_state(
                    &owner,
                    &device_id,
                    captured.state.parameter_values.clone(),
                    captured.state.state_data.clone(),
                )
            })
            .map_err(|error| error.protocol_error())?;
        Ok(converged)
    }

    /// Publishes a commit that acknowledges a native plugin edit token. The
    /// token is recorded after the common changed-device clearing so the
    /// resulting projection carries it without clearing the rack's own state.
    pub(crate) fn finalize_plugin_observation_commit<T>(
        &self,
        committed: riffra_host::open_project::Committed<T>,
        options: PublishOptions,
        owner: riffra_core::EffectOwner,
        device_id: riffra_core::DeviceId,
        edit_token: u64,
    ) -> (ArrangementMutationResult, T) {
        self.finalize_commit_inner(committed, options, Some((owner, device_id, edit_token)))
    }

    fn finalize_commit_inner<T>(
        &self,
        committed: riffra_host::open_project::Committed<T>,
        options: PublishOptions,
        acknowledged: Option<(riffra_core::EffectOwner, riffra_core::DeviceId, u64)>,
    ) -> (ArrangementMutationResult, T) {
        let riffra_host::open_project::Committed {
            snapshot,
            value,
            previous_session,
        } = committed;
        let canonical = snapshot.canonical.clone();
        let observation_result = (|| -> Result<(), String> {
            let generation = self.runtime_generation();
            let changed = super::observations::changed_timeline_devices(
                &previous_session,
                &canonical.session,
            );
            let clear: Vec<_> = changed
                .into_iter()
                .filter(|(owner, device_id)| {
                    !acknowledged
                        .as_ref()
                        .is_some_and(|(kept_owner, kept_device, _)| {
                            kept_owner == owner && kept_device == device_id
                        })
                })
                .collect();
            self.plugin_observations
                .clear_timeline_devices(&clear, canonical.session.arrangement.revision, generation)
                .map_err(|error| error.to_string())?;
            if let Some((owner, device_id, edit_token)) = acknowledged {
                self.plugin_observations
                    .record_timeline_token(owner, device_id, edit_token, generation)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        })();
        library::index::refresh(
            &self.library_db,
            &canonical.project_id,
            &canonical.session,
            &canonical.work,
        );
        self.events
            .emit(HostEvent::CanonicalStateChanged(canonical.clone()));
        let mutation = match observation_result {
            Err(message) => {
                self.runtime.fail_projection(message.clone());
                ArrangementMutationResult {
                    canonical: crate::client_state::canonical_state(canonical),
                    projection: ArrangementProjectionOutcome::Failed { message },
                    created_entity_ids: Default::default(),
                }
            }
            Ok(()) if options.project_runtime => {
                // During an audition the commit's projection only updates the
                // canonical intent, so ending the audition afterwards projects
                // the new revision once, and a work state commit never
                // interrupts the audition.
                context::project_committed(canonical, self)
            }
            Ok(()) => ArrangementMutationResult {
                canonical: crate::client_state::canonical_state(canonical),
                projection: ArrangementProjectionOutcome::NotRequired,
                created_entity_ids: Default::default(),
            },
        };
        self.end_audition_for_revision(mutation.canonical.history.head.number);
        if options.project_runtime {
            self.schedule_audition_rebuild();
        }
        self.notify_score_watch();
        (mutation, value)
    }

    /// Rebuilds a running audition after the writer is no longer held.
    fn schedule_audition_rebuild(&self) {
        let has_audition = self
            .audition
            .lock()
            .is_ok_and(|audition| audition.is_some());
        if !has_audition {
            return;
        }
        let Some(host) = self.owner() else {
            return;
        };
        let revision = self.audition_rebuild.fetch_add(1, Ordering::AcqRel) + 1;
        if let Err(error) = std::thread::Builder::new()
            .name("riffra-audition-rebuild".into())
            .spawn(move || host.rebuild_audition(revision))
        {
            tracing::warn!(%error, "audition rebuild could not be scheduled");
        }
    }
}

/// Which Host-side effects a commit publishes.
pub(crate) struct PublishOptions {
    /// Whether the commit also requests a runtime projection and rebuilds a
    /// running audition.
    pub(crate) project_runtime: bool,
}

impl PublishOptions {
    pub(crate) const RUNTIME: Self = Self {
        project_runtime: true,
    };
    pub(crate) const PERSISTENCE_ONLY: Self = Self {
        project_runtime: false,
    };
}

fn mutation_output(mutation: ArrangementMutationResult) -> (ControlOutput, u64) {
    let sequence = mutation.canonical.sequence;
    (ControlOutput::ArrangementMutation(mutation), sequence)
}

fn adapter_mutation(
    mutation: Result<ArrangementMutationResult, crate::session::adapter::AdapterError>,
) -> Result<(ControlOutput, u64), ProtocolError> {
    mutation
        .map(mutation_output)
        .map_err(|error| error.protocol_error())
}

fn audio_status(
    status: riffra_engine::NativeAudioResult<AudioStatus>,
) -> Result<ControlOutput, ProtocolError> {
    Ok(ControlOutput::AudioStatus(Box::new(
        status.map_err(audio_error)?,
    )))
}

pub(super) fn command_error(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::CommandFailed, message)
}

pub(super) fn runtime_unavailable(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::RuntimeUnavailable, message)
}

pub(super) fn runtime_error(error: RuntimeError) -> ProtocolError {
    match error {
        RuntimeError::RuntimeUnavailable(message) => {
            ProtocolError::new(ErrorCode::RuntimeUnavailable, message).with_details(
                serde_json::json!({
                    "domain": "runtime",
                    "kind": "runtimeUnavailable",
                    "operation": "runtime",
                }),
            )
        }
        RuntimeError::ShuttingDown => {
            ProtocolError::new(ErrorCode::RuntimeUnavailable, "runtime is shutting down")
                .with_details(serde_json::json!({
                    "domain": "runtime",
                    "kind": "shuttingDown",
                    "operation": "runtime.shutdown",
                }))
        }
        RuntimeError::Native {
            kind,
            message,
            operation,
            details,
        } => {
            let code = match kind.as_str() {
                "deviceLost" | "transportLost" | "process" | "safeMode" => {
                    ErrorCode::RuntimeUnavailable
                }
                _ => ErrorCode::CommandFailed,
            };
            crate::protocol::native_error_protocol(
                code,
                riffra_engine::audio::NativeErrorDescriptor {
                    kind,
                    message,
                    operation: Some(operation),
                    details: details.map(|value| *value),
                },
            )
        }
        RuntimeError::Timeout { message } => {
            ProtocolError::new(ErrorCode::CommandFailed, message.clone()).with_details(
                serde_json::json!({
                    "domain": "runtime",
                    "kind": "projectionTimeout",
                    "operation": "runtime.projection.prepare",
                }),
            )
        }
        RuntimeError::TransportLost { message } => {
            ProtocolError::new(ErrorCode::RuntimeUnavailable, message.clone()).with_details(
                serde_json::json!({
                    "domain": "runtime",
                    "kind": "transportLost",
                    "operation": "runtime.transport",
                }),
            )
        }
        RuntimeError::GenerationChanged { expected, actual } => ProtocolError::new(
            ErrorCode::RuntimeUnavailable,
            format!("runtime generation changed (expected {expected}, actual {actual})"),
        )
        .with_details(serde_json::json!({
            "domain": "runtime",
            "kind": "generationChanged",
            "operation": "runtime.generation",
            "expected": expected,
            "actual": actual,
        })),
        RuntimeError::Superseded { message } => {
            ProtocolError::new(ErrorCode::CommandFailed, message).with_details(serde_json::json!({
                "domain": "runtime",
                "kind": "superseded",
                "operation": "runtime.projection",
            }))
        }
        RuntimeError::Cancelled { message } => {
            ProtocolError::new(ErrorCode::CommandFailed, message).with_details(serde_json::json!({
                "domain": "runtime",
                "kind": "cancelled",
                "operation": "runtime.transport",
            }))
        }
        RuntimeError::NativeRejected(message) => {
            ProtocolError::new(ErrorCode::CommandFailed, message).with_details(serde_json::json!({
                "domain": "runtime",
                "kind": "projectionRejected",
                "operation": "runtime.projection.prepare",
            }))
        }
        RuntimeError::Internal(message) => ProtocolError::new(ErrorCode::CommandFailed, message)
            .with_details(serde_json::json!({
                "domain": "runtime",
                "kind": "internal",
                "operation": "runtime",
            })),
    }
}

pub(super) fn audio_error(error: riffra_engine::NativeAudioError) -> ProtocolError {
    crate::protocol::native_audio_error(&error)
}

/// Returns the plugin device that holds a resident plugin instance.
fn canonical_plugin_device<'a>(
    canonical: &'a CanonicalState,
    owner: &riffra_core::EffectOwner,
    device_id: &riffra_core::DeviceId,
) -> Result<&'a riffra_core::Vst3Plugin, ProtocolError> {
    let device = canonical
        .session
        .arrangement
        .device(owner, device_id)
        .map_err(|error| command_error(error.to_string()))?;
    if device.internal_effect().is_some() {
        return Err(command_error(
            "native effects do not expose VST3 plugin controls",
        ));
    }
    let plugin = device
        .plugin()
        .ok_or_else(|| command_error("built-in instruments do not expose VST3 plugin controls"))?;
    if matches!(device, riffra_core::DeviceRef::Instrument(_)) && device.bypassed() {
        return Err(command_error(BYPASSED_DEVICE_MESSAGE));
    }
    Ok(plugin)
}

/// Rejects a device that cannot serve a plugin operation because it is absent
/// from the runtime graph.
fn ensure_live_device(
    canonical: &CanonicalState,
    owner: &riffra_core::EffectOwner,
    device_id: &riffra_core::DeviceId,
) -> Result<(), ProtocolError> {
    canonical_plugin_device(canonical, owner, device_id).map(|_| ())
}

fn canonical_device_inspection(
    canonical: &CanonicalState,
    owner: &riffra_core::EffectOwner,
    device_id: &riffra_core::DeviceId,
) -> Result<Option<DeviceInspection>, ProtocolError> {
    let device = canonical
        .session
        .arrangement
        .device(owner, device_id)
        .map_err(|error| command_error(error.to_string()))?;
    match device {
        riffra_core::DeviceRef::Instrument(instrument) if instrument.as_vst3().is_none() => {
            Ok(Some(DeviceInspection {
                id: instrument.id.clone(),
                name: instrument.name.clone(),
                source: "builtin".into(),
                bypassed: instrument.bypassed,
                capabilities: DeviceCapabilities::default(),
                parameter_count: 0,
                state_persisted: false,
            }))
        }
        riffra_core::DeviceRef::Effect(effect) => Ok(effect
            .as_internal()
            .map(|internal| crate::dispatcher::internal_effect_inspection(effect, internal))),
        riffra_core::DeviceRef::Instrument(_) => Ok(None),
    }
}

/// Returns the parameters of a native effect without querying the runtime.
fn canonical_internal_parameters(
    canonical: &CanonicalState,
    owner: &riffra_core::EffectOwner,
    device_id: &riffra_core::DeviceId,
) -> Result<Option<Vec<DeviceParameterInfo>>, ProtocolError> {
    Ok(
        crate::dispatcher::internal_effect_device(&canonical.session.arrangement, owner, device_id)
            .map_err(command_error)?
            .map(|(_, effect)| crate::dispatcher::internal_effect_parameters(effect)),
    )
}

fn plugin_state_snapshot(
    data_root: &std::path::Path,
    plugin_path: &str,
    state: RuntimePluginState,
) -> Result<PluginStateSnapshot, ProtocolError> {
    let plugin = riffra_catalog::plugins::validated_entry_at_path(data_root, plugin_path)
        .map_err(command_error)?;
    let plugin_identifier = plugin.identifier.ok_or_else(|| {
        command_error(format!(
            "plugin catalog entry has no stable identifier: {plugin_path}"
        ))
    })?;
    let snapshot = PluginStateSnapshot {
        schema_version: 2,
        plugin_identifier,
        plugin_path: plugin_path.into(),
        parameter_values: state.parameter_values,
        state_data: state.state_data,
    };
    if snapshot
        .parameter_values
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err(command_error(
            "Native plugin state contained a non-finite parameter value",
        ));
    }
    Ok(snapshot)
}

fn plugin_state_value(state: &PluginStateSnapshot) -> RuntimePluginState {
    RuntimePluginState {
        state_data: state.state_data.clone(),
        parameter_values: state.parameter_values.clone(),
        program_index: None,
    }
}

fn resolve_plugin_preset(
    presets: &[PluginPresetInfo],
    name: Option<&str>,
    index: Option<u32>,
) -> Result<u32, ProtocolError> {
    if let Some(index) = index {
        if presets.iter().any(|preset| preset.index == index) {
            return Ok(index);
        }
        return Err(command_error(format!(
            "plugin preset is not registered: {index}"
        )));
    }
    let name = name.expect("preset name or index was validated");
    let matches = presets
        .iter()
        .filter(|preset| preset.name == name)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [preset] => Ok(preset.index),
        [] => Err(command_error(format!(
            "plugin preset is not registered: {name}"
        ))),
        _ => Err(command_error(format!(
            "plugin preset name is ambiguous: {name}"
        ))),
    }
}

#[derive(Debug)]
struct ResolvedInstrumentPreview {
    definition_json: String,
    definition_base_dir: PathBuf,
    preview: InstrumentPreviewDefinition,
}

fn resolve_instrument_preview(
    data_root: &std::path::Path,
    sonalloy: &std::path::Path,
    built_in_instruments: &BuiltInInstrumentCatalog,
    instrument_id: &str,
) -> Result<ResolvedInstrumentPreview, ProtocolError> {
    if let Some(preset_id) = instrument_id.strip_prefix("builtin:") {
        let definition = built_in_instruments
            .resolve(preset_id)
            .map_err(command_error)?;
        return Ok(ResolvedInstrumentPreview {
            definition_json: definition.definition_json.clone(),
            definition_base_dir: definition.base_dir.clone(),
            preview: definition.summary.preview.clone(),
        });
    }
    if instrument_id.starts_with("user:") {
        let instrument = UserInstrumentStore::new(data_root, sonalloy)
            .resolve(instrument_id)
            .map_err(command_error)?;
        let preview = instrument.preview.ok_or_else(|| {
            command_error(format!(
                "instrument '{instrument_id}' does not have a preview"
            ))
        })?;
        return Ok(ResolvedInstrumentPreview {
            definition_json: instrument.definition_json,
            definition_base_dir: instrument.package_root,
            preview,
        });
    }
    Err(command_error(format!(
        "instrument preview requires a builtin: or user: instrument ID: {instrument_id}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::HostBootstrap;
    use riffra_control::{
        HelloRequest, HelloResponse, LocalHostClient, LocalHostRegistry, RequestOrigin,
        endpoint_path, read_endpoint, transport,
    };
    use riffra_core::new_instance_id;

    #[test]
    fn resolves_builtin_and_user_previews_with_their_resource_base_directories() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-preview-resolution-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let builtin_root = data_root.join("built-in-instruments");
        let builtin_package = builtin_root.join("01-bass");
        std::fs::create_dir_all(&builtin_package).unwrap();
        std::fs::write(builtin_package.join("definition.json"), br#"{}"#).unwrap();
        std::fs::write(
            builtin_root.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[{"id":"01-bass","name":"Bass","author":"Riffra","description":"Low","category":"Bass","tags":["Low"],"recommendedRange":{"minMidi":36,"maxMidi":84},"preview":{"tempoBpm":120,"ticksPerBeat":480,"timeSignature":{"numerator":4,"denominator":4},"lengthTicks":1920,"notes":[{"tick":0,"durationTicks":480,"note":48,"velocity":100}]},"definitionPath":"01-bass/definition.json","resourceBasePath":"01-bass"}]}"#,
        )
        .unwrap();
        let user_uuid = new_instance_id();
        let user_id = format!("user:{user_uuid}");
        let user_package = data_root.join("instruments/user").join(&user_uuid);
        std::fs::create_dir_all(&user_package).unwrap();
        let user_definition = r#"{"metadata":{"name":"Glass Current","preview":{"tempo_bpm":100,"ticks_per_beat":480,"time_signature":{"numerator":4,"denominator":4},"length_ticks":1920,"notes":[{"tick":0,"duration_ticks":480,"note":60,"velocity":96}]}}}"#;
        std::fs::write(user_package.join("definition.json"), user_definition).unwrap();
        std::fs::write(
            user_package.join(".riffra-instrument.json"),
            serde_json::json!({
                "formatVersion": 1,
                "instrumentId": user_id.clone(),
                "definitionPath": "definition.json",
                "createdAtMs": 1,
                "updatedAtMs": 1
            })
            .to_string(),
        )
        .unwrap();
        let sonalloy = data_root.join("sonalloy");
        let catalog = BuiltInInstrumentCatalog::load(&builtin_root).unwrap();

        let builtin =
            resolve_instrument_preview(&data_root, &sonalloy, &catalog, "builtin:01-bass").unwrap();
        assert_eq!(builtin.definition_base_dir, builtin_package);
        assert_eq!(builtin.preview.tempo_bpm, 120.0);

        let user = resolve_instrument_preview(&data_root, &sonalloy, &catalog, &user_id).unwrap();
        assert_eq!(user.definition_base_dir, user_package);
        assert_eq!(user.definition_json, user_definition);
        assert_eq!(user.preview.tempo_bpm, 100.0);

        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn rejects_user_preview_requests_without_a_preview() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-preview-missing-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let user_uuid = new_instance_id();
        let user_id = format!("user:{user_uuid}");
        let package = data_root.join("instruments/user").join(&user_uuid);
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("definition.json"),
            br#"{"metadata":{"name":"Haze Chord"}}"#,
        )
        .unwrap();
        std::fs::write(
            package.join(".riffra-instrument.json"),
            serde_json::json!({
                "formatVersion": 1,
                "instrumentId": user_id.clone(),
                "definitionPath": "definition.json",
                "createdAtMs": 1,
                "updatedAtMs": 1
            })
            .to_string(),
        )
        .unwrap();
        let sonalloy = data_root.join("sonalloy");
        let catalog =
            BuiltInInstrumentCatalog::load(crate::test_support::prepare_built_in_resource_root(
                &data_root.join("built-in-instruments"),
            ))
            .unwrap();

        let error =
            resolve_instrument_preview(&data_root, &sonalloy, &catalog, &user_id).unwrap_err();
        assert!(error.message.contains(&user_id));
        assert!(error.message.contains("does not have a preview"));

        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn instrument_library_commands_preserve_canonical_state() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-instrument-library-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let preset_root = data_root.join("built-in-instruments").join("01-bass");
        std::fs::create_dir_all(&preset_root).unwrap();
        std::fs::write(preset_root.join("definition.json"), br#"{}"#).unwrap();
        std::fs::write(
            preset_root.parent().unwrap().join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[{"id":"01-bass","name":"Bass","author":"Riffra","description":"Low","category":"Bass","tags":["Low"],"recommendedRange":{"minMidi":36,"maxMidi":84},"preview":{"tempoBpm":120,"ticksPerBeat":480,"timeSignature":{"numerator":4,"denominator":4},"lengthTicks":1920,"notes":[{"tick":0,"durationTicks":480,"note":48,"velocity":100}]},"definitionPath":"01-bass/definition.json","resourceBasePath":"01-bass"}]}"#,
        )
        .unwrap();
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: preset_root.parent().unwrap().to_path_buf(),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let before = host.canonical_state().unwrap();

        let dispatch = |command: &str, params: serde_json::Value| {
            let response = host.dispatch_control(ControlRequest::new(
                command,
                RequestOrigin::Agent,
                command,
                params,
            ));
            assert!(response.ok, "{command}: {:?}", response.error);
            assert_eq!(response.sequence, Some(0), "{command}");
            response.result.unwrap().value
        };

        let listed: Vec<riffra_api::output::InstrumentLibraryItem> =
            serde_json::from_value(dispatch("library.instrument.list", serde_json::json!({})))
                .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "builtin:01-bass");

        let favorite: riffra_api::output::InstrumentLibraryItem = serde_json::from_value(dispatch(
            "library.instrument.favorite.set",
            serde_json::json!({"instrumentId":"builtin:01-bass","favorite":true}),
        ))
        .unwrap();
        assert!(favorite.favorite);

        let fixed_category = host.dispatch_control(ControlRequest::new(
            "library.instrument.category.set",
            RequestOrigin::Agent,
            "library.instrument.category.set",
            serde_json::json!({"instrumentId":"builtin:01-bass","category":"Lead"}),
        ));
        assert!(!fixed_category.ok);

        let tagged: riffra_api::output::InstrumentLibraryItem = serde_json::from_value(dispatch(
            "library.instrument.tags.set",
            serde_json::json!({"instrumentId":"builtin:01-bass","tags":["Verse","verse"," Lead "]}),
        ))
        .unwrap();
        assert_eq!(tagged.user_tags, ["Lead", "Verse"]);

        let created: riffra_api::output::InstrumentCollection = serde_json::from_value(dispatch(
            "library.instrument.collection.create",
            serde_json::json!({"name":"Live Set"}),
        ))
        .unwrap();
        let member: riffra_api::output::InstrumentLibraryItem = serde_json::from_value(dispatch(
            "library.instrument.collection.membership.set",
            serde_json::json!({"collectionId":created.id,"instrumentId":"builtin:01-bass","included":true}),
        ))
        .unwrap();
        assert_eq!(member.collection_ids, [created.id]);

        let renamed: riffra_api::output::InstrumentCollection = serde_json::from_value(dispatch(
            "library.instrument.collection.rename",
            serde_json::json!({"id":created.id,"name":"Rehearsal"}),
        ))
        .unwrap();
        assert_eq!(renamed.name, "Rehearsal");
        let collections: Vec<riffra_api::output::InstrumentCollection> = serde_json::from_value(
            dispatch("library.instrument.collection.list", serde_json::json!({})),
        )
        .unwrap();
        assert_eq!(collections, [renamed]);

        let removed: riffra_api::output::InstrumentLibraryItem = serde_json::from_value(dispatch(
            "library.instrument.collection.membership.set",
            serde_json::json!({"collectionId":created.id,"instrumentId":"builtin:01-bass","included":false}),
        ))
        .unwrap();
        assert!(removed.collection_ids.is_empty());
        let deleted = dispatch(
            "library.instrument.collection.delete",
            serde_json::json!({"id":created.id}),
        );
        assert!(deleted.is_null());
        let collections: Vec<riffra_api::output::InstrumentCollection> = serde_json::from_value(
            dispatch("library.instrument.collection.list", serde_json::json!({})),
        )
        .unwrap();
        assert!(collections.is_empty());

        assert_eq!(host.canonical_state().unwrap(), before);
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn live_host_rejects_project_bound_request_without_expected_project_id() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-missing-project-id-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();

        let response = host.dispatch_control(ControlRequest::new(
            "missing-project-id",
            RequestOrigin::Agent,
            "track.add",
            serde_json::json!({"name": "Rejected", "kind": "instrument"}),
        ));

        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(
            error.message,
            "expectedProjectId is required for Project-bound commands"
        );
        assert_eq!(
            host.canonical_state()
                .unwrap()
                .session
                .arrangement
                .tracks
                .len(),
            0
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn safe_mode_host_publishes_endpoint_and_handles_attached_mutation() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-host-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        std::fs::create_dir_all(data_root.join("renders/render-inaccessible/render.json")).unwrap();
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let expected_project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let descriptor = read_endpoint(&data_root).unwrap();
        let history = host.dispatch_control(ControlRequest::new(
            "history",
            RequestOrigin::Agent,
            "render.list",
            serde_json::json!({}),
        ));
        assert!(history.ok);
        let ControlOutput::RenderList(renders) =
            ControlOutput::try_from(history.result.unwrap()).unwrap()
        else {
            panic!("render.list returns history diagnostics");
        };
        assert_eq!(renders.len(), 1);
        assert!(!renders[0].diagnostics.is_empty());

        {
            let mut stream = transport::connect(descriptor.endpoint()).unwrap();
            transport::write_frame(&mut stream, &HelloRequest::new()).unwrap();
            let hello: HelloResponse = transport::read_frame(&mut stream).unwrap();
            assert_eq!(hello.instance_id, descriptor.instance_id);

            transport::write_frame(
                &mut stream,
                &ControlRequest::new(
                    "session-get",
                    RequestOrigin::Agent,
                    "session.get",
                    serde_json::json!({}),
                )
                .with_expected_project_id(expected_project_id.clone()),
            )
            .unwrap();
            let session_response: ControlResponse = transport::read_frame(&mut stream).unwrap();
            assert!(session_response.ok);
            assert_eq!(session_response.sequence, Some(0));
            assert_eq!(
                session_response
                    .result
                    .as_ref()
                    .map(|result| result.result_type.as_str()),
                Some("session")
            );

            let request = ControlRequest::new(
                "host-test",
                RequestOrigin::Agent,
                "track.add",
                serde_json::json!({"name": "Synth", "kind": "instrument"}),
            )
            .with_expected_project_id(expected_project_id);
            transport::write_frame(&mut stream, &request).unwrap();
            let response: ControlResponse = transport::read_frame(&mut stream).unwrap();
            assert!(response.ok);
            assert_eq!(response.sequence, Some(1));
        }

        assert_eq!(
            host.bootstrap().unwrap().runtime_projection.state,
            riffra_api::output::RuntimeProjectionState::Idle
        );
        host.shutdown();
        assert!(!endpoint_path(&data_root).exists());
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn host_info_returns_the_lightweight_selector_payload() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-info-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let client = LocalHostClient::connect_data_root(&data_root).unwrap();

        let response = client
            .request(&ControlRequest::new(
                "info",
                RequestOrigin::Agent,
                "host.info",
                serde_json::json!({}),
            ))
            .unwrap();

        assert!(response.ok);
        let info = response.result.unwrap().value;
        assert_eq!(info["instanceId"], host.identity().instance_id);
        assert_eq!(info["pid"], host.identity().pid);
        assert_eq!(info["dataRoot"], data_root.to_string_lossy().into_owned());
        assert!(info["projectName"].is_null());
        assert_eq!(info["safeMode"], true);
        assert_eq!(info["runtimeState"], "offline");

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn shared_client_receives_bootstrap_and_canonical_events() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-client-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let client = LocalHostClient::connect_data_root(&data_root).unwrap();
        let mut events = client.open_event_stream().unwrap();

        let bootstrap = client
            .request(&ControlRequest::new(
                "bootstrap",
                RequestOrigin::Agent,
                "host.bootstrap",
                serde_json::json!({}),
            ))
            .unwrap();
        assert!(bootstrap.ok);
        let bootstrap: HostBootstrap =
            serde_json::from_value(bootstrap.result.unwrap().value).unwrap();
        assert_eq!(bootstrap.canonical.sequence, 0);
        let expected_project_id = bootstrap.project_state.active_project_id;

        let mutation = client
            .request(
                &ControlRequest::new(
                    "track-add",
                    RequestOrigin::Agent,
                    "track.add",
                    serde_json::json!({"name": "Synth", "kind": "instrument"}),
                )
                .with_expected_project_id(expected_project_id),
            )
            .unwrap();
        assert!(mutation.ok);
        assert_eq!(
            mutation
                .result
                .as_ref()
                .map(|result| result.result_type.as_str()),
            Some("arrangementMutation")
        );
        let mutation_result: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(mutation.result.unwrap().value).unwrap();
        assert_eq!(mutation_result.canonical.sequence, 1);
        assert!(matches!(
            mutation_result.projection,
            riffra_api::output::ArrangementProjectionOutcome::NotRequired
        ));
        let event = events.recv().unwrap();
        assert_eq!(event.event, "canonical-state-changed");
        assert_eq!(event.payload["sequence"], 1);

        let discovered = LocalHostRegistry::current_user()
            .discover(|registration| {
                riffra_api::ControlCommand::from(riffra_api::RuntimeCommand::HostStatus(
                    riffra_api::params::EmptyParams::default(),
                ))
                .into_request(
                    format!("discovery-{}", registration.instance_id),
                    RequestOrigin::Agent,
                )
            })
            .unwrap()
            .into_iter()
            .find(|entry| entry.registration.instance_id == host.identity().instance_id);
        assert!(discovered.is_some());
        drop(discovered);

        host.shutdown();
        assert!(!endpoint_path(&data_root).exists());
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn an_open_client_cannot_mutate_after_shutdown_and_the_root_reopens() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-shutdown-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config.clone(), Arc::new(crate::NoopHostEventSink)).unwrap();
        let descriptor = read_endpoint(&data_root).unwrap();
        let mut stream = transport::connect(descriptor.endpoint()).unwrap();
        transport::write_frame(&mut stream, &HelloRequest::new()).unwrap();
        let _: HelloResponse = transport::read_frame(&mut stream).unwrap();

        transport::write_frame(
            &mut stream,
            &ControlRequest::new(
                "shutdown-request",
                RequestOrigin::Agent,
                "host.shutdown",
                serde_json::json!({}),
            ),
        )
        .unwrap();
        let shutdown_response: ControlResponse = transport::read_frame(&mut stream).unwrap();
        assert!(shutdown_response.ok);
        transport::write_frame(
            &mut stream,
            &ControlRequest::new(
                "after-shutdown",
                RequestOrigin::Agent,
                "track.add",
                serde_json::json!({"name": "Rejected", "kind": "audio"}),
            ),
        )
        .unwrap();
        let response: ControlResponse = transport::read_frame(&mut stream).unwrap();
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().map(|error| error.code),
            Some(ErrorCode::HostUnavailable)
        );
        drop(stream);
        drop(host);

        let reopened = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        assert_eq!(reopened.canonical_state().unwrap().sequence, 0);
        reopened.shutdown();
        drop(reopened);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn normal_host_returns_arrangement_mutation_before_shutdown() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-startup-shutdown-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: false,
            binaries: RuntimeBinaries::new(
                data_root.join("missing-riffra-engine"),
                data_root.join("missing-sonalloy"),
            ),
        };
        let host = DawHost::open(config.clone(), Arc::new(crate::NoopHostEventSink)).unwrap();
        let expected_project_id = host.bootstrap().unwrap().project_state.active_project_id;

        let response = host.dispatch_control(
            ControlRequest::new(
                "track-add",
                RequestOrigin::Agent,
                "track.add",
                serde_json::json!({"name": "Synth", "kind": "instrument"}),
            )
            .with_expected_project_id(expected_project_id.clone()),
        );

        assert!(response.ok);
        assert_eq!(
            response
                .result
                .as_ref()
                .map(|result| result.result_type.as_str()),
            Some("arrangementMutation")
        );
        let mutation: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(response.result.unwrap().value).unwrap();
        assert_eq!(mutation.canonical.sequence, 1);
        assert!(matches!(
            mutation.projection,
            riffra_api::output::ArrangementProjectionOutcome::Queued
                | riffra_api::output::ArrangementProjectionOutcome::Failed { .. }
        ));

        let marker = host.dispatch_control(
            ControlRequest::new(
                "marker-add",
                RequestOrigin::Agent,
                "music.marker.add",
                serde_json::json!({"name": "Verse", "position": "1:1"}),
            )
            .with_expected_project_id(expected_project_id.clone()),
        );
        assert!(marker.ok);
        assert_eq!(
            marker
                .result
                .as_ref()
                .map(|result| result.result_type.as_str()),
            Some("arrangementMutation")
        );
        let marker: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(marker.result.unwrap().value).unwrap();
        assert_eq!(marker.canonical.sequence, 2);
        assert!(
            matches!(
                marker.projection,
                riffra_api::output::ArrangementProjectionOutcome::NotRequired
                    | riffra_api::output::ArrangementProjectionOutcome::Queued
            ),
            "a work-only marker edit must not fail projection: {:?}",
            marker.projection
        );

        let settings = host.dispatch_control(
            ControlRequest::new(
                "session-settings-update",
                RequestOrigin::Agent,
                "session.settings.update",
                serde_json::json!({"note": "authoring note"}),
            )
            .with_expected_project_id(expected_project_id),
        );
        assert!(settings.ok);
        assert_eq!(
            settings
                .result
                .as_ref()
                .map(|result| result.result_type.as_str()),
            Some("arrangementMutation")
        );
        let settings: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(settings.result.unwrap().value).unwrap();
        assert_eq!(settings.canonical.sequence, 3);
        assert!(
            matches!(
                settings.projection,
                riffra_api::output::ArrangementProjectionOutcome::NotRequired
                    | riffra_api::output::ArrangementProjectionOutcome::Queued
            ),
            "a work-only settings edit must not fail projection: {:?}",
            settings.projection
        );

        host.shutdown();
        drop(host);

        let reopened = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        reopened.shutdown();
        drop(reopened);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn master_gain_set_commits_canonical_state_and_requests_projection() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-master-gain-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: false,
            binaries: RuntimeBinaries::new(
                data_root.join("missing-riffra-engine"),
                data_root.join("missing-sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let expected_project_id = host.bootstrap().unwrap().project_state.active_project_id;

        // Act
        let response = host.dispatch_control(
            ControlRequest::new(
                "master-gain-set",
                RequestOrigin::Agent,
                "audio.master-gain.set",
                serde_json::json!({"gainDb": -9.0}),
            )
            .with_expected_project_id(expected_project_id),
        );

        // Assert
        assert!(response.ok);
        let mutation: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(response.result.unwrap().value).unwrap();
        assert_eq!(mutation.canonical.sequence, 1);
        assert_eq!(mutation.canonical.session.settings.master_db, -9.0);
        assert!(matches!(
            mutation.projection,
            riffra_api::output::ArrangementProjectionOutcome::Queued
                | riffra_api::output::ArrangementProjectionOutcome::Failed { .. }
        ));

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn instrument_apply_assigns_a_user_instrument_through_the_host() {
        // Arrange
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-instrument-apply-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let user_uuid = new_instance_id();
        let user_id = format!("user:{user_uuid}");
        let user_package = data_root.join("instruments/user").join(&user_uuid);
        std::fs::create_dir_all(&user_package).unwrap();
        std::fs::write(
            user_package.join("definition.json"),
            r#"{"metadata":{"name":"Radio Voice Lead"}}"#,
        )
        .unwrap();
        std::fs::write(
            user_package.join(".riffra-instrument.json"),
            serde_json::json!({
                "formatVersion": 1,
                "instrumentId": user_id.clone(),
                "definitionPath": "definition.json",
                "createdAtMs": 1,
                "updatedAtMs": 1
            })
            .to_string(),
        )
        .unwrap();
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let expected_project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let track_added = host.dispatch_control(
            ControlRequest::new(
                "track-add",
                RequestOrigin::Agent,
                "track.add",
                serde_json::json!({"name": "Lead", "kind": "instrument"}),
            )
            .with_expected_project_id(expected_project_id.clone()),
        );
        let track_id = serde_json::from_value::<riffra_api::output::ArrangementMutationResult>(
            track_added.result.unwrap().value,
        )
        .unwrap()
        .created_entity_ids[&riffra_core::application::CreatedEntityKind::Tracks][0]
            .clone();

        // Act
        let response = host.dispatch_control(
            ControlRequest::new(
                "instrument-apply",
                RequestOrigin::Agent,
                "instrument.apply",
                serde_json::json!({"trackId": track_id, "instrumentId": user_id}),
            )
            .with_expected_project_id(expected_project_id),
        );

        // Assert
        assert!(response.ok, "{:?}", response.error);
        let mutation: riffra_api::output::ArrangementMutationResult =
            serde_json::from_value(response.result.unwrap().value).unwrap();
        assert_eq!(mutation.canonical.sequence, 2);
        let instrument = mutation.canonical.session.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap();
        assert_eq!(instrument.name, "Radio Voice Lead");

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn projection_reads_do_not_wait_for_the_project_writer() {
        // Arrange
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-projection-reader-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let mut session = riffra_core::CreativeSession::new(1);
        let mut track = riffra_core::Track::audio("track:1".try_into().unwrap(), "Track".into());
        track.effects.push(
            riffra_core::EffectDevice::new(
                "device:1".try_into().unwrap(),
                "Effect".into(),
                "effect.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let state = super::HostState::for_test(
            &data_root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        let project_id = state.canonical().unwrap().project_id;
        let held = state.project.write(crate::test_support::commit_source());

        // Act and assert: each projection reader must finish while the writer
        // stays held by another owner.
        for (command, params) in [
            (
                "device.inspect",
                serde_json::json!({"owner":{"kind":"track","id":"track:1"},"deviceId":"device:1"}),
            ),
            (
                "device.parameter.list",
                serde_json::json!({"owner":{"kind":"track","id":"track:1"},"deviceId":"device:1"}),
            ),
            (
                "plugin.state.get",
                serde_json::json!({"owner":{"kind":"track","id":"track:1"},"deviceId":"device:1"}),
            ),
            ("audio.projection.retry", serde_json::json!({})),
        ] {
            let thread_state = Arc::clone(&state);
            let request = ControlRequest::new(command, RequestOrigin::Agent, command, params)
                .with_expected_project_id(project_id.clone());
            let (sender, receiver) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                let _ = thread_state.dispatch_request(request);
                let _ = sender.send(());
            });
            receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("{command} waited for the Project writer"));
            worker.join().unwrap();
        }

        drop(held);
        drop(state);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[derive(Default)]
    struct SupervisorEvents(std::sync::Mutex<Vec<HostEvent>>);

    impl crate::HostEventSink for SupervisorEvents {
        fn emit(&self, event: HostEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn audio_status_is_published_for_changes_but_not_for_reads() {
        // Arrange
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-audio-status-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let supervisor_events = Arc::new(SupervisorEvents::default());
        let state = HostState::for_test(
            &data_root,
            riffra_core::CreativeSession::new(1),
            riffra_engine::AudioSupervisor::offline_with_simulated_status_commands(
                "test",
                supervisor_events.clone(),
            ),
            true,
        );
        let subscription = state.subscribe_events().unwrap();
        let published = || {
            let mut events = Vec::new();
            while let Ok(frame) = crate::events::tests::try_recv(&subscription) {
                events.push(frame.event.clone());
            }
            events.extend(supervisor_events.0.lock().unwrap().drain(..).map(|event| {
                assert!(matches!(event, HostEvent::AudioStatus(_)));
                "audio-status".to_owned()
            }));
            events
        };

        // Act and assert: reads publish nothing
        for command in ["audio.status", "record.status"] {
            let response =
                state.dispatch_request(native_request(&state, command, serde_json::json!({})));
            assert!(response.ok, "{command}: {:?}", response.error);
        }
        assert!(published().is_empty());

        // Act and assert: state-changing Runtime commands publish one status each
        for (command, params) in [
            ("audio.emergency-mute", serde_json::json!({"muted": true})),
            ("audio.feedback-protection.reset", serde_json::json!({})),
            ("audio.output-overload.reset", serde_json::json!({})),
        ] {
            let response = state.dispatch_request(native_request(&state, command, params));
            assert!(response.ok, "{command}: {:?}", response.error);
            assert_eq!(published(), ["audio-status"]);
        }

        // Both output kinds that carry a changed status publish one
        let status = state.audio.query().status().unwrap();
        state.publish_audio_status(&ControlOutput::AudioStatus(Box::new(status.clone())));
        assert_eq!(published(), ["audio-status"]);
        state.publish_audio_status(&ControlOutput::RecordingStop(Box::new(
            riffra_api::output::RecordingStopResult {
                canonical: crate::client_state::canonical_state(state.canonical().unwrap()),
                audio: status,
                projection: ArrangementProjectionOutcome::NotRequired,
                finalization: riffra_api::output::RecordingFinalizationOutcome::NotRequired,
            },
        )));
        assert_eq!(published(), ["audio-status"]);

        drop(state);
        let _ = std::fs::remove_dir_all(data_root);
    }

    fn native_effect_host(label: &str) -> (std::path::PathBuf, Arc<HostState>) {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-native-{label}-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let mut session = riffra_core::CreativeSession::new(1);
        let mut track = riffra_core::Track::audio("track:1".try_into().unwrap(), "Track".into());
        track.effects.push(
            riffra_core::EffectDevice::internal(
                "device:comp".try_into().unwrap(),
                "Compressor".into(),
                riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Compressor(
                    riffra_core::CompressorMode::Clean,
                )),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let state = HostState::for_test(
            &data_root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        (data_root, state)
    }

    fn native_request(
        state: &HostState,
        command: &str,
        params: serde_json::Value,
    ) -> ControlRequest {
        let project_id = state.canonical().unwrap().project_id;
        ControlRequest::new(command, RequestOrigin::Agent, command, params)
            .with_expected_project_id(project_id)
    }

    #[test]
    fn native_effect_commands_run_without_the_runtime() {
        // Arrange: Safe Mode leaves the sidecar offline, so every answer comes
        // from the catalog and canonical state.
        let (data_root, state) = native_effect_host("parameters");
        let device = serde_json::json!({"kind":"track","id":"track:1"});

        // Act
        let list = state.dispatch_request(native_request(
            &state,
            "device.parameter.list",
            serde_json::json!({"owner":device, "deviceId":"device:comp"}),
        ));

        // Assert
        let ControlOutput::DeviceParameters(parameters) =
            ControlOutput::try_from(list.result.unwrap()).unwrap()
        else {
            panic!("device.parameter.list returns parameters");
        };
        assert_eq!(parameters.len(), 12);
        let detector = &parameters[0];
        assert_eq!(detector.parameter_id.as_deref(), Some("detector"));
        assert!(detector.discrete);
        assert_eq!(detector.step_count, 2);
        assert_eq!(detector.display_value, "peak");
        assert_eq!(
            detector
                .choices
                .iter()
                .map(|choice| (choice.value, choice.display_value.as_str()))
                .collect::<Vec<_>>(),
            [(0.0, "peak"), (1.0, "rms")]
        );
        let threshold = &parameters[1];
        assert_eq!(threshold.parameter_id.as_deref(), Some("threshold_db"));
        assert_eq!(
            threshold.native_value,
            Some(riffra_core::InternalParamValue::Number(-18.0))
        );
        assert_eq!(threshold.unit, Some(riffra_core::ParameterUnit::Db));
        assert_eq!((threshold.min, threshold.max), (Some(-60.0), Some(0.0)));
        assert!((threshold.value - 0.7).abs() < 1e-6);
        assert!((threshold.default_value - 0.7).abs() < 1e-6);
        assert_eq!(threshold.display_value, "-18 dB");
        assert_eq!(threshold.label, "dB");

        // Act
        let get = state.dispatch_request(native_request(
            &state,
            "device.parameter.get",
            serde_json::json!({"owner":device, "deviceId":"device:comp", "parameterIndex":1}),
        ));
        let format = state.dispatch_request(native_request(
            &state,
            "device.parameter.format",
            serde_json::json!({"owner":device, "deviceId":"device:comp", "parameterIndex":1, "value":0.0}),
        ));
        let set = state.dispatch_request(native_request(
            &state,
            "device.parameter.set",
            serde_json::json!({"owner":device, "deviceId":"device:comp", "parameterIndex":1, "value":0.0}),
        ));

        // Assert
        let ControlOutput::DeviceParameter(got) =
            ControlOutput::try_from(get.result.unwrap()).unwrap()
        else {
            panic!("device.parameter.get returns one parameter");
        };
        assert_eq!(got.index, 1);
        let ControlOutput::DeviceParameterText(text) =
            ControlOutput::try_from(format.result.unwrap()).unwrap()
        else {
            panic!("device.parameter.format returns text");
        };
        assert_eq!(text, "-60 dB");
        let ControlOutput::DeviceParameterMutation(mutation) =
            ControlOutput::try_from(set.result.unwrap()).unwrap()
        else {
            panic!("device.parameter.set returns the changed parameter");
        };
        assert_eq!(
            mutation.parameter.native_value,
            Some(riffra_core::InternalParamValue::Number(-60.0))
        );
        assert_eq!(mutation.parameter.display_value, "-60 dB");
        assert!(mutation.changed_parameters.is_empty());
        assert_eq!(
            mutation.mutation.canonical.session.arrangement.tracks[0].effects[0]
                .as_internal()
                .unwrap()
                .params["threshold_db"],
            riffra_core::InternalParamValue::Number(-60.0)
        );

        // Act: one commit applies several native parameters
        let native_set = state.dispatch_request(native_request(
            &state,
            "effect.native.set",
            serde_json::json!({
                "owner":device,
                "deviceId":"device:comp",
                "params":{"ratio":4.0, "detector":"rms"},
            }),
        ));
        // Act: adding a native effect prepares no plugin runtime
        let added = state.dispatch_request(native_request(
            &state,
            "effect.add",
            serde_json::json!({
                "owner":device,
                "native":{"effectType":{"kind":"utility"}},
            }),
        ));

        let bypassed = state.dispatch_request(native_request(
            &state,
            "device.bypass",
            serde_json::json!({"owner":device, "deviceId":"device:comp", "bypassed":true}),
        ));

        // Assert
        assert!(native_set.ok, "{:?}", native_set.error);
        let ratio = state.canonical().unwrap().session.arrangement.tracks[0].effects[0]
            .as_internal()
            .unwrap()
            .params["ratio"]
            .clone();
        assert_eq!(ratio, riffra_core::InternalParamValue::Number(4.0));
        assert!(added.ok, "{:?}", added.error);
        assert!(bypassed.ok, "{:?}", bypassed.error);
        assert!(
            state.canonical().unwrap().session.arrangement.tracks[0].effects[0].bypassed,
            "a native effect bypass needs no live instance"
        );

        // Act: display text cannot address a native parameter
        let rejected = state.dispatch_request(native_request(
            &state,
            "device.parameter.set",
            serde_json::json!({"owner":device, "deviceId":"device:comp", "parameterIndex":1, "display":"-6 dB"}),
        ));

        // Assert
        assert!(!rejected.ok);
        assert!(
            rejected
                .error
                .unwrap()
                .message
                .contains("effect.native.set")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn native_effect_preview_validates_its_values_and_skips_the_offline_runtime() {
        // Arrange
        let (data_root, state) = native_effect_host("preview");
        let owner = serde_json::json!({"kind":"track","id":"track:1"});

        // Act
        let accepted = state.dispatch_request(native_request(
            &state,
            "effect.native.preview",
            serde_json::json!({
                "owner":owner,
                "deviceId":"device:comp",
                "parameterValues":[0.0, -30.0, 4.0, 10.0, 100.0, 6.0, 0.0, 20.0, 0.7, 0.0, 100.0, 0.0],
            }),
        ));
        let wrong_length = state.dispatch_request(native_request(
            &state,
            "effect.native.preview",
            serde_json::json!({"owner":owner, "deviceId":"device:comp", "parameterValues":[-30.0]}),
        ));
        let out_of_range = state.dispatch_request(native_request(
            &state,
            "effect.native.preview",
            serde_json::json!({
                "owner":owner,
                "deviceId":"device:comp",
                "parameterValues":[0.0, 100.0, 4.0, 10.0, 100.0, 6.0, 0.0, 20.0, 0.7, 0.0, 100.0, 0.0],
            }),
        ));
        let bad_discrete = state.dispatch_request(native_request(
            &state,
            "effect.native.preview",
            serde_json::json!({
                "owner":owner,
                "deviceId":"device:comp",
                "parameterValues":[9.0, -30.0, 4.0, 10.0, 100.0, 6.0, 0.0, 20.0, 0.7, 0.0, 100.0, 0.0],
            }),
        ));

        // Assert
        assert!(accepted.ok, "{:?}", accepted.error);
        assert!(!wrong_length.ok);
        assert!(
            wrong_length
                .error
                .unwrap()
                .message
                .contains("12 finite parameter values")
        );
        assert!(!out_of_range.ok);
        assert!(
            out_of_range
                .error
                .unwrap()
                .message
                .contains("outside its catalog range")
        );
        assert!(!bad_discrete.ok);
        assert!(
            bad_discrete
                .error
                .unwrap()
                .message
                .contains("outside its catalog range")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn vst3_only_commands_reject_native_effects() {
        // Arrange
        let (data_root, state) = native_effect_host("vst3-only");
        let owner = serde_json::json!({"kind":"track","id":"track:1"});
        let replacement = data_root.join("Replacement.vst3");
        std::fs::create_dir_all(&replacement).unwrap();
        let cases = [
            (
                "plugin.editor.open",
                serde_json::json!({"owner":owner, "deviceId":"device:comp"}),
                "do not provide a plugin editor",
            ),
            (
                "plugin.state.get",
                serde_json::json!({"owner":owner, "deviceId":"device:comp"}),
                "do not expose VST3 plugin controls",
            ),
            (
                "plugin.state.set",
                serde_json::json!({"owner":owner, "deviceId":"device:comp", "state":{"schemaVersion":2,"pluginIdentifier":"p","pluginPath":"p.vst3","parameterValues":[]}}),
                "do not expose VST3 plugin controls",
            ),
            (
                "plugin.preset.set",
                serde_json::json!({"owner":owner, "deviceId":"device:comp", "presetIndex":0}),
                "do not expose VST3 plugin controls",
            ),
            (
                "plugin.state.import",
                serde_json::json!({"owner":owner, "deviceId":"device:comp", "state":{"schemaVersion":2,"pluginIdentifier":"p","pluginPath":"p.vst3","parameterValues":[]}}),
                "do not expose VST3 plugin state",
            ),
            (
                "missing.replace-plugin",
                serde_json::json!({"deviceId":"device:comp", "newPath":replacement.to_string_lossy()}),
                "do not reference a VST3 plugin",
            ),
        ];

        for (command, params, expected) in cases {
            // Act
            let response = state.dispatch_request(native_request(&state, command, params));

            // Assert
            assert!(!response.ok, "{command} accepted a native effect");
            let error = response.error.unwrap();
            assert!(
                error.message.contains(expected),
                "{command}: {}",
                error.message
            );
        }
        drop(state);
        let _ = std::fs::remove_dir_all(data_root);
    }
}
