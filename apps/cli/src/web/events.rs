//! Host notification delivery over WebSocket.

use super::{
    AppState,
    socket::{self as web_socket, RelayChannel, SocketMessage},
};
use axum::extract::{
    State,
    ws::{WebSocket, WebSocketUpgrade, close_code},
};
use axum::response::Response;
use riffra_control::LocalHostEventStream;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const CHANNEL_CAPACITY: usize = 64;
const EVENT_READER_THREAD: &str = "riffra-web-events";

pub(super) async fn socket(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    let token = state.connections.token();
    let client = Arc::clone(&state.client);
    let stream = match web_socket::open_host_stream(move || client.open_event_stream()).await {
        Ok(stream) => stream,
        Err(error) => return web_socket::host_unavailable(error),
    };
    let cancel = state.cancel.clone();
    ws.on_upgrade(move |socket| async move {
        let _token = token;
        run(socket, stream, cancel).await;
    })
}

async fn run(socket: WebSocket, stream: LocalHostEventStream, cancel: CancellationToken) {
    web_socket::relay_stream(
        socket,
        stream,
        cancel,
        EVENT_READER_THREAD,
        RelayChannel::Queue(CHANNEL_CAPACITY),
        |frame| match serde_json::to_string(&frame) {
            Ok(text) => SocketMessage::Text(text),
            Err(error) => {
                tracing::warn!(%error, "Host event could not be encoded");
                SocketMessage::Close(close_code::ERROR)
            }
        },
    )
    .await;
}
