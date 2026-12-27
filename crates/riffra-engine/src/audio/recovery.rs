use super::error::{NativeAudioError, NativeAudioResult};
use super::lifecycle::remaining_timeout;
use super::output::OutputBlockQueue;
use super::wire::{EphemeralCommand, LifecycleCommand, SidecarCommand};
use super::{AudioSupervisor, COMMAND_ACK_TIMEOUT};
use crate::preferences::AudioPreferences;
use riffra_api::output::AudioStatus;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Restores non-arrangement state after a new sidecar generation has restored
/// its control state. Arrangement projection remains owned by Host Runtime.
pub type RuntimeRestartHandler = Arc<dyn Fn(&AudioSupervisor, u64) + Send + Sync + 'static>;

/// Describes who owns Runtime restoration after an audio device reopen.
#[derive(Debug)]
pub enum AudioDeviceReopenOutcome {
    ReopenedInPlace(Box<AudioStatus>),
    RestoredPrevious { error: NativeAudioError },
}

#[derive(Clone, Debug)]
pub(crate) struct OutputTapRequest {
    pub(crate) silence_device: bool,
    pub(crate) queue: Arc<OutputBlockQueue>,
    pub(crate) generation: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RuntimeControlState {
    pub(crate) midi_listening: bool,
    pub(crate) user_emergency_muted: bool,
    pub(crate) output_tap: Option<OutputTapRequest>,
    pub(crate) next_output_tap_generation: u64,
}

/// Owns desired controls and restart coordination. Sidecar process ownership
/// and command acknowledgements are represented by separate internal types.
pub(crate) struct RecoveryState {
    pub(crate) runtime_controls: Arc<Mutex<RuntimeControlState>>,
    pub(crate) restart_preferences: Arc<Mutex<AudioPreferences>>,
    pub(crate) restart_gate: Arc<Mutex<()>>,
    pub(crate) restart_outcomes: Arc<Mutex<HashMap<u64, NativeAudioResult<()>>>>,
    pub(crate) runtime_restart_handler: Arc<Mutex<Option<RuntimeRestartHandler>>>,
}

impl RecoveryState {
    pub(crate) fn new(preferences: AudioPreferences) -> Self {
        Self {
            runtime_controls: Arc::new(Mutex::new(RuntimeControlState::default())),
            restart_preferences: Arc::new(Mutex::new(preferences)),
            restart_gate: Arc::new(Mutex::new(())),
            restart_outcomes: Arc::new(Mutex::new(HashMap::new())),
            runtime_restart_handler: Arc::new(Mutex::new(None)),
        }
    }
}

impl AudioSupervisor {
    /// Installs the Host-owned Runtime restoration callback used after a
    /// completed sidecar replacement.
    pub(crate) fn set_runtime_restart_handler(
        &self,
        handler: RuntimeRestartHandler,
    ) -> NativeAudioResult<()> {
        *self.recovery.runtime_restart_handler.lock().map_err(|_| {
            NativeAudioError::LockPoisoned {
                resource: "Runtime restart handler",
            }
        })? = Some(handler);
        Ok(())
    }

    pub(super) fn runtime_restart_handler(&self) -> Option<RuntimeRestartHandler> {
        self.recovery
            .runtime_restart_handler
            .lock()
            .ok()
            .and_then(|handler| handler.clone())
    }

    pub(super) fn completed_restart_outcome(
        &self,
        previous_generation: u64,
    ) -> Option<NativeAudioResult<()>> {
        self.recovery
            .restart_outcomes
            .lock()
            .ok()?
            .get(&previous_generation)
            .cloned()
    }

    pub(super) fn record_restart_outcome(
        &self,
        previous_generation: u64,
        result: &NativeAudioResult<()>,
    ) {
        let Ok(mut outcomes) = self.recovery.restart_outcomes.lock() else {
            return;
        };
        if outcomes.len() >= 32
            && let Some(oldest_generation) = outcomes.keys().min().copied()
        {
            outcomes.remove(&oldest_generation);
        }
        outcomes.insert(previous_generation, result.clone());
    }

    pub(super) fn restore_runtime_controls(&self, deadline: Instant) -> NativeAudioResult<()> {
        restore_runtime_controls_with(
            || {
                self.recovery
                    .runtime_controls
                    .lock()
                    .map(|controls| controls.clone())
                    .map_err(|_| NativeAudioError::LockPoisoned {
                        resource: "Runtime control",
                    })
            },
            |command| self.request_ack(command, remaining_timeout(deadline, COMMAND_ACK_TIMEOUT)?),
        )
    }

    pub(crate) fn set_restart_preferences(
        &self,
        preferences: AudioPreferences,
    ) -> NativeAudioResult<()> {
        *self.recovery.restart_preferences.lock().map_err(|_| {
            NativeAudioError::LockPoisoned {
                resource: "Audio preference",
            }
        })? = preferences;
        Ok(())
    }
}

fn restore_runtime_controls_with(
    mut controls: impl FnMut() -> NativeAudioResult<RuntimeControlState>,
    mut send: impl FnMut(SidecarCommand) -> NativeAudioResult<()>,
) -> NativeAudioResult<()> {
    let restored = controls()?;
    for command in runtime_control_commands(&restored) {
        send(command)?;
    }
    let mut applied = restored.output_tap;
    loop {
        let current = controls()?;
        if same_output_tap(applied.as_ref(), current.output_tap.as_ref()) {
            break;
        }
        let command = match &current.output_tap {
            Some(output_tap) => SidecarCommand::Ephemeral(EphemeralCommand::OpenOutputTap {
                silence_device: output_tap.silence_device,
                listener_generation: output_tap.generation,
            }),
            None => SidecarCommand::Ephemeral(EphemeralCommand::CloseOutputTap),
        };
        send(command)?;
        applied = current.output_tap;
    }
    Ok(())
}

fn same_output_tap(left: Option<&OutputTapRequest>, right: Option<&OutputTapRequest>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => {
            left.silence_device == right.silence_device
                && left.generation == right.generation
                && Arc::ptr_eq(&left.queue, &right.queue)
        }
        _ => false,
    }
}

fn runtime_control_commands(controls: &RuntimeControlState) -> Vec<SidecarCommand> {
    let mut commands = Vec::new();
    if let Some(output_tap) = &controls.output_tap {
        commands.push(SidecarCommand::Ephemeral(EphemeralCommand::OpenOutputTap {
            silence_device: output_tap.silence_device,
            listener_generation: output_tap.generation,
        }));
    }
    commands.push(SidecarCommand::Ephemeral(if controls.midi_listening {
        EphemeralCommand::EnableMidiListening
    } else {
        EphemeralCommand::DisableMidiListening
    }));
    commands.push(SidecarCommand::Lifecycle(
        LifecycleCommand::SetEmergencyMute {
            muted: controls.user_emergency_muted,
        },
    ));
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn restart_opens_the_output_tap_before_restoring_emergency_mute() {
        let controls = RuntimeControlState {
            output_tap: Some(OutputTapRequest {
                silence_device: true,
                queue: Arc::new(OutputBlockQueue::default()),
                generation: 1,
            }),
            user_emergency_muted: true,
            ..RuntimeControlState::default()
        };

        let commands = runtime_control_commands(&controls);
        let open = commands
            .iter()
            .position(|command| {
                matches!(
                    command,
                    SidecarCommand::Ephemeral(EphemeralCommand::OpenOutputTap {
                        silence_device: true,
                        listener_generation: 1
                    })
                )
            })
            .expect("restart must open the output tap");
        let mute = commands
            .iter()
            .position(|command| {
                matches!(
                    command,
                    SidecarCommand::Lifecycle(LifecycleCommand::SetEmergencyMute { muted: true })
                )
            })
            .expect("restart must restore emergency mute");

        assert!(open < mute);
    }

    #[test]
    fn restart_reapplies_a_changed_output_tap_after_restoring_controls() {
        let desired = RefCell::new(RuntimeControlState {
            output_tap: Some(OutputTapRequest {
                silence_device: true,
                queue: Arc::new(OutputBlockQueue::default()),
                generation: 1,
            }),
            user_emergency_muted: true,
            ..RuntimeControlState::default()
        });
        let sent = RefCell::new(Vec::new());

        restore_runtime_controls_with(
            || Ok(desired.borrow().clone()),
            |command| {
                let mute = matches!(
                    command,
                    SidecarCommand::Lifecycle(LifecycleCommand::SetEmergencyMute { muted: true })
                );
                sent.borrow_mut().push(command);
                if mute {
                    desired.borrow_mut().output_tap = None;
                }
                Ok(())
            },
        )
        .unwrap();

        let sent = sent.into_inner();
        assert!(matches!(
            sent.as_slice(),
            [
                SidecarCommand::Ephemeral(EphemeralCommand::OpenOutputTap {
                    silence_device: true,
                    listener_generation: 1
                }),
                SidecarCommand::Ephemeral(EphemeralCommand::DisableMidiListening),
                SidecarCommand::Lifecycle(LifecycleCommand::SetEmergencyMute { muted: true }),
                SidecarCommand::Ephemeral(EphemeralCommand::CloseOutputTap),
            ]
        ));
    }

    #[test]
    fn restart_coordinator_reuses_the_result_for_a_stale_generation() {
        let supervisor = AudioSupervisor::offline("test");
        let result = Err(NativeAudioError::process("restart failed"));
        supervisor.record_restart_outcome(7, &result);

        assert_eq!(supervisor.completed_restart_outcome(7), Some(result));
        assert!(supervisor.completed_restart_outcome(8).is_none());
    }

    #[test]
    fn runtime_controls_store_user_intent_without_native_mute_bits() {
        let state = RuntimeControlState::default();

        assert!(!state.user_emergency_muted);
    }
}
