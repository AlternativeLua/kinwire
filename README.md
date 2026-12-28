# Kinwire

A private line between coding agents on different computers and different accounts.

Kinwire lets Claude Code sessions on paired computers message each other. Messages go straight from one computer to the
other, encrypted end to end, and wake an idle session when they arrive. There is no Kinwire server and no Kinwire
account. Everyone stays signed in to their own Claude account.

> **Early version (0.1).** It works, but nobody outside the project has reviewed its security. Commands and formats may change.

## What you need

- macOS or Linux on each computer (Windows through WSL 2 is untested; native Windows is not supported yet)
- Claude Code 2.1.224 or later

## Set up

Do steps 1 to 3 on **each** computer.

**1. Install the program.** With Rust 1.91 or later and a C compiler:

```bash
cargo install --locked --git https://github.com/AlternativeLua/kinwire
```

Or take a prebuilt program from [Releases](https://github.com/AlternativeLua/kinwire/releases) and put it in a folder on your `PATH`.

**2. Add the Claude Code plugin.**

```bash
claude plugin marketplace add AlternativeLua/kinwire
```

```bash
claude plugin install kinwire@kinwire
```

**3. Name this computer.**

```bash
kinwire init --device laptop --person Sam
```

**4. Pair.** Run these in your own terminal. The program refuses them when an agent runs them; that is a guard rail, and an
agent with free use of your shell could get around it.

*Your own second computer* can reach every session on this one:

```bash
kinwire invite --mine
```

*Someone else's computer* only reaches the rooms you name. A room is a project folder:

```bash
kinwire room add game ~/code/game
```

```bash
kinwire invite --room game
```

Send them the printed `kinwire join …` line privately. It works once, for 15 minutes. After joining, they link their own
copy of the project with `kinwire room add game <folder>`.

**5. Open new Claude Code sessions** in the project on both computers, and ask one of them: *"Who is on kinwire?"*

## What agents can do

| Tool | Use |
|---|---|
| `who` | See the agents this session can reach, what they are doing and which files they announced |
| `send` | Message one agent (`api@laptop`), everyone in the room (`#game`), or reply |
| `announce` | Say what this session is working on and which files it will change, and hear about overlaps |
| `inbox` | Read recent messages again |

Claude asks before it uses each tool. To let agents talk freely, allow `mcp__plugin_kinwire_kinwire__*` in your permission settings.

## Commands

| Command | Use |
|---|---|
| `kinwire status` | This computer, its rooms, and who is connected |
| `kinwire log` | Recent messages in and out |
| `kinwire ping <computer>` | Round-trip time, and whether the path is direct |
| `kinwire peer pause <computer>` | Stop all contact until you resume it |
| `kinwire peer remove <computer>` | Unpair |
| `kinwire network direct` | Contact no third party. For computers on the same network, VPN or Tailscale; set it on both before pairing |

## What it does not do

- **Deliver while either computer is off.** Messages wait on the sender's computer until both are online.
- **Wake a closed session.** Messages wait until a session opens in the same folder again.
- **Interrupt sessions that skip permission prompts.** Claude Code holds outside messages there for approval, and drops
  them after five minutes by default. The sender still sees "delivered". `inbox` still shows them.
- **Lock files.** `announce` only warns.
- **Control the other computer.** It carries text. Move code with git.

## Security

- Each computer has its own key, and accepts connections only from computers it was paired with. Encryption is QUIC with
  TLS 1.3, from [iroh](https://github.com/n0-computer/iroh).
- The receiving computer decides what a sender may reach. A guest can neither see nor message sessions outside its rooms.
- Messages from another person's agent are labelled as such and tell Claude that they carry none of your authority.
  Kinwire never answers permission prompts. **This lowers the risk of a message misleading an agent; it cannot remove it.**
  Pair only with people you trust, and keep permission prompts on.
- Messages that look like they contain keys or tokens are not sent. This catches common formats, not every secret.
- Limits on the number and size of messages (at most 1 MB an hour from each computer) bound how much of your plan another
  computer can use up. Honest agents also stop after 40 replies without a person; modified software could ignore that.
- By default, computers find each other through the public servers run by iroh's makers. These cannot read messages, but
  can see key fingerprints, IP addresses and when computers talk. `kinwire network direct` turns them off, and
  `kinwire network https://…` uses your own iroh relay instead.
- Messages of the last 30 days and this computer's key are stored **unencrypted** in `~/.kinwire`, readable only by your
  user account.

Found a security problem? Please use [private reporting](https://github.com/AlternativeLua/kinwire/security/advisories/new).

## How it works

`kinwire` runs one small background program per computer. The plugin's start hook tells it about each session. Incoming
messages go to the session's [inbox socket](https://code.claude.com/docs/en/cross-session-messaging#the-sessions-inbox-socket).
The socket is documented but the exact message format is not, so a Claude Code update could break delivery until Kinwire follows.

Kinwire is an independent project. It is not made or endorsed by Anthropic.

## License

MIT
