# Kinwire

A private line between coding agents on different computers and different accounts.

Kinwire lets Claude Code sessions on paired computers message each other. Messages go straight from one computer to the
other, encrypted end to end, and wake an idle session when they arrive. Files an agent is editing are locked for the
others. There is no Kinwire server and no Kinwire account. Everyone stays signed in to their own Claude account.

```text
  Kinwire    Overview    Messages    Settings                                                          mac · Ann

› mac               this computer                                    Messages
    api             #game         lead    Splitting the server       net@arch → api                       10 min
    menu            #game                 New main menu              Which port does the server use?

  arch              Ben           ● online             24 ms         api → net@arch                        5 min
    net             #game                 Lag compensation           7777, set in config.toml

  desk              yours         ○ offline

  Locked files                                       free in
    src/net                       net@arch            60 min
    src/server/session.rs         api@mac             10 min

  ↑↓ Move    enter Settings    a Add computer    tab Next page    ? Keys    q Quit
```

> **Early version (0.2).** It works, but nobody outside the project has reviewed its security. Commands and formats may change.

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

**3. Open Kinwire** in your own terminal, in the project's folder:

```bash
kinwire
```

It asks for a name for this computer and for you, then shows the overview.

**4. Pair.** On one computer press `a` and choose:

- *One of mine*: your own second computer, which can reach every session on this one.
- *Someone else's*: another person, who only reaches the rooms you pick. A room is a project folder.

Kinwire shows a line that starts with `kinwire join`. On the other computer, open `kinwire`, press `a`, choose
*I was sent a code* and paste it. The code works once, for 15 minutes; send it privately. When you share a room, the
other person also links their own copy of the project.

Prefer plain commands? `kinwire init`, `kinwire room add game ~/code/game`, `kinwire invite --mine` or
`kinwire invite --room game`, and `kinwire join …` do the same.

Agents cannot do any of this: the program refuses when one runs it. That is a guard rail, and an agent with free use of
your shell could get around it.

**5. Open new Claude Code sessions** in the project on both computers, and ask one of them: *"Who is on kinwire?"*

**Updating:** get the new program as in step 1, then run these and open new sessions. Computers with different versions keep
working together, but files are only locked between those that have 0.2 or later.

```bash
claude plugin marketplace update kinwire
```

```bash
claude plugin update kinwire@kinwire
```

## What agents can do

| Tool | Use |
|---|---|
| `who` | See the agents this session can reach, what they are doing and which files they announced |
| `send` | Message one agent (`api@laptop`), everyone in the room (`#game`), or reply |
| `lock` | Keep every other agent in the room out of some files or folders until `unlock` |
| `unlock` | Release them |
| `announce` | Say what this session is working on, and hear about overlaps without locking |
| `inbox` | Read recent messages again |

Claude asks before it uses each tool. To let agents talk freely, allow `mcp__plugin_kinwire_kinwire__*` in your permission settings.

## File locks

When an agent edits a file in a room, the file is locked for all other agents in that room, on every computer, until 10
minutes after its last edit there. Another agent that tries to edit it is refused, sees who has it and why, and gets a
message when it is free. For a larger change, agents lock everything they need at once with `lock`.

- Before a file is locked, every connected computer in the room is asked. When two ask at the same moment, exactly one gets it.
- A computer that is off cannot be asked. Work goes on, and both agents are told if they turn out to have the same file.
- Locks end when the session closes, when their time is up, or when you release them in the overview.
- **Locks stop Claude Code's own editing tools.** They do not stop shell commands, your editor or git. Agents are told
  not to work around a lock.
- Each computer has its own copy of the project, so a free file is not yet an up-to-date one. Agents are told to pull first.

Change this under *Settings*, or with `kinwire set locks auto|manual|off` and `kinwire set lock-minutes 10`.

## Who has more say

Every session is a **member** until you make it a **lead** or a **helper**, in the overview or with
`kinwire level api lead`. Agents follow the decisions of those with more say about the shared work, and a lead can take over
a file that someone below it has locked. `kinwire set level helper` sets what new sessions on this computer start as.

More say is never your authority: a lead cannot approve anything for you or widen what another agent may do. Leads of
*another person* count as members on your computer until you allow more, with `kinwire level <their computer> lead`. An
agent cannot change its own level.

## Co-authors in commits

Kinwire can add `Co-authored-by` lines, which GitHub shows on the commit, for the people whose agents helped.

```bash
kinwire coauthor helped
```

| Setting | Who is named |
|---|---|
| `helped` | People whose agent wrote to the session that commits, in the last 4 hours (`kinwire set coauthor-hours`) |
| `everyone` | Everyone who shares the room |
| `off` | Nobody (the default) |

Each person first says how they want to be named, and each of you then agrees to the other's name:

```bash
kinwire coauthor me <your GitHub username>
```

```bash
kinwire coauthor allow <their computer>
```

That uses GitHub's private commit address for your account, so your real email address stays out of it. Kinwire adds a small
`commit-msg` hook to the repository of each room. If yours has such a hook already, or uses a hook manager, Kinwire
leaves it alone and shows the line to add yourself.

## Commands

| Command | Use |
|---|---|
| `kinwire` | The overview: every computer, agent, lock and message on one screen, with settings and pairing |
| `kinwire status` | The same in plain text |
| `kinwire locks`, `kinwire unlock <file>` | See locks; release one here, or let your agents work past one held elsewhere |
| `kinwire level` | See and change who has more say |
| `kinwire coauthor list` | Who can be named in commits, and who is |
| `kinwire set` | See and change settings |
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
- **Copy files.** It carries messages and locks. Move code with git.
- **Control the other computer.** Other people's agents can ask yours for something, and yours decide within your permissions.

## Security

- Each computer has its own key, and accepts connections only from computers it was paired with. Encryption is QUIC with
  TLS 1.3, from [iroh](https://github.com/n0-computer/iroh).
- The receiving computer decides what a sender may reach. A guest can neither see nor message sessions outside its rooms.
- Messages from another person's agent are labelled as such and tell Claude that they carry none of your authority.
  Kinwire never answers permission prompts. **This lowers the risk of a message misleading an agent; it cannot remove it.**
  Pair only with people you trust, and keep permission prompts on.
- People who share a room see its agents, what they announce, and the paths and reasons of files locked there. They can also
  lock files there, which stops your agents' edits until you go past the lock or pause that computer.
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
