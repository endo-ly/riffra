//! Host engine output delivery over WebSocket.

use super::{
    AppState,
    socket::{self as web_socket, RelayChannel, SocketMessage},
};
use axum::{
    extract::{
        Query, State,
        ws::{WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use riffra_control::{LocalHostOutputStream, OutputFrame};
use serde::Deserialize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const OUTPUT_CHANNEL_CAPACITY: usize = 10;
const OUTPUT_READER_THREAD: &str = "riffra-web-output";
const REPLACED_CLOSE_CODE: u16 = 4001;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OutputQuery {
    silence_device: bool,
}

pub(super) async fn socket(
    State(state): State<AppState>,
    Query(query): Query<OutputQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let token = state.connections.token();
    let client = Arc::clone(&state.client);
    let silence_device = query.silence_device;
    let stream =
        match web_socket::open_host_stream(move || client.open_output_stream(silence_device)).await
        {
            Ok(stream) => stream,
            Err(error) => return web_socket::host_unavailable(error),
        };
    let cancel = state.cancel.clone();
    ws.on_upgrade(move |socket| async move {
        let _token = token;
        run(socket, stream, cancel).await;
    })
}

async fn run(socket: WebSocket, stream: LocalHostOutputStream, cancel: CancellationToken) {
    web_socket::relay_stream(
        socket,
        stream,
        cancel,
        OUTPUT_READER_THREAD,
        RelayChannel::Broadcast(OUTPUT_CHANNEL_CAPACITY),
        |frame| match frame {
            OutputFrame::Block(block) => SocketMessage::Binary(block.encode_payload()),
            OutputFrame::Replaced => SocketMessage::Close(REPLACED_CLOSE_CODE),
        },
    )
    .await;
}
