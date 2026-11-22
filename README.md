# Events — Rust / Axum

Servicio del contrato API §§7, 14.1, 20 y 21. Catálogo, gestión por organizador y cupos en memoria. Sin DB, sin llamadas a otros servicios y sin infraestructura añadida.

## Ejecutar

Requisitos: Rust/Cargo.

```sh
cp .env.example .env
# Editar JWT_SECRET para que coincida con auth, e INTERNAL_API_KEY para llamadas internas.
set -a
source .env
set +a
cargo run --locked
```

Rust no carga `.env` automáticamente; se exporta explícitamente. Escucha únicamente en `127.0.0.1:4002`. Configuración: PORT (4002 por defecto, entero 1–65535), JWT_SECRET e INTERNAL_API_KEY (obligatorios, mínimo 32 bytes), RUST_LOG (info por defecto). Los logs JSON incluyen timestamp/nivel y resultado de petición, nunca tokens ni cuerpos. Variables de frontend nunca deben contener secretos backend.

## API pública (sin prefijo /api dentro del servicio)

| Método | Ruta | Permisos |
|---|---|---|
| GET | /health | Público; readiness real de memoria |
| GET | /events | Público; filtros q/category/city; status no permite ver borradores |
| GET | /events/mine | organizer; todos sus estados |
| GET | /events/{id} | Público salvo draft, solo dueño |
| POST | /events | organizer; 201 EventItem |
| PUT | /events/{id} | organizer dueño; reemplazo de campos editables |
| PATCH | /events/{id}/status | organizer dueño; transiciones del contrato |

Arrays completos sin paginar, objetos camelCase, imageUrl null cuando no hay imagen. Fechas RFC3339/ISO8601 con zona obligatoria, serializadas en UTC. Se deriva organizerId del JWT, no del body. Recurso ajeno devuelve 404; rol incorrecto 403; token inválido 401. En detalle con auth opcional, un Authorization proporcionado pero inválido devuelve 401; sin token puede verse cualquier evento publicado/cancelado.

## API interna

Header obligatorio: `X-Internal-Key`. Un JWT público no lo sustituye.

- GET /internal/events?organizerId={id}: lista actual de todos los estados, filtrable por organizador.
- GET /internal/events/{id}: detalle actual, también drafts/cancelled, para contexto y reportes de consumidores internos.
- POST /internal/events/{eventId}/sectors/{sectorId}/reserve: `{orderId,quantity}` (1–6).
- POST .../release: `{orderId,quantity?}`.
- POST .../confirm: `{orderId}`.

Reserva exitosa responde 200 con reserved, available, orderId/eventId/sectorId, quantity, unitPrice, total, currency=BOB y reservationStatus. El precio cotizado se conserva aunque el organizador lo cambie. El campo available en reserve refleja inventario actual; no es un contador de ventas.

Confirmar cambia reserved → confirmed sin descontar de nuevo. Confirmada no se libera sin política de reembolso (409 reservation_confirmed). Liberar usa la cantidad almacenada, no una nueva cantidad del request; si se proporciona otra cantidad, 409 idempotency_conflict. Release repetido devuelve el recibo original con available como snapshot de esa liberación, incluso si el sector fue eliminado después: no usar ese recibo como consulta de inventario actual. Reserva liberada no se reactiva (409 reservation_released). Orden desconocida: 404. No hay expiración automática de reservas.

## Reglas importantes

- Reserva/liberación/confirmación, edición y cancelación usan el mismo mutex y no ejecutan await dentro de la sección crítica.
- capacity − available incluye reservas y ventas; los reportes de ingresos corresponderán a orders.
- Edición conserva cupos ocupados y rechaza reducir capacidad por debajo de ellos o eliminar sectores ocupados. IDs de sector extranjeros/duplicados se rechazan; un sector nuevo no trae ID.
- Cancelación con compromisos y cambio de fecha/lugar/ciudad con compromisos se rechazan. Un evento cancelado no se republica/edita. PUT no permite eludir esas reglas.
- Publicar exige fecha futura; las ventas cierran al inicio. Cartelera conserva visibilidad hasta seis horas después del inicio, pero eso no reabre ventas. No se cambia la fecha de un evento publicado pasado para reabrirlo.
- Precios entran/salen como números Bs, pero se parsean exactamente a centavos, sin cálculos monetarios en f64. Máximo dos decimales y límite de centavos `(2^53−1)/6` por entrada. Serde JSON usa arbitrary_precision para no redondear silenciosamente entradas inválidas. Capacidad es u32 positiva.
- imageUrl admite http(s), rutas locales relativas al origen y data URLs png/jpeg/webp de hasta 2.100.000 caracteres; no hay upload ni procesamiento de imagen. Body total limitado a 5 MiB.
- Errores uniformes `{error:{code,message}}`, incluido JSON inválido, rutas o métodos incorrectos. 405 conserva Allow.

## Semillas y reinicios

`contracts/events-demo-seeds.json` contiene 14 eventos, IDs estables, fechas relativas al día en Bolivia (UTC−4), categorías y dos organizadores de auth. No se copió el frontend porque no está disponible en el repositorio; sectores/datos son de demostración, no una copia verificada de sus fixtures.

Al integrar orders se retiró la reserva artificial seed-pending-voley: todos los sectores comienzan libres. La final de vóley tiene seis cupos; `scripts/seed-demo-order.sh` los compra por el flujo público real para demostrar agotado sin reservas huérfanas ni ventas inventadas. Tormenta mantiene IDs/precios del contrato; no se fingen ventas previas. Reiniciar procesos actualizados para aplicar este cambio de semillas.

La cotización reserve también congela eventName/eventDate/venue/city/sectorName, además de precio y cantidad. Reintentar una reserva conserva ese snapshot aunque luego se editen textos del evento o sector.

Reiniciar restaura esas semillas y pierde cambios/reservas nuevas. Para pruebas integradas reiniciar coordinadamente todos los servicios; no hay recuperación persistente.

## Verificación

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

Pruebas Tower del router sin puerto: no equivalen a prueba HTTP sobre red. Cubren permisos/JWT, filtros, estados, precios, reservas y concurrencia por último cupo. También se ejecuta una prueba de interoperabilidad (`tests/auth_interop.rs`) que valida tokens HS256 con el formato y claims emitidos por NestJS (`@nestjs/authentication`) sin depender del repositorio de auth.

No se declara integración frontend ni flujo completo de compra probado. Gateway, PDF/QR y correo real siguen pendientes.
