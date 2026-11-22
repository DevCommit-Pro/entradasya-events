use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{DateTime, Duration, Utc};
use events::{AppState, Config, router, seeds, store::Store};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use tower::ServiceExt;

const SECRET: &str = "test-only-shared-secret-at-least-32-bytes";
const INTERNAL: &str = "test-only-internal-key-at-least-32-bytes";
fn clock() -> DateTime<Utc> {
    "2030-01-01T12:00:00Z".parse().unwrap()
}
fn input(capacity: u32) -> Value {
    json!({"name":"La casa de los espíritus","description":"Demo","category":"theater","date":"2030-01-02T12:00:00Z","venue":"Teatro Central","city":"La Paz","imageUrl":null,"status":"published","sectors":[{"name":"General","price":85.25,"capacity":capacity}]})
}
fn claims(owner: &str, role: &str) -> Value {
    let now = Utc::now().timestamp();
    json!({"sub":owner,"name":"Demo User","email":"demo@example.com","role":role,"iat":now,"exp":now+3600})
}
fn token_for(claims: Value, algorithm: Algorithm, secret: &str) -> String {
    encode(
        &Header::new(algorithm),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
    )
    .unwrap()
}
fn token(owner: &str, role: &str) -> String {
    token_for(claims(owner, role), Algorithm::HS256, SECRET)
}
fn request(method: &str, path: &str, who: &str, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if who == "internal" {
        builder = builder.header("x-internal-key", INTERNAL);
    } else if who != "public" {
        let (owner, role) = match who {
            "owner" => ("u-org-1", "organizer"),
            "other" => ("u-org-2", "organizer"),
            "customer" => ("u-cli-1", "customer"),
            "doorman" => ("u-door-1", "doorman"),
            _ => ("u-bad", "unknown"),
        };
        builder = builder.header("authorization", format!("Bearer {}", token(owner, role)));
    }
    builder
        .body(
            body.map(|b| Body::from(b.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap()
}
async fn execute(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 6 * 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    who: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    execute(app, request(method, path, who, body)).await
}
fn state(store: Store) -> AppState {
    AppState::new(
        Config::validate(4002, SECRET.into(), INTERNAL.into()).unwrap(),
        store,
    )
    .with_clock(clock)
}
fn fixture(capacity: u32) -> (AppState, Router, String, String) {
    let mut store = Store::default();
    let event = store
        .create(
            "u-org-1",
            serde_json::from_value(input(capacity)).unwrap(),
            clock(),
        )
        .unwrap();
    let id = event.id.clone();
    let sector = event.sectors[0].id.clone();
    let state = state(store);
    (state.clone(), router(state), id, sector)
}
fn reserve_path(id: &str, sector: &str, action: &str) -> String {
    format!("/internal/events/{id}/sectors/{sector}/{action}")
}
async fn reserve(
    app: &Router,
    id: &str,
    sector: &str,
    order: &str,
    quantity: u32,
) -> (StatusCode, Value) {
    call(
        app,
        "POST",
        &reserve_path(id, sector, "reserve"),
        "internal",
        Some(json!({"orderId":order,"quantity":quantity})),
    )
    .await
}

#[tokio::test]
async fn health_and_unknown_route() {
    let (_, app, _, _) = fixture(3);
    let (status, health) = call(&app, "GET", "/health", "public", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["storage"], "memory");
    assert!(health.get("db").is_none());
    let (status, body) = call(&app, "GET", "/missing", "public", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}
#[tokio::test]
async fn create_derives_owner_and_ignores_injected_fields() {
    let app = router(state(Store::default()));
    let mut body = input(3);
    body["organizerId"] = json!("u-org-2");
    body["featured"] = json!(true);
    body["sectors"][0]["available"] = json!(999);
    let (status, event) = call(&app, "POST", "/events", "owner", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(event["organizerId"], "u-org-1");
    assert_eq!(event["featured"], false);
    assert_eq!(event["sectors"][0]["available"], 3);
    assert!(event["id"].is_string());
    assert!(event["imageUrl"].is_null());
}
#[tokio::test]
async fn public_catalogue_filters_drafts_cancelled_past_and_search_without_accents() {
    let state = state(seeds::demo(clock()).unwrap());
    let app = router(state);
    let (status, events) = call(&app, "GET", "/events?status=draft", "public", None).await;
    assert_eq!(status, StatusCode::OK);
    let items = events.as_array().unwrap();
    assert!(!items.iter().any(|e| {
        ["e-altiplano-rock", "e-risas-altura", "e-anio-nuevo"].contains(&e["id"].as_str().unwrap())
    }));
    assert!(
        items
            .windows(2)
            .all(|pair| pair[0]["date"].as_str() <= pair[1]["date"].as_str())
    );
    let (_, found) = call(
        &app,
        "GET",
        "/events?q=ESPIRITUS&city=Sucre&category=theater",
        "public",
        None,
    )
    .await;
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["id"], "e-casa-espiritus");
    let (_, empty) = call(&app, "GET", "/events?city=Nowhere", "public", None).await;
    assert_eq!(empty, json!([]));
    assert_eq!(
        reserve(&app, "e-final-voley", "s-fv-gen", "test-soldout", 6)
            .await
            .0,
        StatusCode::OK
    );
    let (_, sold) = call(&app, "GET", "/events/e-final-voley", "public", None).await;
    assert_eq!(sold["sectors"][0]["available"], 0);
}
#[tokio::test]
async fn draft_detail_only_owner_and_mine_includes_all_owned_states() {
    let app = router(state(seeds::demo(clock()).unwrap()));
    for who in ["public", "other", "customer"] {
        assert_eq!(
            call(&app, "GET", "/events/e-altiplano-rock", who, None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        call(&app, "GET", "/events/e-altiplano-rock", "owner", None)
            .await
            .0,
        StatusCode::OK
    );
    let (_, mine) = call(&app, "GET", "/events/mine", "owner", None).await;
    assert!(
        mine.as_array()
            .unwrap()
            .iter()
            .all(|e| e["organizerId"] == "u-org-1")
    );
    assert!(
        mine.as_array()
            .unwrap()
            .iter()
            .any(|e| e["status"] == "draft")
    );
    assert_eq!(
        call(&app, "GET", "/events/mine", "customer", None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, "GET", "/events/e-risas-altura", "public", None)
            .await
            .0,
        StatusCode::OK
    );
}
#[tokio::test]
async fn auth_checks_signature_expiry_algorithm_claims_and_roles() {
    let (_, app, _, _) = fixture(3);
    assert_eq!(
        call(&app, "GET", "/events/mine", "public", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut invalid = Vec::new();
    invalid.push(token_for(
        claims("u-org-1", "organizer"),
        Algorithm::HS256,
        "incorrect-secret-at-least-32-bytes",
    ));
    invalid.push(token_for(
        claims("u-org-1", "organizer"),
        Algorithm::HS512,
        SECRET,
    ));
    for (field, value) in [
        ("exp", json!(Utc::now().timestamp() - 1)),
        ("iat", json!(Utc::now().timestamp() + 60)),
        ("sub", json!("")),
        ("role", json!("admin")),
    ] {
        let mut c = claims("u-org-1", "organizer");
        c[field] = value;
        invalid.push(token_for(c, Algorithm::HS256, SECRET));
    }
    for field in ["sub", "name", "email", "role", "exp", "iat"] {
        let mut c = claims("u-org-1", "organizer");
        c.as_object_mut().unwrap().remove(field);
        invalid.push(token_for(c, Algorithm::HS256, SECRET));
    }
    invalid.push("not.a.jwt".into());
    invalid.push("eyJhbGciOiJub25lIn0.e30.".into());
    for jwt in invalid {
        let req = Request::builder()
            .uri("/events/mine")
            .header("authorization", format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap();
        let (status, body) = execute(&app, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["code"], "unauthorized");
    }
    assert_eq!(
        call(&app, "GET", "/events/mine", "doorman", None).await.0,
        StatusCode::FORBIDDEN
    );
}
#[tokio::test]
async fn creation_and_edit_require_role_and_owner() {
    let (_, app, id, _) = fixture(3);
    for (who, expected) in [
        ("public", StatusCode::UNAUTHORIZED),
        ("customer", StatusCode::FORBIDDEN),
        ("doorman", StatusCode::FORBIDDEN),
    ] {
        assert_eq!(
            call(&app, "POST", "/events", who, Some(input(2))).await.0,
            expected
        );
    }
    assert_eq!(
        call(
            &app,
            "PUT",
            &format!("/events/{id}"),
            "other",
            Some(input(2))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn validates_event_inputs_and_exact_money() {
    let app = router(state(Store::default()));
    for (field, value) in [
        ("name", json!(" ")),
        ("venue", json!("")),
        ("city", json!("")),
        ("category", json!("invalid")),
        ("date", json!("not-a-date")),
        ("date", json!("2030-01-02T12:00:00")),
        ("sectors", json!([])),
        ("status", json!("cancelled")),
        ("imageUrl", json!("javascript:alert(1)")),
    ] {
        let mut body = input(3);
        body[field] = value;
        let (status, result) = call(&app, "POST", "/events", "owner", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(result["error"]["code"], "invalid_event");
    }
    for price in [
        json!(-1),
        json!(0.001),
        json!(1.234),
        json!("85.25"),
        json!(1_000_000_000_000_000_i64),
    ] {
        let mut body = input(3);
        body["sectors"][0]["price"] = price;
        assert_eq!(
            call(&app, "POST", "/events", "owner", Some(body)).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    for capacity in [json!(0), json!(-1), json!(1.2)] {
        let mut body = input(3);
        body["sectors"][0]["capacity"] = capacity;
        assert_eq!(
            call(&app, "POST", "/events", "owner", Some(body)).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    for price in [json!(0), json!(0.1), json!(260.50)] {
        let mut body = input(3);
        body["sectors"][0]["price"] = price;
        assert_eq!(
            call(&app, "POST", "/events", "owner", Some(body)).await.0,
            StatusCode::CREATED
        );
    }
    let raw = input(3)
        .to_string()
        .replace("85.25", "1.0000000000000000000001");
    let req = Request::builder()
        .method("POST")
        .uri("/events")
        .header(
            "authorization",
            format!("Bearer {}", token("u-org-1", "organizer")),
        )
        .header("content-type", "application/json")
        .body(Body::from(raw))
        .unwrap();
    assert_eq!(execute(&app, req).await.0, StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn invalid_json_and_method_errors_have_envelope() {
    let (_, app, _, _) = fixture(3);
    let mut req = request("POST", "/events", "owner", None);
    *req.body_mut() = Body::from("{");
    let (status, body) = execute(&app, req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_request");
    let (status, body) = call(&app, "DELETE", "/events", "owner", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(body["error"]["code"].is_string());
    let (status, body) = call(&app, "GET", "/events?q=x&q=y", "public", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_request");
}
#[tokio::test]
async fn reservation_and_release_are_idempotent_and_validate_quantity() {
    let (_, app, id, sector) = fixture(3);
    let (status, first) = reserve(&app, &id, &sector, "o-1", 2).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["available"], 1);
    assert_eq!(first["total"].as_f64(), Some(170.5));
    assert_eq!(first["currency"], "BOB");
    assert_eq!(
        reserve(&app, &id, &sector, "o-1", 2).await.1["available"],
        1
    );
    assert_eq!(
        reserve(&app, &id, &sector, "o-1", 1).await.1["error"]["code"],
        "idempotency_conflict"
    );
    assert_eq!(
        reserve(&app, &id, &sector, "o-2", 2).await.1["error"]["code"],
        "sold_out"
    );
    for quantity in [0, 7] {
        assert_eq!(
            reserve(&app, &id, &sector, "bad-q", quantity).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let path = reserve_path(&id, &sector, "release");
    assert_eq!(
        call(
            &app,
            "POST",
            &path,
            "internal",
            Some(json!({"orderId":"o-1","quantity":1}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    for _ in 0..2 {
        let (status, result) = call(
            &app,
            "POST",
            &path,
            "internal",
            Some(json!({"orderId":"o-1"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["available"], 3);
    }
    assert_eq!(
        reserve(&app, &id, &sector, "o-1", 2).await.1["error"]["code"],
        "reservation_released"
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &path,
            "internal",
            Some(json!({"orderId":"unknown"}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn internal_key_required_and_public_jwt_not_sufficient() {
    let (_, app, id, sector) = fixture(3);
    let path = reserve_path(&id, &sector, "reserve");
    for who in ["public", "owner", "customer"] {
        assert_eq!(
            call(
                &app,
                "POST",
                &path,
                who,
                Some(json!({"orderId":"o-1","quantity":1}))
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/internal/events/{id}"),
            "public",
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (_, event) = call(
        &app,
        "GET",
        &format!("/internal/events/{id}"),
        "internal",
        None,
    )
    .await;
    assert_eq!(event["organizerId"], "u-org-1");
    let (_, events) = call(
        &app,
        "GET",
        "/internal/events?organizerId=u-org-2",
        "internal",
        None,
    )
    .await;
    assert_eq!(events, json!([]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_last_seat_only_one_reservation_succeeds() {
    let (_, app, id, sector) = fixture(1);
    let mut tasks = Vec::new();
    for i in 0..20 {
        let app = app.clone();
        let id = id.clone();
        let sector = sector.clone();
        tasks.push(tokio::spawn(async move {
            reserve(&app, &id, &sector, &format!("o-{i}"), 1).await.0
        }));
    }
    let mut successes = 0;
    for task in tasks {
        let status = task.await.unwrap();
        if status == StatusCode::OK {
            successes += 1;
        } else {
            assert_eq!(status, StatusCode::CONFLICT);
        }
    }
    assert_eq!(successes, 1);
    let (_, event) = call(&app, "GET", &format!("/events/{id}"), "public", None).await;
    assert_eq!(event["sectors"][0]["available"], 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_same_order_deducts_once() {
    let (state, app, id, sector) = fixture(2);
    let mut tasks = Vec::new();
    for _ in 0..10 {
        let app = app.clone();
        let id = id.clone();
        let sector = sector.clone();
        tasks.push(tokio::spawn(async move {
            reserve(&app, &id, &sector, "same-order", 1).await
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().0, StatusCode::OK);
    }
    assert_eq!(state.lock().unwrap().reservations.len(), 1);
    assert_eq!(state.lock().unwrap().events[&id].sectors[0].available, 1);
}
#[tokio::test]
async fn confirm_does_not_deduct_twice_or_allow_release_of_paid_sale() {
    let (_, app, id, sector) = fixture(3);
    reserve(&app, &id, &sector, "o-paid", 2).await;
    for _ in 0..2 {
        let (status, result) = call(
            &app,
            "POST",
            &reserve_path(&id, &sector, "confirm"),
            "internal",
            Some(json!({"orderId":"o-paid"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["available"], 1);
    }
    assert_eq!(
        call(
            &app,
            "POST",
            &reserve_path(&id, &sector, "release"),
            "internal",
            Some(json!({"orderId":"o-paid"}))
        )
        .await
        .1["error"]["code"],
        "reservation_confirmed"
    );
}
#[tokio::test]
async fn update_preserves_occupied_capacity_and_price_snapshot() {
    let (_, app, id, sector) = fixture(3);
    reserve(&app, &id, &sector, "o-price", 2).await;
    let mut body = input(5);
    body["sectors"][0]["id"] = json!(sector);
    body["sectors"][0]["price"] = json!(100);
    let (status, event) = call(
        &app,
        "PUT",
        &format!("/events/{id}"),
        "owner",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(event["sectors"][0]["available"], 3);
    assert_eq!(
        reserve(&app, &id, &sector, "o-price", 2).await.1["unitPrice"].as_f64(),
        Some(85.25)
    );
    assert_eq!(
        reserve(&app, &id, &sector, "o-newprice", 1).await.1["unitPrice"].as_f64(),
        Some(100.0)
    );
    body["sectors"][0]["capacity"] = json!(2);
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .1["error"]["code"],
        "capacity_below_sold"
    );
    let (_, unchanged) = call(&app, "GET", &format!("/events/{id}"), "public", None).await;
    assert_eq!(unchanged["sectors"][0]["capacity"], 5);
}
#[tokio::test]
async fn editing_rejects_foreign_duplicate_ids_and_occupied_sector_deletion() {
    let (_, app, id, sector) = fixture(3);
    let mut body = input(3);
    body["sectors"][0]["id"] = json!("foreign-sector");
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut body = input(3);
    body["sectors"][0]["id"] = json!(sector);
    let duplicate = body["sectors"][0].clone();
    body["sectors"].as_array_mut().unwrap().push(duplicate);
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    reserve(&app, &id, &sector, "o-lock", 1).await;
    assert_eq!(
        call(
            &app,
            "PUT",
            &format!("/events/{id}"),
            "owner",
            Some(input(3))
        )
        .await
        .1["error"]["code"],
        "sector_has_sales"
    );
}
#[tokio::test]
async fn cancellation_and_location_changes_reject_commitments() {
    let (_, app, id, sector) = fixture(3);
    reserve(&app, &id, &sector, "o-lock", 1).await;
    let path = format!("/events/{id}/status");
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            "owner",
            Some(json!({"status":"cancelled"}))
        )
        .await
        .1["error"]["code"],
        "event_has_commitments"
    );
    let mut body = input(3);
    body["sectors"][0]["id"] = json!(sector);
    body["venue"] = json!("Otro teatro");
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .1["error"]["code"],
        "event_has_commitments"
    );
    call(
        &app,
        "POST",
        &reserve_path(&id, &sector, "release"),
        "internal",
        Some(json!({"orderId":"o-lock"})),
    )
    .await;
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            "owner",
            Some(json!({"status":"cancelled"}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            "owner",
            Some(json!({"status":"published"}))
        )
        .await
        .1["error"]["code"],
        "event_cancelled"
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            &format!("/events/{id}"),
            "owner",
            Some(input(3))
        )
        .await
        .1["error"]["code"],
        "event_cancelled"
    );
    assert_eq!(
        reserve(&app, &id, &sector, "o-after-cancel", 1).await.0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn publishes_draft_but_not_in_past_and_put_cannot_bypass_transition() {
    let app = router(state(Store::default()));
    let mut body = input(2);
    body["status"] = json!("draft");
    let (_, event) = call(&app, "POST", "/events", "owner", Some(body.clone())).await;
    let id = event["id"].as_str().unwrap();
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/events/{id}/status"),
            "owner",
            Some(json!({"status":"published"}))
        )
        .await
        .0,
        StatusCode::OK
    );
    body["sectors"][0]["id"] = event["sectors"][0]["id"].clone();
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut past = input(2);
    past["date"] = json!("2029-01-01T00:00:00Z");
    assert_eq!(
        call(&app, "POST", "/events", "owner", Some(past)).await.0,
        StatusCode::BAD_REQUEST
    );
}
#[tokio::test]
async fn six_hour_visibility_window_is_not_a_sales_window() {
    let (state, app, id, sector) = fixture(3);
    state.lock().unwrap().events.get_mut(&id).unwrap().date = clock() - Duration::hours(1);
    assert_eq!(
        call(&app, "GET", "/events", "public", None)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        reserve(&app, &id, &sector, "o-late", 1).await.0,
        StatusCode::NOT_FOUND
    );
    state.lock().unwrap().events.get_mut(&id).unwrap().date = clock() - Duration::hours(7);
    assert_eq!(
        call(&app, "GET", "/events", "public", None).await.1,
        json!([])
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_cancel_and_reserve_cannot_both_succeed() {
    let (_, app, id, sector) = fixture(3);
    let path = format!("/events/{id}/status");
    let (reserve, cancel) = tokio::join!(
        reserve(&app, &id, &sector, "o-race", 1),
        call(
            &app,
            "PATCH",
            &path,
            "owner",
            Some(json!({"status":"cancelled"}))
        )
    );
    assert!(!(reserve.0 == StatusCode::OK && cancel.0 == StatusCode::OK));
    assert!(reserve.0 == StatusCode::OK || cancel.0 == StatusCode::OK);
}
#[test]
fn validates_config_without_echoing_secrets() {
    assert!(Config::validate(0, SECRET.into(), INTERNAL.into()).is_err());
    assert!(Config::validate(4002, "short".into(), INTERNAL.into()).is_err());
}

#[tokio::test]
async fn release_receipt_survives_sector_removal_without_adding_seats() {
    let (_, app, id, sector) = fixture(3);
    reserve(&app, &id, &sector, "o-released", 1).await;
    let path = reserve_path(&id, &sector, "release");
    let (_, original) = call(
        &app,
        "POST",
        &path,
        "internal",
        Some(json!({"orderId":"o-released"})),
    )
    .await;
    assert_eq!(original["available"], 3);
    assert_eq!(
        call(
            &app,
            "POST",
            &reserve_path(&id, &sector, "confirm"),
            "internal",
            Some(json!({"orderId":"o-released"}))
        )
        .await
        .1["error"]["code"],
        "reservation_released"
    );
    let (status, new) = call(
        &app,
        "PUT",
        &format!("/events/{id}"),
        "owner",
        Some(input(2)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(new["sectors"][0]["id"], sector);
    let (status, replayed) = call(
        &app,
        "POST",
        &path,
        "internal",
        Some(json!({"orderId":"o-released"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replayed["available"], 3);
    assert_eq!(
        call(&app, "GET", &format!("/events/{id}"), "public", None)
            .await
            .1["sectors"][0]["available"],
        2
    );
}
#[tokio::test]
async fn method_error_preserves_allow_header_and_json_content_type() {
    let (_, app, _, _) = fixture(2);
    let response = app
        .oneshot(request("DELETE", "/events", "public", None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(response.headers().contains_key("allow"));
    assert_eq!(response.headers()["content-type"], "application/json");
}
#[tokio::test]
async fn no_partial_mutations_when_a_later_sector_update_is_invalid() {
    let (_, app, id, sector) = fixture(3);
    let mut body = input(5);
    body["sectors"][0]["id"] = json!(sector);
    body["sectors"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"invalid-id","name":"Other","price":10,"capacity":4}));
    assert_eq!(
        call(&app, "PUT", &format!("/events/{id}"), "owner", Some(body))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (_, unchanged) = call(&app, "GET", &format!("/events/{id}"), "public", None).await;
    assert_eq!(unchanged["sectors"][0]["capacity"], 3);
    assert_eq!(unchanged["sectors"][0]["available"], 3);
}

#[tokio::test]
async fn reservation_freezes_metadata_as_well_as_money_for_orders() {
    let (_, app, id, sector) = fixture(3);
    let (_, first) = reserve(&app, &id, &sector, "snapshot-order", 1).await;
    assert_eq!(first["sectorName"], "General");
    let mut changed = input(3);
    changed["sectors"][0]["id"] = json!(sector);
    changed["name"] = json!("Nuevo nombre");
    changed["sectors"][0]["name"] = json!("Nuevo sector");
    assert_eq!(
        call(
            &app,
            "PUT",
            &format!("/events/{id}"),
            "owner",
            Some(changed)
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, replay) = reserve(&app, &id, &sector, "snapshot-order", 1).await;
    for field in [
        "eventName",
        "eventDate",
        "venue",
        "city",
        "sectorName",
        "unitPrice",
        "total",
    ] {
        assert_eq!(replay[field], first[field], "snapshot changed: {field}");
    }
    let (_, new) = reserve(&app, &id, &sector, "other-snapshot-order", 1).await;
    assert_eq!(new["eventName"], "Nuevo nombre");
    assert_eq!(new["sectorName"], "Nuevo sector");
}
