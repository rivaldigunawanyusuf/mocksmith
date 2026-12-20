//! Server-sent event stream for one project: `GET /api/projects/{id}/events`.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue, Method};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use core_types::{HelloEvent, LaggedEvent, SseEvent};
use futures_util::StreamExt;
use futures_util::stream;
use time::OffsetDateTime;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use crate::ServerState;
use crate::management::{authorize_owner, error_response};

pub async fn events(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let project = match authorize_owner(&state, &headers, &project_id, &method).await {
        Ok(project) => project,
        Err(error) => return error_response(&error),
    };

    let receiver = state.router.events.subscribe(&project_id);
    let hello = SseEvent::Hello(HelloEvent {
        project_id: project_id.clone(),
        version: project.current_version,
        server_time: OffsetDateTime::now_utc(),
    });
    let hello_stream = stream::once(async move { Ok::<Event, Infallible>(to_event(&hello)) });
    let broadcast_stream = BroadcastStream::new(receiver).filter_map(|item| async move {
        match item {
            Ok(event) => Some(Ok::<Event, Infallible>(to_event(&event))),
            Err(BroadcastStreamRecvError::Lagged(missed)) => {
                Some(Ok(to_event(&SseEvent::Lagged(LaggedEvent { missed }))))
            }
        }
    });

    let sse = Sse::new(hello_stream.chain(broadcast_stream)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    );
    let mut response = sse.into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

fn to_event(event: &SseEvent) -> Event {
    let payload = event.payload().unwrap_or(serde_json::Value::Null);
    Event::default()
        .event(event.event_name())
        .json_data(payload)
        .unwrap_or_else(|_| Event::default().comment("event serialization failed"))
}
