# Use zycode from another computer

You can start `zypi` on one computer and work with the sessions of another one. The agent, its files and its commands stay on that other computer. `zypi` shows the conversation and sends your answers.

This page calls the two computers:

- **desk**: the computer with your projects. `zycode-daemon` runs here, and the daemon runs the agent.
- **laptop**: the computer that you use from another place. It runs only `zypi`.

> **State:** released in 1.11.0, off by default. It is **not** in release 1.10.0 or older. See [Not verified](#not-verified) for what nobody has tried yet.

## Before you start

**A paired computer can run commands on the desk, as you can.** It can send prompts and allow tool calls. So:

- Pair only computers that are yours.
- Use a network that you trust: Tailscale, WireGuard, or your own local network. Do not forward the port of the daemon in your router, and do not use a public address.
- The connection is encrypted, and each side proves its key. **There was no independent security audit.**

You need:

- The same zycode version on both computers. On the desk: `zypi`, `zycode-agent` and `zycode-daemon` (the bundle has them). On the laptop: `zypi`.
- A model and its API key on the desk. The laptop needs none.
- The command `zycode` on the desk. The Python package has it. With the bundle, make a link one time:

  ```bash
  sudo ln -sf /usr/local/lib/zycode/zycode-agent /usr/local/bin/zycode
  ```

The two computers can have different systems. **On Windows**, open PowerShell in the folder of the bundle. Write `.\zycode-agent.exe` where this page has `zycode`, and `.\zypi.exe` where it has `zypi`. `~/.zycode` is `%USERPROFILE%\.zycode`.

## 1. Choose the network

| Network | Use it when | Address of the desk |
|---|---|---|
| **Tailscale** (recommended) | You want to connect from anywhere, with little setup | `tailscale ip -4` shows it, for example `100.64.0.10`. It stays the same in each network |
| **WireGuard** | You have a WireGuard network, or you want no account | The address that you give the desk in the tunnel, for example `10.8.0.1` |
| **Local network** | Both computers are always in the same home network | For example `192.168.1.20`. Your router can change it |

**Without such a network**, a relay in your own Cloudflare account can carry the connection. It is not in a release yet, and nobody has run it at Cloudflare: [`relay/README.md`](../relay/README.md).

The daemon listens on one address. If you connect from home and from other places, use the Tailscale or WireGuard address in both cases.

### Tailscale

1. [Install Tailscale](https://tailscale.com/download) on both computers, and log in to the same account.
2. On the desk, run `tailscale ip -4`. Write the address down. The Tailscale app shows it too.
3. On the laptop, run `tailscale ping <address>`. It must get an answer.

The default policy of Tailscale lets all devices of your account connect to each other. If other people use your Tailscale network, limit who can reach the port in the [policy file](https://tailscale.com/docs/reference/syntax/policy-file). This grant lets each person reach only their own devices. Rules add up, so remove the wider rules, and add grants for the other programs that you use:

```json
{
  "grants": [
    { "src": ["autogroup:member"], "dst": ["autogroup:self"], "ip": ["tcp:47800"] }
  ]
}
```

### WireGuard

If you already have a WireGuard network, use the address that the desk has there, and go to [step 2](#2-turn-on-remote-access-on-the-desk). If not, this is the smallest setup. Both computers use Linux here.

1. On both computers, install `wireguard-tools` and make a key pair:

   ```bash
   (umask 077; wg genkey > wg-private.key); wg pubkey < wg-private.key
   ```

   The command shows the public key. The private key is in the file. Do not copy it to the other computer.

2. On the desk, write `/etc/wireguard/wg0.conf`:

   ```ini
   [Interface]
   Address = 10.8.0.1/24
   ListenPort = 51820
   PrivateKey = <private key of the desk>

   [Peer]
   PublicKey = <public key of the laptop>
   AllowedIPs = 10.8.0.2/32
   ```

3. On the laptop, write `/etc/wireguard/wg0.conf`:

   ```ini
   [Interface]
   Address = 10.8.0.2/24
   PrivateKey = <private key of the laptop>

   [Peer]
   PublicKey = <public key of the desk>
   AllowedIPs = 10.8.0.1/32
   Endpoint = <address of the desk>:51820
   PersistentKeepalive = 25
   ```

   `Endpoint` is the address that the laptop can reach from outside, for example the public address of your router. The router must forward **UDP 51820** to the desk. Forward only this port, and not the port of the daemon.

4. On both computers, make the file private and start the tunnel:

   ```bash
   sudo chmod 600 /etc/wireguard/wg0.conf
   sudo wg-quick up wg0
   ```

   To start it with the computer, run `sudo systemctl enable wg-quick@wg0`.

5. If the desk has a firewall, open the port of the tunnel. With `ufw`:

   ```bash
   sudo ufw allow 51820/udp
   ```

6. On the laptop, run `ping -c 1 10.8.0.1`. It must get an answer.

### Local network

1. On the desk, find the address: `ip -4 -brief addr` (Linux), `ipconfig getifaddr en0` (macOS, Wi-Fi) or `ipconfig` (Windows).
2. In your router, reserve this address for the desk. If the address changes, you must do step 2 and step 4 again.

Other people in this network can reach the port too. They cannot use the daemon without a paired key.

## 2. Turn on remote access on the desk

1. Add these lines to `~/.zycode/agent.toml`, with the address of the desk from step 1. The port can be any free port:

   ```toml
   [daemon.remote]
   listen = "100.64.0.10:47800"
   ```

   Write an IP address, not a name. `0.0.0.0` (all addresses) is refused, so that you choose the network that can connect.

2. Make sure that the API key is in `~/.zycode/local.env`. `zypi --setup` writes it there. A daemon that starts with the computer does not see the variables of your terminal.

3. Let the daemon run all the time. The laptop cannot start it:

   ```bash
   zycode daemon stop
   zycode daemon install-service
   ```

   `stop` ends a daemon that runs already. If a turn runs, it refuses: wait for the end of the turn, and run it again.

   - The service starts when you log in. For a Linux desk where nobody logs in, run `loginctl enable-linger` one time.
   - Without a service, run `zypi attach` on the desk one time after each start of the computer. With `[daemon.remote]`, the daemon then goes on after you quit.

4. Look at the state:

   ```bash
   zycode daemon devices
   ```

   It must say `Remote access: on` and the address.

The daemon reads `agent.toml` when it starts. **After each change of `[daemon.remote]`, start it again:**

- Linux with the service: `systemctl --user restart zycode-daemon`.
- macOS with the service: `zycode daemon stop`. The service starts it again.
- Windows with the service: `zycode daemon stop`, then `schtasks /Run /TN ZycodeDaemon`.
- Without a service: `zycode daemon stop`, then `zypi attach` on the desk.

A desk that sleeps does not answer. Change its energy settings if you want to connect at any time.

## 3. Open the firewall of the desk

You can skip this step if the desk has no firewall. Open the port only for the network that you chose. These are the commands for `ufw` on Linux:

| Network | Command |
|---|---|
| Tailscale | `sudo ufw allow in on tailscale0 to any port 47800 proto tcp` |
| WireGuard | `sudo ufw allow in on wg0 to any port 47800 proto tcp` |
| Local network | `sudo ufw allow from 192.168.1.0/24 to any port 47800 proto tcp` |

On macOS, the system can ask if `zycode-daemon` may accept connections. Allow it.

On Windows, open PowerShell as an administrator and make a rule. This one is for Tailscale:

```powershell
New-NetFirewallRule -DisplayName "zycode remote access" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 47800 -RemoteAddress 100.64.0.0/10
```

For WireGuard, the last value is the network of the tunnel, for example `10.8.0.0/24`. For the local network, it is `LocalSubnet`. Windows can also ask by itself if `zycode-daemon` may accept connections. If you cancel that question, Windows makes a rule that blocks the program, and that rule wins: remove it in "Windows Defender Firewall with Advanced Security", "Inbound Rules".

## 4. Pair the laptop

1. On the desk, make a link:

   ```bash
   zycode daemon pair
   ```

   In the desktop app: **Settings**, **Daemon & Trust**, the card **Remote Access**, **Pair a Device**.

   Both also show the link as a QR code, for a phone. `zypi` cannot read it: use the link.

2. Send the link to the laptop in a safe way, for example with your password manager. **The link is a secret:** who uses it first can run commands on the desk. It works one time, for 10 minutes. A new link replaces the one before it.

3. On the laptop, use the link. Put it in quotes, because it has `&` in it. `--cwd` is a folder on the desk, written as the desk writes it. For a Windows desk, that is for example `'C:\Users\you\project'`:

   ```bash
   zypi attach --pair '<link>' --cwd /home/you/project
   ```

The desk then says `Paired:` and the name of the laptop. `zypi` opens a session on the desk.

## 5. Work

| Task | Command on the laptop |
|---|---|
| Start a new session in a folder of the desk | `zypi attach --remote desk --cwd /home/you/project` |
| Open a session again | `zypi attach --remote desk <session id>`. `/exit` prints this command |
| See the sessions of the desk | Type `/resume` in `zypi` |

`desk` is the host name of the other computer. The status bar shows it with the folder.

- **You can close the laptop.** The session goes on. When the agent asks for an approval, it waits. A question with options needs a `zypi` or a desktop app that shows the session. Without one, the agent is told to ask in plain text, and does not wait.
- **When the network goes away**, `zypi` says so after 25 seconds at the most, and connects again by itself. If you answer an approval or a question in this time, the answer goes to the desk later. An approved command runs one time.
- **`/resume` also lists the saved sessions of a plain `zypi`** on the desk. Quit that `zypi` before you open its session from the laptop: it does not run in the daemon, so it does not show what you do from the laptop.

### What the laptop cannot do

`zypi` tells you the reason, and where to do it.

| Not possible from the laptop | What to do |
|---|---|
| Say if you trust a project | Answer on the desk: `zypi attach <session id>` |
| `Allow always` for a tool call | Allow each call, or select it on the desk |
| Always-approve | Set `remote_always_approve = true` in `[daemon]` of the desk's `agent.toml`, and start the daemon again. Read the warning at the top of this page first |
| Turn on Plan mode | Do it on the desk |
| Delete a session, or see the parts of `/context` | Do it on the desk |

`@` does not list the files of the desk. Type the path.

## 6. Take the access away

On the desk:

```bash
zycode daemon devices
zycode daemon revoke laptop
```

The connections of the laptop close at once. **A turn that the laptop started goes on.** Look at the sessions on the desk, and stop the turn if you do not want it.

If you lose the laptop, do this at once. Then change the API keys and passwords that were in the sessions, because the person who has the laptop could read them.

To turn off remote access for all devices, remove `[daemon.remote]` from `agent.toml` and start the daemon again.

## If it does not work

First, run `zycode daemon devices` on the desk. If it says `Remote access: on`, the problem is between the two computers.

| Message | Cause | What to do |
|---|---|---|
| `cannot connect to … at …` and "timed out" | The desk sleeps, the VPN is off, or a firewall drops the connection | `ping` the address. If it answers, look at the firewall ([step 3](#3-open-the-firewall-of-the-desk)) |
| `cannot connect to … at …` and "refused" | The desk is there, and the daemon does not listen | Start the daemon ([step 2](#2-turn-on-remote-access-on-the-desk)) |
| `cannot connect to … at …` and "unreachable" | The laptop has no network, or its VPN is off | Turn it on |
| `did not prove that it is …` | Another computer has this address now, or the desk has a new key | Look at the address of the desk. Then pair again |
| `does not know this device: it was removed there` | You took the access away | Pair again |
| `the pairing link is not valid any more` | It was used, it is older than 10 minutes, or a newer link replaced it | Make a new link |
| `the pairing link is damaged` | A part of the link is missing | Copy the whole link, and put it in quotes |
| `this device is not paired with a computer named …` | The name is wrong | The message has the names that you can use |
| `Remote access: off` | `agent.toml` has no `[daemon.remote]`, or the daemon started before you wrote it | Start the daemon again |
| `cannot listen on …` | The desk does not have this address now, for example because the VPN is off | Turn on the VPN. The daemon tries again every 10 seconds. If the desk has a new address, write it in `agent.toml` |
| `is not an IP address and a port` | The value of `listen` is a name, or it has no port | Write it as `100.64.0.10:47800` |
| `is too old for paired devices` | An older daemon still runs | `zycode daemon stop`, then start the new one |
| `zycode-daemon is not running under …` | No daemon runs on the desk | [Step 2](#2-turn-on-remote-access-on-the-desk) |

**The address of the desk changed:** write the new one in `agent.toml`, start the daemon again, and pair again ([step 4](#4-pair-the-laptop)). The laptop keeps its place in the list, and the name of the desk stays the same.

## Not verified

- **Two real computers.** The steps for WireGuard and for the local network were tried on Linux, with two separate networks and host names on one machine, a mock model, `ufw` and the systemd service. The tunnel was real, but WireGuard ran as a normal program (`wireguard-go`), not in the kernel.
- **Tailscale.** The commands and the policy come from its documentation. Nobody has run these steps in a real Tailscale network yet.
- **macOS and Windows**, on either side, with their firewalls and with `install-service`.
- **A phone.** There is a first Android app, and no release has it. Nobody has tried it on a real phone: [`apps/zycode-mobile/README.md`](../apps/zycode-mobile/README.md).

The design, with the list of threats, is in [`docs/specs/2026-12-22-phase4-remote-protocol-design.md`](specs/2026-12-22-phase4-remote-protocol-design.md) (in Chinese).
