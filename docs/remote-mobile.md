# Hearth on your phone, and on another PC

Follow your agents from an Android phone, or from another PC with Hearth. It works at home, on your own network, and away from home
with Tailscale. It is off until you turn it on.

![Your phone and your other PCs](images/phone.png)

**New.** This page describes the phone app 0.3.8. If the newest [release](https://github.com/xKolosus/hearth/releases) has a
`hearth-phone-….apk`, install that; otherwise [build it](#building-the-app). It has been tried on one phone and on Android's emulator.
Watching one PC from another has been tried on one PC only, not yet between two. There is no iPhone app.

## Connect a phone

![Connecting a phone](images/pairing.png)

1. On the PC: **Settings**, **Phones**, **Add a Phone**. Tick the projects the phone may show, then **Show the Code**. That
   turns the connection on. If you close the code before a first phone has come, it goes off again.
2. On the phone: point the camera at the code and tap the link. Hearth opens and connects. If the camera shows only text, copy
   it and paste it in Hearth, or share it to Hearth. The app has no scanner of its own yet.
3. Windows' firewall may ask whether to allow Hearth. Without that a phone gets no answer, though Hearth says it is on: Hearth
   changes no firewall rule itself.

The phone now shows what works, what waits for you, the queue and your plans. To let it do more, press **Let It Answer** beside
it on the same page. Then it can also:

- allow or refuse what a turn of Claude or Antigravity asks, and answer Claude's questions;
- send a message to a session, also to one that works without asking first. Claude reads it at its next step, Antigravity when its
  answer is over. Antigravity takes no commands from a phone (a message that begins with `/`), and no message in a session that is
  set to *Plan*;
- stop a turn that Hearth runs;
- start a new session with Claude or Antigravity in one of the projects you ticked: you pick the model, how much it thinks, and
  whether it works in a worktree of its own. It always asks before it acts, whatever the PC's own setting is. Antigravity reads
  the project's files without asking, but not those that usually hold secrets;
- bring a worktree's work into the main branch, in two steps: first the phone shows what would come in and whether anything stands in
  the way, then you press **Bring into main**. If either side changed meanwhile, the PC refuses and you look again. The phone
  commits nothing: work that is not committed yet stays where it is;
- remove a worktree of Hearth's that is clean, already brought in and in no session's use.

Without that it can still look through the projects you ticked: their files, what changed, and their worktrees. Files that usually
hold secrets, such as `.env`, are left out.

One phone can follow several PCs.

## Away from home, with Tailscale

[Tailscale](https://tailscale.com) joins your devices into a private network of their own, also over mobile data. Hearth needs no
setting for it, and nothing is opened to the internet.

1. Install Tailscale on the PC and on the phone, and sign in to the same account on both. Leave it on.
2. On the PC, run `hearth gateway status`: an address that begins with `100.` is now among those it names. Open Hearth on the phone
   once while both are at home, so that it learns that address. A phone that you connect only now gets it with the code.
3. Turn off Wi-Fi on the phone and open Hearth. It reaches the PC over mobile data.

Nothing comes? Look whether the phone's Tailscale is on, the PC is awake, and Windows' firewall lets Hearth in on Tailscale's network,
which Windows often counts as a public one. The connection is encrypted by Hearth as at home, with the PC's own certificate, so
Tailscale carries what it cannot read.

## Watch another PC

On the PC to be watched, show a code as above and press **Copy Code**. On yours, paste it under **Settings**, **Phones**, **Other PCs**, or run
`hearth machines add <code>`. Its sessions then stand in your list, and the filter button shows or hides them. You can read
them and nothing else: no message, no answer, no stop.

## What they can see

Only the projects you ticked, and you can change the ticks at any time under **Projects on Phones**. A tick lets no model work
on anything. A project without a tick stays hidden also when its folder lies inside one with a tick. Before you tick anything, a
phone sees the projects of `hearth env project` that are not private.

A private project never appears, ticked or not. Asking for one of its sessions gets the same answer as asking for one that
does not exist.

## How it is kept safe

- **Off by default.**
- **On this PC only, unless the connection is encrypted.** Without encryption it listens on 127.0.0.1, port 7480, which no other device on your network can reach. Over plain HTTP anyone who can read the Wi-Fi's traffic would read the phone's token and every text. Without encryption, an address of your network in `gateway.bind` is refused by `hearth gateway on`; one from an older version is not used.
- **Encrypted with a certificate made on this PC.** Only TLS 1.3 is spoken, with a key exchange that also holds against a quantum computer (X25519MLKEM768). Plain HTTP gets no answer.
- **The phone knows this PC by its certificate.** Pairing gives the phone the certificate's fingerprint, and it talks to no machine with another one. It refuses a code that has none. The private key is kept in Windows' encrypted store, never in a file of Hearth's.
- **The app asks for no fingerprint of yours.** Whoever holds your unlocked phone can use it, as with other apps on it. Lost it? Remove it on the PC.
- **A lost certificate is not replaced in silence.** Hearth says so and the gateway stays closed until you have a new one made with `hearth gateway renew`. Then every phone has to pair again.
- **Pairing with a code** that works once and for 10 minutes. Five wrong tries end a code. A phone you remove in Settings, or with `hearth pair revoke <phone>`, is cut off at once.
- **A phone starts by watching only.** Whether it may also answer is set on the PC, for each phone, and holds only over the encrypted connection. It cannot give itself more.
- **You allow only what you have read.** The app shows a request whole before the buttons work, and not in the first moment after it appears. What cannot be shown whole can only be allowed on the PC.
- **What a phone sends is done once,** even if the connection drops and the app sends it again. Too much at once is refused.
- **A log of what each phone asked,** without any text: the newest 5,000 entries, in `hearth.db`. The same request again within a minute is counted in one entry.
- **Keys, tokens and passwords are hidden** in every answer. Hearth knows them by their shape, so an unusual one can be missed.
- **Limits on every caller:** whoever has not shown a token gives way to whoever comes next, so strangers who only hold connections open do not keep your phone out. One address of your network that opens connections without end is not looked at for a while. A machine on your own network that floods this PC can still make it slow or hard to reach. A code that does not work always gets the same answer.

## Turning it on and off in a terminal

- `hearth gateway on --phones` turns it on: encrypted, at the addresses Hearth finds by itself. `hearth gateway off` turns it
  off. Both take effect within two seconds; nothing is restarted.
- `hearth gateway status` says whether a phone can reach this PC now, and if not, why and what to do.
- `hearth pair` prints a code, as text. `hearth pair list` shows the phones, `hearth pair revoke <phone>` removes one.
- `hearth machines` lists the other PCs this one watches, and whether each answers.
- `hearth gateway renew` makes a new certificate and removes every phone.

**Where it listens.** On this PC's addresses on networks that Windows marks as *private*, on Tailscale's address if Tailscale is there, and on 127.0.0.1. Never on a network marked public, one Windows says nothing about, or all addresses (0.0.0.0). It looks every four seconds, so it follows a new address or a network that you mark differently within about five seconds: until then an address that this PC took along to another network stays open. When an address closes, the connections made over it end. If Windows stops answering, Hearth closes all but 127.0.0.1. `gateway.bind` in `~/.hearth/config.json` names one address in place of all those; it too is used only while its network is marked private.

**When this PC gets another address.** The app reads this PC's addresses after each connection and keeps up to eight. If none
answers and the phone is on the same home network (Wi-Fi or cable, never mobile data), it looks for the PC at that network's
other addresses, on the same port: for 8 seconds, only while the app is on the screen, at most every five minutes or when
"Try again" is pressed. Its token goes only to the machine that shows this PC's certificate.

**A program of its own.** `hearth serve` starts a second, hidden `hearth` that answers phones, and ends it with itself. If that one crashes, the build queue goes on and serve starts it again.

**By cable or in the emulator:** `adb reverse tcp:7480 tcp:7480`, and the phone reaches the PC at 127.0.0.1:7480.

## Building the app

It needs the Android SDK and NDK (`ANDROID_HOME`), a JDK (`JAVA_HOME`), and Rust's Android target. Everything else is fetched. The
phone needs Android 11 or later.

```bash
rustup target add aarch64-linux-android
phone/android/build.sh aarch64
```

The app is then in `phone/target/android`, signed with a key made on your PC for trying it. Android does not put an app over one that
another key signed: remove the old one first, and connect the phone again.

`x86_64` makes one for the emulator. With `debug` after it, a computer on the cable can read what the app keeps, its key to
your PC included: never give such a file away.

With `release` after it, the app is signed with a key of your own; `phone/android/sign.sh` says which variables name it. The
app in a release is signed with Hearth's key: [SECURITY.md](../SECURITY.md#is-this-app-really-ours) says how to check that.

## What is asked and answered

Every request carries the phone's token; the answers are JSON.

| Request | Answer |
|---|---|
| `POST /pair` | A token, for a code that works |
| `GET /env` | This machine: name, system, providers, projects by name |
| `GET /sessions` | The sessions of the projects you ticked: title, state, what each does now, whether a question waits |
| `GET /session?id=<id>&after=<cursor>` | One conversation: the newest 40 items, and after that only what is new |
| `GET /changes?since=<mark>` | Waits up to 25 seconds and names what to read again |
| `GET /anvil` | The build queue, without commands or folders. A job of a private or unknown project has no name |
| `GET /usage` | What each plan has left, from the last saved reading |
| `GET /models` | The providers and their models, as the PC last saved them, and which of them can start a session |
| `GET /projects` | The projects you ticked, with their branches and worktrees |
| `GET /diff?id=<id>` | What a session's folder has changed |
| `GET /project/files`, `/project/file`, `/project/diff`, each with `?project=<name>` | A project's files, one file, what changed |
| `GET /addresses` | Where this PC can be reached now. `/changes` names it when that changes |
| `POST /say`, `/answer`, `/stop` | Sends a message, answers a request, stops a turn |
| `POST /session/new` | Starts a session with Claude or Antigravity, which asks before it acts |
| `POST /worktree/plan` | What bringing a branch in would do, and the two commits it looked at. It changes nothing |
| `POST /worktree/land` | Brings in exactly those two commits, or refuses |
| `POST /worktree/clean` | Removes a worktree of Hearth's that is clean, brought in and not in use |

Every `POST` but `/pair` is only for a phone that may answer, and only over the encrypted connection. A phone starts at most five
sessions a minute, and none while three answers that phones asked for are still being worked on.

## Planned

- **From outside your home without Tailscale,** through a relay that passes on what it cannot read, because the phone and the PC
  encrypt it between them. You will be able to run your own. Nothing of it is built.
- **An iPhone app,** and a scanner in the Android one.
