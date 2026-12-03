<p align="center"><img src="docs/logo.png" width="140" alt="K9sCraft logo"></p>

# K9sCraft

**A cross-platform desktop app for watching and managing Kubernetes clusters.**
Inspired by [k9s](https://github.com/derailed/k9s): it keeps k9s' vim-style
keyboard controls, but lives in a real window that remembers things. Your open
tabs, settings and namespaces are still there the next time you start it.

Written in Rust ([egui](https://github.com/emilk/egui) for the window,
[kube-rs](https://github.com/kube-rs/kube) for the cluster). Runs on macOS,
Windows and Linux.

![Pods](docs/screenshots/pods.png)

## Highlights

- **Tabs, one cluster per tab.** Open several clusters side by side, or the
  same cluster twice. Each tab has its own connection, namespace and screens,
  and the open tabs come back when you restart.
- **Every resource type**, built-in or custom (CRDs), with the same columns as
  `kubectl get`, status colours, sorting, search (regex, `!exclude`,
  `-f fuzzy`, `-l app=web` labels), wide columns and bulk select.
- **Safe by default.** Read-only mode is on until you switch it off, and every
  change asks first: delete, kill, scale, restart, drain, cordon, cronjob
  trigger and saving an edited YAML.
- **Readable logs:** JSON and `key=value` lines become Time / Level / Message /
  Fields columns with colour-coded levels and a level filter; click a line to see
  every field (or switch to raw text). Also follow, tail size, timestamps,
  previous container, filter,
  every container of a pod or every pod of a deployment, copy and save.
- **Shell** into a container inside the app, or in your system terminal.
- **Details** (describe with events), **YAML** (with secret decoding) and a YAML editor.
- **Port-forwards** for pods and services, managed in one list.
- **Pulses** dashboard and an **X-Ray** tree from deployments down to containers.
- CPU and memory per pod and node when the cluster runs metrics-server.
- **You choose when it refreshes:** click Refresh, or turn on Auto-refresh and
  set its interval in Settings.
- Works with kubeconfig login helpers and HTTP/SOCKS proxies (`HTTPS_PROXY`).

| | |
| --- | --- |
| ![Tabs](docs/screenshots/tabs.png) | ![Pulses](docs/screenshots/pulses.png) |
| ![Logs](docs/screenshots/logs.png) | ![Command palette](docs/screenshots/palette.png) |

## Keyboard (vim-style, like k9s)

Everything also works with the mouse: toolbar buttons, right-click menus,
double-click to open.

| Key | Does |
| --- | --- |
| `:` or ⌘/Ctrl-P | Command palette: `pods`, `deploy kube-system`, `svc app=web`, `ctx`, `pulses`, `xray deploy` |
| `/` | Search the current view |
| `j` / `k`, `g` / `G` | Move down / up, first / last row |
| `enter` | Open (pod → containers, workload → pods, namespace → its pods) |
| `esc` | Clear the search, or go back |
| `d` / `y` / `e` | Describe / YAML / edit |
| `l` / `p` | Logs / previous logs |
| `s` | Shell (pods) · scale (deployments, statefulsets) |
| `shift-f` | Port-forward |
| `ctrl-d` / `ctrl-k` | Delete / kill (both ask first) |
| `r` | Restart (workloads) · drain (nodes) |
| `space` | Select rows for bulk actions |
| `0`–`9` | Switch to a recent namespace (`0` = all) |
| `-` | Previous command |
| ⌘/Ctrl-T, Ctrl-Tab, ⌘/Ctrl-1…9 | New tab, next tab, jump to a tab |
| `?` | Every shortcut |

## Install

### macOS (.dmg)

```sh
make dmg          # → dist/K9sCraft-<version>.dmg
```

Open the `.dmg` and drag K9sCraft into Applications. On macOS the app menu is in
the menu bar at the top of the screen. The build is signed ad hoc, so the first
time, right-click the app and choose Open.

### From source (any system)

You need Rust 1.80 or newer (<https://rustup.rs>).

```sh
make              # or: cargo build --release
./target/release/k9scraft      # k9scraft.exe on Windows
```

On Linux, install the desktop libraries first, for example on Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libgl1-mesa-dev libxcursor-dev libxrandr-dev libxi-dev libwayland-dev libgtk-3-dev
```

### Downloads

`.github/workflows/package.yml` builds and tests every push on macOS (Apple
Silicon and Intel), Windows and Linux, and keeps the packages as workflow
artifacts. Pushing a version tag publishes them on a GitHub Release:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

You get `K9sCraft-<version>-macos-arm64.dmg`, `…-macos-x86_64.dmg`,
`…-windows-x86_64.zip`, a `.deb` and `…-linux-x86_64.tar.gz`.

### Make targets

| Target | Does |
| --- | --- |
| `make` | Release build |
| `make run` | Build and start |
| `make demo` | Start against the bundled fake cluster (no real cluster needed) |
| `make test` | Run the tests |
| `make app` | macOS: `dist/K9sCraft.app` |
| `make dmg` | macOS: `dist/K9sCraft-<version>.dmg` |
| `make deb` | Linux: a `.deb` package in `dist/` |
| `make tarball` | Linux: `dist/K9sCraft-<version>-linux-<arch>.tar.gz` |
| `make clean` | Remove build output |

## Command-line options

```
--kubeconfig <path>  Use this kubeconfig file instead of ~/.kube/config
--context <name>     Start in this kubeconfig context
--config-dir <path>  Keep K9sCraft's settings here (or set K9SCRAFT_CONFIG_DIR)
-n, --namespace <ns> Start in this namespace ("all" for every namespace)
-c, --command <cmd>  Start screen, e.g. pods, deploy, svc, pulses, "xray deploy"
--readonly           Start in read-only mode
--list-contexts      Print the contexts in your kubeconfig and exit
--check              Connect, list pods and deployments, print them and exit
```

## Where things are kept

- Settings and open tabs: `~/Library/Application Support/K9sCraft` (macOS),
  `~/.config/K9sCraft` (Linux), `%APPDATA%\K9sCraft` (Windows).
- Saved tables, logs and YAML: `Downloads/K9sCraft`.

## Code map

| Path | What it holds |
| --- | --- |
| `src/main.rs` | Command-line options, window, icon |
| `src/tabs.rs` | The tab strip; one cluster connection per tab |
| `src/app.rs` | One tab: cluster bar, sidebar, palette, dialogs, keys |
| `src/ui.rs` | Drawing each screen (tables, logs, YAML, shell, pulses, x-ray, help) |
| `src/views.rs` | The state behind each screen (filtering, sorting, selection) |
| `src/logparse.rs` | Turns log lines (JSON, logfmt, text) into time / level / message / fields |
| `src/backend.rs` | Talking to Kubernetes on a background thread |
| `src/catalog.rs` | Resource types and their aliases |
| `src/macmenu.rs` | The macOS menu bar |
| `src/theme.rs` | Colours and fonts, taken from the logo |
| `src/platform.rs` | Per-system bits: opening a terminal, saving files |
| `packaging/macos/` | App bundle template for `make dmg` |
| `packaging/linux/` | Desktop entry for the `.deb` and tarball |
| `tools/` | Fake API server and demo kubeconfig |
| `examples/make_logo.rs` | Crops the logo and removes its background |

Screenshots without a display (uses the fake cluster):

```sh
python3 tools/mock_apiserver.py &
K9SCRAFT_SNAPSHOT=target/shots KUBECONFIG=tools/demo-kubeconfig.yaml cargo test --release snapshot
```

## Contributing and troubleshooting

See [AGENTS.md](AGENTS.md): how the code fits together, how to add a resource
action or a screen, and fixes for the usual build and connection problems.

## Honorary mention: k9s

K9sCraft exists because of [k9s](https://github.com/derailed/k9s) by Fernand
Galiana and its contributors: the terminal UI that showed how pleasant cluster
work can be. The keyboard controls, the command aliases, pulses and x-ray all
come from its ideas. K9sCraft is a separate project and shares no code with it.
If you live in the terminal, use k9s.

## License

[Apache License 2.0](LICENSE)
