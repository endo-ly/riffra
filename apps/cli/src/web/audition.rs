//! Audition file delivery through the web gateway.

use super::{AppState, commands};
use axum::{
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use riffra_api::{
    ControlCommand, RuntimeCommand,
    client::job_status_from_response,
    output::{BackgroundJobStatus, JobState},
    params::IdParams,
};
use riffra_control::{ControlResponse, ErrorCode, ProtocolError};
use std::{path::PathBuf, sync::Arc};
use tower_http::services::ServeFile;

pub(super) async fn audio(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    request: Request,
) -> Response {
    with_no_store(audio_response(state, job_id, request).await)
}

async fn audio_response(state: AppState, job_id: String, request: Request) -> Response {
    let client = Arc::clone(&state.client);
    let command = ControlCommand::from(RuntimeCommand::JobGet(IdParams { id: job_id }));
    let result = tokio::task::spawn_blocking(move || client.request(command, None)).await;
    let response = match result {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => return commands::error_response(error),
        Err(error) => {
            return commands::error_response(ProtocolError::new(
                ErrorCode::HostUnavailable,
                format!("web audition task failed: {error}"),
            ));
        }
    };
    respond_for_job(response, request).await
}

async fn respond_for_job(response: ControlResponse, request: Request) -> Response {
    let Some(path) = completed_audition_path(&response) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    serve_file(path, request).await
}

fn completed_audition_path(response: &ControlResponse) -> Option<PathBuf> {
    if !response.ok {
        return None;
    }
    let Ok(Some(status)) = job_status_from_response(response) else {
        return None;
    };
    match status {
        BackgroundJobStatus::Audition {
            state: JobState::Completed,
            result: Some(path),
            ..
        } if !path.is_empty() => Some(PathBuf::from(path)),
        _ => None,
    }
}

async fn serve_file(path: PathBuf, request: Request) -> Response {
    let mut service = ServeFile::new(path);
    match service.try_call(request).await {
        Ok(response) => response.into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn with_no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use riffra_api::output::ControlOutput;
    use riffra_control::CommandResult;

    fn job_response(status: BackgroundJobStatus) -> ControlResponse {
        let result: CommandResult = ControlOutput::Job(Some(status)).into();
        ControlResponse::success("test", 1, result)
    }

    #[tokio::test]
    async fn completed_audition_job_serves_file_and_range() {
        // Arrange
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("audition.wav");
        std::fs::write(&path, b"0123456789abcdef").unwrap();
        let job = job_response(BackgroundJobStatus::Audition {
            id: "job:1".into(),
            state: JobState::Completed,
            progress: None,
            message: String::new(),
            result: Some(path.to_string_lossy().into_owned()),
        });
        let range_request = Request::builder()
            .header(header::RANGE, "bytes=4-9")
            .body(Body::empty())
            .unwrap();

        // Act
        let full = with_no_store(respond_for_job(job.clone(), Request::new(Body::empty())).await);
        let range = with_no_store(respond_for_job(job, range_request).await);

        // Assert
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(full.headers()[header::CACHE_CONTROL], "private, no-store");
        let full_body = axum::body::to_bytes(full.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(full_body.as_ref(), b"0123456789abcdef");
        assert_eq!(range.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(range.headers()[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(range.headers()[header::CONTENT_RANGE], "bytes 4-9/16");
        let range_body = axum::body::to_bytes(range.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(range_body.as_ref(), b"456789");
    }

    #[tokio::test]
    async fn other_jobs_and_missing_files_are_not_found() {
        // Arrange
        let running = job_response(BackgroundJobStatus::Audition {
            id: "job:2".into(),
            state: JobState::Running,
            progress: None,
            message: String::new(),
            result: Some("/tmp/audition.wav".into()),
        });
        let no_path = job_response(BackgroundJobStatus::Audition {
            id: "job:3".into(),
            state: JobState::Completed,
            progress: None,
            message: String::new(),
            result: None,
        });
        let render = job_response(BackgroundJobStatus::Render {
            id: "job:4".into(),
            state: JobState::Completed,
            progress: None,
            message: String::new(),
            result: None,
        });
        let missing = job_response(BackgroundJobStatus::Audition {
            id: "job:5".into(),
            state: JobState::Completed,
            progress: None,
            message: String::new(),
            result: Some("/definitely/missing/audition.wav".into()),
        });

        // Act
        let mut statuses = Vec::new();
        for job in [running, no_path, render, missing] {
            let response = with_no_store(respond_for_job(job, Request::new(Body::empty())).await);
            statuses.push(response.status());
        }

        // Assert
        assert_eq!(
            statuses,
            [
                StatusCode::NOT_FOUND,
                StatusCode::NOT_FOUND,
                StatusCode::NOT_FOUND,
                StatusCode::NOT_FOUND
            ]
        );
    }
}
