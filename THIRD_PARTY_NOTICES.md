# Third-party notices

BlakeVoiceX depends on open-source crates listed in `Cargo.lock`. The most visible runtime
components are:

## Slint

- Project: <https://slint.dev>
- License: Slint Royalty-free Desktop, Web and Mobile License 2.0, GPL-3.0-only, or a commercial
  license (see the crate metadata and `LICENSES/` in the Slint distribution).
- BlakeVoiceX uses Slint under the **royalty-free desktop license with attribution**. The
  application includes Slint's `AboutSlint` widget in its About/Settings screen. If you fork
  BlakeVoiceX and remove that attribution, you must use another Slint license option (for
  example GPLv3 or commercial).

## Other notable components

| Component | Purpose | License |
|---|---|---|
| Tokio | Async runtime | MIT |
| reqwest / rustls | HTTPS client | MIT / Apache-2.0 / ISC |
| tokio-tungstenite | WebSocket client | MIT / Apache-2.0 |
| rusqlite / SQLite | Local cache and outbox | MIT / Public Domain |
| serde / rmp-serde | Serialization and MessagePack | MIT / Apache-2.0 |
| ulid | Sortable message IDs | MIT |
| ed25519-dalek | Device signing keys | BSD-3-Clause |
| Cloudflare `worker` crate | Worker + Durable Object bindings | Apache-2.0 |
| keyring | Windows Credential Manager access | MIT / Apache-2.0 |
| windows / tray-icon | Win32 integration | MIT / Apache-2.0 |

This file is informational; the authoritative license texts ship with each crate and are
audited in CI with `cargo deny check`.
