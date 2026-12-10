# ADR 0004: Model client libraries

Date: 2026-12-09. Status: accepted.

## Context

Phase 3 needs an OpenAI-compatible chat client with streaming, cancellation,
timeouts and typed errors, callable from a Win32 message loop that has no async
runtime. The plan forbids disabling certificate verification, and the work
gateway sits behind corporate TLS inspection whose root lives in the Windows
certificate store.

## Decisions

- **reqwest 0.13 with `native-tls`** (SChannel on Windows), `default-features = false`
  plus `stream`, `json`, `system-proxy`. SChannel uses the Windows trust store, so
  inspection roots work with no code; rustls would need extra platform-verifier
  wiring and a bigger dependency tree. `system-proxy` honours the user's proxy
  settings. No HTTP/2, no cookies, no compression, no charset crates. Redirects are
  off, so a bearer token can never be carried to another host. We never call
  `danger_accept_invalid_certs`.
- **tokio, current-thread runtime on one background thread** (`rt`, `time`, `sync`,
  `macros`). Chat is IO-bound and one thread is plenty; it keeps the footprint small
  (efficiency target). `tokio-util` supplies `CancellationToken`.
- **Hand-written SSE parser** (about 100 lines) instead of an SSE crate: byte-level
  buffering, CRLF/CR/LF, and mid-UTF-8 splits are the whole job, and the parser is
  unit-tested at every split point. Response framing stays in reqwest/hyper.
- **Callback sink, not a Stream**: `Client::chat(req, cancel, &mut sink)` pushes
  `Delta`s; the facade's sink feeds a bounded, text-coalescing queue. This avoids
  `futures`/`async-stream` and makes back-pressure explicit.
- **Mutex/Condvar queue, not mpsc**, for `AgentHandle`, because coalescing needs to
  merge into the newest queued event.
- **No automatic retry, no provider fallback** (plan section 4). One call is one
  request.
- **No mock-server crate**: tests use a 100-line tokio TcpListener HTTP/1.1 server.

## Consequences

- `timeout_secs` bounds the time to a first reply (headers and first chunk when
  streaming, the whole reply otherwise). A started stream is bounded by a 60 s idle
  timeout, so long generations from slow thinking models are not cut by the overall
  timeout; cancellation is the user's stop button.
- Token counts are an over-estimate (ceil(bytes/3) + 4 per message) until a model
  tokenizer is known; it errs toward sending less history.
