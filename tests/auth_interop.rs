//! Standalone contract test validating HS256 JWT tokens matching NestJS `@nestjs/authentication`.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::Utc;
use events::{AppState, Config, router, seeds};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Serialize)]
struct NestJsClaims<'a> {
    sub: &'a str,
    name: &'a str,
    email: &'a str,
    role: &'a str,
    iat: i64,
    exp: i64,
    jti: String,
}

fn sign_nestjs_compatible_jwt(
    secret: &str,
    sub: &str,
    name: &str,
    email: &str,
    role: &str,
) -> String {
    let iat = Utc::now().timestamp();
    let claims = NestJsClaims {
        sub,
        name,
        email,
        role,
        iat,
        exp: iat + 8 * 3600,
        jti: Uuid::new_v4().to_string(),
    };
    encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn nestjs_hs256_token_is_accepted_by_rust_with_same_owner() {
    let secret = "cross-language-test-secret-at-least-32-bytes";
    let jwt = sign_nestjs_compatible_jwt(
        secret,
        "u-org-1",
        "Marcelo Quispe",
        "organizador@entradasya.bo",
        "organizer",
    );
    let state = AppState::new(
        Config::validate(
            4002,
            secret.into(),
            "test-only-internal-key-at-least-32-bytes".into(),
        )
        .unwrap(),
        seeds::demo(Utc::now()).unwrap(),
    );
    let response = router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/events/mine")
                .header("authorization", format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let events: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(!events.as_array().unwrap().is_empty());
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["organizerId"] == "u-org-1")
    );

    let wrong_secret_jwt = sign_nestjs_compatible_jwt(
        "another-secret-that-does-not-match-at-all",
        "u-org-1",
        "Marcelo Quispe",
        "organizador@entradasya.bo",
        "organizer",
    );
    let unauthorized = router(state)
        .oneshot(
            Request::builder()
                .uri("/events/mine")
                .header("authorization", format!("Bearer {wrong_secret_jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
}
