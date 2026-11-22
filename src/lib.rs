pub mod auth;
pub mod error;
mod http;
pub mod model;
pub mod seeds;
pub mod store;

use chrono::{DateTime, Utc};
use error::{ApiError, Result};
pub use http::router;
use std::{
    env,
    sync::{Arc, Mutex, MutexGuard},
};
use store::Store;

#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub jwt_secret: String,
    pub internal_key: String,
}
impl Config {
    pub fn from_env() -> std::result::Result<Self, String> {
        let port = env::var("PORT")
            .unwrap_or_else(|_| "4002".into())
            .parse::<u16>()
            .map_err(|_| "PORT no válido.")?;
        if port == 0 {
            return Err("PORT no válido.".into());
        }
        let jwt_secret = env::var("JWT_SECRET").map_err(|_| "Falta JWT_SECRET.")?;
        let internal_key = env::var("INTERNAL_API_KEY").map_err(|_| "Falta INTERNAL_API_KEY.")?;
        Self::validate(port, jwt_secret, internal_key)
    }
    pub fn validate(
        port: u16,
        jwt_secret: String,
        internal_key: String,
    ) -> std::result::Result<Self, String> {
        if port == 0 || jwt_secret.len() < 32 || internal_key.len() < 32 {
            return Err("Puerto o secretos no válidos (mínimo 32 bytes).".into());
        }
        Ok(Self {
            port,
            jwt_secret,
            internal_key,
        })
    }
}
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub store: Arc<Mutex<Store>>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}
impl AppState {
    pub fn new(config: Config, store: Store) -> Self {
        Self {
            config: Arc::new(config),
            store: Arc::new(Mutex::new(store)),
            clock: Arc::new(Utc::now),
        }
    }
    pub fn with_clock(mut self, clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }
    pub fn now(&self) -> DateTime<Utc> {
        (self.clock)()
    }
    pub fn lock(&self) -> Result<MutexGuard<'_, Store>> {
        self.store.lock().map_err(|_| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "service_unavailable",
                "El almacenamiento temporal no está disponible.",
            )
        })
    }
}
