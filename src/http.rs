use crate::{
    AppState, auth,
    error::{ApiError, Result},
    model::*,
};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::Request,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use serde_json::{Value, json};
use std::time::Instant;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/events", get(list).post(create))
        .route("/events/mine", get(mine))
        .route("/events/{id}", get(detail).put(edit))
        .route("/events/{id}/status", patch(change_status))
        .route("/internal/events", get(internal_list))
        .route("/internal/events/{id}", get(internal_detail))
        .route(
            "/internal/events/{id}/sectors/{sector}/reserve",
            post(reserve),
        )
        .route(
            "/internal/events/{id}/sectors/{sector}/release",
            post(release),
        )
        .route(
            "/internal/events/{id}/sectors/{sector}/confirm",
            post(confirm),
        )
        .fallback(|| async { ApiError::missing() })
        .layer(DefaultBodyLimit::max(5 * 1024 * 1024))
        .layer(middleware::from_fn(envelope_and_log))
        .with_state(state)
}
async fn envelope_and_log(request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "unmatched".into());
    let response = next.run(request).await;
    let status = response.status();
    tracing::info!(%method,route,status=status.as_u16(),elapsed_ms=started.elapsed().as_millis(),"request_completed");
    if !status.is_client_error() && !status.is_server_error() {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    parts.headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    let bytes = to_bytes(body, 5 * 1024 * 1024).await.unwrap_or_default();
    if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && value["error"]["code"].is_string()
        && value["error"]["message"].is_string()
    {
        return (parts, Json(value)).into_response();
    }
    let code = if status == StatusCode::NOT_FOUND {
        "not_found"
    } else if status.is_server_error() {
        "internal_error"
    } else {
        "invalid_request"
    };
    (
        parts,
        Json(json!({"error":{"code":code,"message":"La solicitud no es válida."}})),
    )
        .into_response()
}
fn json_body<T>(body: std::result::Result<Json<T>, JsonRejection>, event: bool) -> Result<T> {
    body.map(|Json(value)| value)
        .map_err(|rejection| match rejection {
            JsonRejection::JsonDataError(_) if event => ApiError::invalid(),
            _ => ApiError::request(),
        })
}
async fn health(State(state): State<AppState>) -> Result<Json<Value>> {
    drop(state.lock()?);
    Ok(Json(
        json!({"status":"ok","service":"events","storage":"memory","time":state.now()}),
    ))
}
async fn list(
    State(state): State<AppState>,
    query: std::result::Result<Query<Filters>, QueryRejection>,
) -> Result<Json<Vec<Event>>> {
    let Query(filters) = query.map_err(|_| ApiError::request())?;
    Ok(Json(state.lock()?.list(&filters, state.now())))
}
async fn mine(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Vec<Event>>> {
    let user = auth::organizer(&headers, &state.config.jwt_secret)?;
    Ok(Json(state.lock()?.mine(&user.sub)))
}
async fn detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Event>> {
    let user = auth::optional(&headers, &state.config.jwt_secret)?;
    let event = state
        .lock()?
        .events
        .get(&id)
        .cloned()
        .ok_or_else(ApiError::missing)?;
    if event.status == Status::Draft
        && !user.is_some_and(|u| u.role == "organizer" && u.sub == event.organizer_id)
    {
        return Err(ApiError::missing());
    }
    Ok(Json(event))
}
async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: std::result::Result<Json<EventInput>, JsonRejection>,
) -> Result<impl IntoResponse> {
    let user = auth::organizer(&headers, &state.config.jwt_secret)?;
    let event = state
        .lock()?
        .create(&user.sub, json_body(body, true)?, state.now())?;
    Ok((StatusCode::CREATED, Json(event)))
}
async fn edit(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: std::result::Result<Json<EventInput>, JsonRejection>,
) -> Result<Json<Event>> {
    let user = auth::organizer(&headers, &state.config.jwt_secret)?;
    Ok(Json(state.lock()?.edit(
        &id,
        &user.sub,
        json_body(body, true)?,
        state.now(),
    )?))
}
async fn change_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: std::result::Result<Json<StatusInput>, JsonRejection>,
) -> Result<Json<Event>> {
    let user = auth::organizer(&headers, &state.config.jwt_secret)?;
    Ok(Json(state.lock()?.status(
        &id,
        &user.sub,
        json_body(body, true)?.status,
        state.now(),
    )?))
}
async fn internal_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Event>> {
    auth::internal(&headers, &state.config.internal_key)?;
    Ok(Json(
        state
            .lock()?
            .events
            .get(&id)
            .cloned()
            .ok_or_else(ApiError::missing)?,
    ))
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InternalFilters {
    organizer_id: Option<String>,
}
async fn internal_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: std::result::Result<Query<InternalFilters>, QueryRejection>,
) -> Result<Json<Vec<Event>>> {
    auth::internal(&headers, &state.config.internal_key)?;
    let Query(filters) = query.map_err(|_| ApiError::request())?;
    let store = state.lock()?;
    let mut items: Vec<Event> = match filters.organizer_id {
        Some(owner) => store.mine(&owner),
        None => store.events.values().cloned().collect(),
    };
    items.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    Ok(Json(items))
}
async fn reserve(
    State(state): State<AppState>,
    Path((id, sector)): Path<(String, String)>,
    headers: HeaderMap,
    body: std::result::Result<Json<ReservationInput>, JsonRejection>,
) -> Result<Json<ReservationResponse>> {
    auth::internal(&headers, &state.config.internal_key)?;
    Ok(Json(state.lock()?.reserve(
        &id,
        &sector,
        json_body(body, false)?,
        state.now(),
    )?))
}
async fn release(
    State(state): State<AppState>,
    Path((id, sector)): Path<(String, String)>,
    headers: HeaderMap,
    body: std::result::Result<Json<OrderInput>, JsonRejection>,
) -> Result<Json<Value>> {
    auth::internal(&headers, &state.config.internal_key)?;
    Ok(Json(state.lock()?.change_reservation(
        &id,
        &sector,
        json_body(body, false)?,
        false,
    )?))
}
async fn confirm(
    State(state): State<AppState>,
    Path((id, sector)): Path<(String, String)>,
    headers: HeaderMap,
    body: std::result::Result<Json<OrderInput>, JsonRejection>,
) -> Result<Json<Value>> {
    auth::internal(&headers, &state.config.internal_key)?;
    Ok(Json(state.lock()?.change_reservation(
        &id,
        &sector,
        json_body(body, false)?,
        true,
    )?))
}
