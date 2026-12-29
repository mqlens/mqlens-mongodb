# MongoDB Rust driver 3.11.0, patched for MQLens

This is the published `mongodb` 3.11.0 crate with one change, in
`src/client/auth/scram.rs`. `src-tauri/Cargo.toml` uses it through
`[patch.crates-io]`.

**Why:** driver 3.9.0 removed the empty `saslContinue` that ends a SCRAM login on
servers before 4.4. Some MongoDB-compatible services still need it, and logins to
them failed with "expected SCRAM authentication to have completed"
([#327](https://github.com/mqlens/mqlens-mongodb/issues/327)).

**On a driver upgrade:** the patch applies only to the exact version here. If
`Cargo.lock` moves to another version, Cargo ignores this folder with only a
warning, and the test
`logs_in_to_a_server_that_ends_scram_with_an_empty_exchange` fails. Copy the new
release here, put the change marked "MQLens patch" back, and run that test. Once
a release passes it unpatched, delete this folder and the `[patch.crates-io]`
entry.

`Cargo.lock` and `Cargo.toml.orig` from the published crate are left out, and its
licence (Apache-2.0) is added as `LICENSE`.
