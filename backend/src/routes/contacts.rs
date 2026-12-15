use std::sync::Arc;

use axum::extract::{Multipart, Path, Query};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::session::SessionState;
use crate::db;
use crate::contacts::vcard::Fields;
use crate::db::contacts::{Entry, Kind};
use crate::db::contacts::Contact;
use crate::contacts::address_books::BookOwner;
use crate::error::AppError;

// ---------------------------------------------------------------------------
// Query / request types
// ---------------------------------------------------------------------------

/// Query parameters for `GET /api/contacts`.
#[derive(Deserialize)]
pub struct ListContactsParams {
    /// Optional search query to filter by name or email.
    pub q: Option<String>,
    /// Maximum number of results (default 50).
    #[serde(default = "default_limit")]
    pub limit: u32,
    /// Offset for pagination (default 0).
    #[serde(default)]
    pub offset: u32,
}

/// Query parameters for `GET /api/contacts/autocomplete`.
#[derive(Deserialize)]
pub struct AutocompleteParams {
    /// Search query (required for autocomplete).
    pub q: Option<String>,
    /// Maximum number of suggestions (default 10).
    #[serde(default = "default_autocomplete_limit")]
    pub limit: u32,
}

/// JSON body for `POST /api/contacts`.
///
/// With the `id` of an existing contact this is a full replace, not a patch:
/// a field left out is its default (empty), so leaving out `phones`,
/// `emails`, `addresses`, `birthday`, `company` or `notes` clears them on the
/// contact (and on its card in an address book). Send the whole contact as
/// `GET /api/contacts/{id}` returns it, changed where wanted; the web
/// interface always does.
///
/// `email` may be empty (or left out): a contact needs a name, an address, a
/// phone number or a company.
#[derive(Deserialize)]
pub struct CreateContactBody {
    pub id: Option<String>,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub notes: String,
    /// The star; left out: unchanged (a new contact: none). An edit that does
    /// not send it must not unstar the contact (at Google too).
    #[serde(default)]
    pub is_favorite: Option<bool>,
    pub last_contacted: Option<String>,
    #[serde(default)]
    pub contact_count: i64,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    /// What kind of address `email` is.
    #[serde(default)]
    pub email_kind: Kind,
    /// `YYYY-MM-DD`, or `--MM-DD` without the year; anything else is none.
    #[serde(default)]
    pub birthday: String,
    /// Postal addresses, with their kinds.
    #[serde(default)]
    pub addresses: Vec<crate::db::contacts::PostalAddress>,
    /// Phones, and the addresses after `email`, with their kinds (plain
    /// strings are read as entries without one).
    #[serde(default)]
    pub phones: Vec<Entry>,
    #[serde(default)]
    pub emails: Vec<Entry>,
    /// A new contact: the address book (of a calendar & contacts account) to
    /// create it in; none keeps it in Rave only.
    pub book_id: Option<i64>,
}

fn default_limit() -> u32 {
    50
}

fn default_autocomplete_limit() -> u32 {
    10
}

fn default_source() -> String {
    "manual".to_string()
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

/// Response envelope for `GET /api/contacts`.
#[derive(Serialize)]
pub struct ListContactsResponse {
    pub contacts: Vec<Contact>,
    pub total_count: usize,
}

/// A single autocomplete suggestion.
#[derive(Serialize)]
pub struct AutocompleteSuggestion {
    pub email: String,
    pub name: String,
    pub source: Option<String>,
    /// Unix time the user last sent mail to this address (0 = never).
    #[serde(default)]
    pub last_sent: i64,
    /// Unix time mail from this address last arrived (0 = never).
    #[serde(default)]
    pub last_received: i64,
}

/// Response envelope for `GET /api/contacts/autocomplete`.
#[derive(Serialize)]
pub struct AutocompleteResponse {
    pub suggestions: Vec<AutocompleteSuggestion>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/contacts?q=&limit=50&offset=0`
///
/// Lists contacts with optional search and LIMIT/OFFSET pagination.
pub async fn list_contacts_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Query(params): Query<ListContactsParams>,
) -> Result<Response, AppError> {
    struct ContactsPage {
        contacts: Vec<Contact>,
        total_count: usize,
    }

    // The Contacts view opening: Google's changes fetched in the background
    // (with the calendars and tasks, at most once a minute).
    if params.offset == 0 && params.q.as_deref().is_none_or(|q| q.trim().is_empty())
        && let Some(g) = crate::calendar::google::global()
    {
        g.sync_soon(Arc::clone(&db_pool_manager), &session.user_hash);
    }
    let ContactsPage { contacts, total_count } = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let query = params.q.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty());
        let limit = params.limit.min(200);

        let mut contacts = db::contacts::list_contacts(conn, query, limit, params.offset)?;
        // Contacts linked as one person say so (the list shows the person once).
        crate::contacts::people::annotate(conn, &mut contacts)?;
        let total_count = db::contacts::count_contacts(conn, query)?;

        Ok(ContactsPage { contacts, total_count })
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(ListContactsResponse {
        contacts,
        total_count,
    })
    .into_response())
}

/// `POST /api/contacts`
///
/// Creates or updates a contact. Generates a UUID for `id` if not provided.
/// An update replaces the whole contact: fields left out of the body are
/// cleared (see [`CreateContactBody`]).
pub async fn create_contact_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<CreateContactBody>,
) -> Result<Response, AppError> {
    let new = body.id.is_none();
    let saved = save_contact(&session, &db_pool_manager, body, Replacing::Form).await;
    if new && saved.is_ok() {
        db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::ContactsAdded);
    }
    saved
}

/// Whether a save may remove another contact that has its main address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Replacing {
    /// The contact form: the user typed the address, so another of Rave's
    /// own contacts with it gives way; one of an address book never does.
    Form,
    /// An AI agent: never; the save is refused.
    Never,
}

/// The refusal when another contact has the address.
fn address_taken() -> AppError {
    AppError::Status {
        status: axum::http::StatusCode::CONFLICT,
        code: crate::error::codes::CONTACT_ADDRESS_TAKEN,
        message: "A contact with that address exists; update that one".to_string(),
    }
}

/// [`create_contact_handler`] with the choice of [`Replacing`].
pub async fn save_contact(
    session: &SessionState,
    db_pool_manager: &Arc<db::pool::DbPoolManager>,
    body: CreateContactBody,
    replacing: Replacing,
) -> Result<Response, AppError> {
    let db_pool_manager = Arc::clone(db_pool_manager);
    let existing = match body.id.clone() {
        Some(id) => db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| db::contacts::get_contact(conn, &id))
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?,
        None => None,
    };
    let is_favorite = body.is_favorite.unwrap_or_else(|| existing.as_ref().is_some_and(|c| c.is_favorite));
    let mut wanted = Fields {
        name: body.name.clone(),
        emails: std::iter::once(Entry { value: body.email.clone(), kind: body.email_kind.clone() }).chain(body.emails.iter().cloned()).collect(),
        phones: body.phones.clone(),
        company: body.company.clone(),
        notes: body.notes.clone(),
        birthday: body.birthday.clone(),
        addresses: body.addresses.clone(),
    }
    .cleaned();
    if wanted.is_blank() {
        return Err(AppError::BadRequest("A contact needs a name, an address, a phone number or a company".to_string())
            .with_code(crate::error::codes::CONTACT_EMPTY));
    }
    // A new address: no line breaks or other control characters in any (they
    // would end a vCard line), and the ones after the first plausible. One the
    // contact already has stays as it is.
    let had: std::collections::HashSet<String> = existing
        .iter()
        .flat_map(|c| std::iter::once(c.email.to_lowercase()).chain(c.emails.iter().map(|e| e.value.to_lowercase())))
        .collect();
    for (i, e) in wanted.emails.iter().enumerate() {
        if had.contains(&e.value.to_lowercase()) {
            continue;
        }
        if e.value.chars().any(char::is_control) || (i > 0 && !db::contacts::is_plausible_address(&e.value)) {
            return Err(AppError::BadRequest(format!("Not an email address: {}", e.value.escape_debug())));
        }
    }

    // Another contact with the main address (exactly, as the unique index
    // and the replacing upsert compare it): only one of Rave's own gives way,
    // and only to the contact form.
    if let Some(main) = wanted.emails.first().map(|e| e.value.clone()).filter(|v| !v.is_empty()) {
        let me = body.id.clone().unwrap_or_default();
        let holder = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| db::contacts::address_holder(conn, &main, &me))
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
        if let Some(in_book) = holder
            && (replacing == Replacing::Never || in_book)
        {
            return Err(address_taken());
        }
    }

    // A contact of an address book: the change goes to the server first.
    let linked = existing.as_ref().filter(|c| c.book_id.is_some());
    if let Some(have) = linked {
        let had = Fields {
            name: have.name.clone(),
            emails: std::iter::once(Entry { value: have.email.clone(), kind: have.email_kind.clone() }).chain(have.emails.iter().cloned()).collect(),
            phones: have.phones.clone(),
            company: have.company.clone(),
            notes: have.notes.clone(),
            birthday: have.birthday.clone(),
            addresses: have.addresses.clone(),
        }
        .cleaned();
        // What contacts merged into it brought is kept in Rave only, never
        // written to the card: those of its entries still in the form stay
        // so, those taken out go.
        let (mut had, mut wanted, mut kept) = (had, wanted, None);
        if let Some(x) = &have.local_extra {
            kept = Some(x.kept_in(&wanted.emails, &wanted.phones, &wanted.addresses)).filter(|k| k != x);
            x.strip(&mut had.emails, &mut had.phones, &mut had.addresses);
            x.strip(&mut wanted.emails, &mut wanted.phones, &mut wanted.addresses);
        }
        let google = matches!(owner_of(&db_pool_manager, &session.user_hash, have.book_id).await?, Some(BookOwner::Google(_)));
        let mut contact = if had == wanted {
            have.clone()
        } else if google {
            google_contacts()?.update_contact(&db_pool_manager, &session.user_hash, &have.id, &wanted).await.map_err(contact_refusal)?
        } else {
            let service = crate::routes::calendar::caldav_service()?;
            service.update_contact(&session.user_hash, &have.id, &wanted).await.map_err(contact_refusal)?
        };
        if let Some(kept) = kept {
            let id = contact.id.clone();
            contact = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                crate::contacts::address_books::set_local_extra(conn, &id, Some(&kept))?;
                db::contacts::get_contact(conn, &id)?.ok_or_else(|| "The contact went".to_string())
            })
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
        }
        // The star: Google's starred group for Google's contacts; in Rave
        // only for any other book's (CardDAV has no favourite of its own,
        // and a read-only book's contacts can still be starred).
        if google && is_favorite != have.is_favorite {
            google_contacts()?.set_starred(&db_pool_manager, &session.user_hash, &have.id, is_favorite).await.map_err(contact_refusal)?;
        }
        contact.is_favorite = is_favorite;
        return save_local(&db_pool_manager, &session.user_hash, contact).await;
    }
    if let (None, Some(book)) = (&existing, body.book_id) {
        let mut contact = match owner_of(&db_pool_manager, &session.user_hash, Some(book)).await? {
            Some(BookOwner::Google(_)) => {
                let made = google_contacts()?.create_contact(&db_pool_manager, &session.user_hash, book, &wanted).await.map_err(contact_refusal)?;
                if is_favorite {
                    google_contacts()?.set_starred(&db_pool_manager, &session.user_hash, &made.id, true).await.map_err(contact_refusal)?;
                }
                made
            }
            _ => crate::routes::calendar::caldav_service()?.create_contact(&session.user_hash, book, &wanted).await.map_err(contact_refusal)?,
        };
        contact.is_favorite = is_favorite;
        return save_local(&db_pool_manager, &session.user_hash, contact).await;
    }

    // Without an address: `email` empty.
    let first = if wanted.emails.is_empty() { Entry::default() } else { wanted.emails.remove(0) };
    let contact = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let now: String = conn
            .query_row("SELECT datetime('now')", [], |row| row.get(0))
            .map_err(|e| format!("Database error: {e}"))?;
        let id = body.id.unwrap_or_else(|| Uuid::new_v4().to_string());

        let contact = Contact {
            id,
            email: first.value,
            email_kind: first.kind,
            name: wanted.name,
            company: wanted.company,
            notes: wanted.notes,
            is_favorite,
            last_contacted: body.last_contacted,
            contact_count: body.contact_count,
            source: body.source,
            created_at: if body.created_at.is_empty() {
                now.clone()
            } else {
                body.created_at
            },
            updated_at: if body.updated_at.is_empty() {
                now
            } else {
                body.updated_at
            },
            book_id: None,
            card_href: None,
            phones: wanted.phones,
            emails: wanted.emails,
            // A photo of its own (kept from a Google book) stays.
            photo: existing.as_ref().filter(|c| c.book_id.is_none()).map(|c| c.photo.clone()).unwrap_or_default(),
            birthday: wanted.birthday,
            addresses: wanted.addresses,
            local_extra: None,
            person: None,
        };

        // The user saved this address: another contact with it gives way
        // (never one without an address).
        db::contacts::upsert_contact_replacing(conn, &contact)?;

        Ok(contact)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(contact).into_response())
}

/// Who keeps the address book `book`.
async fn owner_of(pool: &db::pool::DbPoolManager, user: &str, book: Option<i64>) -> Result<Option<BookOwner>, AppError> {
    let Some(book) = book else { return Ok(None) };
    db::pool::with_user_db(pool, user, move |c| crate::contacts::address_books::book_owner(c, book))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))
}

fn google_contacts() -> Result<crate::contacts::google::GoogleContacts<'static>, AppError> {
    crate::calendar::google::global()
        .map(|g| crate::contacts::google::GoogleContacts::new(g))
        .ok_or_else(|| AppError::ServiceUnavailable("Google is not set up on this server".to_string()))
}

#[derive(Deserialize)]
pub struct FavoriteBody {
    pub is_favorite: bool,
}

/// `PUT /api/contacts/{id}/favorite` `{is_favorite}`: only the star (Google's
/// starred group for Google's contacts, in Rave for any other). Nothing else
/// of the contact is sent, so a copy in the browser older than the last sync
/// cannot write old values back to the address book.
pub async fn favorite_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(body): Json<FavoriteBody>,
) -> Result<Response, AppError> {
    let lookup = id.clone();
    let mut contact = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| db::contacts::get_contact(conn, &lookup))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
        .ok_or_else(|| AppError::NotFound("Contact not found".to_string()))?;
    if contact.is_favorite == body.is_favorite {
        return Ok(Json(contact).into_response());
    }
    if matches!(owner_of(&db_pool_manager, &session.user_hash, contact.book_id).await?, Some(BookOwner::Google(_))) {
        google_contacts()?.set_starred(&db_pool_manager, &session.user_hash, &id, body.is_favorite).await.map_err(contact_refusal)?;
    }
    contact.is_favorite = body.is_favorite;
    save_local(&db_pool_manager, &session.user_hash, contact).await
}

/// Store what stays in Rave only (the favourite mark) of a contact the
/// address book's server has written.
async fn save_local(pool: &db::pool::DbPoolManager, user: &str, contact: Contact) -> Result<Response, AppError> {
    let contact = db::pool::with_user_db(pool, user, move |conn| {
        conn.execute("UPDATE contacts SET is_favorite = ?2 WHERE id = ?1", rusqlite::params![contact.id, contact.is_favorite])
            .map_err(|e| e.to_string())?;
        Ok(contact)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(contact).into_response())
}

/// A write to an address book that did not happen, as an API error.
fn contact_refusal(e: crate::calendar::caldav_accounts::edit::EditError) -> AppError {
    use crate::calendar::caldav_accounts::edit::EditError;
    match e {
        EditError::NotFound => AppError::NotFound("Contact or address book not found".to_string()),
        EditError::Conflict => AppError::Status {
            status: axum::http::StatusCode::CONFLICT,
            code: crate::error::codes::CONTACT_CONFLICT,
            message: "The contact was changed elsewhere and has been reloaded".to_string(),
        },
        other => crate::routes::calendar::caldav_refusal(other),
    }
}

/// `GET /api/contacts/books`: the address books contacts come from (those
/// with `can_write` take new contacts).
pub async fn books_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let books = db::pool::with_user_db(&db_pool_manager, &session.user_hash, crate::calendar::caldav_accounts::contacts::contact_books)
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(serde_json::json!({ "books": books })).into_response())
}

/// `GET /api/contacts/autocomplete?q=al&limit=10`
///
/// Fast autocomplete endpoint. Returns matching contacts as lightweight
/// suggestions with only email, name, and source.
pub async fn autocomplete_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Query(params): Query<AutocompleteParams>,
) -> Result<Response, AppError> {
    let query = params
        .q
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let Some(query) = query else {
        return Ok(Json(AutocompleteResponse {
            suggestions: vec![],
        })
        .into_response());
    };

    let suggestions = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        // Search contacts first
        let contacts = db::contacts::search_contacts(conn, &query, params.limit)?;
        let recency = db::contacts::address_recency(conn)?;
        let when = |email: &str| recency.get(&email.to_lowercase()).copied().unwrap_or((0, 0));

        // Build suggestions from contacts with deduplication by email (lowercase)
        let mut seen_emails = std::collections::HashSet::new();
        let mut suggestions: Vec<AutocompleteSuggestion> = Vec::new();

        for c in contacts {
            if !db::contacts::is_plausible_address(&c.email) {
                continue;
            }
            let email_lower = c.email.to_lowercase();
            if seen_emails.insert(email_lower) {
                let (last_sent, last_received) = when(&c.email);
                suggestions.push(AutocompleteSuggestion {
                    email: c.email,
                    name: c.name,
                    source: Some("contact".to_string()),
                    last_sent,
                    last_received,
                });
            }
        }

        // If we haven't hit the limit, also search known addresses
        if suggestions.len() < params.limit as usize {
            let remaining = params.limit as usize - suggestions.len();
            let known = db::contacts::search_known_addresses(conn, &query, remaining as u32)?;

            for k in known {
                if !db::contacts::is_plausible_address(&k.email) {
                    continue;
                }
                if !db::contacts::is_plausible_address(&k.email) {
                continue;
            }
            let email_lower = k.email.to_lowercase();
                if seen_emails.insert(email_lower) {
                    let (last_sent, last_received) = when(&k.email);
                    suggestions.push(AutocompleteSuggestion {
                        email: k.email,
                        name: k.name,
                        source: Some("known".to_string()),
                        last_sent,
                        last_received,
                    });
                }
            }
        }

        // Truncate to limit in case we went over
        suggestions.truncate(params.limit as usize);

        Ok(suggestions)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(AutocompleteResponse { suggestions }).into_response())
}

/// `GET /api/contacts/autocomplete/all`
///
/// Returns all contacts and known addresses for client-side autocomplete.
/// Used for prefetching to enable instant fuzzy search without network latency.
pub async fn autocomplete_all_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let suggestions = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        let contacts = db::contacts::list_contacts(conn, None, 50000, 0)?;
        let known = db::contacts::search_known_addresses(conn, "", 50000)?;
        let recency = db::contacts::address_recency(conn)?;
        let when = |email: &str| recency.get(&email.to_lowercase()).copied().unwrap_or((0, 0));

        let mut seen_emails = std::collections::HashSet::new();
        let mut suggestions: Vec<AutocompleteSuggestion> = Vec::new();

        for c in contacts {
            if !db::contacts::is_plausible_address(&c.email) {
                continue;
            }
            let email_lower = c.email.to_lowercase();
            if seen_emails.insert(email_lower) {
                let (last_sent, last_received) = when(&c.email);
                suggestions.push(AutocompleteSuggestion {
                    email: c.email,
                    name: c.name,
                    source: Some("contact".to_string()),
                    last_sent,
                    last_received,
                });
            }
        }

        for k in known {
            if !db::contacts::is_plausible_address(&k.email) {
                continue;
            }
            let email_lower = k.email.to_lowercase();
            if seen_emails.insert(email_lower) {
                let (last_sent, last_received) = when(&k.email);
                suggestions.push(AutocompleteSuggestion {
                    email: k.email,
                    name: k.name,
                    source: Some("known".to_string()),
                    last_sent,
                    last_received,
                });
            }
        }

        Ok(suggestions)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(AutocompleteResponse { suggestions }).into_response())
}

/// `GET /api/contacts/:id`
///
/// Returns a single contact by id. Returns 404 if not found.
pub async fn get_contact_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let contact = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let mut found: Vec<Contact> = db::contacts::get_contact(conn, &id)?.into_iter().collect();
            crate::contacts::people::annotate(conn, &mut found)?;
            Ok(found.pop())
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    match contact {
        Some(c) => Ok(Json(c).into_response()),
        None => Err(AppError::NotFound(format!("Contact '{id}' not found"))),
    }
}

/// `GET /api/contacts/photos`: the photo of each address that has one
/// (senders' photos), `{"photos": {"<address, lower-case>": {"id", "v"}}}`;
/// an address two contacts share has the first one's; every address of
/// contacts linked as one person has the person's photo.
pub async fn photos_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    // A person's photo first, for the addresses of all its contacts.
    let rows = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        let mut rows = crate::contacts::people::photos_by_address(conn)?;
        rows.extend(db::contacts::photos_by_address(conn)?);
        Ok(rows)
    })
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    let mut photos = serde_json::Map::new();
    for (address, id, v) in rows {
        photos.entry(address).or_insert_with(|| serde_json::json!({ "id": id, "v": v }));
    }
    Ok(Json(serde_json::json!({ "photos": photos })).into_response())
}

/// `GET /api/contacts/:id/photo?v=`: the contact's photo from its vCard
/// (JPEG, PNG, GIF or WebP, never SVG). The version in the URL changes with
/// the photo, so the browser keeps it.
pub async fn photo_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    use axum::http::{header, HeaderValue};
    let photo = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| crate::contacts::address_books::contact_photo(conn, &id))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
        .ok_or_else(|| AppError::NotFound("No photo".to_string()))?;
    let mut res = Response::new(axum::body::Body::from(photo.data));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(photo.mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; sandbox"));
    Ok(res)
}

/// `DELETE /api/contacts/:id`
///
/// Deletes a contact by id. Returns 404 if the contact does not exist.
pub async fn delete_contact_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let linked = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| db::contacts::get_contact(conn, &id)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    .and_then(|c| c.book_id);
    if let Some(book) = linked {
        match owner_of(&db_pool_manager, &session.user_hash, Some(book)).await? {
            Some(BookOwner::Google(_)) => google_contacts()?.delete_contact(&db_pool_manager, &session.user_hash, &id).await.map_err(contact_refusal)?,
            _ => crate::routes::calendar::caldav_service()?.delete_contact(&session.user_hash, &id).await.map_err(contact_refusal)?,
        }
        return Ok(Json(serde_json::json!({ "status": "deleted" })).into_response());
    }
    let deleted = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| db::contacts::delete_contact(conn, &id)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    if deleted {
        Ok(Json(serde_json::json!({ "status": "deleted" })).into_response())
    } else {
        Err(AppError::NotFound(format!("Contact '{id}' not found")))
    }
}

// ---------------------------------------------------------------------------
// vCard import/export
// ---------------------------------------------------------------------------

/// Escape special characters in a vCard field value (a line break of any
/// kind as `\n`, so a value never ends its line).
fn vcard_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "\\n")
}

/// Serialize a Contact to vCard 3.0 format: its addresses and phone
/// numbers (a contact without an address has no `EMAIL`; its `FN` is the
/// name, else the address, the company or the first phone number).
fn contact_to_vcard(c: &Contact, groups: &[String]) -> String {
    let mut lines = Vec::new();
    lines.push("BEGIN:VCARD".to_string());
    lines.push("VERSION:3.0".to_string());

    let shown = Fields {
        name: c.name.clone(),
        emails: std::iter::once(Entry::from(c.email.as_str())).filter(|e| !e.value.is_empty()).collect(),
        phones: c.phones.clone(),
        company: c.company.clone(),
        ..Fields::default()
    }
    .shown_name();
    lines.push(format!("FN:{}", vcard_escape(&shown)));
    // A contact without a name has an empty N: its FN is not read back as one.
    lines.push(format!("N:{};;;;", vcard_escape(c.name.trim())));
    // An address with a control character in it (stored before addresses
    // were checked) is left out: no value may end its line.
    for email in std::iter::once(c.email.as_str())
        .chain(c.emails.iter().map(|e| e.value.as_str()))
        .filter(|e| !e.trim().is_empty() && !e.chars().any(char::is_control))
    {
        lines.push(format!("EMAIL:{}", vcard_escape(email.trim())));
    }
    for phone in c.phones.iter().filter(|p| !p.value.trim().is_empty()) {
        lines.push(format!("TEL:{}", vcard_escape(&phone.value)));
    }

    if !c.company.is_empty() {
        lines.push(format!("ORG:{}", vcard_escape(&c.company)));
    }
    if !c.notes.is_empty() {
        lines.push(format!("NOTE:{}", vcard_escape(&c.notes)));
    }
    if !groups.is_empty() {
        lines.push(format!("CATEGORIES:{}", groups.iter().map(|g| vcard_escape(g)).collect::<Vec<_>>().join(",")));
    }
    if let Some(md) = c.birthday.strip_prefix("--") {
        lines.push(format!("BDAY;X-APPLE-OMIT-YEAR=1604:1604-{md}"));
    } else if !c.birthday.is_empty() {
        lines.push(format!("BDAY:{}", vcard_escape(&c.birthday)));
    }

    lines.push("END:VCARD".to_string());
    lines.join("\r\n")
}

/// A parsed vCard entry with optional fields.
struct ParsedVCard {
    name: String,
    /// Empty: a card without an address.
    email: String,
    company: String,
    notes: String,
    phones: Vec<String>,
    /// `CATEGORIES`: the contact groups it is in.
    groups: Vec<String>,
}

/// The values of a list property (`CATEGORIES:a,b\,c`): split at commas
/// that are not escaped, each unescaped and trimmed, empty ones left out.
fn vcard_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ',' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|v| v.replace("\\n", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\").trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Parse vCard data (potentially multiple entries) from a string.
fn parse_vcards(data: &str) -> Vec<ParsedVCard> {
    let mut results = Vec::new();

    // Unfold continuation lines (lines starting with space or tab are continuations).
    let unfolded = data
        .replace("\r\n ", "")
        .replace("\r\n\t", "")
        .replace("\n ", "")
        .replace("\n\t", "");

    let mut in_vcard = false;
    let mut name = String::new();
    let mut email = String::new();
    let mut company = String::new();
    let mut notes = String::new();
    let mut phones: Vec<String> = Vec::new();
    let mut groups: Vec<String> = Vec::new();
    let mut group = false;
    // The name in N ("First Last"), apart from FN.
    let mut n_name = String::new();

    for line in unfolded.lines() {
        let line = line.trim();

        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            in_vcard = true;
            name.clear();
            n_name.clear();
            email.clear();
            company.clear();
            notes.clear();
            phones.clear();
            groups.clear();
            group = false;
            continue;
        }

        if line.eq_ignore_ascii_case("END:VCARD") {
            // A card with an address, or without one but with a name, a
            // phone number or a company; not a contact group (Apple's).
            // FN, else N. A card without a name has its address, company or
            // first phone as FN (Rave's export too): that is no name.
            let fallback = [email.trim(), company.trim(), phones.first().map_or("", |p| p.trim())].into_iter().find(|v| !v.is_empty()).unwrap_or("");
            let name = if name.trim().is_empty() {
                n_name.clone()
            } else if n_name.is_empty() && name.trim() == fallback {
                String::new()
            } else {
                name.clone()
            };
            let known = !email.is_empty() || !name.trim().is_empty() || !phones.is_empty() || !company.trim().is_empty();
            if in_vcard && known && !group {
                results.push(ParsedVCard {
                    name,
                    email: email.clone(),
                    company: company.clone(),
                    notes: notes.clone(),
                    phones: std::mem::take(&mut phones),
                    groups: std::mem::take(&mut groups),
                });
            }
            in_vcard = false;
            continue;
        }

        if !in_vcard {
            continue;
        }

        // Extract field name and value (handle parameters like EMAIL;TYPE=WORK:...)
        let (field_name, value) = if let Some(colon_pos) = line.find(':') {
            let raw_key = &line[..colon_pos];
            let value = &line[colon_pos + 1..];
            // Strip parameters (e.g., EMAIL;TYPE=WORK -> EMAIL)
            let field = if let Some(semi_pos) = raw_key.find(';') {
                &raw_key[..semi_pos]
            } else {
                raw_key
            };
            // Strip a property group (RFC 6350 §3.3), e.g. ITEM1.EMAIL -> EMAIL,
            // as written by Thunderbird and Apple Contacts.
            let field = field.rsplit('.').next().unwrap_or(field);
            (field.to_uppercase(), value.to_string())
        } else {
            continue;
        };

        if field_name == "CATEGORIES" {
            for g in vcard_list(&value) {
                if !groups.iter().any(|x: &String| x.eq_ignore_ascii_case(&g)) {
                    groups.push(g);
                }
            }
            continue;
        }

        // Unescape vCard values
        let value = value
            .replace("\\n", "\n")
            .replace("\\,", ",")
            .replace("\\;", ";")
            .replace("\\\\", "\\");

        match field_name.as_str() {
            "FN"
                if name.is_empty() => {
                    name = value;
                }
            "N"
                // N:Last;First;Middle;Prefix;Suffix — FN is used if there is one.
                if n_name.is_empty() => {
                    let parts: Vec<&str> = value.splitn(5, ';').collect();
                    let last = parts.first().unwrap_or(&"").trim();
                    let first = parts.get(1).unwrap_or(&"").trim();
                    n_name = format!("{first} {last}").trim().to_string();
                }
            "EMAIL"
                if email.is_empty() => {
                    email = value;
                }
            "ORG"
                if company.is_empty() => {
                    company = value;
                }
            "NOTE"
                if notes.is_empty() => {
                    notes = value;
                }
            "TEL" => {
                let v = value.trim();
                let v = v.strip_prefix("tel:").unwrap_or(v).trim();
                if !v.is_empty() && !phones.iter().any(|p| p == v) {
                    phones.push(v.to_string());
                }
            }
            "KIND" | "X-ADDRESSBOOKSERVER-KIND" if value.trim().eq_ignore_ascii_case("group") => group = true,
            _ => {}
        }
    }

    results
}

/// Query parameters for `GET /api/contacts/export`.
#[derive(Deserialize)]
pub struct ExportParams {
    /// `csv`: Google's CSV layout; else vCard.
    #[serde(default)]
    pub format: String,
    /// Only the members of this contact group.
    pub group: Option<String>,
}

/// `GET /api/contacts/export[?format=csv][&group=<id>]`
///
/// Export all contacts, or a group's, as a .vcf file download (their
/// groups as `CATEGORIES`), or as a CSV file in Google's layout (groups as
/// `Labels`) with `format=csv`.
pub async fn export_contacts_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Query(params): Query<ExportParams>,
) -> Result<Response, AppError> {
    let group = params.group.filter(|g| !g.is_empty());
    let (contacts, mut groups) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let contacts = match &group {
            Some(g) => db::contact_groups::list_group_members(conn, g)?,
            None => db::contacts::list_contacts(conn, None, 10000, 0)?,
        };
        Ok::<_, String>((contacts, db::contact_groups::group_names_by_contact(conn)?))
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    if params.format.eq_ignore_ascii_case("csv") {
        let rows: Vec<(Contact, Vec<String>)> = contacts.into_iter().map(|c| {
            let g = groups.remove(&c.id).unwrap_or_default();
            (c, g)
        }).collect();
        let body = crate::contacts::csv::write_google(&rows).map_err(|e| AppError::InternalError(format!("CSV error: {e}")))?;
        return Ok(Response::builder()
            .header("content-type", "text/csv; charset=utf-8")
            .header("content-disposition", "attachment; filename=\"contacts.csv\"")
            .body(axum::body::Body::from(body))
            .unwrap());
    }

    let vcf: String = contacts
        .iter()
        .map(|c| contact_to_vcard(c, groups.get(&c.id).map(Vec::as_slice).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\r\n");

    Ok(Response::builder()
        .header("content-type", "text/vcard; charset=utf-8")
        .header(
            "content-disposition",
            "attachment; filename=\"contacts.vcf\"",
        )
        .body(axum::body::Body::from(vcf))
        .unwrap())
}

/// `GET /api/contacts/{id}/export`
///
/// Export a single contact as a .vcf file download.
pub async fn export_single_contact_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let contact = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let Some(c) = db::contacts::get_contact(conn, &id)? else { return Ok(None) };
            let groups: Vec<String> = db::contact_groups::list_contact_groups(conn, &id)?.into_iter().map(|g| g.name).collect();
            Ok::<_, String>(Some((c, groups)))
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    match contact {
        Some((c, groups)) => {
            let vcf = contact_to_vcard(&c, &groups);
            // Strip ASCII control characters (U+0000-U+001F and U+007F) from
            // the contact name before using it in the Content-Disposition
            // filename. HeaderValue::from_str routes through is_valid
            // (accepts 0x09, 0x20-0x7E, 0x80-0xFF; rejects 0x00-0x08,
            // 0x0A-0x1F, 0x7F), so non-ASCII UTF-8 bytes are fine.
            let safe_name: String = c.name.chars().filter(|c| !c.is_ascii_control()).collect();
            let filename = if safe_name.is_empty() {
                "contact.vcf".to_string()
            } else {
                format!("{}.vcf", safe_name.replace(' ', "_"))
            };

            Ok(Response::builder()
                .header("content-type", "text/vcard; charset=utf-8")
                .header(
                    "content-disposition",
                    format!("attachment; filename=\"{filename}\""),
                )
                .body(axum::body::Body::from(vcf))
                .map_err(|e| AppError::InternalError(format!("Failed to build response: {e}")))?)
        }
        None => Err(AppError::NotFound(format!("Contact '{id}' not found"))),
    }
}

/// Import response with counts.
#[derive(Serialize)]
pub struct ImportResponse {
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
}

/// What an import did.
#[derive(Debug, PartialEq)]
struct ImportCounts {
    created: usize,
    updated: usize,
    skipped: usize,
}

/// The digits of a phone number (and a leading `+`), for comparing.
fn phone_key(p: &str) -> String {
    let t = p.trim();
    let plus = if t.starts_with('+') { "+" } else { "" };
    format!("{plus}{}", t.chars().filter(char::is_ascii_digit).collect::<String>())
}

/// The contact an imported card is the same as: by its address. A card
/// without one only matches a contact without one: with a name and phone
/// numbers, the same name (any case) and a shared phone number; with a name
/// and no phone, the same name and company; without a name (a phone number
/// or a company), a contact without a name that has the company and every
/// phone number of the card. None such: a new contact, so importing the same
/// file again changes nothing.
fn import_match(conn: &rusqlite::Connection, entry: &ParsedVCard) -> Result<Option<Contact>, String> {
    if !entry.email.is_empty() {
        return db::contacts::get_contact_by_email(conn, &entry.email);
    }
    let name = entry.name.trim();
    let company = entry.company.trim();
    let keys: Vec<String> = entry.phones.iter().map(|p| phone_key(p)).filter(|k| !k.trim_start_matches('+').is_empty()).collect();
    let sql = format!(
        "SELECT {} FROM contacts WHERE email = '' AND trim(name) = ?1 COLLATE NOCASE ORDER BY created_at, id",
        db::contacts::CONTACT_SELECT_COLS
    );
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st.query_map([name], db::contacts::row_to_contact).map_err(|e| e.to_string())?;
    for c in rows {
        let c = c.map_err(|e| e.to_string())?;
        let theirs: Vec<String> = c.phones.iter().map(|p| phone_key(&p.value)).collect();
        let same = if !name.is_empty() && !keys.is_empty() {
            keys.iter().any(|k| k.trim_start_matches('+').len() >= 3 && theirs.contains(k))
        } else if !name.is_empty() {
            c.company.trim().eq_ignore_ascii_case(company)
        } else {
            (company.is_empty() || c.company.trim().eq_ignore_ascii_case(company)) && keys.iter().all(|k| theirs.contains(k))
        };
        if same {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// Import a .vcf file's cards. A card with an address updates the contact
/// with it (only fields it lacks); a card without one (a phone number, a name
/// or a company) updates a contact without an address with the same name and
/// a shared phone number, else it is a new contact. Its `CATEGORIES` put
/// the contact in those groups (made when there is none of the name).
fn import_vcards(conn: &rusqlite::Connection, vcf: &str) -> Result<ImportCounts, String> {
    let now: String = conn
        .query_row("SELECT datetime('now')", [], |row| row.get(0))
        .map_err(|e| format!("Database error: {e}"))?;
    let mut counts = ImportCounts { created: 0, updated: 0, skipped: 0 };
    let mut groups = GroupsByName::load(conn)?;
    for entry in &parse_vcards(vcf) {
        match import_match(conn, entry)? {
            Some(mut c) => {
                // Merge only empty fields (don't overwrite manual edits).
                let mut changed = false;
                if c.name.is_empty() && !entry.name.is_empty() {
                    c.name = entry.name.clone();
                    changed = true;
                }
                if c.company.is_empty() && !entry.company.is_empty() {
                    c.company = entry.company.clone();
                    changed = true;
                }
                if c.notes.is_empty() && !entry.notes.is_empty() {
                    c.notes = entry.notes.clone();
                    changed = true;
                }
                if c.phones.is_empty() && !entry.phones.is_empty() {
                    c.phones = entry.phones.iter().map(|p| Entry::from(p.as_str())).collect();
                    changed = true;
                }
                let joined = groups.join(conn, &c.id, &entry.groups)?;
                if changed {
                    c.updated_at = now.clone();
                    db::contacts::upsert_contact(conn, &c)?;
                    counts.updated += 1;
                } else if joined {
                    counts.updated += 1;
                } else {
                    counts.skipped += 1;
                }
            }
            None => {
                let contact = Contact {
                    id: Uuid::new_v4().to_string(),
                    email: entry.email.clone(),
                    name: entry.name.clone(),
                    company: entry.company.clone(),
                    notes: entry.notes.clone(),
                    phones: entry.phones.iter().map(|p| Entry::from(p.as_str())).collect(),
                    source: "imported".to_string(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    ..Contact::default()
                };
                db::contacts::upsert_contact(conn, &contact)?;
                groups.join(conn, &contact.id, &entry.groups)?;
                counts.created += 1;
            }
        }
    }
    Ok(counts)
}

/// Contact groups by name (any case), as an import puts contacts in them:
/// a group is made the first time a name is not one yet.
struct GroupsByName(std::collections::HashMap<String, String>);

impl GroupsByName {
    fn load(conn: &rusqlite::Connection) -> Result<Self, String> {
        Ok(GroupsByName(db::contact_groups::list_groups(conn)?.into_iter().map(|g| (g.name.to_lowercase(), g.id)).collect()))
    }

    /// Put a contact in the named groups; whether it was not in one of them before.
    fn join(&mut self, conn: &rusqlite::Connection, contact_id: &str, names: &[String]) -> Result<bool, String> {
        let mut added = false;
        for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
            let id = match self.0.get(&name.to_lowercase()) {
                Some(id) => id.clone(),
                None => {
                    let id = Uuid::new_v4().to_string();
                    db::contact_groups::create_group(conn, &id, name)?;
                    self.0.insert(name.to_lowercase(), id.clone());
                    id
                }
            };
            added |= db::contact_groups::add_member(conn, &id, contact_id)?;
        }
        Ok(added)
    }
}

/// Import the rows of a CSV file (see [`crate::contacts::csv`]): each as a
/// card ([`import_card`]: matched as the vCard import matches, a contact
/// already here only gets what it lacks), put in its groups (`Labels`,
/// `Categories`); a new one starred when Google's `* starred` says so. All
/// or nothing.
fn import_csv(conn: &rusqlite::Connection, rows: Vec<crate::contacts::csv::CsvContact>) -> Result<ImportCounts, String> {
    let tx = conn.unchecked_transaction().map_err(|e| format!("Database error: {e}"))?;
    let now: String = tx.query_row("SELECT datetime('now')", [], |row| row.get(0)).map_err(|e| format!("Database error: {e}"))?;
    let mut counts = ImportCounts { created: 0, updated: 0, skipped: 0 };
    let mut groups = GroupsByName::load(&tx)?;
    for row in rows {
        let (mut outcome, id) = import_card(&tx, row.fields, &now)?;
        if let Some(id) = id {
            if groups.join(&tx, &id, &row.groups)? && outcome == Outcome::Skipped {
                outcome = Outcome::Updated;
            }
            if row.starred && outcome == Outcome::Created {
                tx.execute("UPDATE contacts SET is_favorite = 1 WHERE id = ?1", [&id]).map_err(|e| format!("Database error: {e}"))?;
            }
        }
        counts.count(outcome);
    }
    tx.commit().map_err(|e| format!("Database error: {e}"))?;
    Ok(counts)
}

/// What `POST /api/contacts/import` answers for a CSV file whose layout
/// Rave does not know: its columns, the first rows and the columns Rave
/// would read (the mapping step starts from them). Nothing is imported;
/// the file is sent again with the chosen `mapping`.
#[derive(Serialize)]
pub struct CsvMappingNeeded {
    pub needs_mapping: bool,
    pub columns: Vec<String>,
    pub preview: Vec<Vec<String>>,
    pub rows: usize,
    pub suggested: crate::contacts::csv::Mapping,
}

fn import_invalid(msg: &str) -> AppError {
    AppError::BadRequest(msg.to_string()).with_code(crate::error::codes::CONTACTS_IMPORT_INVALID)
}

/// Whether an upload is a CSV file: by its name or type, else by not being
/// a vCard.
fn is_csv(filename: &str, content_type: &str, data: &[u8]) -> bool {
    let name = filename.to_ascii_lowercase();
    if name.ends_with(".csv") || name.ends_with(".tsv") {
        return true;
    }
    if name.ends_with(".vcf") || name.ends_with(".vcard") {
        return false;
    }
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("csv") || ct.contains("tab-separated") {
        return true;
    }
    let text = crate::contacts::csv::decode(&data[..data.len().min(4096)]);
    !text.trim_start().to_ascii_uppercase().starts_with("BEGIN:VCARD")
}

/// `POST /api/contacts/import`
///
/// Import contacts from an uploaded .vcf or .csv file (multipart form data:
/// the file, and for a CSV file of a layout Rave does not know, `mapping`:
/// a [`crate::contacts::csv::Mapping`] as JSON). → `{created, updated,
/// skipped}`, or [`CsvMappingNeeded`] for a CSV file that needs a mapping.
pub async fn import_contacts_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let mut file: Option<(String, String, Vec<u8>)> = None;
    let mut mapping: Option<crate::contacts::csv::Mapping> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart data: {e}")))?
    {
        let is_mapping = field.name() == Some("mapping");
        let filename = field.file_name().unwrap_or_default().to_string();
        let content_type = field.content_type().unwrap_or_default().to_string();
        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed to read field: {e}")))?;
        if is_mapping {
            mapping = Some(serde_json::from_slice(&data).map_err(|_| import_invalid("Invalid column mapping"))?);
        } else if file.is_none() {
            file = Some((filename, content_type, data.to_vec()));
        }
    }

    let Some((filename, content_type, data)) = file.filter(|f| !f.2.is_empty()) else {
        return Err(import_invalid("No file uploaded"));
    };

    if is_csv(&filename, &content_type, &data) {
        let rows = crate::contacts::csv::read(&data).map_err(|e| import_invalid(&e))?;
        let Some(header) = rows.first() else {
            return Err(import_invalid("No contacts in the file"));
        };
        let contacts = match &mapping {
            Some(m) => crate::contacts::csv::contacts_mapped(&rows, m),
            None => {
                let detected = crate::contacts::csv::detect(header);
                if detected.layout.is_none() {
                    let width = rows.iter().take(crate::contacts::csv::PREVIEW_ROWS + 1).map(Vec::len).max().unwrap_or(0);
                    let pad = |r: &Vec<String>| {
                        let mut r = r.clone();
                        r.resize(width, String::new());
                        r
                    };
                    let mut suggested = detected.suggested();
                    suggested.columns.resize(width, crate::contacts::csv::Field::Ignore);
                    return Ok(Json(CsvMappingNeeded {
                        needs_mapping: true,
                        columns: pad(header),
                        preview: rows.iter().skip(1).take(crate::contacts::csv::PREVIEW_ROWS).map(pad).collect(),
                        rows: rows.len() - 1,
                        suggested,
                    })
                    .into_response());
                }
                crate::contacts::csv::contacts(&rows)
            }
        };
        let ImportCounts { created, updated, skipped } = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| import_csv(conn, contacts))
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
        return Ok(Json(ImportResponse { created, updated, skipped }).into_response());
    }

    let vcf_content = String::from_utf8(data).map_err(|_| import_invalid("Invalid UTF-8 in vCard file"))?;
    let ImportCounts { created, updated, skipped } = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        import_vcards(conn, &vcf_content)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(ImportResponse {
        created,
        updated,
        skipped,
    })
    .into_response())
}

/// Most cards one `POST /api/contacts/import-cards` takes (the share
/// preview reads at most this many, `MAX_SHARED_CARDS` in the web app).
pub const MAX_IMPORT_CARDS: usize = 500;

/// `POST /api/contacts/import-cards` body: the cards the user saw and chose
/// (shared to Rave, read in the browser), each as the contact form sends one.
#[derive(Deserialize)]
pub struct ImportCardsBody {
    pub cards: Vec<CreateContactBody>,
}

/// `POST /api/contacts/import-cards`: add chosen cards to Rave's own
/// contacts with everything they hold (all addresses and phone numbers with
/// their kinds, birthday, postal addresses). A card that is a contact here
/// already (as the vCard import matches them) only fills in what that
/// contact lacks; one of an address book is left alone. → `{created,
/// updated, skipped}`.
pub async fn import_cards_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<ImportCardsBody>,
) -> Result<Response, AppError> {
    if body.cards.len() > MAX_IMPORT_CARDS {
        return Err(AppError::BadRequest(format!("At most {MAX_IMPORT_CARDS} cards at once")).with_code(crate::error::codes::CONTACTS_IMPORT_INVALID));
    }
    let cards: Vec<Fields> = body.cards.into_iter().map(card_fields).collect();
    let ImportCounts { created, updated, skipped } = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| import_cards(conn, cards))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(ImportResponse { created, updated, skipped }).into_response())
}

/// A card as the import keeps it: cleaned, and no address with a line break
/// or other control character (it would end a vCard line), the ones after
/// the first only when plausible.
fn card_fields(b: CreateContactBody) -> Fields {
    let mut f = Fields {
        name: b.name,
        emails: std::iter::once(Entry { value: b.email, kind: b.email_kind }).chain(b.emails).collect(),
        phones: b.phones,
        company: b.company,
        notes: b.notes,
        birthday: b.birthday,
        addresses: b.addresses,
    }
    .cleaned();
    let mut i = 0;
    f.emails.retain(|e| {
        let ok = !e.value.chars().any(char::is_control) && (i == 0 || db::contacts::is_plausible_address(&e.value));
        i += 1;
        ok
    });
    f.phones.retain(|p| !p.value.chars().any(char::is_control));
    f
}

/// What importing one card did, and the contact it is (none when skipped
/// as blank).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Created,
    Updated,
    Skipped,
}

impl ImportCounts {
    fn count(&mut self, o: Outcome) {
        match o {
            Outcome::Created => self.created += 1,
            Outcome::Updated => self.updated += 1,
            Outcome::Skipped => self.skipped += 1,
        }
    }
}

/// Import cards read in the browser (see [`import_cards_handler`]).
fn import_cards(conn: &rusqlite::Connection, cards: Vec<Fields>) -> Result<ImportCounts, String> {
    let now: String = conn.query_row("SELECT datetime('now')", [], |row| row.get(0)).map_err(|e| format!("Database error: {e}"))?;
    let mut counts = ImportCounts { created: 0, updated: 0, skipped: 0 };
    for f in cards {
        counts.count(import_card(conn, f, &now)?.0);
    }
    Ok(counts)
}

/// Import one card with everything it holds: a contact already here (as
/// the vCard import matches them) only gets what it lacks; one of an
/// address book is left alone. → what it did and the contact's id.
fn import_card(conn: &rusqlite::Connection, f: Fields, now: &str) -> Result<(Outcome, Option<String>), String> {
    if f.is_blank() {
        return Ok((Outcome::Skipped, None));
    }
    let probe = ParsedVCard {
        name: f.name.clone(),
        email: f.emails.first().map(|e| e.value.clone()).unwrap_or_default(),
        company: f.company.clone(),
        notes: f.notes.clone(),
        phones: f.phones.iter().map(|p| p.value.clone()).collect(),
        groups: Vec::new(),
    };
    let mut emails = f.emails.into_iter();
    let main = emails.next();
    let extra: Vec<Entry> = emails.collect();
    Ok(match import_match(conn, &probe)? {
        // An address book's contact changes only through its book.
        Some(c) if c.book_id.is_some() => (Outcome::Skipped, Some(c.id)),
        Some(mut c) => {
            // Only what the contact lacks, never over what is there.
            let mut changed = false;
            let mut fill = |have: &mut String, new: &String| {
                if have.is_empty() && !new.is_empty() {
                    *have = new.clone();
                    changed = true;
                }
            };
            fill(&mut c.name, &f.name);
            fill(&mut c.company, &f.company);
            fill(&mut c.notes, &f.notes);
            fill(&mut c.birthday, &f.birthday);
            if c.phones.is_empty() && !f.phones.is_empty() {
                c.phones = f.phones;
                changed = true;
            }
            if c.addresses.is_empty() && !f.addresses.is_empty() {
                c.addresses = f.addresses;
                changed = true;
            }
            if c.emails.is_empty() && !extra.is_empty() {
                let main = c.email.to_lowercase();
                c.emails = extra.into_iter().filter(|e| e.value.to_lowercase() != main).collect();
                changed |= !c.emails.is_empty();
            }
            if changed {
                c.updated_at = now.to_string();
                db::contacts::upsert_contact(conn, &c)?;
                (Outcome::Updated, Some(c.id))
            } else {
                (Outcome::Skipped, Some(c.id))
            }
        }
        None => {
            let (email, email_kind) = main.map(|e| (e.value, e.kind)).unwrap_or_default();
            let contact = Contact {
                id: Uuid::new_v4().to_string(),
                email,
                email_kind,
                emails: extra,
                name: f.name,
                company: f.company,
                notes: f.notes,
                phones: f.phones,
                birthday: f.birthday,
                addresses: f.addresses,
                source: "imported".to_string(),
                created_at: now.to_string(),
                updated_at: now.to_string(),
                ..Contact::default()
            };
            db::contacts::upsert_contact(conn, &contact)?;
            (Outcome::Created, Some(contact.id))
        }
    })
}

#[cfg(test)]
mod import_cards_tests {
    use super::*;

    fn card(json: serde_json::Value) -> Fields {
        card_fields(serde_json::from_value(json).unwrap())
    }

    #[test]
    fn every_field_of_the_chosen_cards_is_kept() {
        let conn = crate::db::pool::open_test_db();
        let cards = vec![
            card(serde_json::json!({
                "name": "Åsa Ångström",
                "email": "asa@example.com",
                "email_kind": { "types": ["home"] },
                "emails": [{ "value": "asa@work.example.org", "types": ["work"] }, { "value": "not an address" }],
                "phones": [{ "value": "+46700000001", "types": ["cell"] }],
                "birthday": "1990-04-01",
                "addresses": [{ "types": ["home"], "street": "Storgatan 1", "city": "Göteborg", "region": "", "postal_code": "411 01", "country": "Sverige" }],
            })),
            card(serde_json::json!({ "name": "  " })),
        ];
        assert_eq!(import_cards(&conn, cards).unwrap(), ImportCounts { created: 1, updated: 0, skipped: 1 });
        let c = db::contacts::get_contact_by_email(&conn, "asa@example.com").unwrap().unwrap();
        assert_eq!(c.name, "Åsa Ångström");
        assert_eq!(c.email_kind.types, vec!["home"]);
        assert_eq!(c.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["asa@work.example.org"]);
        assert_eq!(c.emails[0].kind.types, vec!["work"]);
        assert_eq!(c.phones[0].kind.types, vec!["cell"]);
        assert_eq!(c.birthday, "1990-04-01");
        assert_eq!(c.addresses[0].city, "Göteborg");
        assert_eq!(c.source, "imported");
    }

    #[test]
    fn a_contact_already_here_only_gets_what_it_lacks() {
        let conn = crate::db::pool::open_test_db();
        let have = Contact {
            id: "c1".into(),
            email: "bob@example.org".into(),
            name: "Bob".into(),
            notes: "mine".into(),
            ..Contact::default()
        };
        db::contacts::upsert_contact(&conn, &have).unwrap();
        let again = || card(serde_json::json!({ "name": "Robert", "email": "bob@example.org", "notes": "theirs", "birthday": "--05-06" }));
        assert_eq!(import_cards(&conn, vec![again()]).unwrap(), ImportCounts { created: 0, updated: 1, skipped: 0 });
        let c = db::contacts::get_contact(&conn, "c1").unwrap().unwrap();
        assert_eq!((c.name.as_str(), c.notes.as_str(), c.birthday.as_str()), ("Bob", "mine", "--05-06"));
        assert_eq!(import_cards(&conn, vec![again()]).unwrap(), ImportCounts { created: 0, updated: 0, skipped: 1 });
    }
}

#[cfg(test)]
mod vcard_tests {
    use super::*;

    #[test]
    fn cards_without_an_address_are_imported_once_and_exported() {
        let conn = crate::db::pool::open_test_db();
        let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:The Plumber\r\nTEL;TYPE=WORK:+46 8 555 12\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nORG:Rör AB\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Family\r\nX-ADDRESSBOOKSERVER-KIND:group\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE:nothing else\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna\r\nEMAIL:anna@example.com\r\nTEL:070-1\r\nEND:VCARD\r\n";
        assert_eq!(import_vcards(&conn, vcf).unwrap(), ImportCounts { created: 3, updated: 0, skipped: 0 }, "the group and the empty card are not contacts");
        let all = db::contacts::list_contacts(&conn, None, 10, 0).unwrap();
        let plumber = all.iter().find(|c| c.name == "The Plumber").unwrap();
        assert_eq!((plumber.email.as_str(), plumber.phones[0].value.as_str()), ("", "+46 8 555 12"));
        assert_eq!(all.iter().find(|c| c.email == "anna@example.com").unwrap().phones[0].value, "070-1");

        // Again: the same name and phone (written another way) is the same
        // contact; another name with that phone is another one.
        let again = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:the plumber\r\nTEL:+46 8 55512\r\nNOTE:Fixed the sink\r\nEND:VCARD\r\n\
                     BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Painter\r\nTEL:+46 8 555 12\r\nEND:VCARD\r\n";
        assert_eq!(import_vcards(&conn, again).unwrap(), ImportCounts { created: 1, updated: 1, skipped: 0 });
        assert_eq!(db::contacts::get_contact(&conn, &plumber.id).unwrap().unwrap().notes, "Fixed the sink");
        assert_eq!(db::contacts::count_contacts(&conn, None).unwrap(), 4);

        // Exported with its phone and without an address; read back the same.
        let plumber = db::contacts::get_contact(&conn, &plumber.id).unwrap().unwrap();
        let out = contact_to_vcard(&plumber, &[]);
        assert!(out.contains("FN:The Plumber\r\n") && out.contains("TEL:+46 8 555 12\r\n") && !out.contains("EMAIL"), "{out}");
        let company = all.iter().find(|c| c.company == "Rör AB").unwrap();
        assert!(contact_to_vcard(company, &[]).contains("FN:Rör AB\r\n"));
        let back = parse_vcards(&out);
        assert_eq!((back[0].name.as_str(), back[0].email.as_str(), back[0].phones.as_slice()), ("The Plumber", "", &["+46 8 555 12".to_string()][..]));
    }

    #[test]
    fn nameless_cards_are_imported_once_and_keep_no_name() {
        let conn = crate::db::pool::open_test_db();
        let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna\r\nORG:Acme\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna\r\nORG:Initech\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nTEL:+46 8 555\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nORG:Rör AB\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Rör AB\r\nORG:Rör AB\r\nTEL:08-1\r\nEND:VCARD\r\n";
        assert_eq!(import_vcards(&conn, vcf).unwrap(), ImportCounts { created: 5, updated: 0, skipped: 0 });
        assert_eq!(import_vcards(&conn, vcf).unwrap(), ImportCounts { created: 0, updated: 0, skipped: 5 }, "the same file again");
        let all = db::contacts::list_contacts(&conn, None, 10, 0).unwrap();
        assert!(all.iter().filter(|c| c.company == "Rör AB").all(|c| c.name.is_empty()), "the company in FN is no name");

        // Exported and imported again: the same contacts, still without names.
        let out: String = all.iter().map(|c| contact_to_vcard(c, &[])).collect::<Vec<_>>().join("\r\n");
        assert!(out.contains("FN:+46 8 555\r\nN:;;;;\r\n"), "{out}");
        assert_eq!(import_vcards(&conn, &out).unwrap(), ImportCounts { created: 0, updated: 0, skipped: 5 });
        let back = parse_vcards(&out);
        assert!(back.iter().filter(|c| c.name != "Anna").all(|c| c.name.is_empty()), "{:?}", back.iter().map(|c| &c.name).collect::<Vec<_>>());
    }

    #[test]
    fn exported_addresses_and_notes_never_end_their_line() {
        let c = Contact {
            email: "a@example.com".into(),
            emails: vec![Entry::from("b@example.com\r\nX-EVIL:1"), Entry::from("c;d@example.com")],
            notes: "one\r\ntwo\rthree".into(),
            ..Contact::default()
        };
        let out = contact_to_vcard(&c, &[]);
        assert!(!out.contains("X-EVIL:1\r\n") && !out.contains("b@example.com"), "{out}");
        assert!(out.contains("EMAIL:c\\;d@example.com\r\n") && out.contains("NOTE:one\\ntwo\\nthree\r\n"), "{out}");
        assert_eq!(out.matches("\r\n").count() + 1, out.lines().count());
    }

    #[test]
    fn reads_grouped_properties_as_written_by_thunderbird() {
        let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:1234 Example Branch\r\nN:Branch;1234;Example;;\r\nITEM1.EMAIL;TYPE=INTERNET:branch.office@bank.example\r\nITEM1.X-ABLABEL:\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nITEM1.EMAIL;TYPE=INTERNET:1234567890@mail.example\r\nEND:VCARD\r\n\
                   BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Plain\r\nEMAIL:plain@example.com\r\nEND:VCARD\r\n";
        let cards = parse_vcards(vcf);
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0].name, "1234 Example Branch");
        assert_eq!(cards[0].email, "branch.office@bank.example");
        assert_eq!(cards[1].email, "1234567890@mail.example");
        assert_eq!(cards[1].name, "");
        assert_eq!(cards[2].email, "plain@example.com");
    }
}

// ---------------------------------------------------------------------------
// Google Contacts (`crate::contacts::google`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct GoogleSwitchBody {
    pub enabled: bool,
    /// Switching off: keep the contacts in Rave as its own (default).
    #[serde(default = "keep_default")]
    pub keep: bool,
}

fn keep_default() -> bool {
    true
}

fn google_refusal(e: crate::contacts::google::GError) -> AppError {
    use crate::contacts::google::GError;
    match e {
        GError::NotFound => AppError::NotFound("No such Google account".to_string()),
        GError::Internal(m) => AppError::InternalError(m),
        other => AppError::ServiceUnavailable(other.to_string()),
    }
}

async fn google_view(pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<crate::contacts::google::GoogleContactsView, AppError> {
    db::pool::with_user_db(pool, user, move |c| crate::contacts::google::view(c, account))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))
}

/// `PUT /api/contacts/google/{account}`: Google Contacts on or off (`enabled`,
/// `keep`). `needs_scope`: Google has not granted the contacts scope yet; the
/// user approves at Google (`/api/calendar/google/connect?contacts=1`). On:
/// the first sync runs in the background.
pub async fn set_google_handler(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(account): Path<i64>,
    Json(b): Json<GoogleSwitchBody>,
) -> Result<Response, AppError> {
    let needs_scope = google_contacts()?.set_enabled(&pool, &session.user_hash, account, b.enabled, b.keep).await.map_err(google_refusal)?;
    if b.enabled && !needs_scope && let Some(g) = crate::calendar::google::global() {
        let (pool, user) = (Arc::clone(&pool), session.user_hash.clone());
        tokio::spawn(async move {
            if let Err(e) = crate::contacts::google::GoogleContacts::new(g).sync_account(&pool, &user, account).await {
                tracing::warn!(account, error = %e, "First Google Contacts sync failed");
            }
        });
    }
    let view = google_view(&pool, &session.user_hash, account).await?;
    Ok(Json(serde_json::json!({ "contacts": view, "needs_scope": needs_scope })).into_response())
}

/// `DELETE /api/contacts/google/{account}/summary`: the first sync's summary seen.
pub async fn dismiss_google_summary_handler(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(account): Path<i64>,
) -> Result<Response, AppError> {
    let found = db::pool::with_user_db(&pool, &session.user_hash, move |c| crate::contacts::google::dismiss_summary(c, account))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    if !found {
        return Err(AppError::NotFound("No such Google account".to_string()));
    }
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}
