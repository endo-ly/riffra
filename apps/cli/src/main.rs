mod args;
mod attached;
mod help;
mod instrument;
mod interactive;
mod mcp;
mod output;
mod resources;
mod serve;
mod web;

use args::{Cli, CliCommand, RequestError};
use attached::AttachedBackend;
use interactive::with_input_line;
use output::write_audio_diagnostics;
use riffra_api::client::{self, HostDiscoveryRetryPolicy, HostSessionClient};
use riffra_api::output::ControlOutput;
use riffra_api::params::{
    AuditionRange, AuditionStartParams, MusicalAuditionRange, RenderOptions, RenderRange,
    RenderStartParams,
};
use riffra_api::{ControlCommand, RuntimeCommand, compact_agent_response};
use riffra_control::{
    CommandResult, ControlRequest, ControlResponse, EXIT_DATA_ROOT_IN_USE, ErrorCode,
    ProtocolError, RequestOrigin,
};
use riffra_runtime::{Dispatcher, HostError};
use std::io;
use std::path::{Path, PathBuf};

/// One-shot run outcome: a Riffra command failure is emitted as structured JSON on stdout,
/// while a local CLI failure stays on stderr as plain text.
enum RunFailure {
    Protocol(Box<ControlResponse>),
    Job(Box<ControlResponse>),
    Local(String),
    /// The arguments do not form a command; reported with the usage of the command.
    Usage(String),
    DataRootInUse(String),
}

impl std::fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protocol(response) | Self::Job(response) => match &response.error {
                Some(error) => write!(formatter, "{}: {}", error.code, error.message),
                None => formatter.write_str("command failed"),
            },
            Self::Local(message) | Self::Usage(message) | Self::DataRootInUse(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl From<String> for RunFailure {
    fn from(message: String) -> Self {
        Self::Local(message)
    }
}

impl From<&str> for RunFailure {
    fn from(message: &str) -> Self {
        Self::Local(message.to_owned())
    }
}

impl From<ProtocolError> for RunFailure {
    fn from(error: ProtocolError) -> Self {
        Self::Local(format!("{}: {}", error.code, error.message))
    }
}

impl From<HostError> for RunFailure {
    fn from(error: HostError) -> Self {
        match error {
            HostError::DataRootInUse => Self::DataRootInUse(error.to_string()),
            HostError::DataRoot(_)
            | HostError::Session(_)
            | HostError::Control(_)
            | HostError::State(_) => Self::Local(error.to_string()),
        }
    }
}

impl From<RequestError> for RunFailure {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::Usage(message) => Self::Usage(message),
            RequestError::Params(error) => Self::Protocol(Box::new(ControlResponse::failure(
                ONE_SHOT_REQUEST_ID,
                None,
                error.into(),
            ))),
        }
    }
}

const ONE_SHOT_REQUEST_ID: &str = "one-shot";

fn main() {
    let args = instrument::prepare_cli_args(std::env::args_os());
    let cli = help::parse(&args).unwrap_or_else(|error| error.exit());
    if let Some(command) = instrument::passthrough_command(&cli) {
        if cli.interactive {
            eprintln!("riffra: instrument passthrough cannot be combined with --interactive");
            std::process::exit(1);
        }
        if cli.attach {
            eprintln!("riffra: instrument passthrough cannot be combined with --attach");
            std::process::exit(1);
        }
        if cli.host.is_some() {
            eprintln!("riffra: instrument passthrough cannot be combined with --host");
            std::process::exit(1);
        }
        if let Err(error) = instrument::run(command, cli.data_root.as_deref()) {
            if !error.message.is_empty() {
                eprintln!("riffra: {}", error.message);
            }
            std::process::exit(error.exit_code);
        }
        return;
    }
    match run(cli) {
        Ok(()) => {}
        Err(RunFailure::Protocol(response) | RunFailure::Job(response)) => {
            if let Err(error) = write_response(&response) {
                eprintln!("riffra: {error}");
            }
            std::process::exit(1);
        }
        Err(RunFailure::Local(message)) => {
            eprintln!("riffra: {message}");
            std::process::exit(1);
        }
        Err(RunFailure::Usage(message)) => {
            eprintln!("riffra: {message}\n\nUsage: {}", help::usage(&args));
            std::process::exit(1);
        }
        Err(RunFailure::DataRootInUse(message)) => {
            eprintln!("riffra: {message}");
            std::process::exit(EXIT_DATA_ROOT_IN_USE);
        }
    }
}

fn init_stderr_logging() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .without_time()
        .init();
}

fn connect_host(
    host: Option<&str>,
    origin: RequestOrigin,
) -> Result<std::sync::Arc<HostSessionClient>, String> {
    let selected =
        client::select_host(host, HostDiscoveryRetryPolicy::NONE).map_err(|error| error.message)?;
    tracing::info!(
        instance_id = selected.registration.instance_id,
        "connected to Riffra Host"
    );
    Ok(std::sync::Arc::new(HostSessionClient::from_discovery(
        selected, origin,
    )))
}

fn reject_process_mode_combinations(mode: &str, cli: &Cli) -> Result<(), RunFailure> {
    if cli.attach {
        return Err(format!("{mode} cannot be combined with --attach").into());
    }
    if cli.data_root.is_some() {
        return Err(format!("{mode} cannot be combined with --data-root").into());
    }
    if cli.interactive {
        return Err(format!("{mode} cannot be combined with --interactive").into());
    }
    Ok(())
}

fn run(cli: Cli) -> Result<(), RunFailure> {
    if let Some(CliCommand::Mcp) = cli.command.as_ref() {
        reject_process_mode_combinations("mcp", &cli)?;
        return mcp::run(cli.host.as_deref()).map_err(RunFailure::Local);
    }
    if let Some(CliCommand::Web(args)) = cli.command.as_ref() {
        reject_process_mode_combinations("web", &cli)?;
        return web::run(args, cli.host.as_deref()).map_err(RunFailure::Local);
    }
    if cli.interactive && cli.command.is_some() {
        return Err("--interactive cannot be combined with a one-shot command".into());
    }
    let interactive = cli.interactive;
    let attach = cli.attach;
    let data_root = cli.data_root.clone();
    let plugin_state_output = cli.plugin_state_save_output();
    let plugin_state_read_output = cli.plugin_state_read_output();
    let audio_diagnostics_options = cli.audio_diagnostics_options();
    let host_id = cli.host.clone();
    let batch_operation_lines = cli.batch_operation_lines()?;
    let is_host_list = matches!(
        cli.command.as_ref(),
        Some(CliCommand::Host {
            command: args::HostCommand::List
        })
    );
    let job_wait = match cli.command.as_ref() {
        Some(CliCommand::Job {
            command: args::JobCommand::Wait(args),
        }) => Some((args.job.id().to_owned(), args.timeout_ms)),
        _ => None,
    };
    let job_auto_wait = match cli.command.as_ref() {
        Some(CliCommand::Render {
            command: args::RenderCommand::Start(args),
        }) => args.wait,
        Some(CliCommand::Render {
            command: args::RenderCommand::Stems(args),
        }) => args.wait,
        Some(CliCommand::Render {
            command: args::RenderCommand::Remix(args),
        }) => args.wait,
        Some(CliCommand::Render {
            command: args::RenderCommand::Capture(args),
        }) => args.wait,
        Some(CliCommand::Analysis {
            command: args::AnalysisCommand::Levels(args),
        }) => args.wait,
        Some(CliCommand::Audition {
            command: args::AuditionCommand::Render(_),
        }) => true,
        _ => false,
    };
    if job_auto_wait && !attach {
        return Err("--wait requires --attach".into());
    }
    let export_visual_with_audio = matches!(
        cli.command.as_ref(),
        Some(CliCommand::Project {
            command: args::ProjectCommand::ExportVisual(args),
        }) if args.with_audio
    );
    if export_visual_with_audio && !attach {
        return Err("--with-audio requires --attach".into());
    }
    if is_host_list {
        if interactive {
            return Err("host list cannot be combined with --interactive".into());
        }
        if attach {
            return Err("host list cannot be combined with --attach".into());
        }
        if host_id.is_some() {
            return Err("--host can only be used with --attach".into());
        }
        if data_root.is_some() {
            return Err("host list does not use --data-root".into());
        }
        return list_hosts().map_err(RunFailure::Local);
    }
    if let Some(CliCommand::Score {
        command: args::ScoreCommand::Spec(args),
    }) = cli.command.as_ref()
    {
        let topics = args
            .topic
            .iter()
            .copied()
            .map(Into::into)
            .collect::<Vec<_>>();
        let spec = riffra_runtime::score_spec(&topics);
        println!("{}", spec.content);
        return Ok(());
    }
    if let Some(CliCommand::Serve(args)) = cli.command.as_ref() {
        if attach {
            return Err("serve cannot be combined with --attach".into());
        }
        if interactive {
            return Err("serve cannot be combined with --interactive".into());
        }
        if host_id.is_some() {
            return Err("--host can only be used with --attach".into());
        }
        return serve::run(
            data_root.ok_or_else(|| "--data-root is required for serve".to_string())?,
            args.clone(),
        );
    }
    if let Some((job_id, timeout_ms)) = job_wait {
        if !attach {
            return Err("job wait requires --attach".into());
        }
        if interactive {
            return Err("job wait cannot be combined with --interactive".into());
        }
        if data_root.is_some() {
            return Err("job wait cannot be combined with --data-root".into());
        }
        let attached = AttachedBackend::from_client(HostSessionClient::connect(
            host_id.as_deref(),
            HostDiscoveryRetryPolicy::CLI,
            RequestOrigin::Agent,
        )?);
        return wait_and_write_job(&attached, &job_id, timeout_ms);
    }
    if let Some(CliCommand::Audition {
        command: args::AuditionCommand::Start(args),
    }) = cli.command.as_ref()
    {
        if !attach {
            return Err("audition start requires --attach".into());
        }
        if data_root.is_some() {
            return Err("--data-root cannot be combined with --attach".into());
        }
        let attached = AttachedBackend::from_client(HostSessionClient::connect(
            host_id.as_deref(),
            HostDiscoveryRetryPolicy::CLI,
            RequestOrigin::Agent,
        )?);
        return start_audition(&attached, args);
    }
    let command = if interactive {
        None
    } else {
        Some(cli.request()?)
    };
    if attach {
        if data_root.is_some() {
            return Err("--data-root cannot be combined with --attach".into());
        }
        let attached = AttachedBackend::from_client(HostSessionClient::connect(
            host_id.as_deref(),
            HostDiscoveryRetryPolicy::CLI,
            RequestOrigin::Agent,
        )?);
        if interactive {
            return attached.run_interactive().map_err(RunFailure::Local);
        }
        let response = attached.request(
            ONE_SHOT_REQUEST_ID.into(),
            command.expect("one-shot command is present"),
            None,
        )?;
        if job_auto_wait && response.ok {
            let job_id = extract_job_id(&response)?;
            return wait_and_write_job(&attached, &job_id, None);
        }
        if export_visual_with_audio && response.ok {
            render_visual_export_audio(&attached, &response)?;
        }
        let response = annotate_batch_error(response, batch_operation_lines.as_deref());
        let response = save_plugin_state_response(plugin_state_output.as_deref(), response)?;
        let response = save_plugin_state_read(plugin_state_read_output.as_deref(), response)?;
        let response = compact_agent_response(response);
        if let Some((json, _)) = audio_diagnostics_options {
            if !response.ok {
                return Err(RunFailure::Protocol(Box::new(response)));
            }
            return write_audio_diagnostics(&response, json).map_err(RunFailure::Local);
        }
        if response.ok {
            return write_response(&response).map_err(RunFailure::Local);
        }
        return Err(RunFailure::Protocol(Box::new(response)));
    }

    if host_id.is_some() {
        return Err("--host requires --attach".into());
    }
    let data_root = data_root.ok_or_else(|| {
        "--attach (use the running Host) or --data-root (edit a data root) is required".to_string()
    })?;
    let built_in_instruments_root = resources::built_in_instruments_root()?;
    let showcase_resources_root = resources::showcase_resources_root()?;
    let dispatcher = Dispatcher::open(
        data_root,
        built_in_instruments_root,
        showcase_resources_root,
    )?;
    if interactive {
        return run_interactive(&dispatcher).map_err(RunFailure::Local);
    }
    let command = command.expect("one-shot command is present");
    let dispatched = match dispatcher.dispatch(command) {
        Ok(dispatched) => dispatched,
        Err(error) => {
            let response = annotate_batch_error(
                ControlResponse::failure(ONE_SHOT_REQUEST_ID, None, error.protocol_error()),
                batch_operation_lines.as_deref(),
            );
            return Err(RunFailure::Protocol(Box::new(response)));
        }
    };
    let response = ControlResponse::success(
        ONE_SHOT_REQUEST_ID,
        dispatched.sequence,
        dispatched.output.into(),
    );
    let response = save_plugin_state_response(plugin_state_output.as_deref(), response)?;
    if let Some((json, _)) = audio_diagnostics_options {
        if !response.ok {
            return Err(RunFailure::Protocol(Box::new(response)));
        }
        return write_audio_diagnostics(&response, json).map_err(RunFailure::Local);
    }
    write_response(&compact_agent_response(response)).map_err(RunFailure::Local)
}

/// Starts an audition from musical positions, resolved atomically by the Host.
fn start_audition(
    attached: &AttachedBackend,
    args: &args::AuditionStartArgs,
) -> Result<(), RunFailure> {
    let command = ControlCommand::Runtime(RuntimeCommand::AuditionStart(AuditionStartParams {
        revision: args.revision.clone(),
        range: AuditionRange::Musical(MusicalAuditionRange {
            start: args.start.to_string(),
            end: args.end.to_string(),
        }),
    }));
    let response =
        compact_agent_response(attached.request(ONE_SHOT_REQUEST_ID.into(), command, None)?);
    if response.ok {
        write_response(&response).map_err(RunFailure::Local)
    } else {
        Err(RunFailure::Protocol(Box::new(response)))
    }
}
fn extract_job_id(response: &ControlResponse) -> Result<String, RunFailure> {
    match response
        .result
        .clone()
        .and_then(|result| ControlOutput::try_from(result).ok())
    {
        Some(ControlOutput::Job(Some(job))) => Ok(job.id().to_owned()),
        _ => Err("response did not contain the expected job".into()),
    }
}

fn render_visual_export_audio(
    attached: &AttachedBackend,
    export_response: &ControlResponse,
) -> Result<(), RunFailure> {
    let exported_path = match export_response
        .result
        .clone()
        .and_then(|result| ControlOutput::try_from(result).ok())
    {
        Some(ControlOutput::VisualExport(exported)) => exported.path,
        _ => return Err("response did not contain the expected visual export".into()),
    };
    let output_path = PathBuf::from(exported_path)
        .join("master.wav")
        .to_string_lossy()
        .into_owned();
    let render_command = ControlCommand::Runtime(RuntimeCommand::RenderStart(RenderStartParams {
        options: Some(RenderOptions {
            range: RenderRange::EntireArrangement,
            normalize: false,
            track_id: None,
            render_mode: None,
            output_path: Some(output_path),
        }),
    }));
    let render_response = attached.request(ONE_SHOT_REQUEST_ID.into(), render_command, None)?;
    if !render_response.ok {
        return Err(RunFailure::Protocol(Box::new(render_response)));
    }
    let job_id = extract_job_id(&render_response)?;
    let waited = attached.wait_for_job(&job_id, None)?;
    if !waited.response.ok {
        return Err(RunFailure::Protocol(Box::new(waited.response)));
    }
    if !waited.completed {
        return Err(RunFailure::Job(Box::new(waited.response)));
    }
    Ok(())
}

fn wait_and_write_job(
    attached: &AttachedBackend,
    job_id: &str,
    timeout_ms: Option<u64>,
) -> Result<(), RunFailure> {
    let waited = attached.wait_for_job(job_id, timeout_ms)?;
    if !waited.response.ok {
        return Err(RunFailure::Protocol(Box::new(waited.response)));
    }
    if !waited.completed {
        return Err(RunFailure::Job(Box::new(waited.response)));
    }
    write_response(&compact_agent_response(waited.response)).map_err(RunFailure::Local)
}

fn annotate_batch_error(
    mut response: ControlResponse,
    operation_lines: Option<&[usize]>,
) -> ControlResponse {
    let Some(operation_lines) = operation_lines else {
        return response;
    };
    let Some(error) = response.error.as_mut() else {
        return response;
    };
    let Some(details) = error
        .details
        .as_mut()
        .and_then(serde_json::Value::as_object_mut)
    else {
        return response;
    };
    let Some(operation_index) = details
        .get("operationIndex")
        .and_then(serde_json::Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
    else {
        return response;
    };
    let Some(input_line) = operation_lines.get(operation_index).copied() else {
        return response;
    };
    details.insert("inputLine".into(), serde_json::json!(input_line));
    error.message = format!("input line {input_line}: {}", error.message);
    response
}

fn save_plugin_state_response(
    output: Option<&Path>,
    mut response: ControlResponse,
) -> Result<ControlResponse, String> {
    let Some(output) = output else {
        return Ok(response);
    };
    if !response.ok {
        return Ok(response);
    }
    let result = response
        .result
        .take()
        .ok_or_else(|| "plugin state response did not contain a result".to_string())?;
    let encoded = serde_json::to_vec_pretty(&result.value)
        .map_err(|error| format!("plugin state could not be encoded: {error}"))?;
    std::fs::write(output, encoded)
        .map_err(|error| format!("plugin state file could not be written: {error}"))?;
    response.result = Some(CommandResult {
        result_type: "pluginStateSaved".into(),
        value: serde_json::json!({"output": output.to_string_lossy()}),
    });
    Ok(response)
}

fn save_plugin_state_read(
    output: Option<&Path>,
    mut response: ControlResponse,
) -> Result<ControlResponse, String> {
    let Some(output) = output else {
        return Ok(response);
    };
    if !response.ok {
        return Ok(response);
    }
    let result = response
        .result
        .take()
        .ok_or_else(|| "plugin state response did not contain a result".to_string())?;
    let encoded = match result.value.get("kind").and_then(serde_json::Value::as_str) {
        Some("xml") => result.value["text"].as_str().map(str::to_owned),
        Some("value") => result.value["value"].as_str().map(str::to_owned),
        _ => None,
    };
    let encoded = match encoded {
        Some(text) => text.into_bytes(),
        None => serde_json::to_vec_pretty(&result.value)
            .map_err(|error| format!("plugin state value could not be encoded: {error}"))?,
    };
    std::fs::write(output, encoded)
        .map_err(|error| format!("plugin state value could not be written: {error}"))?;
    response.result = Some(CommandResult {
        result_type: "pluginStateValueSaved".into(),
        value: serde_json::json!({"output": output.to_string_lossy()}),
    });
    Ok(response)
}

fn list_hosts() -> Result<(), String> {
    let hosts = client::discover_hosts(HostDiscoveryRetryPolicy::CLI)
        .map_err(|error| format!("Host discovery failed: {}", error.message))?;
    let entries = hosts
        .iter()
        .map(|host| {
            serde_json::json!({
                "instanceId": host.registration.instance_id,
                "pid": host.registration.pid,
                "dataRoot": host.registration.data_root,
                "startedAtMs": host.registration.started_at_ms,
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_writer_pretty(io::stdout().lock(), &entries)
        .map_err(|error| format!("Host list could not be encoded: {error}"))?;
    println!();
    Ok(())
}

fn run_interactive(dispatcher: &Dispatcher) -> Result<(), String> {
    interactive::run(
        io::stdin().lock(),
        io::stdout().lock(),
        |request, command, input_line| {
            execute_interactive(dispatcher, request, command, input_line)
        },
    )
}

fn execute_interactive(
    dispatcher: &Dispatcher,
    request: ControlRequest,
    command: ControlCommand,
    input_line: Option<usize>,
) -> ControlResponse {
    let mut normalized = command.into_request(request.request_id.clone(), RequestOrigin::Agent);
    normalized.expected_project_id = request.expected_project_id;
    match dispatcher.dispatch_request(normalized) {
        Ok(result) => compact_agent_response(ControlResponse::success(
            request.request_id,
            result.sequence,
            result.output.into(),
        )),
        Err(error) => {
            let error = error.protocol_error();
            let error = if error.code == ErrorCode::InvalidRequest {
                with_input_line(error, input_line)
            } else {
                error
            };
            ControlResponse::failure(request.request_id, None, error)
        }
    }
}

fn write_response(response: &ControlResponse) -> Result<(), String> {
    serde_json::to_writer_pretty(io::stdout().lock(), response)
        .map_err(|error| format!("response could not be encoded: {error}"))?;
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{annotate_batch_error, execute_interactive, with_input_line};
    use riffra_control::{ControlResponse, ErrorCode, ProtocolError};
    use riffra_runtime::Dispatcher;
    use serde_json::json;
    use std::fs;

    fn handle_request(dispatcher: &Dispatcher, line: &str) -> ControlResponse {
        super::interactive::handle_line(line, None, |request, command, input_line| {
            execute_interactive(dispatcher, request, command, input_line)
        })
    }

    fn open_test_dispatcher(root: std::path::PathBuf) -> Dispatcher {
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[]}"#,
        )
        .unwrap();
        Dispatcher::open(root.clone(), root.clone(), root).unwrap()
    }

    #[test]
    fn interactive_mutations_return_a_compact_receipt() {
        let root = std::env::temp_dir().join(format!(
            "riffra-cli-mutation-receipt-{}",
            std::process::id()
        ));
        let dispatcher = open_test_dispatcher(root.clone());
        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"mutation","command":"track.add","params":{"name":"Bass","kind":"instrument"}}"#,
        );

        assert!(response.ok);
        assert_eq!(response.sequence, Some(1));
        let result = response.result.unwrap();
        assert_eq!(result.result_type, "mutation");
        assert!(result.value.get("canonical").is_none());
        assert!(result.value.get("createdEntityIds").is_some());
        assert!(!result.value.to_string().contains("arrangement"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_receipt_contains_only_generated_notes_and_invalid_ids_fail() {
        let root = std::env::temp_dir().join(format!(
            "riffra-cli-note-duplicate-receipt-{}",
            std::process::id()
        ));
        let dispatcher = open_test_dispatcher(root.clone());

        let track = handle_request(
            &dispatcher,
            &json!({
                "requestId": "track",
                "command": "track.add",
                "params": {"name": "Keys", "kind": "instrument"}
            })
            .to_string(),
        );
        let track_id = track.result.as_ref().unwrap().value["createdEntityIds"]["tracks"][0]
            .as_str()
            .unwrap();
        let clip = handle_request(
            &dispatcher,
            &json!({
                "requestId": "clip",
                "command": "clip.midi.create",
                "params": {
                    "trackId": track_id,
                    "startTick": 0,
                    "durationTicks": 1920
                }
            })
            .to_string(),
        );
        let clip_id = clip.result.as_ref().unwrap().value["createdEntityIds"]["midiClips"][0]
            .as_str()
            .unwrap();

        let first_note = handle_request(
            &dispatcher,
            &json!({
                "requestId": "note-1",
                "command": "clip.midi.note.add",
                "params": {
                    "clipId": clip_id,
                    "pitch": 60,
                    "startTick": 0,
                    "durationTicks": 480,
                    "velocity": 96,
                    "channel": 1
                }
            })
            .to_string(),
        );
        let first_note_id =
            first_note.result.as_ref().unwrap().value["createdEntityIds"]["midiNotes"][0]
                .as_str()
                .unwrap()
                .to_owned();
        let second_note = handle_request(
            &dispatcher,
            &json!({
                "requestId": "note-2",
                "command": "clip.midi.note.add",
                "params": {
                    "clipId": clip_id,
                    "pitch": 64,
                    "startTick": 480,
                    "durationTicks": 480,
                    "velocity": 96,
                    "channel": 1
                }
            })
            .to_string(),
        );
        let second_note_id =
            second_note.result.as_ref().unwrap().value["createdEntityIds"]["midiNotes"][0]
                .as_str()
                .unwrap()
                .to_owned();

        let duplicated = handle_request(
            &dispatcher,
            &json!({
                "requestId": "duplicate",
                "command": "clip.midi.note.duplicate",
                "params": {
                    "clipId": clip_id,
                    "noteIds": [first_note_id, second_note_id],
                    "offsetTicks": 480
                }
            })
            .to_string(),
        );
        assert!(duplicated.ok);
        assert_eq!(duplicated.result.as_ref().unwrap().result_type, "mutation");
        let generated_ids =
            duplicated.result.as_ref().unwrap().value["createdEntityIds"]["midiNotes"]
                .as_array()
                .unwrap();
        assert_eq!(generated_ids.len(), 2);
        assert!(generated_ids.iter().all(|id| {
            id.as_str() != Some(first_note_id.as_str())
                && id.as_str() != Some(second_note_id.as_str())
        }));
        assert_ne!(generated_ids[0], generated_ids[1]);

        let invalid = handle_request(
            &dispatcher,
            &json!({
                "requestId": "invalid-duplicate",
                "command": "clip.midi.note.duplicate",
                "params": {
                    "clipId": clip_id,
                    "noteIds": [first_note_id, "note:missing"],
                    "offsetTicks": 480
                }
            })
            .to_string(),
        );
        assert!(!invalid.ok);
        assert_eq!(
            invalid.error.as_ref().map(|error| error.code),
            Some(ErrorCode::CommandFailed)
        );
        assert!(invalid.result.is_none());

        let current = handle_request(
            &dispatcher,
            &json!({
                "requestId": "inspect",
                "command": "session.inspect",
                "params": {}
            })
            .to_string(),
        );
        assert_eq!(current.sequence, Some(5));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_request_cases_return_consistent_errors() {
        let root =
            std::env::temp_dir().join(format!("riffra-cli-protocol-params-{}", std::process::id()));
        let dispatcher = open_test_dispatcher(root.clone());
        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"43","command":"track.add","params":{"name":"Bass"}}"#,
        );
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().unwrap().code,
            ErrorCode::InvalidRequest
        );

        let response = super::interactive::handle_line(
            "{\"requestId\":",
            Some(3),
            |request, command, line| {
                super::execute_interactive(&dispatcher, request, command, line)
            },
        );
        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.details.unwrap()["inputLine"], 3);
        assert!(error.message.starts_with("input line 3: "));

        let error = with_input_line(
            ProtocolError::new(ErrorCode::InvalidRequest, "invalid command parameters")
                .with_details(serde_json::json!({"path":"/notes/37/velocity"})),
            Some(12),
        );
        let details = error.details.unwrap();
        assert_eq!(details["inputLine"], 12);
        assert_eq!(details["path"], "/notes/37/velocity");

        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"44","command":"unknown.command","params":{}}"#,
        );
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().unwrap().code,
            ErrorCode::InvalidRequest
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn created_track_receipt_drives_instrument_and_track_update() {
        let root = std::env::temp_dir().join(format!(
            "riffra-cli-created-track-flow-{}",
            std::process::id()
        ));
        let resources = root.join("resources");
        fs::create_dir_all(resources.join("drum-kit")).unwrap();
        fs::write(
            resources.join("drum-kit/definition.json"),
            br#"{"metadata":{"name":"Drum Kit"}}"#,
        )
        .unwrap();
        fs::write(
            resources.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[{"id":"drum-kit","name":"Drum Kit","description":"Test drums","author":"Riffra","category":"Drums","tags":["test"],"recommendedRange":{"minMidi":36,"maxMidi":84},"preview":{"tempoBpm":120.0,"ticksPerBeat":480,"timeSignature":{"numerator":4,"denominator":4},"lengthTicks":1920,"notes":[{"tick":0,"durationTicks":480,"note":48,"velocity":100}]},"definitionPath":"drum-kit/definition.json","resourceBasePath":"drum-kit"}]}"#,
        )
        .unwrap();
        let dispatcher = Dispatcher::open(root.clone(), resources, root.clone()).unwrap();

        let lead = handle_request(
            &dispatcher,
            r#"{"requestId":"lead","command":"track.add","params":{"name":"Lead","kind":"instrument"}}"#,
        );
        let pad = handle_request(
            &dispatcher,
            r#"{"requestId":"pad","command":"track.add","params":{"name":"Pad","kind":"instrument"}}"#,
        );
        let drums = handle_request(
            &dispatcher,
            r#"{"requestId":"drums","command":"track.add","params":{"name":"Drums","kind":"instrument"}}"#,
        );
        assert!(lead.ok && pad.ok && drums.ok);
        let lead_id = lead.result.as_ref().unwrap().value["createdEntityIds"]["tracks"][0]
            .as_str()
            .unwrap();
        let pad_id = pad.result.as_ref().unwrap().value["createdEntityIds"]["tracks"][0]
            .as_str()
            .unwrap();
        let drums_id = drums.result.as_ref().unwrap().value["createdEntityIds"]["tracks"][0]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(lead_id, drums_id);
        assert_ne!(pad_id, drums_id);

        let instrument = handle_request(
            &dispatcher,
            &json!({
                "requestId":"instrument",
                "command":"instrument.apply",
                "params":{"trackId":drums_id,"instrumentId":"builtin:drum-kit"}
            })
            .to_string(),
        );
        assert!(instrument.ok);
        assert_eq!(
            instrument.result.unwrap().value["createdEntityIds"]["devices"][0],
            format!("device:instrument:{drums_id}")
        );

        let update = handle_request(
            &dispatcher,
            &json!({
                "requestId":"update",
                "command":"track.update",
                "params":{"trackId":drums_id,"gainDb":-12.0,"pan":-0.5}
            })
            .to_string(),
        );
        assert!(update.ok);

        let list = handle_request(
            &dispatcher,
            r#"{"requestId":"list","command":"track.list","params":{}}"#,
        );
        assert!(list.ok);
        let tracks = list.result.unwrap().value.as_array().unwrap().clone();
        let lead = tracks.iter().find(|track| track["id"] == lead_id).unwrap();
        let pad = tracks.iter().find(|track| track["id"] == pad_id).unwrap();
        let drums = tracks.iter().find(|track| track["id"] == drums_id).unwrap();
        assert!(lead["instrument"].is_null());
        assert!(pad["instrument"].is_null());
        assert_eq!(drums["gainDb"], -12.0);
        assert_eq!(drums["pan"], -0.5);
        assert_eq!(drums["instrument"]["source"], "internal");
        assert_eq!(drums["instrument"]["presetId"], "drum-kit");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn split_tick_is_required_in_protocol_requests() {
        let root =
            std::env::temp_dir().join(format!("riffra-cli-protocol-split-{}", std::process::id()));
        let dispatcher = open_test_dispatcher(root.clone());
        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"44","command":"clip.audio.split","params":{"clipId":"clip:missing"}}"#,
        );
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().unwrap().code,
            ErrorCode::InvalidRequest
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn core_failures_return_command_failed() {
        let root = std::env::temp_dir().join(format!(
            "riffra-cli-protocol-command-{}",
            std::process::id()
        ));
        let dispatcher = open_test_dispatcher(root.clone());
        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"45","command":"track.remove","params":{"trackId":"track:missing"}}"#,
        );
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().unwrap().code,
            ErrorCode::CommandFailed
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn runtime_host_commands_return_runtime_unavailable_in_standalone_mode() {
        let root = std::env::temp_dir().join(format!(
            "riffra-cli-runtime-unavailable-{}",
            std::process::id()
        ));
        let dispatcher = open_test_dispatcher(root.clone());
        let response = handle_request(
            &dispatcher,
            r#"{"requestId":"46","command":"missing.list","params":{}}"#,
        );
        assert!(!response.ok);
        assert_eq!(
            response.error.as_ref().unwrap().code,
            ErrorCode::RuntimeUnavailable
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn batch_errors_are_annotated_with_physical_input_lines() {
        let response = ControlResponse::failure(
            "batch",
            None,
            ProtocolError::new(ErrorCode::InvalidRequest, "batch operation failed")
                .with_details(json!({"operationIndex": 2})),
        );
        let response = annotate_batch_error(response, Some(&[1, 4, 7]));
        let error = response.error.unwrap();
        assert_eq!(error.details.unwrap()["inputLine"], 7);
        assert_eq!(error.message, "input line 7: batch operation failed");
    }
}
