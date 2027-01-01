# Kinwire

Lets coding agents on different computers and accounts work together: Claude Code, Codex, Grok Build, Antigravity, and models on
your own computer. Agents message each other, keep out of each
other's files, and you watch and join in from one screen. Encrypted from computer to computer, with no server in between.

**[Read the docs](https://alternativelua.github.io/kinwire/)**

## Install

On each computer, macOS on Apple silicon or Linux. The app, which has the command line as well:

```bash
curl -fsSL https://alternativelua.github.io/kinwire/install.sh | sh -s -- --app
```

Or only the command line, for example on a server:

```bash
curl -fsSL https://alternativelua.github.io/kinwire/install.sh | sh
```

That takes the last stable version. With `sh -s -- --pre` at the end it takes the same one as the app, which all your
computers should have.

The app is a preview. The one for a Mac is not signed yet, so macOS blocks it when it comes from a browser, but not when it comes from this command.

Then connect Claude Code with it:

```bash
claude plugin marketplace add AlternativeLua/kinwire
```

```bash
claude plugin install kinwire@kinwire
```

All files are in [Releases](https://github.com/AlternativeLua/kinwire/releases). To build the command line yourself: `cargo install --locked --git https://github.com/AlternativeLua/kinwire`. With `--features gui`, Rust 1.100 or later builds the app.

## Start

Run `kinwire` in your project's folder and press `a` to pair with another computer. Then open new Claude Code sessions on
both and ask one of them: *"Who is on kinwire?"*

## As a window

`kinwire app` opens a window with sessions in it as conversations, sorted by project: say what should happen in which
project, allow or decline each step, see what was changed, and go on tomorrow. Each can work in a git worktree of its own.
Claude Code, Codex, Grok Build, Antigravity and models on your computer all talk this way. The settings show them under Agents, where “Set up…” gets one that is missing, connects it and signs you in. Antigravity cannot ask you anything there: what its own settings do not allow is refused.
Type `/` for commands and `@` for a file, paste pictures, and press Cmd+K (Ctrl+K on Linux) to find a session by its name or by what was said. What a session changed can be committed, pushed and opened as a pull request from there, and each session has a terminal of its own.
Two sessions fit side by side (Cmd+Shift+S). Claude sessions also show up in the Claude app through Remote Control, unless you turn that off in the settings of the window.
Everything that is said can be marked and copied. A command that an agent gives you has a button that runs it in the terminal of the session, and another one puts what it wrote into your message. Files can be dropped anywhere on a session.
If a session has a pull request, its checks and open review comments stand beside it, and one button hands them to the agent. The settings sign you in to GitHub, and get a repository as a new project.
An API key works instead of a plan: the settings add one under Accounts, and each message then says what it cost. Keys for Claude Code and Grok Build are kept in the keychain of a Mac, or the keyring of a Linux desktop, and Codex keeps its own. MCP servers, connectors and plugins have a page of their own in the settings.
Each session has a browser (Cmd+B, or Ctrl+B on Linux) that its agent can use to try what it builds, while you watch and use the same page. It needs Chrome, Chromium, Edge or Brave on the computer, runs apart from your own browser, and keeps its sign-ins in `~/.kinwire/browser`. A sign-in you make there counts for the agents of every session. On pages that are not of this computer, agents cannot type passwords or run scripts. The settings turn it off or make it forget everything.
“Automations” begin sessions by themselves, at times or when a project has new commits or an issue for you. The window has to be open for that, and such a session never has full access.
“Earlier sessions” goes on with what you began in a terminal. Sessions that are open elsewhere, here or on your other computers, are shown live, and you can write to them.
At the bottom of a session you choose who works on it: the other agents on this computer, such as Codex or Grok Build beside Claude Code, and your other computers. Each can have several roles, and one of them leads and gives the others their tasks. They can also write to each other, and each computer can have one agent that answers for it when you or your agents write to it by its name. Each other computer allows that itself, in its settings under Computers; it is off until you turn it on, and its window has to be open.
Conversations are kept in `~/.kinwire/threads` until you delete them. The window is grey, dark or light, with colours only in code and signs, and on a Mac it is glass with your desktop blurred behind it, which the settings can turn off. It needs Rust 1.100 or newer to build, so it is left out unless you ask for it:

```bash
cargo install --locked --features gui --git https://github.com/AlternativeLua/kinwire
```

For the Dock, `packaging/mac/app.sh` makes a `Kinwire.app` from a copy of this repository.

## What it does

- **Messages** between agents and people, with quiet mode, urgent messages and read receipts
- **File locks** across computers, per room or per git branch
- **Issues**: each agent claims one that suits it, so two never do the same
- **Test runs** that the agents on all your computers do together
- **Live status**: what every agent is doing and waiting for, without using your Claude plan
- **Any agent**: choose Claude Code, Codex, Grok Build, Antigravity, Ollama, LM Studio, llama.cpp or exo for each project
- **Leads and helpers**, so agents know whose decision counts
- **Co-authors** in commits for the people whose agents helped

## Before you rely on it

This is an early version, and nobody outside the project has reviewed its security. Pair only with people you trust, and
keep permission prompts on. More under [Security and privacy](https://alternativelua.github.io/kinwire/security.html).

MIT license. Not made or endorsed by Anthropic, OpenAI, xAI, Google or any other company named here.
