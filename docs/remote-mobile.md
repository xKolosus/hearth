# Hearth on the phone

**Status: the PC's side is written, and it is off.** Hearth can answer a phone or another of your machines, read only. Settings has its page. There is no phone app yet and no tunnel. Hearth encrypts the connection itself once it is turned on for phones; without that it listens on this PC only.

## What a paired phone can ask

Every request carries the phone's token; the answers are JSON.

| Request | Answer |
|---|---|
| `GET /env` | This machine: name, system, providers, projects by name |
| `GET /sessions` | The sessions of the projects you ticked: title, state, what each does now, whether a question waits |
| `GET /session?id=<id>&after=<cursor>` | One conversation: the newest 40 items, and after that only what is new |
| `GET /changes?since=<mark>` | Waits up to 25 seconds and names what to read again |
| `GET /anvil` | The build queue, without commands or folders. A job of a private or unknown project has no name |
| `GET /usage` | What each plan has left, from the last saved reading |
| `GET /addresses` | Where this PC can be reached now. `/changes` names it when that changes |

**Which projects a phone sees** is ticked in Settings, under Phone, before the first code is shown, and can be changed there at any time; the next answer follows it. The ticks are kept under `phone` in `~/.hearth/config.json`, apart from the projects of `hearth env project`: a tick lets no model work on anything. A project without a tick stays hidden also when its folder lies inside one with a tick. Until something is ticked, a phone sees the projects of `hearth env project` that are not private.

A private project never appears, ticked or not; asking for one of its sessions gets the same answer as asking for one that does not exist.

## Turning it on and off

**In Hearth:** Settings, Phone, Add a Phone. Tick the projects, press Show the Code, and scan it with the phone. That turns the connection on; if you close the code before a first phone has come, it goes off again. The same page shows whether a phone can reach this PC, lists the phones, and removes one.

**In a terminal:**

- `hearth gateway on --phones` turns it on for phones: encrypted, at the addresses Hearth finds by itself. `hearth gateway off` turns it off. Both take effect within two seconds; nothing is restarted.
- `hearth gateway status` says whether a phone can reach this PC now, and if not, why and what to do: no private network, a port that another program uses, a certificate that is gone.
- `hearth pair` prints a one-time code, the addresses and the certificate's fingerprint, and all of it in one line: what the QR code in Settings holds.
- `hearth gateway renew` makes a new certificate and removes every phone.

**Where it listens.** On this PC's addresses on networks that Windows marks as *private*, on Tailscale's address if Tailscale is there, and on 127.0.0.1. Never on a network marked public, one Windows says nothing about, or all addresses (0.0.0.0). It looks every four seconds, so it follows a new address or a network that you mark differently within about five seconds: until then an address that this PC took along to another network stays open. When an address closes, the connections made over it end. If Windows stops answering, Hearth closes all but 127.0.0.1. `gateway.bind` in `~/.hearth/config.json` names one address in place of all those; it too is used only while its network is marked private.

**Windows' firewall.** Hearth changes no firewall rule. The first time it listens on a network, Windows may ask whether to allow it; without that, a phone gets no answer though Hearth says that it is on.

**A program of its own.** `hearth serve` starts a second, hidden `hearth` that answers phones, and ends it with itself. If that one crashes, the build queue goes on and serve starts it again.

## How it is kept safe

- **Off by default.**
- **On this PC only, unless the connection is encrypted.** Without encryption it listens on 127.0.0.1, port 7480, which no other device on your network can reach. Over plain HTTP anyone who can read the Wi-Fi's traffic would read the phone's token and every text. Without encryption, an address of your network in `gateway.bind` is refused by `hearth gateway on`; one from an older version is not used.
- **Encrypted with a certificate made on this PC.** Only TLS 1.3 is spoken, with a key exchange that also holds against a quantum computer (X25519MLKEM768). Plain HTTP gets no answer.
- **The phone knows this PC by its certificate.** Pairing gives the phone the certificate's fingerprint, and it talks to no machine with another one. It refuses a code that has none. The private key is kept in Windows' encrypted store, never in a file of Hearth's.
- **A lost certificate is not replaced in silence.** Hearth says so and the gateway stays closed until you have a new one made with `hearth gateway renew`. Then every phone has to pair again.
- **Pairing with a code** that works once and for 10 minutes. Five wrong tries end a code. `hearth pair list` shows the phones; `hearth pair revoke <phone>` removes one, and what it is waiting for ends at once.
- **Two levels for each phone, set on the PC:** `watch`, how every phone starts, and `full`, which nothing uses yet. There is no command or page for it yet.
- **A log of what each phone asked,** without any text: the newest 5,000 entries, in `hearth.db`. The same request again within a minute is counted in one entry.
- **Keys, tokens and passwords are hidden** in every answer. Hearth knows them by their shape, so an unusual one can be missed.
- **Limits that hold behind a tunnel,** where every caller has the same address: whoever has not shown a token gives way to whoever comes next, so strangers who only hold connections open do not keep your phone out. One address of your network that opens connections without end is not looked at for a while. A machine on your own network that floods this PC can still make it slow or hard to reach. A code that does not work always gets the same answer.

## How a phone gets there today

- **An Android phone by cable:** `adb reverse tcp:7480 tcp:7480`, then the phone uses 127.0.0.1:7480.
- **The Android emulator:** 10.0.2.2:7480.
- **A tunnel program on this PC** that passes requests on to 127.0.0.1:7480. Between the phone and that program, the tunnel has to encrypt.

## Planned

- **From outside your home: Cloudflare Tunnel.** Cloudflare can technically read what passes through it, and Settings will say so. Tailscale is possible too: Hearth listens on its address by itself. It needs Tailscale on both devices and has not been tried yet.
- **`hearth machines add` over the encrypted connection.** Today it reaches only a gateway without encryption.
- **Native apps for iPhone and Android,** built on Hyperpane (Rust) and sharing `hearth-core`. No web page.
- **Answers, messages and stop from the phone,** only at the `full` level, over an encrypted connection, and after the phone's own unlock.
