use axum::{
    Json,
    body::Bytes,
    extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, close_code},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use riffra_control::{ErrorCode, HostStream, ProtocolError, StreamReader};
use std::{ops::ControlFlow, time::Duration};
use tokio::{
    sync::{broadcast, mpsc},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const PING_INTERVAL: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) enum RelayChannel {
    Queue(usize),
    Broadcast(usize),
}

#[derive(Clone)]
pub(super) enum SocketMessage {
    Text(String),
    Binary(Vec<u8>),
    Close(u16),
}

enum RelaySender {
    Queue(mpsc::Sender<SocketMessage>),
    Broadcast(broadcast::Sender<SocketMessage>),
}

impl RelaySender {
    fn send(&self, message: SocketMessage) -> bool {
        match self {
            Self::Queue(sender) => sender.blocking_send(message).is_ok(),
            Self::Broadcast(sender) => sender.send(message).is_ok(),
        }
    }
}

enum SocketSource {
    Queue(mpsc::Receiver<SocketMessage>),
    Broadcast(broadcast::Receiver<SocketMessage>),
}

impl SocketSource {
    async fn recv(&mut self) -> Option<SocketMessage> {
        match self {
            Self::Queue(receiver) => receiver.recv().await,
            Self::Broadcast(receiver) => loop {
                match receiver.recv().await {
                    Ok(message) => return Some(message),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            },
        }
    }
}

pub(super) fn host_unavailable(error: ProtocolError) -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response()
}

pub(super) async fn open_host_stream<T: Send + 'static>(
    open: impl FnOnce() -> Result<T, ProtocolError> + Send + 'static,
) -> Result<T, ProtocolError> {
    match tokio::task::spawn_blocking(open).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(ProtocolError::new(
            ErrorCode::HostUnavailable,
            format!("Host connection task failed: {error}"),
        )),
    }
}

pub(super) async fn relay_stream<S: HostStream>(
    mut socket: WebSocket,
    stream: S,
    cancel: CancellationToken,
    reader_thread: &'static str,
    channel: RelayChannel,
    mut convert: impl FnMut(S::Item) -> SocketMessage + Send + 'static,
) {
    let (sender, mut source) = match channel {
        RelayChannel::Queue(capacity) => {
            let (sender, receiver) = mpsc::channel(capacity);
            (RelaySender::Queue(sender), SocketSource::Queue(receiver))
        }
        RelayChannel::Broadcast(capacity) => {
            let (sender, receiver) = broadcast::channel(capacity);
            (
                RelaySender::Broadcast(sender),
                SocketSource::Broadcast(receiver),
            )
        }
    };
    let spawned = tokio::task::spawn_blocking(move || {
        StreamReader::spawn(reader_thread, stream, move |item| {
            let message = match item {
                Ok(item) => convert(item),
                Err(error) => {
                    tracing::warn!(%error, "Host stream reader ended");
                    return ControlFlow::Break(());
                }
            };
            let closes = matches!(message, SocketMessage::Close(_));
            if sender.send(message) && !closes {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })
    })
    .await;
    let reader = match spawned {
        Ok(Ok(reader)) => reader,
        Ok(Err(error)) => {
            tracing::warn!(%error, "Host stream reader could not start");
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
        Err(error) => {
            tracing::warn!(%error, "Host stream reader task failed");
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
    };
    let close_code = run(&mut socket, &mut source, &cancel).await;
    drop(source);
    if let Err(error) = tokio::task::spawn_blocking(move || drop(reader)).await {
        tracing::warn!(%error, "Host stream reader cleanup failed");
    }
    if let Some(code) = close_code {
        send_close(&mut socket, code).await;
    }
}

async fn run(
    socket: &mut WebSocket,
    source: &mut SocketSource,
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
            message = source.recv() => {
                let Some(message) = message else {
                    return Some(close_code::RESTART);
                };
                match message {
                    SocketMessage::Text(text) => {
                        if !send_with_cancel(socket, Message::Text(Utf8Bytes::from(text)), cancel).await {
                            return Some(close_code::AWAY);
                        }
                    }
                    SocketMessage::Binary(bytes) => {
                        if !send_with_cancel(socket, Message::Binary(Bytes::from(bytes)), cancel).await {
                            return Some(close_code::AWAY);
                        }
                    }
                    SocketMessage::Close(code) => return Some(code),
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
