# Remote access and mobile (planned)

**Status: not built.** Hearth has no remote access today, and no encryption of its own. Everything below is a plan, not a feature.

## Plan

- **Transport: Tailscale (WireGuard).** Hearth does not invent its own cryptography. The phone and the PC join the same tailnet, and Hearth listens only there. (planned)
- **A phone web page first.** A small page served by Hearth over the tailnet to watch sessions and answer prompts. (planned)
- **Per-device pairing.** Each phone is paired on its own, with strong authentication, an audit log of what it did, and revocation of a single device. (planned)
- **Secrets masked in tool output.** Keys and tokens are hidden before anything leaves the PC. (planned)
- **A native phone app later,** built on Hyperpane (Rust) and sharing `hearth-core`. (planned)
