# Hearth on the phone

**Status: the PC's side is written, and it is off.** `hearth serve` can answer a phone or another of your machines, read only. There is no phone app yet, no tunnel, and no encryption of Hearth's own, so it listens on this PC only.

## What a paired phone can ask

Every request carries the phone's token; the answers are JSON.

| Request | Answer |
|---|---|
| `GET /env` | This machine: name, system, providers, projects by name |
| `GET /sessions` | The sessions of the projects you allow: title, state, what each does now, whether a question waits |
| `GET /session?id=<id>&after=<cursor>` | One conversation: the newest 40 items, and after that only what is new |
| `GET /changes?since=<mark>` | Waits up to 25 seconds and names what to read again |
| `GET /anvil` | The build queue, without commands or folders. A job of a private or unknown project has no name |
| `GET /usage` | What each plan has left, from the last saved reading |

A private project never appears; asking for one of its sessions gets the same answer as asking for one that does not exist.

## How it is kept safe

- **Off by default.** `hearth gateway on` turns it on.
- **On this PC only, until the connection is encrypted.** It listens on 127.0.0.1, port 7480, which no other device on your network can reach. Over plain HTTP anyone who can read the Wi-Fi's traffic would read the phone's token and every text. An address of your network in `gateway.bind` is refused by `hearth gateway on`; one from an older version is not used, and Hearth listens on 127.0.0.1 instead.
- **Pairing with a code** that works once and for 10 minutes. Five wrong tries end a code. `hearth pair list` shows the phones; `hearth pair revoke <phone>` removes one, and what it is waiting for ends at once.
- **Two levels for each phone, set on the PC:** `watch`, how every phone starts, and `full`, which nothing uses yet. There is no command or page for it yet.
- **A log of what each phone asked,** without any text: the newest 5,000 entries, in `hearth.db`. The same request again within a minute is counted in one entry.
- **Keys, tokens and passwords are hidden** in every answer. Hearth knows them by their shape, so an unusual one can be missed.
- **Limits that hold behind a tunnel,** where every caller has the same address: whoever has not shown a token gives way to whoever comes next, so strangers cannot keep your phone out. A code that does not work always gets the same answer.

## How a phone gets there today

- **An Android phone by cable:** `adb reverse tcp:7480 tcp:7480`, then the phone uses 127.0.0.1:7480.
- **The Android emulator:** 10.0.2.2:7480.
- **A tunnel program on this PC** that passes requests on to 127.0.0.1:7480. Between the phone and that program, the tunnel has to encrypt.

## Planned

- **Next: encryption, so that a phone can connect over your Wi-Fi.** Hearth will speak TLS with rustls, which is already among its packages. The certificate is made on this PC, and its fingerprint is in the QR code, so the phone knows it is talking to this PC. Making the certificate still needs a way of its own: rustls does not make them. Only then will `gateway.bind` take an address of your network.
- **From outside your home: Cloudflare Tunnel.** Cloudflare can technically read what passes through it, and Settings will say so. Tailscale becomes possible with encryption, or today through its own `tailscale serve`.
- **Pairing with a QR code** in Settings, with the list of phones.
- **Native apps for iPhone and Android,** built on Hyperpane (Rust) and sharing `hearth-core`. No web page.
- **Answers, messages and stop from the phone,** only at the `full` level, over an encrypted connection, and after the phone's own unlock.
