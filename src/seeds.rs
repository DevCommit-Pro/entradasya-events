use crate::{model::*, store::Store};
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeedEvent {
    id: String,
    organizer_id: String,
    name: String,
    description: String,
    category: String,
    days_from_today: i64,
    hour_bolivia: u32,
    minute: u32,
    venue: String,
    city: String,
    image_url: Option<String>,
    status: Status,
    featured: bool,
    sectors: Vec<SectorInput>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeedReservation {
    order_id: String,
    event_id: String,
    sector_id: String,
    quantity: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seeds {
    events: Vec<SeedEvent>,
    pending_reservations: Vec<SeedReservation>,
}
pub fn demo(now: DateTime<Utc>) -> std::result::Result<Store, String> {
    let seeds: Seeds =
        serde_json::from_str(include_str!("../contracts/events-demo-seeds.json"))
            .map_err(|_| "Semillas no válidas.")?;
    let day = (now - Duration::hours(4)).date_naive();
    let mut store = Store::default();
    for item in seeds.events {
        let local = (day + Duration::days(item.days_from_today))
            .and_hms_opt(item.hour_bolivia, item.minute, 0)
            .ok_or("Fecha de semilla no válida.")?;
        let date = Utc.from_utc_datetime(&(local + Duration::hours(4)));
        let event = Event {
            id: item.id.clone(),
            organizer_id: item.organizer_id,
            name: item.name,
            description: item.description,
            category: item.category,
            date,
            venue: item.venue,
            city: item.city,
            image_url: item.image_url,
            status: item.status,
            featured: item.featured,
            created_at: now - Duration::days(30),
            sectors: item
                .sectors
                .into_iter()
                .map(|s| {
                    Ok(Sector {
                        id: s.id.ok_or("Sector de semilla sin ID.")?,
                        name: s.name,
                        price: s.price,
                        capacity: s.capacity,
                        available: s.capacity,
                    })
                })
                .collect::<std::result::Result<Vec<_>, String>>()?,
        };
        store.events.insert(item.id, event);
    }
    for r in seeds.pending_reservations {
        store
            .reserve(
                &r.event_id,
                &r.sector_id,
                ReservationInput {
                    order_id: r.order_id,
                    quantity: r.quantity,
                },
                now,
            )
            .map_err(|_| "Reserva de semilla no válida.")?;
    }
    Ok(store)
}
