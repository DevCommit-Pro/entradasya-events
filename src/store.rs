use crate::{
    error::{ApiError, Result},
    model::*,
};
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use uuid::Uuid;

#[derive(Default)]
pub struct Store {
    pub events: HashMap<String, Event>,
    pub reservations: HashMap<String, Reservation>,
}
fn folded(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}
fn committed(event: &Event) -> bool {
    event.sectors.iter().any(|s| s.available < s.capacity)
}
fn transition(old: Status, new: Status) -> Result<()> {
    match (old, new) {
        (a, b) if a == b => Ok(()),
        (Status::Cancelled, _) => Err(ApiError::conflict(
            "event_cancelled",
            "Un evento cancelado no se puede volver a publicar. Crea uno nuevo.",
        )),
        (Status::Draft, Status::Published | Status::Cancelled)
        | (Status::Published, Status::Cancelled) => Ok(()),
        _ => Err(ApiError::invalid()),
    }
}
impl Store {
    pub fn list(&self, filters: &Filters, now: DateTime<Utc>) -> Vec<Event> {
        let query = folded(filters.q.as_deref().unwrap_or(""));
        let mut items: Vec<_> = self
            .events
            .values()
            .filter(|e| {
                e.status == Status::Published
                    && e.date >= now - Duration::hours(6)
                    && filters.category.as_ref().is_none_or(|v| &e.category == v)
                    && filters.city.as_ref().is_none_or(|v| &e.city == v)
                    && (query.is_empty()
                        || folded(&format!("{} {} {}", e.name, e.venue, e.city)).contains(&query))
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        items
    }
    pub fn mine(&self, owner: &str) -> Vec<Event> {
        let mut items: Vec<_> = self
            .events
            .values()
            .filter(|e| e.organizer_id == owner)
            .cloned()
            .collect();
        items.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        items
    }
    pub fn owned(&self, id: &str, owner: &str) -> Result<Event> {
        self.events
            .get(id)
            .filter(|e| e.organizer_id == owner)
            .cloned()
            .ok_or_else(ApiError::missing)
    }
    pub fn create(
        &mut self,
        owner: &str,
        mut input: EventInput,
        now: DateTime<Utc>,
    ) -> Result<Event> {
        input.validate()?;
        if input.status == Status::Cancelled
            || (input.status == Status::Published && input.date <= now)
            || input.sectors.iter().any(|s| s.id.is_some())
        {
            return Err(ApiError::invalid());
        }
        let event = Event {
            id: Uuid::new_v4().to_string(),
            organizer_id: owner.to_owned(),
            name: input.name,
            description: input.description,
            category: input.category,
            date: input.date,
            venue: input.venue,
            city: input.city,
            image_url: input.image_url,
            status: input.status,
            featured: false,
            created_at: now,
            sectors: input
                .sectors
                .into_iter()
                .map(|s| Sector {
                    id: Uuid::new_v4().to_string(),
                    name: s.name,
                    price: s.price,
                    capacity: s.capacity,
                    available: s.capacity,
                })
                .collect(),
        };
        self.events.insert(event.id.clone(), event.clone());
        Ok(event)
    }
    pub fn edit(
        &mut self,
        id: &str,
        owner: &str,
        mut input: EventInput,
        now: DateTime<Utc>,
    ) -> Result<Event> {
        let old = self.owned(id, owner)?;
        if old.status == Status::Cancelled {
            return Err(ApiError::conflict(
                "event_cancelled",
                "Un evento cancelado no se puede editar.",
            ));
        }
        input.validate()?;
        transition(old.status, input.status)?;
        if input.status == Status::Published
            && (old.status != Status::Published || input.date != old.date)
            && input.date <= now
        {
            return Err(ApiError::invalid());
        }
        // Do not reopen a past event by changing its date, even without sales.
        if old.status == Status::Published && old.date <= now && input.date != old.date {
            return Err(ApiError::conflict(
                "event_has_commitments",
                "No se puede reabrir la venta de un evento pasado.",
            ));
        }
        if committed(&old)
            && (input.date != old.date
                || input.venue != old.venue
                || input.city != old.city
                || input.status == Status::Cancelled)
        {
            return Err(ApiError::conflict(
                "event_has_commitments",
                "El evento tiene reservas o ventas; no se puede cancelar ni cambiar fecha o lugar.",
            ));
        }
        let mut seen = HashSet::new();
        let mut sectors = Vec::new();
        for sector in input.sectors {
            if let Some(sid) = sector.id {
                if !seen.insert(sid.clone()) {
                    return Err(ApiError::invalid());
                }
                let previous = old
                    .sectors
                    .iter()
                    .find(|s| s.id == sid)
                    .ok_or_else(ApiError::invalid)?;
                let occupied = previous.capacity - previous.available;
                if sector.capacity < occupied {
                    return Err(ApiError::conflict(
                        "capacity_below_sold",
                        "El cupo no puede ser menor que las reservas y ventas del sector.",
                    ));
                }
                sectors.push(Sector {
                    id: sid,
                    name: sector.name,
                    price: sector.price,
                    capacity: sector.capacity,
                    available: sector.capacity - occupied,
                });
            } else {
                sectors.push(Sector {
                    id: Uuid::new_v4().to_string(),
                    name: sector.name,
                    price: sector.price,
                    capacity: sector.capacity,
                    available: sector.capacity,
                });
            }
        }
        if old
            .sectors
            .iter()
            .any(|s| !seen.contains(&s.id) && s.available < s.capacity)
        {
            return Err(ApiError::conflict(
                "sector_has_sales",
                "No se puede eliminar un sector con reservas o ventas.",
            ));
        }
        let event = Event {
            name: input.name,
            description: input.description,
            category: input.category,
            date: input.date,
            venue: input.venue,
            city: input.city,
            image_url: input.image_url,
            status: input.status,
            sectors,
            ..old
        };
        self.events.insert(id.to_owned(), event.clone());
        Ok(event)
    }
    pub fn status(
        &mut self,
        id: &str,
        owner: &str,
        status: Status,
        now: DateTime<Utc>,
    ) -> Result<Event> {
        let mut event = self.owned(id, owner)?;
        transition(event.status, status)?;
        if event.status != status {
            if status == Status::Published && event.date <= now {
                return Err(ApiError::invalid());
            }
            if status == Status::Cancelled && committed(&event) {
                return Err(ApiError::conflict(
                    "event_has_commitments",
                    "El evento tiene reservas o ventas y no se puede cancelar.",
                ));
            }
            event.status = status;
            self.events.insert(id.to_owned(), event.clone());
        }
        Ok(event)
    }
    fn reservation_response(&self, r: &Reservation) -> Result<ReservationResponse> {
        let sector = self
            .events
            .get(&r.event_id)
            .and_then(|e| e.sectors.iter().find(|s| s.id == r.sector_id))
            .ok_or_else(ApiError::missing)?;
        Ok(ReservationResponse {
            snapshot: r.snapshot.clone(),
            reserved: r.status != ReservationStatus::Released,
            available: sector.available,
            order_id: r.order_id.clone(),
            event_id: r.event_id.clone(),
            sector_id: r.sector_id.clone(),
            quantity: r.quantity,
            unit_price: r.unit_price,
            total: r.unit_price.total(r.quantity),
            currency: "BOB",
            reservation_status: r.status,
        })
    }
    pub fn reserve(
        &mut self,
        event_id: &str,
        sector_id: &str,
        input: ReservationInput,
        now: DateTime<Utc>,
    ) -> Result<ReservationResponse> {
        if input.order_id.trim().is_empty()
            || input.order_id.len() > 128
            || !(1..=6).contains(&input.quantity)
        {
            return Err(ApiError::request());
        }
        if let Some(previous) = self.reservations.get(&input.order_id) {
            if previous.event_id != event_id
                || previous.sector_id != sector_id
                || previous.quantity != input.quantity
            {
                return Err(ApiError::conflict(
                    "idempotency_conflict",
                    "La orden ya tiene otra reserva.",
                ));
            }
            if previous.status == ReservationStatus::Released {
                return Err(ApiError::conflict(
                    "reservation_released",
                    "La reserva ya fue liberada; no se puede reactivar.",
                ));
            }
            return self.reservation_response(previous);
        }
        let event = self
            .events
            .get_mut(event_id)
            .filter(|e| e.status == Status::Published && e.date > now)
            .ok_or_else(ApiError::missing)?;
        let sector = event
            .sectors
            .iter_mut()
            .find(|s| s.id == sector_id)
            .ok_or_else(ApiError::missing)?;
        if sector.available < input.quantity {
            return Err(ApiError::conflict(
                "sold_out",
                "No quedan entradas suficientes en ese sector.",
            ));
        }
        sector.available -= input.quantity;
        let reservation = Reservation {
            order_id: input.order_id,
            event_id: event_id.to_owned(),
            sector_id: sector_id.to_owned(),
            quantity: input.quantity,
            unit_price: sector.price,
            status: ReservationStatus::Reserved,
            released_available: None,
            snapshot: EventSnapshot {
                event_name: event.name.clone(),
                event_date: event.date,
                venue: event.venue.clone(),
                city: event.city.clone(),
                sector_name: sector.name.clone(),
            },
        };
        self.reservations
            .insert(reservation.order_id.clone(), reservation.clone());
        self.reservation_response(&reservation)
    }
    pub fn change_reservation(
        &mut self,
        event_id: &str,
        sector_id: &str,
        input: OrderInput,
        confirm: bool,
    ) -> Result<serde_json::Value> {
        if input.order_id.trim().is_empty() || input.order_id.len() > 128 {
            return Err(ApiError::request());
        }
        let mut reservation = self
            .reservations
            .get(&input.order_id)
            .cloned()
            .ok_or_else(ApiError::missing)?;
        if reservation.event_id != event_id
            || reservation.sector_id != sector_id
            || input.quantity.is_some_and(|q| q != reservation.quantity)
        {
            return Err(ApiError::conflict(
                "idempotency_conflict",
                "La orden no coincide con la reserva.",
            ));
        }
        if confirm && reservation.status == ReservationStatus::Released {
            return Err(ApiError::conflict(
                "reservation_released",
                "La reserva ya fue liberada.",
            ));
        }
        if !confirm && reservation.status == ReservationStatus::Confirmed {
            return Err(ApiError::conflict(
                "reservation_confirmed",
                "Una venta confirmada no se puede liberar sin reembolso.",
            ));
        }
        // Released retries stay successful even after a now-unoccupied sector is removed.
        if !confirm && reservation.status == ReservationStatus::Released {
            let available = reservation
                .released_available
                .ok_or_else(ApiError::missing)?;
            return Ok(
                serde_json::json!({"confirmed":false,"released":true,"available":available,"orderId":input.order_id,"reservationStatus":"released"}),
            );
        }
        let sector = self
            .events
            .get_mut(event_id)
            .and_then(|e| e.sectors.iter_mut().find(|s| s.id == sector_id))
            .ok_or_else(ApiError::missing)?;
        if confirm {
            reservation.status = ReservationStatus::Confirmed;
        } else {
            sector.available += reservation.quantity;
            reservation.status = ReservationStatus::Released;
            reservation.released_available = Some(sector.available);
        }
        let response = serde_json::json!({"confirmed":confirm,"released":!confirm,"available":sector.available,"orderId":input.order_id,"reservationStatus":reservation.status});
        self.reservations.insert(input.order_id, reservation);
        Ok(response)
    }
}
