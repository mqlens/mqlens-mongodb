# MQLens 1.5 desktop

The GPUI rebuild of MQLens. It is not released: the shipping app is `src-tauri/`
plus `src/`, and it keeps releasing until 1.5 can do everything it does.

- `core/` is the engine both apps use. It has no UI toolkit in it. Move code there
  from `src-tauri/` as 1.5 needs it, and re-export it so the shipping app is
  unchanged.
- `desktop/` is the 1.5 app. It needs the Rust version in `rust-toolchain.toml`;
  the shipping app and `core/` still build with the older one.

## Rules until 1.5 replaces the shipping app

- **Never write to the user's config folder.** Both apps can be open on it at once.
- **Never change the file formats.** `core/tests/fixtures/config-0.23.1` was written
  by the shipping app and has to keep opening.

## Run it

From this folder, with a throwaway vault (password `fixture-password`):

```powershell
$env:MQLENS_CONFIG_DIR = "../core/tests/fixtures/config-0.23.1"; cargo run
```

Without `MQLENS_CONFIG_DIR` it opens the shipping app's own folder.

```powershell
cargo test
```

Tests that browse a server need `MQLENS_TEST_MONGO_URI`, for example
`mongodb://127.0.0.1:27017`, and pass without doing anything when it is not set.

`cargo run --features driver` with `GPUI_KIT_DRIVER=stdin` takes clicks, typing and
screenshots from a script.
