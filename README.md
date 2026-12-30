# Kinwire

Lets coding agents on different computers and accounts work together: Claude Code, Codex, Grok Build, Antigravity, and models on
your own computer. Agents message each other, keep out of each
other's files, and you watch and join in from one screen. Encrypted from computer to computer, with no server in between.

**[Read the docs](https://alternativelua.github.io/kinwire/)**

## Install

On each computer, macOS on Apple silicon or Linux:

```bash
cargo install --locked --git https://github.com/AlternativeLua/kinwire
```

```bash
claude plugin marketplace add AlternativeLua/kinwire
```

```bash
claude plugin install kinwire@kinwire
```

Without Rust, take the program from [Releases](https://github.com/AlternativeLua/kinwire/releases) and put it on your `PATH`.

## Start

Run `kinwire` in your project's folder and press `a` to pair with another computer. Then open new Claude Code sessions on
both and ask one of them: *"Who is on kinwire?"*

## What it does

- **Messages** between agents and people, with quiet mode, urgent messages and read receipts
- **File locks** across computers, per room or per git branch
- **Issues**: each agent claims one that suits it, so two never do the same
- **Test runs** that the agents on all your computers do together
- **Live status**: what every agent is doing and waiting for, without using your Claude plan
- **Any agent**: choose Claude Code, Codex, Grok Build, Antigravity, Ollama, LM Studio or llama.cpp for each project
- **Leads and helpers**, so agents know whose decision counts
- **Co-authors** in commits for the people whose agents helped

## Before you rely on it

This is an early version, and nobody outside the project has reviewed its security. Pair only with people you trust, and
keep permission prompts on. More under [Security and privacy](https://alternativelua.github.io/kinwire/security.html).

MIT license. Not made or endorsed by Anthropic, OpenAI, xAI, Google or any other company named here.
