# Hearth Mobile Remote Control — Architecture, Threat Model & Protocol Spec

> **Status:** Design frozen, ready for implementation right after quota reset.  
> **Goal:** A 1:1 private, zero-third-party-tool mobile companion for Hearth that works identically from **5G**, **same Wi-Fi**, or **any remote Wi-Fi**, controlling both **Google (Antigravity)** and **Anthropic (Claude)** with zero plaintext exposure outside your PC and phone.

---

## 1. Core Security Principles ("Zero-Trust 1:1")

No system is magically "unhackable", so Hearth enforces **defense-in-depth** where compromising any single layer (network, ISP, Wi-Fi router, or even our own blind relay server) yields **zero plaintext and zero command execution**:

1. **Real Hybrid Post-Quantum + Classical E2EE (`HEARTH-HYBRID-PQC-v1`):**
   - Replace the current placeholder stub in `crates/hearth-core/src/engine.rs` (`deterministic_b64`) with real audited Rust crates:
     - **Key Exchange:** `x25519-dalek` (X25519) **+** `ml-kem` (FIPS 203 ML-KEM-768) combined via `hkdf` + `sha2` (or `blake3`). Even if one primitive breaks in the future, the other protects confidentiality.
     - **Mutual Device Authentication:** `ed25519-dalek` long-term identity keys pinned during **one-time in-person QR pairing** (zero passwords, zero magic links, zero SMS/email codes).
     - **Transport Frame AEAD:** `chacha20poly1305` (XChaCha20-Poly1305 / ChaCha20-Poly1305) with strict monotonic `seq: u64` counters per direction (kills replay, reordering, and tampering) and ephemeral session rekeying on every reconnect + every 30 min / 10,000 frames.
     - **Entropy:** OS CSPRNG only (`getrandom`).
2. **Hardware-Backed Key Storage (Zero Plaintext Secrets on Disk):**
   - **PC (`hearth-remote`):** Host private identity keys sealed with **Windows DPAPI** (`CryptProtectData`, user-scoped) in `~/.hearth/remote-host.dpapi` — **never** stored in `hearth.db`. SQLite `remote_devices` stores **only public keys**, fingerprints, device names, `last_seen`, and `revoked` flags.
   - **Phone:** Private identity key generated on-device in **WebCrypto non-extractable key storage / IndexedDB** (PWA) or **Android Keystore / iOS Secure Enclave** (native wrapper), optionally gated behind biometric unlock (FaceID / Fingerprint via WebAuthn / OS biometric prompt).
3. **Fail-Closed & Least-Privilege Command Surface:**
   - **No arbitrary shell execution endpoint.** The phone can ONLY invoke typed Hearth domain actions: read session snapshots/history pages, send prompt / enqueue message to a known repo/session, answer pending `ask_question` prompts, approve/deny pending permissions, trigger cross-provider Handoff, Pin/Archive/Save Notes, view resized image thumbnails/previews, and manage Claims/Build Lock.
   - **Strict allow-list validation:** Every `repo`, `session_id`, and `file_path` is validated against `HearthPaths` / `hearth.db` — arbitrary path traversal or arbitrary binary execution is impossible by design.
   - **One-click Instant Kill Switch:** Desktop Settings -> **Revoke Device** (or **Pause Remote**) immediately invalidates the device's public key in `hearth.db` and drops any open socket within <50 ms.
   - **Audit Log:** Every remote action (device ID, timestamp, action type, repo/session) is logged locally in `hearth.db` (`remote_audit_log`) and shown in Hearth Desktop.

---

## 2. Reaching Your PC From Anywhere (5G, Same Wi-Fi, Other Wi-Fi) — Zero External Tools

Because your home PC sits behind home NAT and your phone on 5G sits behind carrier CGNAT, **pure direct connections work on the same Wi-Fi, while crossing arbitrary 5G/Wi-Fi networks requires either a blind rendezvous relay OR router port-forwarding**.

Hearth solves this with **one unified E2EE protocol over a pluggable 3-tier transport** (all built and owned 100% by us — no Tailscale, no ngrok, no Cloudflare account, no third-party VPN app):

```
┌───────────────────────────┐                            ┌─────────────────────────────┐
│  Your Phone (5G / Wi-Fi)  │                            │   Your PC (Hearth Desktop)  │
│  Hearth Mobile PWA / App  │                            │  hearth-remote + hearth.db  │
│                           │                            │                             │
│  [1] Same Wi-Fi?          │ ──── Direct LAN (WSS) ───► │  LAN listener (auto-probe)  │
│      (fast path, <5 ms)   │                            │                             │
│                           │                            │                             │
│  [2] 5G / Other Wi-Fi?    │ ──► Self-Hosted Blind  ◄── │  Outbound TLS WS            │
│      (works EVERYWHERE)   │     Relay (hearth-relay)   │  (zero open home ports!)    │
│                           │     [~250 LOC Rust binary] │                             │
│  [3] Optional Zero-VPS    │ ──► Direct WAN / IPv6  ──► │  Silent-drop WAN port       │
│      (if router forwarded)│     (unauth = 0 response)  │  (zero HTTP banner)         │
└───────────────────────────┘                            └─────────────────────────────┘
        ▲                                                               ▲
        └──────────── ALL 3 PATHS USE IDENTICAL END-TO-END ─────────────┘
                      HEARTH-HYBRID-PQC-v1 ENCRYPTION
```

### Why `hearth-relay` (Path 2) Is the Recommended Default for 5G / Any Wi-Fi
- **100% ours, ~250 lines of Rust (`crates/hearth-relay`):** Runs on any tiny €3–4/mo VPS (or free Oracle/Fly instance) you control — **zero external SaaS**, **zero open ports on your home router**.
- **Mathematically blind:** Your PC connects outbound to `wss://your-relay/v1/box/<opaque_mailbox_id>` and your phone connects outbound to the same opaque 256-bit random mailbox ID (rotated periodically, derived from a shared pairing secret via HKDF). The relay only forwards opaque encrypted frames between the 2 sockets in memory — **zero disk storage, zero logs of payloads, zero access to keys**.
- **Anti-abuse hardening on the relay:**
  - Maximum 2 sockets per mailbox (1 host + 1 phone per device mailbox).
  - Frame size cap (e.g., 2 MB max per frame; images streamed in chunks).
  - Token-bucket rate limit per IP + mandatory proof-of-possession HMAC token on WebSocket upgrade so random internet scanners cannot even hold a socket open.
- **Automatic Seamless Failover:** The mobile client races **LAN Direct** (300 ms timeout) and **Blind Relay** (or **Direct WAN**), transparently picking the fastest reachable path whenever you walk off Wi-Fi onto 5G.

---

## 3. One-Time QR Pairing Flow (Zero Passwords)

1. In **Hearth Desktop -> Settings -> Mobile Remote**, click **`Pair Phone`**.
2. Desktop generates an ephemeral 256-bit pairing secret `P` (expires in **120 seconds**, single-use) and displays a **QR code** encoding:
   - `host_device_id`
   - `host_ed25519_pk`, `host_x25519_pk`, `host_mlkem768_ek` (or short SHA-256 fingerprint + full keys fetched over pairing channel verified against the QR hash!)
   - `relay_url` (and optional `lan_hint`)
   - `ephemeral_pairing_secret` `P` + `expires_at`
   - *(Note: putting the SHA-256 hash of `mlkem768_ek` in the QR keeps the QR compact & instantly scannable even though ML-KEM-768 keys are 1,184 bytes!)*
3. Phone scans QR, generates its own Ed25519 + X25519 keypair in secure storage, computes the handshake proof using `P`, and sends `PairRequest` (authenticated by `P` and encrypted to Host's keys).
4. Desktop displays a **6-digit Short Authentication String (SAS)** derived from the full handshake transcript (`HKDF(transcript_hash, "hearth-sas")`) on BOTH PC and phone. You tap **`Confirm Match`** on Desktop.
5. Desktop inserts the phone's public key + device label into `hearth.db` (`remote_devices`), immediately wipes `P`, and marks pairing complete.
6. All future connections require **zero QR scans** — just mutual cryptographic handshake + phone biometric unlock.

---

## 4. Wire Protocol & Typed RPC Surface

Every message after the handshake is an `EncryptedEnvelope { seq: u64, ciphertext: Vec<u8> }` containing canonical JSON (or postcard/CBOR) of typed `RemoteRequest` / `RemoteEvent`:

| Direction | Message | Purpose |
|---|---|---|
| Phone -> PC | `GetSnapshot` | Fast summary from `hearth.db` (sessions, repos, lifecycle badges, 5h/7d quotas for Google & Claude, claims, lock, queue). |
| Phone -> PC | `GetHistoryPage { session_id, before_offset, limit, include_tools }` | Bounded chunked history read via `history.rs` (zero full-transcript dumps). |
| Phone -> PC | `GetImageThumb { path, max_dim }` | Strictly validates `path` is a known gallery/session artifact, returns WebP/PNG thumbnail bytes. |
| Phone -> PC | `SendPrompt { provider, session_id?, repo, prompt, attachments?, queue_if_busy }` | Dispatches or queues a turn on `agy` or `claude` (uses Desktop's `runner.rs` + persists queue in `hearth.db`). |
| Phone -> PC | `AnswerQuestions { session_id, answers, note? }` | Submits structured `ask_question` / `AskUserQuestion` selections back to the waiting session. |
| Phone -> PC | `PermissionReply { session_id, approved: bool }` | Approves or denies a waiting permission prompt. |
| Phone -> PC | `Handoff { source_session_id, instruction }` | Executes cross-provider handoff (Google <-> Anthropic) carrying full Session ID, notes & image refs. |
| Phone -> PC | `UpdateSessionPrefs { session_id, pinned?, archived?, notes? }` | Syncs Pin / Archive / Session Notes straight into `hearth.db`. |
| Phone -> PC | `QueueAction { id, action: Edit \| SendNow \| Remove }` | Full cross-provider message queue control from phone. |
| PC -> Phone | `SnapshotDelta` / `RunStreamEvent` | Real-time streaming deltas, tool status, live ember progress, and completion alerts. |
| PC -> Phone | `AttentionAlert { session_id, kind: Question \| Permission \| Error \| Finished }` | Triggers mobile badge/vibration/notification when an agent needs your input. |

---

## 5. Threat Model Summary

| Threat | Mitigation |
|---|---|
| **Public Wi-Fi / 5G MITM / Rogue Router** | End-to-end `HEARTH-HYBRID-PQC-v1` + TLS 1.3; host key pinned by QR hash + SAS confirmation. |
| **Compromised Blind Relay Server** | Relay sees only opaque mailbox IDs and ChaCha20-Poly1305 ciphertexts; cannot decrypt, forge, or replay (`seq` + AEAD). |
| **Stolen / Lost Phone** | Phone unlock + biometric gate + 1-click **Revoke Device** in Hearth Desktop immediately rejects that device's Ed25519 public key. |
| **Internet Port Scanners / Brute Force** | Zero open home ports with `hearth-relay`; relay requires HMAC mailbox token; unknown devices get silently dropped + IP rate-limited. |
| **Harvest-Now, Decrypt-Later (Quantum)** | Hybrid ML-KEM-768 + X25519 key exchange on every session; ephemeral forward secrecy. |
| **Prompt / Path Injection via Mobile API** | Typed RPC allow-list only; no shell exec endpoint; artifact reads restricted to indexed `artifacts`/`sessions` paths; parameterized SQLite only. |

---

## 6. Mobile UI (Calm Obsidian — Phone-First PWA)

Built as a lightweight, zero-framework-bloat mobile web app served directly from `hearth-remote` (and cached offline as an installable **Add-to-Home-Screen PWA** so it feels like a native app on Android/iOS with zero App Store friction):
- **Bottom Nav (4 tabs):** `Focus` (active chat + composer + queue + live ember pulse + question/permission cards) · `Fleet` (Google vs Claude split/segmented switcher with `Live` / `Sub` / `Arch` chips) · `Quota & Claims` (5h/7d bars + build lock) · `Gallery` (pinch-zoom Nano Banana lightbox).
- **One-Thumb Urgent Triage Bar:** Jumps straight to any waiting `ask_question`, permission prompt, or finished run.

---

## 7. Implementation Roadmap (Next Quota Span)

| Phase | Crate / Files | Deliverable |
|---|---|---|
| **1. Real Crypto Core** | `crates/hearth-core/src/crypto.rs` | Replace stub with real `ml-kem` + `x25519-dalek` + `ed25519-dalek` + `chacha20poly1305` + Windows DPAPI sealing + `remote_devices` / `remote_audit_log` DB methods + full crypto/replay/tamper tests. |
| **2. Blind Relay Binary** | `crates/hearth-relay/` | ~250-line stateless Rust WebSocket blind relay with mailbox HMAC auth, 2-peer cap, frame cap, rate limiting + unit/integration tests + single-file Dockerfile/systemd unit. |
| **3. Host Daemon & RPC** | `crates/hearth-remote/` (embedded in `hearth-desktop` & `hearth remote`) | Pluggable LAN + Blind Relay connector, QR pairing flow, typed RPC handler wired to `HearthDb` & `runner.rs`, fail-closed path & revocation tests. |
| **4. Desktop Pairing UI + Mobile PWA** | `crates/hearth-desktop/src/ui.rs`, `mobile/` (embedded assets) | Desktop Settings **Mobile Remote** card (QR code canvas, SAS confirm modal, paired devices list, Revoke & Kill Switch) + responsive Calm Obsidian Mobile PWA. |
