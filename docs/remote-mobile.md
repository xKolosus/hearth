# Remote access and mobile (planned)

**Status: not built.** Hearth has no remote access today, and no encryption of its own. Everything below is a plan, not a feature.

## Plan

- **Transport: Tailscale (WireGuard).** Hearth does not invent its own cryptography. The phone and the PC join the same tailnet, and Hearth listens only there. (planned)
- **Per-device pairing.** Each phone is paired on its own, with strong authentication, an audit log of what it did, and revocation of a single device. (planned)
- **Secrets masked in tool output.** Keys and tokens are hidden before anything leaves the PC. (planned)
- **Native apps for iPhone and Android,** built on Hyperpane (Rust) and sharing `hearth-core`, to watch sessions and answer prompts. No web page. (planned)
