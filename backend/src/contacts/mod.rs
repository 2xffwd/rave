//! Contacts from CardDAV address books (of calendar & contacts accounts) and
//! from Google accounts.
//!
//! - [`carddav`]: the protocol, finding address books and reading and writing vCards.
//! - [`vcard`]: what Rave reads of a vCard, surgical edits and new cards.
//! - [`csv`]: contacts as CSV (Google, Outlook and spreadsheet layouts).
//! - [`address_books`]: an account's books, their sync and the contacts made
//!   from them (the account itself is `calendar::caldav_accounts`).
//! - [`duplicates`]: likely duplicate contacts (Contacts → Duplicates).
//! - [`merge`]: merging contacts of Rave's own, the merge log and undo.
//! - [`people`]: contacts of different address books linked as one person.
//! - [`chat_suggest`]: people in chats who look like a contact (links to suggest).
//! - [`google`]: Google Contacts of a connected Google account (People API),
//!   one address book per account, kept as vCards made by Rave.
//!
//! Contacts themselves are stored by `db::contacts`.

pub mod address_books;
pub mod carddav;
pub mod chat_suggest;
pub mod csv;
pub mod duplicates;
pub mod google;
pub mod merge;
pub mod people;
pub mod vcard;
