# meshcore-bridge (Rust)

A Rust port of `meshcore_bridge.py` — the local HTTP bridge that lets
Response_Creator.html send and receive RI strips over a MeshCore radio. This
version is a native binary: no Python, pip, or `meshcore`/`flask` install
required. It exposes the exact same HTTP API on the same default port
(5199), so it's a drop-in replacement for the Python bridge.

## Status: unverified — please read before relying on this

This project was generated without a Rust toolchain available in the
environment that wrote it (no `cargo`/`rustc` to compile or run it against
real hardware). Every API call into the third-party [`meshcore-rs`
crate](https://crates.io/crates/meshcore-rs) (an unofficial, single-maintainer,
0.1.x port of the `meshcore` Python library this bridge already depends on)
was checked against that crate's actual public source on GitHub — struct
fields, method signatures, and event types were read directly, not guessed.
Even so, **the first `cargo build` you run is likely to surface small
mismatches** (the crate is pre-1.0 and can change between patch releases).
Please build locally first and report any compile errors before pushing a
release tag.

```sh
cargo build
cargo test        # exercises the CORS origin-matching logic
```

## Building for Windows / Mac / Debian via GitHub

1. Push this directory to a GitHub repository.
2. Push a tag like `v0.1.0` (`git tag v0.1.0 && git push origin v0.1.0`), or
   run the workflow manually from the Actions tab (workflow_dispatch). A manual
   run attaches the binaries to the run as downloadable artifacts instead of
   publishing a release.
3. `.github/workflows/release.yml` builds five binaries (Linux x86_64, Windows
   x86_64, Windows 7 32-bit, macOS x86_64, macOS arm64) and, on a tag push,
   attaches them to a GitHub Release.

The Windows x86_64 build needs Windows 10 or later (a requirement of Rust's
standard library). For Windows 7, use `meshcore-bridge-i686-win7-windows-gnu.exe`,
which is built with nightly Rust for the Tier-3 `i686-win7-windows-gnu` target
and runs on both 32-bit and 64-bit Windows 7.

The Linux build targets `x86_64-unknown-linux-gnu` on `ubuntu-latest`. If you
need it to run on an older Debian release than the runner's glibc supports,
switch the target to `x86_64-unknown-linux-musl` for a statically-linked
binary — but verify first that `meshcore-rs`'s serial dependency builds
cleanly against musl in your environment, since that wasn't tested here.

## Running

```sh
./meshcore-bridge --port 5199 --device /dev/ttyACM0   # Linux
./meshcore-bridge --port 5199 --device COM3           # Windows
./meshcore-bridge --port 5199 --device /dev/cu.usbmodemXXXX  # macOS
```

Device selection, in order: `--device` if given; otherwise the last device
that connected successfully (saved as `meshcore-bridge.json` next to the
executable, updated after every successful connect); otherwise the first
detected serial port. The HTTP server starts and stays up even if the radio
fails to connect. Switch ports at runtime with `POST /api/connect`.

The bridge does not open a browser; open Response_Creator.html yourself.
(`--no-browser` is still accepted but has no effect.) `--logging verbose` mirrors the
Python script's verbose flag.

## HTTP API

`/api/ports`, `/api/connect` and the `device` status field are additions;
the rest is unchanged from meshcore_bridge.py.

| Endpoint | Method | Notes |
|---|---|---|
| `/api/status` | GET | `{connected, error, contactCount, queuedMessages, device}`; `device` is the current or last-tried port (`""` if none) |
| `/api/nodes` | GET | `{<key>: {name, pubkey, type}}` — same shape `fetchMeshcoreNodes()` in Response_Creator.html expects |
| `/api/send` | POST | `{message, destination}` → `{ok, message, length}` or `{ok:false, error}` |
| `/api/receive` | GET | Drains and returns queued `{from, text, timestamp}` messages |
| `/api/refresh` | POST | Re-fetches contacts from the radio |
| `/api/ports` | GET | `{ok:true, ports:[...]}`. Linux lists `/dev/ttyACM*` and `/dev/ttyUSB*`; Windows/macOS use serialport enumeration |
| `/api/connect` | POST | `{device}` → drops the current connection and connects to `device`; returns the `/api/status` JSON, or 503 `{ok:false, error}` |

CORS is restricted the same way as the just-patched Python bridge: the
`Access-Control-Allow-Origin` header is only reflected for `null` (a page
opened via `file://`) or `http(s)://localhost[:port]` /
`http(s)://127.0.0.1[:port]` — see `src/cors.rs`.

## Known differences from meshcore_bridge.py

- **Channel resolution.** `meshcore-rs` has no "list all channels" call, only
  `get_channel(idx)` one at a time. Sending to `#<name>` scans channel
  indices `0..max_channels` (from the device's reported `max_channels`,
  default 8) looking for a name match, instead of the Python version's
  single `get_channels()` call. `#<number>` and `public` are unaffected.
- **Contact-by-index ordering.** The Python bridge fell back to a plain
  dict's insertion order for numeric destinations. This port sorts contacts
  alphabetically by name first, so numeric indices are stable but may not
  match the Python version's ordering.
- **BLE/TCP not wired up.** `meshcore-rs` supports Bluetooth and TCP
  transports, but only serial is used here, matching how your Python bridge
  is actually invoked (`MeshCore.create_serial`).
- Logging is plain `[HH:MM:SS] message` to stdout, same as the Python
  version's `log()`/`vlog()`.
