//! Host notification delivery over WebSocket.

use super::AppState;
use axum::{
    Json,
    body::Bytes,
    extract::{
        State,
        ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade, close_code},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use riffra_control::{
    ErrorCode, HostEventFrame, HostEventReader, LocalHostEventStream, ProtocolError,
};
use std::{ops::ControlFlow, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

const CHANNEL_CAPACITY: usize = 64;
const PING_INTERVAL: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const EVENT_READER_THREAD: &str = "riffra-web-events";

pub(super) async fn socket(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    let token = state.connections.token();
    let client = Arc::clone(&state.client);
    let opened = tokio::task::spawn_blocking(move || client.open_event_stream()).await;
    let stream = match opened {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => return host_unavailable(error),
        Err(error) => {
            return host_unavailable(ProtocolError::new(
                ErrorCode::HostUnavailable,
                format!("Host event connection task failed: {error}"),
            ));
        }
    };
    let cancel = state.cancel.clone();
    ws.on_upgrade(move |socket| async move {
        let _token = token;
        run(socket, stream, cancel).await;
    })
}

fn host_unavailable(error: ProtocolError) -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response()
}

async fn run(mut socket: WebSocket, stream: LocalHostEventStream, cancel: CancellationToken) {
    let (sender, mut receiver) = mpsc::channel(CHANNEL_CAPACITY);
    let spawned = tokio::task::spawn_blocking(move || {
        HostEventReader::spawn(EVENT_READER_THREAD, stream, move |event| {
            let frame = match event {
                Ok(frame) => frame,
                Err(error) => {
                    tracing::warn!(%error, "Host event stream ended");
                    return ControlFlow::Break(());
                }
            };
            if matches!(frame.event.as_str(), "audio-meters" | "transport-status") {
                return ControlFlow::Continue(());
            }
            if sender.blocking_send(frame).is_err() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
    })
    .await;
    let reader = match spawned {
        Ok(Ok(reader)) => reader,
        Ok(Err(error)) => {
            tracing::warn!(%error, "Host event reader could not start");
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
        Err(error) => {
            tracing::warn!(%error, "Host event reader task failed");
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
    };
    let close_code = event_loop(&mut socket, &mut receiver, &cancel).await;
    drop(receiver);
    if let Err(error) = tokio::task::spawn_blocking(move || drop(reader)).await {
        tracing::warn!(%error, "Host event reader cleanup failed");
    }
    if let Some(code) = close_code {
        send_close(&mut socket, code).await;
    }
}

async fn event_loop(
    socket: &mut WebSocket,
    receiver: &mut mpsc::Receiver<HostEventFrame>,
    cancel: &CancellationToken,
) -> Option<u16> {
    let mut ping = tokio::time::interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_seen = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Some(close_code::AWAY);
        }
        tokio::select! {
            _ = cancel.cancelled() => return Some(close_code::AWAY),
            frame = receiver.recv() => {
                let Some(frame) = frame else {
                    return Some(close_code::RESTART);
                };
                let text = match serde_json::to_string(&frame) {
                    Ok(text) => text,
                    Err(error) => {
                        tracing::warn!(%error, "Host event could not be encoded");
                        return Some(close_code::ERROR);
                    }
                };
                if !send_with_cancel(socket, Message::Text(Utf8Bytes::from(text)), cancel).await {
                    return Some(close_code::AWAY);
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
                Some(Ok(_)) => last_seen = Instant::now(),
            },
            _ = ping.tick() => {
                if last_seen.elapsed() >= IDLE_TIMEOUT {
                    tracing::warn!("WebSocket client stopped answering");
                    return Some(close_code::AWAY);
                }
                if !send_with_cancel(socket, Message::Ping(Bytes::new()), cancel).await {
                    return Some(close_code::AWAY);
                }
            }
        }
    }
}

async fn send_with_cancel(
    socket: &mut WebSocket,
    message: Message,
    cancel: &CancellationToken,
) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    let send = tokio::time::timeout(SEND_TIMEOUT, socket.send(message));
    tokio::select! {
        result = send => matches!(result, Ok(Ok(()))),
        _ = cancel.cancelled() => false,
    }
}

async fn send_close(socket: &mut WebSocket, code: u16) {
    let frame = CloseFrame {
        code,
        reason: Utf8Bytes::from_static(""),
    };
    match tokio::time::timeout(CLOSE_TIMEOUT, socket.send(Message::Close(Some(frame)))).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "WebSocket close could not be sent"),
        Err(_) => tracing::warn!("WebSocket close timed out"),
    }
}
