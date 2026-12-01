# qr-relay · Cross-screen QR relay

English | [简体中文](README.md)

Move a QR code that only the local camera can read off one device's screen and onto another screen — a computer, or another phone.

Take a screenshot on your phone and the other screen immediately shows that QR code full-screen; scan it with that same phone and you're done. The image never touches disk.

![The Display receives a QR code sent from a phone](assets/display-showing.png)

## The gap we're bridging

On HarmonyOS 6.0+, an Android app running inside Zhuoyitong (Huawei's Android compatibility layer on HarmonyOS) can't launch the authorization flow of native HarmonyOS WeChat, so it falls back to QR-code login. WeChat validates login QR codes against the server-side origin: it only accepts a camera scan, and it has closed off the photo library and long-press image recognition entirely. On a single phone, WeChat can't scan a code on its own screen, so a second screen is mandatory.

This gap won't disappear any time soon: Tencent won't open a separate authorization channel for the HarmonyOS compatibility layer, HarmonyOS won't change WeChat's authorization model for Android apps, and Zhuoyitong, being a container, can only get the app running — it can't make the two sides' identities recognize each other.

Here is the path a user has to walk today:

```
Open the Official Account Assistant → tap WeChat login → QR code pops up → screenshot → open WeChat/File Transfer
→ send → open WeChat on the computer → find the image → open/full-screen → scan the computer screen with the phone → confirm → switch back to the Official Account Assistant
```

7–10 steps, across 2–3 devices, and the QR code is only good for about half a minute — dawdle and you start over. This isn't an occasional annoyance; it's a fixed routine replayed on every single login.

The workarounds don't hold up either: username/password login covers only a handful of apps, a second phone is extra cost, and modifying WeChat violates the terms and breaks with every release. They all share the same hole — there is no pipeline that says "after the screenshot, the QR code automatically appears on another screen."

This product compresses that into one step: **screenshot → the Display goes full-screen automatically → scan**. And the Display isn't limited to a computer: an old phone plugged in and kept awake on the desk is a QR secondary screen.

## What it does

| Scenario | Behavior |
|:--|:--|
| Phone → computer | Screenshot on the phone; a topmost floating window slides out on the right side of the computer screen and shows the QR code full-screen, then collapses automatically when the countdown ends |
| Phone → phone | The other phone switches to "Display mode" and receives and shows it full-screen the same way |
| Auto-discovery | Displays on the same Wi-Fi are found and connected automatically — zero interaction in daily use |
| Fallback | If discovery fails, a pairing QR code is shown for the phone to scan; if that fails too, enter the IP + 6-digit pairing code by hand |
| Burn-after-display | The image lives only in the Display's memory until the countdown ends, and is never written to disk |
| Multiple displays | Open `http://<display>:47654` in a browser and you have a Display — no client to install |

Two roles:

| Role | Responsibility | Runtime form | Network position |
|:--|:--|:--|:--|
| Source | Screenshot, push, optional on-device cropping | Phone app (send mode), HarmonyOS first | TLS client |
| Display | Detect, crop, integer scaling, full-screen display, countdown, burn-after-display | Desktop client; phone app (display mode) | TLS server |

Platform status:

- **macOS desktop**: works end to end. The Tauri shell lives in the menu bar (`LSUIElement`, no Dock icon), closing the window doesn't quit it, it packages to .app / dmg, and the menu bar menu has a launch-at-login toggle.
- **HarmonyOS 6 app**: the protocol implemented in ArkTS, send/display dual mode, compiled, installed and integration-tested on a real KLE-AL00U (API 26).
- **Windows**: reuses the same Rust desktop shell, not separately validated.
- **Android sender**: M3, MediaProjection screenshots + the same protocol.

## How it works

### Runtime model: a long-running service behind a thin UI on both ends

The Display is the only server; one process runs three things:

- TCP `47653`: the TLS entry point, sending and receiving custom frames.
- HTTP `47654`: the display page, `/state`, `/frame`, `/pair.png`, `/overlay`, plus the `/api/mode`, `/api/code`, `/api/revoke`, `/api/hide` management endpoints.
- UDP `47655`: LAN discovery.

The UI holds no state. The desktop main window is just a WebView loading `http://127.0.0.1:47654`; the real state lives in the daemon's memory (current frame, connection count, device table, pairing code). Closing the window therefore doesn't affect receiving, and opening the same address in a browser also gives you a working Display.

```
crates/qrrelay-core      protocol frames, Ed25519 identity and signatures, token/ticket storage, TLS (self-signed + fingerprint pinning),
                         QR detection and cropping, UDP/mDNS discovery
crates/qrrelayd          Display service: persistent TLS connections, pairing/auth/token rotation, local HTTP mini-frontend, discovery upkeep
crates/qrrelayd/ui       display page and floating window (plain HTML/CSS/JS, no build step)
crates/qrrelay-sim       reference implementation of the phone-side protocol (CLI); the HarmonyOS ArkTS side is aligned to it
crates/qrrelay-desktop   Tauri desktop shell: embeds qrrelayd, the window loads the local display page
harmony/                 HarmonyOS project (ArkTS, send/display dual mode)
```

### Connections and frames

TCP + TLS 1.3, not WebSocket. One frame format throughout: `u32 big-endian length` (including the type byte) + `1-byte type` + payload, where type `1` is a JSON control frame and `2` is a binary image, with a 4MB per-frame cap.

Control messages are told apart by a tag: `pair` / `auth_req` / `auth` / `frame_meta` / `ping`, and the replies are `pair_ok` / `challenge` / `auth_ok` / `err` / `frame_ack` / `pong`. One connection carries both control and picture, which removes the state-synchronization problem of two separate channels.

### Discovery: UDP broadcast first, mDNS second

The Display opens both channels at once:

- UDP: on a plain-text `QRRELAY/1 DISCOVER` it unicasts back `QRRELAY/1 OFFER {json}`, carrying `v`, `id`, `name`, `port`, `fp` (certificate fingerprint), `pairing` (auto/code), `host`, `cert` (PEM).
- mDNS: registers `_qrrelay._tcp`, with the same `id/name/port/fp/pairing` in the TXT records.

The Rust side deduplicates and merges the two result sets by `id`. The phone side currently implements only UDP broadcast, with no mDNS browsing — that's the state of the code, not the design intent.

### Pairing: three paths, one `pair` message

The first message after the Source connects to `47653` must be `pair` or `auth_req`; anything else gets `bad_state`. `pair` carries `v`, `device_id`, `name`, `pubkey` (Ed25519), `platform`, and one of two credentials, `code` or `nonce`.

| Path | Condition | Credential |
|:--|:--|:--|
| Automatic `auto` | The Display is in auto mode and no nonce is attached | None; trusted on first connect |
| Pairing code `code` | The Display is in code mode | 6 digits, valid for 300 seconds |
| QR ticket | The request carries a `nonce` | One-time ticket, valid for 600 seconds |

QR code contents:

```
qrrelay://pair?v=1&h=<ip>&p=47653&f=<cert SHA-256>&n=<ticket>&m=auto|code&c=<base64url(PEM)>
```

`n` is the ticket, `c` is the certificate itself, `f` is the fingerprint. The QR code is generated at 840px on its shorter edge; the Display rebuilds the pairing UI every 20 seconds (refills the ticket, refills the pairing code, redraws the QR code), and the ticket itself isn't swapped before it expires.

![The Display showing the pairing QR code and the 6-digit pairing code](assets/display-pairing.png)

Once pairing succeeds, the Display writes the device into its device table and replies `pair_ok`: `display_id`, `name`, `pubkey`, `refresh_token`, `refresh_expires_at`, `pairing_mode`. Pairing again with the same `device_id` overwrites the old record instead of piling up devices.

There are three gates on the failure side: a protocol version mismatch returns `version`; more than 5 pairing requests per minute from the same IP returns `rate_limited`; a wrong credential returns `pair_denied`. Pairing codes are compared in constant time.

### Mutual authentication

Two layers, each with one job:

- **Transport layer**: the Source trusts only the certificate whose fingerprint equals `f` (comparing the SHA-256 of the certificate DER), so a man-in-the-middle that swaps the certificate fails the handshake outright.
- **Application layer**: the Display issues `challenge { nonce }`, the Source signs `qrrelay-auth-v1|<nonce>|<device_id>` with its Ed25519 private key, and the Display verifies the signature with the public key stored at pairing time.

The Display doesn't ask for a client certificate (`with_no_client_auth`); device identity rests entirely on the challenge signature. Signed messages carry a fixed prefix so a signature can't be lifted into some other protocol.

### Where the certificate comes from

On first start the Display generates a self-signed certificate with `rcgen`; the CN is `QR Relay Display`, and the SAN holds `qrrelay.local` plus every non-loopback IPv4 address on the machine. The IP must be in the SAN — HarmonyOS `TLSSocket` validates the hostname against the connection address, so connecting by IP fails the handshake when only a DNS name is present. When a new local IP appears, the certificate is re-signed (keeping the old IPs) and the fingerprint changes with it.

There is no CA. The trust anchor is face-to-face delivery: the certificate PEM goes to the Source in the UDP OFFER and the pairing QR code, and the Source installs it as a root certificate in `secureOptions.ca`; the Rust side pins by the fingerprint from the QR code. Equivalent to SSH's known_hosts, except the fingerprint is exchanged in person rather than blindly trusted on first connect.

### Credentials and reconnection

Three token layers:

| Layer | Validity | Storage and rotation |
|:--|:--|:--|
| Refresh token | 30 days | Stores only the SHA-256 hash; single use, rotated on use; up to 3 coexist per device |
| Session ticket | 15 minutes | Hash only, in memory, deleted after one use |
| Signature challenge | Single use | 16-byte random nonce, discarded once signed |

All Display state is in `display.json` (permissions 0600, written to a temp file and then renamed): display identity, TLS certificate and private key, paired devices, tickets, refresh token hashes, pairing mode and pairing code. The phone side stores it in the `qrrelay` Preferences: its own Ed25519 identity, plus the list of paired displays (host, port, fingerprint, certificate PEM, refresh token, ticket, lastUsed), sorted by `lastUsed` in reverse order, so sending defaults to the most recently used one.

On reconnect it tries three credentials in order and establishes a session on the first that passes: session ticket → refresh token (validate the hash, then rotate immediately, invalidating the old token) → signature challenge. If all three fail and the device isn't in the table, it returns `unknown_device` and the phone prompts for re-pairing. In other words, **pairing happens exactly once**; the user never has to step in again.

### The relay pipeline

1. **Get the full-screen image.** The phone has two entry points: the system share sheet shares a screenshot to QR Relay (receiving `ohos.want.action.sendData`), or the app picks an image from the photo library ("Send the most recent one" takes the latest 8 and probes each in turn).
2. **Probe.** The Source first sends a `frame_meta` frame (with `probe: true`) followed by the binary image. The Display only decodes it and replies in `frame_ack.text`; it doesn't put anything on screen or take over the view. Only the first image that yields a QR code proceeds — an ordinary screenshot never reaches the big screen.
3. **Push.** The real frame is likewise `frame_meta` + binary: `frame_id`, `expires_at`, `sender_name`, `mime`, `cropped`, `sent_at_ms`. The phone always sends `cropped: false`, handing the whole screen to the Display.
4. **Detect and crop** (the Display's `decode_and_crop`): convert to grayscale → `rqrr` finds all finder patterns → take the one with the largest area → decode the text → crop to the outer frame and leave a 14% quiet zone around it (minimum 8px) → integer-factor nearest-neighbor upscale to a target shorter edge of 760px, capped at 4×. Integer factors keep module boundaries pixel-aligned; interpolation smears the QR code.
5. **Already-cropped frames** take a different branch: only `ensure_png` normalization, no re-detection.
6. **Put it on screen.** The result goes into the in-memory `FrameView` (PNG bytes, width/height, expiry time, source, decode duration), `frame_id` increments, the state becomes `showing`, and `FrameShown` is broadcast to the desktop shell.
7. **Full-screen display and countdown.** `/frame` returns the image with `Cache-Control: no-store`; the display page polls `/state` every 120ms and draws the countdown and progress bar from `expires_at - now`. The phone grants a 15-second validity by default.
8. **Burn-after-display.** The daemon runs `expire_frame` every second: on expiry it clears the frame, returns the state to `connected`/`idle`, and broadcasts `FrameCleared`, whereupon the desktop shell collapses the floating window. The image exists only in memory.

Failure branches: no QR code in the image returns `no_qr`, a corrupt image returns `bad_image`, anything over 4MB returns `too_large`, and an `expires_at` already in the past returns `expired`. On `err` the Source only updates local state; it shows no dialog.

### Presentation

**The Source stays minimal.** One screen holds everything: connection status (device name + green dot), the auto-relay toggle, the list of paired displays, and a thumbnail and time of the last send. There is no "Send" button — a screenshot or picking an image is the trigger. You shouldn't normally need to open this page.

**Phone Display is full-screen.** One page in the app: starting display mode brings up the TLS server, sends the UDP broadcast, and shows the 6-digit pairing code; when a frame arrives, an `Image` fills the remaining area with `Contain`, and on standby it shows the device name and "Waiting for QR code".

**Desktop is menu bar + floating window.** The main window is 620×600 and serves only first-time pairing, settings and manual inspection; closing it is `prevent_close` + `hide` and the process stays alive. The menu bar menu has three items: Open QR Relay, Launch at login (checkable), Quit; a left click also opens the main window. When a frame arrives the main window collapses automatically and a 460×560 borderless, transparent, always-on-top window appears on the right side of the screen (`skip_taskbar`, doesn't steal focus), holding only the QR code, the source and the countdown; it collapses on expiry or when × is clicked. Launch at login writes a user-level LaunchAgent at `~/Library/LaunchAgents/com.qrrelay.display.plist`.

### Self-healing

| Situation | Behavior |
|:--|:--|
| Frame expired | `expire_frame` checks every second, clears memory and collapses the floating window; expired content is never shown |
| Source disconnects | `ConnGuard` decrements `conns` when the connection ends; once it reaches zero the state returns to `idle` |
| Display restarts | The device table and tokens live in `display.json`, so old devices are still recognized after a restart |
| Token expired / revoked | Returns `unknown_device`; the phone prompts for re-pairing |
| Frame arrives after expiry | The Display returns `expired` and doesn't put it on screen |

### HarmonyOS's limits

The conclusion up front: **there is no reliable 24/7 background survival.** HarmonyOS is strict about background execution, and long-running tasks are granted only to "continuous tasks the user can perceive."

The mechanisms available, ranked by reliability: long-running task (multi-device collaboration / data transfer, with a persistent notification; deleting the notification stops it), Live View (status display only, doesn't keep anything alive by itself), appRecovery (restores the page after a kill; doesn't prevent the kill), startup-management allowlist (the user enables it by hand), and the Share Kit entry point (share after a screenshot; one extra step, but no background dependency).

Three things it definitively can't do: **no silent screenshots, no screen reading** (third-party apps don't have that permission, so "screenshot and it auto-pushes" has to go through a system screenshot + share, or back into the app to pick an image); **no long-term background residency without a notification**; **no forced autostart**.

The product response: put the primary Display on the desktop (no background limits there, and menu bar residency + launch at login are what make "zero involvement" real); a phone Display runs full-screen in the foreground with the screen kept on; a phone Source promises only to be "usable within 1 step when you need it", never to stay alive in the background forever.

None of these survival mechanisms are wired up yet: the ArkTS side has no long-running task, no appRecovery, no `setKeepScreenOn`, and display mode is just a page in the app rather than a system-level full-screen window.

## Known issues

These are the gaps that remain after checking the code; they're written here rather than hidden:

- **The scan path never consumes the ticket.** The phone's `parsePairUri` only takes `h/p/f/m/c` and passes `null` for `nonce` when sending `pair`, so ticket validation never actually happens. Security still rests on the TLS fingerprint plus Ed25519 signatures, but the "one-time ticket" design is empty on the scan path.
- **The `no_qr` branch writes to disk.** When the Display can't decode a QR code it writes the raw frame into the data directory (`debug-frame-<ms>.bin`) for troubleshooting, which conflicts with the "nothing touches disk" goal; a release build should turn this off.
- **`auto` mode means trust on first connect.** Anyone on the same LAN can pair successfully and then push frames. This is a deliberate tradeoff for home/personal networks; on a public network you should switch to `code` mode.
- **The certificate is re-signed when the IP changes.** A new local IP means a new certificate and a new fingerprint, while paired devices still hold the old certificate, so the handshake very likely fails; whether it actually breaks hasn't been tested.
- **Reconnect backoff and network-change rescan are not implemented.** The docs describe a 1s→2s→4s→8s backoff capped at 30s, but no such logic exists in either the Rust or the ArkTS code.
- **The HarmonyOS private key is plaintext**, stored in a JSON file in Preferences, not in HUKS.
- **The phone Display is missing two things**: no burn-after-display timer (a received frame stays on screen until the next one), and no system-level full-screen/keep-awake. The desktop's burn-after-display is complete.
- **HarmonyOS `TLSSocketServer` real-device parameters** (whether the server supports disabling mTLS, certificate chain length) haven't been verified on a real device.

## Running it

```bash
# 1. Display (local long-running service + display page)
cargo run -p qrrelayd -- --name "Desk Mac"

# 2. Discovery (simulating the phone's discovery logic)
cargo run -p qrrelay-sim -- discover

# 3. Pairing (auto-discovery; or --code for a pairing code; or --uri for a scanned link)
cargo run -p qrrelay-sim -- pair --discover

# 4. Send a phone screenshot (a full-screen uncropped image; the Display finds the code, crops and upscales it)
cargo run -p qrrelay-sim -- send --file /tmp/shot.png

# 5. Watch a screenshot directory and send new images automatically (simulating the phone's "screenshot → auto-relay")
cargo run -p qrrelay-sim -- watch --dir ~/Desktop/shots --ttl 120
```

Display page: <http://127.0.0.1:47654>, data directory defaults to `~/.qrrelay`.

Bundle the desktop app into a double-clickable .app (ad-hoc signed, menu bar app, optional dmg):

```bash
./scripts/bundle_macos.sh --dmg
open "dist/QR Relay.app"
```

On first launch macOS asks "Allow QR Relay to find devices on your local network" — click Allow (otherwise only manual IP works); during development the app is unsigned, so a firewall prompt may appear as well. If the menu bar icon gets tucked into the arrow by something like Hidden Bar, click the arrow to expand it.

HarmonyOS build, protocol alignment, icon generation and distribution constraints are covered in [harmony/README.md](harmony/README.md). The repository ships **no HarmonyOS installer**: a hap cannot be copied onto a phone, it has to match a signature and a device allowlist, so you either build it yourself or go through invite testing.

## Next steps

1. macOS release packaging: signing, notarization, launch at login.
2. HarmonyOS: fill in screenshot listening / share entry point / background survival (long-running task, Live View), and move the private key to HUKS.
3. Android sender (MediaProjection screenshots + the same protocol), Windows desktop build validation.
4. Turn off debug disk writes, implement ticket consumption on the scan path, add reconnect backoff.
5. Real-device metrics: auto-discovery success rate, pairing latency, screenshot-to-display latency, scan recognition rate, reconnection after a drop.

## License

[AGPL-3.0](LICENSE) (GNU Affero General Public License v3.0).

It was chosen because this project may end up being run as a hosted service: AGPL section 13 requires that people who use the program over a network be able to get its source code. Personal use, self-hosting on an internal network, and distributing it as-is carry no additional restrictions.
