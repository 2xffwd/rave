# async-imap 0.11.2, patched for Rave

This is [async-imap](https://github.com/chatmail/async-imap) 0.11.2 as published on crates.io
(MIT or Apache-2.0, see `LICENSE-MIT` and `LICENSE-APACHE`), used through `[patch.crates-io]` in
`backend/Cargo.toml`. Only these changes were made, all marked "Rave patch":

- `src/imap_stream.rs`: an optional `size_limit` (a shared `Arc<AtomicUsize>`). Before the read
  buffer is grown, a response that would need more than the limit fails the stream with
  `InvalidData`. Upstream sizes the buffer from the length a literal announces (`{N}`) and
  zero-fills it before any of those bytes arrive, up to 512 MiB, so a hostile server could make a
  client hold that much memory per connection by announcing a literal and going silent.
- `src/types/fetch.rs`: `Fetch::gmail_thr_id`, the `X-GM-THRID` of a FETCH response (upstream
  has accessors for `X-GM-LABELS` and `X-GM-MSGID` only), for the Gmail import.
- `src/parse.rs`: `parse_ids` (SEARCH and UID SEARCH) checks the command's tagged status. Upstream
  stops at the tagged line without looking at it, so a `NO` or `BAD` (a busy server,
  `[UNAVAILABLE]`, a search key the server does not know) came back as an empty result, i.e. "no
  matches"; it is now `Error::No` / `Error::Bad`, as for SELECT and STATUS.
- `src/client.rs`: `Connection::set_response_limit` to install the limit (Rave changes the value
  before each command: small for headers, the message size limit for a message body), and
  `Connection::buffer_capacity` for tests.

Without `set_response_limit` the crate behaves as upstream (Rave's own mail server connections
do not set one). When upgrading async-imap, re-apply the patch or drop it if upstream gains an
equivalent limit.
