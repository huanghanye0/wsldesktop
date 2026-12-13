# wsldesktop-core

The platform-independent domain boundary for WSLDesktop. This crate contains
structured errors, persistence schemas, resource locks, and synchronous adapter
ports. It forbids unsafe code and has no runtime UI, i18n, or Win32 dependencies.

## Data directories

`AppDataDirOptions` receives facts from the startup adapter instead of reading or
changing process environment variables. The caller supplies the executable
directory, `%LOCALAPPDATA%`, optional command-line and environment overrides,
and whether `portable.flag` or the executable's `data` directory exists.

Resolution follows the V1 priority order. An empty explicit override is an error.
`prepare` creates the selected directory and reports failures at that path;
there is no fallback to another directory. Startup must surface write failures
and exit when Portable Mode storage is unavailable.

`ElevatedIpcDir` always derives from `%LOCALAPPDATA%`. The host adapter owns ACL
and non-reparse-point validation through `HostIntegration::validate_elevated_ipc`.
Resolving a path alone does not validate its filesystem security.

## Structured diagnostics

`DomainError` carries an `ErrorKind` and an optional `DiagnosticContext`.
The latter sanitizes credentials at construction and deserialization, stores
only a byte count for stdin, and limits each UTF-8 output excerpt to 16 KiB.
WSL summaries fall back to stdout when stderr has no nonempty line.

`CommandSpec` keeps execution arguments and stdin private. Its custom `Debug`
uses sanitized arguments, byte counts, and only the diagnostic environment
allowlist. `CommandOutput::Debug` records byte counts rather than raw output.

## JSON storage

`JsonStore` writes `settings.json`, `window-state.json`, `tasks-history.json`, and
`migrations/<tx-id>.json`. Each document has a top-level `schema_version` of `1`.
The files are independent; this is not a transaction across all documents.

Writes create an exclusive temporary sibling, write and `sync_all` its contents,
close the handle, and replace the destination with `std::fs::rename`. Unix also
synchronizes the parent directory. Failed replacements clean up the temporary
file. Guarantees remain subject to the underlying filesystem and storage device.

Missing files return defaults without a warning. Corrupt files are preserved as
`.corrupt.<timestamp>-<pid>-<sequence>` siblings, and `LoadOutcome` returns both
the fallback value and a `PersistenceWarning`. Callers must surface that warning.
Unsupported schema versions return an error and leave the original file intact.
Corrupt migration documents return `None` with a warning; they never fabricate
a recoverable transaction. Transaction IDs must match their filenames.

`AppSettings::new` initializes Default Install Location from the supplied
`.wslconfig` value or `<LOCALAPPDATA>/wsl`. A `None` location means startup
initialization has not run. Task history accepts newest-first records and keeps
the first 50. Task and update timestamps use Unix milliseconds.

## Resource locks

`ResourceLockManager::try_acquire` sorts and deduplicates a complete request
under one mutex. Distro and WSLC resource locks automatically add their parent
shared locks. A conflict returns the occupying task ID and kind without retaining
any part of the request. Each guard owns a separate lease, including when the
same task ID acquires multiple compatible leases.

Guard drop releases its lease during normal completion and panic unwinding.
`subscribe` supplies a bounded, coalescing `LocksChanged` notification channel.
After a notification, consumers read `revision` and `holders` for the latest
state. The channel does not deliver an initial snapshot.

## Ports and shared fakes

All seven ports are `Send + Sync` and synchronous. Application integration runs
blocking calls on dedicated I/O threads. The core never starts a subprocess or
wakes a WSL Distro or WSLC Session.

Enable `test-support` to use the in-memory fakes. Builders configure default
responses, `push_response` queues one-shot results, and `fail_next` injects a
fault. Call spies record attempts through each public port operation. No fake
touches a host service. The WSLC fake filters configured resources by session.

The dependency guard permits transitive `windows-sys` only through the mandatory
`proptest` dev-dependency when workspace feature unification enables its fork backend.
Direct core Win32 dependencies and transitive runtime Win32 dependencies remain
forbidden, as do UI/i18n dependencies and all `tokio`/`gpui-pre` paths.

## References

- [V1 specification](../../docs/spec/v1.md), sections 3–5, 8, and 10.
- [Rust filesystem API and platform contracts](https://github.com/rust-lang/rust/blob/1.100.0/library/std/src/fs.rs).
- [Serde container attributes](https://serde.rs/container-attrs.html).
- [Proptest](https://docs.rs/proptest/1.12.0/proptest/).
