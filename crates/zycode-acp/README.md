# zycode-pi

`pi-rust` is the Rust agent of [zycode](https://github.com/zy1233/zycode). It is a port of the
Python agent of zycode (`pi-python`), which ports
[`@earendil-works/pi-agent-core`](https://github.com/earendil-works/pi). zycode is unofficial and
is not affiliated with the official `pi` project.

`pi-rust` speaks [ACP](https://agentclientprotocol.com) over stdio: an ACP client, such as an
editor, starts it. It reads the same `agent.toml`, `local.env` and session files as the Python
agent (`~/.zycode`).

## Install

```bash
cargo binstall zycode-pi
```

```bash
cargo install zycode-pi --locked
```

Both commands install the program `pi-rust`. `cargo binstall` downloads the program of the GitHub
Release for Linux (x86_64, aarch64), macOS (arm64, x86_64) and Windows (x86_64). `cargo install`
builds it from source and needs Rust 1.96 or later. The
[GitHub Releases](https://github.com/zy1233/zycode/releases) have the same programs.

## Status

Alpha. The differences from the Python agent, each with its status, are in
[`docs/specs/2026-12-03-pi-rust-v1-plan.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-03-pi-rust-v1-plan.md)
(section 6).

The other `zycode-pi-*` crates are the parts of `pi-rust`. They have no stable API.

## License

MIT
