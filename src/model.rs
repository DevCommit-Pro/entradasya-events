use crate::error::{ApiError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{fmt, str::FromStr};

// Exact cents, bounded so a six-ticket total is a safe integer in JSON consumers.
const MAX_CENTS: i64 = 9_007_199_254_740_991 / 6;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Money(pub i64);
impl Money {
    fn parse(text: &str) -> Option<Self> {
        if text.starts_with('-') {
            return None;
        }
        let (mantissa, exp) = match text.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let decimal_places = mantissa.split_once('.').map_or(0, |(_, v)| v.len() as i32);
        let mut digits = mantissa.replace('.', "");
        // A zero value remains zero at any exponent; don't allocate based on an untrusted exponent.
        if digits.bytes().all(|c| c == b'0') {
            return Some(Self(0));
        }
        let shift = exp.checked_add(2)?.checked_sub(decimal_places)?;
        if !(-100..=16).contains(&shift) {
            return None;
        }
        if shift < 0 {
            let remove = usize::try_from(-shift).ok()?;
            if remove > digits.len() || !digits[digits.len() - remove..].bytes().all(|c| c == b'0')
            {
                return None;
            }
            digits.truncate(digits.len() - remove);
        } else {
            digits.extend(std::iter::repeat_n('0', shift as usize));
        }
        let cents = digits.parse::<i64>().ok()?;
        (cents <= MAX_CENTS).then_some(Self(cents))
    }
    pub fn total(self, quantity: u32) -> Money {
        Money(self.0 * i64::from(quantity))
    }
}
impl Serialize for Money {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let number = serde_json::Number::from_str(&format!("{}.{:02}", self.0 / 100, self.0 % 100))
            .map_err(serde::ser::Error::custom)?;
        number.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for Money {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let number = serde_json::Number::deserialize(deserializer)?;
        Self::parse(&number.to_string())
            .ok_or_else(|| de::Error::custom("Precio no negativo con máximo dos decimales."))
    }
}
impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Draft,
    Published,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sector {
    pub id: String,
    pub name: String,
    pub price: Money,
    pub capacity: u32,
    pub available: u32,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub organizer_id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub date: DateTime<Utc>,
    pub venue: String,
    pub city: String,
    pub image_url: Option<String>,
    pub status: Status,
    pub featured: bool,
    pub sectors: Vec<Sector>,
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectorInput {
    pub id: Option<String>,
    pub name: String,
    pub price: Money,
    pub capacity: u32,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventInput {
    pub name: String,
    pub description: String,
    pub category: String,
    pub date: DateTime<Utc>,
    pub venue: String,
    pub city: String,
    pub image_url: Option<String>,
    pub status: Status,
    pub sectors: Vec<SectorInput>,
}
impl EventInput {
    pub fn validate(&mut self) -> Result<()> {
        self.name = self.name.trim().to_owned();
        self.venue = self.venue.trim().to_owned();
        self.city = self.city.trim().to_owned();
        if self.name.is_empty()
            || self.venue.is_empty()
            || self.city.is_empty()
            || self.sectors.is_empty()
            || !["concert", "sports", "theater", "fair", "talk"].contains(&self.category.as_str())
        {
            return Err(ApiError::invalid());
        }
        for sector in &mut self.sectors {
            sector.name = sector.name.trim().to_owned();
            if sector.name.is_empty() || sector.capacity == 0 {
                return Err(ApiError::invalid());
            }
        }
        if let Some(image) = &self.image_url {
            let allowed = image.starts_with("https://")
                || image.starts_with("http://")
                || (image.starts_with('/') && !image.starts_with("//"))
                || [
                    "data:image/png;base64,",
                    "data:image/jpeg;base64,",
                    "data:image/webp;base64,",
                ]
                .iter()
                .any(|prefix| image.starts_with(prefix));
            if !allowed || image.len() > 2_100_000 {
                return Err(ApiError::invalid());
            }
        }
        Ok(())
    }
}
#[derive(Debug, Default, Deserialize)]
pub struct Filters {
    pub q: Option<String>,
    pub category: Option<String>,
    pub city: Option<String>,
    pub status: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct StatusInput {
    pub status: Status,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReservationInput {
    pub order_id: String,
    pub quantity: u32,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderInput {
    pub order_id: String,
    pub quantity: Option<u32>,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReservationStatus {
    Reserved,
    Confirmed,
    Released,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSnapshot {
    pub event_name: String,
    pub event_date: DateTime<Utc>,
    pub venue: String,
    pub city: String,
    pub sector_name: String,
}
#[derive(Clone, Debug)]
pub struct Reservation {
    pub order_id: String,
    pub event_id: String,
    pub sector_id: String,
    pub quantity: u32,
    pub unit_price: Money,
    pub status: ReservationStatus,
    pub released_available: Option<u32>,
    pub snapshot: EventSnapshot,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReservationResponse {
    #[serde(flatten)]
    pub snapshot: EventSnapshot,
    pub reserved: bool,
    pub available: u32,
    pub order_id: String,
    pub event_id: String,
    pub sector_id: String,
    pub quantity: u32,
    pub unit_price: Money,
    pub total: Money,
    pub currency: &'static str,
    pub reservation_status: ReservationStatus,
}
