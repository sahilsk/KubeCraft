# AGENTS.md

A guide for people and coding agents who extend or troubleshoot K9sCraft.
Read this before changing code. `README.md` covers what the app does for users.

## Build, run, test

```sh
make                 # release build → target/release/k9scraft
make run             # build and start
make demo            # start against the fake cluster in tools/ (no real cluster)
make test            # unit tests
make dmg             # macOS installer → dist/K9sCraft-<version>.dmg
make deb tarball     # Linux packages → dist/
target/release/k9scraft --check   # headless: connect, list pods/deployments, exit
```

Pictures of the main screens without a display (egui's off-screen renderer):

```sh
python3 tools/mock_apiserver.py &
K9SCRAFT_SNAPSHOT=target/shots KUBECONFIG=tools/demo-kubeconfig.yaml cargo test --release snapshot
```

Look at `target/shots/*.png` after any UI change. Run the snapshot tests with
the fake server up; without `K9SCRAFT_SNAPSHOT` they skip.

## How it fits together

```
main.rs ──► tabs.rs (Tabs: eframe::App, the tab strip, macOS menu)
              └─► app.rs (App = one tab: panels, keys, dialogs, navigation)
                    ├─► ui.rs     draws each screen; returns Act values
                    ├─► views.rs  state per screen (TableView, LogView, …)
                    └─► backend.rs  worker thread + Tokio runtime per tab
                          ⇅  Cmd (UI → worker) / Ev (worker → UI), model.rs
```

- **One worker per tab.** `App::create` spawns a thread running
  `backend::run`. The UI sends `Cmd`s on a Tokio channel; the worker answers
  with `Ev`s on a std channel and calls `ctx.request_repaint()`. Dropping a tab
  drops its sender, which ends the worker.
- **The UI never blocks.** Every cluster call happens in the worker, in
  `tokio::spawn`, with a timeout (`REQ_TIMEOUT`). Answers carry a `req_id`, so
  stale ones are ignored.
- **Lists use the server's Table API** (`fetch_table`): the same columns as
  `kubectl get` for every resource, CRDs included. Other requests are plain
  JSON (`get_json`, `send_json`, `merge_patch`). Only logs, exec and
  port-forward use the typed `Api<Pod>`.
- **Logs are parsed as they arrive** (`logparse::parse`): JSON, logfmt or text
  become `LogEntry` values kept next to the raw lines in `LogView`; the table
  (`ui::draw_log_table`) only draws visible rows.
- **Resource types** come from discovery (`discover`) and are merged into
  `catalog.rs`, which also resolves aliases (`po`, `dp`, `deploy`, `svc`, …).
- **Drawing is immediate mode.** `ui.rs` functions take `&mut` view state and
  push `Act`s; `App::apply_act` / `do_op` / `do_op_on` carry them out after
  drawing, which keeps the borrow checker happy.
- **Settings** (`settings.rs`) are one JSON file shared by all tabs. `Tabs`
  copies the front tab's settings to the others every frame, and saves open
  tabs in `open_tabs`.

## Common changes

**A new action on a resource.** Add an `Op` variant in `views.rs`, list it with
its key in `ui::ops_for` (this feeds the toolbar, the right-click menu and the
keyboard), handle it in `App::do_op` / `do_op_on`, and if it talks to the
cluster add a `Cmd` in `model.rs` and handle it in `backend.rs`. Anything that
changes the cluster must call `guard_write()` (read-only mode) and open a
confirmation `Dialog` before sending the `Cmd`.

**A new screen.** Add state in `views.rs`, a `View` variant with a `crumb()`,
a draw function in `ui.rs`, a case in `App::draw_main`, a command name in
`App::run_command` and, if it should autocomplete, `catalog::SPECIAL_COMMANDS`.
Periodic loading goes in `App::tick` and must respect `self.s.auto_refresh`
(load once, then only when asked).

**A new setting.** Add the field with a default in `settings.rs` (it's
`#[serde(default)]`, so old files keep working) and a row in
`App::draw_settings`.

**macOS menu items.** `macmenu.rs` builds the menu; ids are plain strings
handled in `Tabs::update` (`tab:*`) and `App::menu_command` (the rest).

## Rules that keep it safe

- Read-only mode is on by default. Never send a changing `Cmd` without
  `guard_write()` and a confirmation dialog.
- Never log or store secret values; the secret decoder only renders on demand.
- Keep the UI thread free of blocking calls; use the worker.
- Pin egui, eframe and egui_extras to the same minor version (0.31 now).
  kube 0.98 goes with k8s-openapi 0.24.

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| Build fails with `unable to run rust-objcopy` | Rust without rustup (e.g. Homebrew) lacks it. `Cargo.toml` sets `strip = false`; keep it. |
| `configured proxy … requires the disabled feature "kube/http-proxy"` | `HTTPS_PROXY` is set. kube's `http-proxy` and `socks5` features are on; keep them. |
| "Couldn't load this context" / login helper not found | The kubeconfig uses an exec helper that isn't on PATH. On macOS `main.rs` reads the login shell's PATH at start; check that the helper runs in a terminal. |
| A tab connects but lists fail with "forbidden" | The account can't list that resource or every namespace. Pick a namespace in the sidebar (you can type one in). |
| CPU/Memory show `n/a` | The cluster has no metrics-server. |
| Symbols show as empty boxes | The glyph isn't in egui's default fonts. `theme::apply` adds the monospace font as a fallback; prefer symbols that font has. |
| Panic: ``muda::Menu` can only be created on the main thread`` | Only create `NativeMenu` from `Tabs::new` on the main thread; tests skip it with `cfg!(test)`. |
| `kubectl` shell button does nothing | "Shell in terminal" needs `kubectl` (path in Settings) and a terminal app; the built-in shell doesn't. |
| macOS says the app can't be opened | The dmg is signed ad hoc. Right-click the app, choose Open, or sign it with a Developer ID. |

`--check` against a context is the fastest way to tell a connection problem
from a UI problem.

## Layout of the repository

```
src/            the app (see the code map in README.md)
assets/         logo and icon; examples/make_logo.rs makes them from logo-source.png
docs/           screenshots and logo used by README.md
packaging/macos Info.plist template for make dmg
tools/          fake Kubernetes API server and demo kubeconfig
.github/        CI (package.yml): test and package on macOS, Windows, Linux; tags publish a Release
```
