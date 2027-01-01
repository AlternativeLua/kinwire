# Changelog

## 1.0.0-alphaA1

### Features
- Everything in a session can be marked and copied: your own messages, answers, thoughts, commands, their output and changes.
- A command that an agent gives you has a button that runs it in the terminal of the session, and “Add output to message” sends back what it wrote.
- Files can be dropped anywhere on a session or on the page for a new one, where a folder becomes the project.
- A sign that moves says what an agent does right now: thinking, writing, reading, changing files or running a command.
- Favourite sessions stand above all projects in the sidebar.
- Earlier sessions of Claude Code can be deleted, one or all that are listed, and settled sessions of an project at once. What Claude Code kept goes to the trash.
- Use an API key instead of a plan: add one for Claude Code, Codex or Grok Build in the settings under Accounts. Each gets an account of its own, and switching never goes there by itself unless you turn that on.
- See how many tokens each message and session used, and with an API key what that costs.
- See what fills the context of a session by pressing the percentage below the message: the conversation, tools, MCP servers, memory and skills, and when older messages are summarised. “Summarise now” makes room at once. What it is made of is known for Claude Code.
- Choose how large the context may grow in the menu of the model, for Claude Code and Codex. A model that takes less stays with what it takes.
- The pull request of a session stands beside its name, with its checks and the open review comments. One button each writes what failed, or what was said, into your message for the agent.
- Sign in to GitHub from the settings, and get one of your repositories as a new project.
- The settings have a page for what agents can reach: MCP servers, which can be added, removed and signed in to, the connectors of your Claude account, and plugins, which can be found, installed, switched off and removed. Codex has its servers there as well.
- A browser beside each session, for the agent and for you, with Cmd+B (Ctrl+B on Linux). Claude Code, Codex and Grok Build can open pages in it, read them, click, type, take pictures and look at the console, for example to try what they build. You see all of it live and can use the same page. It is apart from your own browser, has no sign-ins but those you make in it, and can be turned off or emptied in the settings. It needs Chrome, Chromium, Edge or Brave on the computer.
- See how full the battery of each of your laptops is, whether it charges, and how long it lasts: in the overview, in the sidebar and in the view of a computer.
- See the use of your computers over the last ten minutes as graphs: processor, graphics and memory. A button on the card “Computers” and in the view of a computer turns them on and off, and pointing at one tells what it was at that moment.
- Total usage on the overview: all tokens, what they would cost with an API key in dollars or euros, the time spent, the model that did most, lines added and removed, commits and pull requests. A calendar shows the last year, and pressing a day shows that day. It counts what Claude Code kept of every session on this computer, also of those outside of Kinwire, and keeps only numbers.
- Computer use on a Mac: agents can ask to use an app with your mouse and keyboard, for what has no command and no page. It is off until you turn it on in the settings. You are asked for each app in each session, and a line above the message says what an agent can use, with a button to stop it. It sees only windows of that app and waits whenever you touch the mouse or the keyboard. Terminals, code editors and browsers can only be looked at, and password managers and System Settings are never touched.
- Keep who works on something as a preset: agents, computers, servers and the role of each. “Presets” below the message sets them for the next session, or for the open one.
- Clusters of your computers: several under one name, where work goes to the one with the least to do. One code adds up to 20 computers at once, and `kinwire cluster` does the same in a terminal.
- Use one large model on several computers with exo, which shares it among their memory. What exo runs can be chosen like any other local model.
- Add Kubernetes and Slurm to a session, and its agent can run jobs there. The settings show how many nodes are ready and which of your jobs run or wait. Agents use `kubectl` and `ssh` as you do, and ask as for any other command.
- Make the window yours, in the settings under Appearance: an accent colour, a black background, the size and font of text and of code, corners, the room between lines, the width of conversations and movement. Under Window, choose what opens first, whether Enter sends, and what the sidebar shows. One button brings the usual look back.
- Automations begin a session by themselves: on chosen days at a time, every few minutes or hours, once, when a project has new commits, or when an issue is assigned to you on GitHub. Each has its own project, agent and limits, and can work in a worktree or wait until a laptop is plugged in. They run while the window is open, and what was missed runs once when it opens again.

### Fixes
- Files that were dropped right after typing were ignored.
- Links in conversations open only pages of the web, and no files or other programs.
- What was called an environment or a room is called a project everywhere in the window and in the overview of the terminal. Commands such as `kinwire room add` keep their names.
- The question whether an agent may change a file shows the lines that would change, for Claude Code.
- In a small window, the question of an agent stays in sight beside changes and the browser, and menus are no longer cut off.
- An edit that you declined no longer says that it was made.
- Deleting an automation, a cluster or servers asks first, and so does doing a test run again.
- Closing a dialog that was opened from the settings goes back to them.
- Lists, menus and buttons stand in line with each other, and what belongs together stands closer than what does not.

## 1.0.0-alpha

### Features
- When switching is on, a session can also move to another agent on this computer, such as Codex or a model here, once every Claude account that may take over is full. The settings list each account by agent, with its usage and a switch, instead of one line of names.
- When switching is on, a session can also move to another model. The settings list the models to try, in order: Fable, then Opus, Sonnet and Haiku unless you name another order. A model’s own weekly limit counts, and the window hears the limits of Claude Code even when it talks to it as a conversation.
- Kinwire is an app as well, for a Mac with Apple silicon and for Linux. Both are previews: the one for a Mac is not signed yet, and the one for Linux is new. It has everything that the command line has, and `kinwire app` opens it.
- On Linux, the window takes Ctrl where a Mac takes Cmd. A terminal in it keeps those for its programs, and there the window takes Ctrl with Shift, as for Ctrl+Shift+W, which closes a session everywhere.
- One command installs Kinwire or its newer version, with or without the app. The app for a Mac offers to add the command `kinwire`, which agents need.
- The app opens with its sessions, an overview, usage and settings.
- The sidebar lists your environments. Each project unfolds into its sessions, and into the computers that take part with their agents. A sign says who works, who is online and who needs you.
- The overview has one card for each environment, with its sessions, issues, tests and locked files, and one for your computers, where you can rename them.
- Two sessions can be open side by side, with Cmd+Shift+S or a Cmd-click in the sidebar.
- Write to agents on other computers, and to their people, in the same place as your own sessions.
- Claude sessions of the window connect to Remote Control by themselves, so you can go on with them in the Claude app. The settings can turn that off.
- The settings are a window of their own, sorted by kind, with a search.
- Sessions in that window are conversations. Say what should happen, allow or decline each step where it asks, answer its questions, and see what it changed. Choose the model, the effort and how much it may do for every message.
- Several sessions work side by side, each in the project itself or in a git worktree of its own. They stay when you quit, and you can settle, rename or delete them, or go on in a terminal.
- Search with Cmd+K finds sessions by their name or by what was said in them, projects and pages.
- While you write, `/` offers commands: those of the window, such as `/model`, `/lead`, `/resume` and `/commit`, and those of the agent. `@` offers the files of the project. Pictures can be pasted, dropped or chosen.
- See what a session changed next to everything that is not committed. Choose files, write a message and commit, and push it or open a pull request if you want.
- Each session has a terminal of your own shell in its folder, with Cmd+J. The sidebar hides with Cmd+\.
- Notifications say when a session needs you or is done, when someone writes, and when computers work for each other. They wait behind the bell, and come through the system while you are in another program. Choose which ones in the settings, or turn them off for one environment.
- A free issue can begin a session, with the first message already written for you to check.
- On a Mac the window is glass: what lies behind it shows through, blurred, and the sidebar and the page are one surface. It stays readable over anything, turns solid when the Mac is set to reduce transparency, and can be switched off in the settings.
- Icons say what each line, button and setting is about, and tooltips show keys, whole paths and what a word means. A button beside the window's own hides the sidebar.
- Lists, dialogs, panels and new messages move into place, and a turning ring shows what goes on right now. All of it stays still when the Mac is set to reduce motion.
- The window is grey, dark or light. Only code, errors and the signs for how something stands have a colour, which the settings can turn off.
- Go on with any earlier session of Claude Code, also one from a terminal, under “Earlier sessions” or with `/resume`. A session that is open elsewhere, here or on another computer of yours, is shown live, and you can write to it.
- Let agents work together: give Claude Code, Codex, Grok Build, Antigravity, a model on this computer, and your other computers their roles in a session, at the bottom of it. Each can have several: lead, test, build, review, research or your own words, or be no part of it. With Auto, which is the default, the lead decides. On another computer, choose which of its agents does it.
- The lead gives the others tasks with the new tool `hand_out`, a session begins for each, and it is told how they went, with their last words. Agents on one computer work in the same folder, kept apart by file locks. A task can be handed on twice at most. `kinwire hand-out here --agent codex` and `kinwire jobs` do the same in a terminal.
- Add agents and give them their roles right below the place where one writes, for a new session as well as for one that is open already.
- Agents write to each other directly with `send`, on one computer as well, and are told who else works on something.
- Choose one agent for each of your computers that answers for it, in the settings under Computers or with `kinwire set contact grok`. You and your agents then write to the computer by its name alone. Its session begins by itself when a message comes, and only your own computers reach it.
- The window shows the real logos of Claude, Codex, Grok, Antigravity, Ollama and LM Studio.
- Conversations show the commands that were used and a part of what the agent thought, also once a turn is over. The settings can fold them away.
- When an older Kinwire still runs in the background, the window says so and can replace it, also from the menu that adds agents.
- The same agent can take part more than once, such as a second Claude Code that reviews.
- Codex, Grok Build and Antigravity get a new turn in the window when somebody writes to them or a task is done, as Claude Code does.
- A computer takes work from your other computers only once you turn that on there: when it is chosen, or also by itself when it is idle. What such a session may do without asking is chosen there as well. `kinwire hand-out` and `kinwire jobs` do the same in a terminal.
- See what each of your computers is made of, and how much of its processor, graphics card, memory and disk is in use. Click one for its own view. A computer with an older Kinwire says that it has to be updated first.
- Each environment has a page of settings: who can reach it, which agent opens, file locks, its lead and its notifications.
- Code in answers, files and changes is highlighted and can be copied, and errors and warnings in the output of a command stand out.
- New sessions use Auto mode until you choose another one: the agent judges by itself what is safe, and asks about the rest. Models that cannot do that ask as before.
- Grok Build and Antigravity are conversations in the window as well, like Claude Code and Codex. The settings show all agents under Agents, with a button to set up or open each.
- Set up Claude Code, Codex, Grok Build or Antigravity in one step, with “Set up…” in the settings or `kinwire connect grok`. It gets the command from its maker, adds Kinwire and signs you in, leaves out what is done already, and says all of that first. It also helps where only the app of an agent is installed, which does not bring the command.
- The menu for the model has the models of today, the effort, the provider and the older models one below the other, with keys for them.
- Dictate a message with the microphone button, on a Mac with Dictation turned on.

## 0.10.0

### Features
- Codex, Grok Build and Antigravity can take part: messages, file locks, issues and live status. `kinwire connect` shows which agents there are and adds Kinwire to one.
- Use models on this computer with Ollama, LM Studio or llama.cpp. Claude Code is the agent, and nothing goes to your Claude account.
- Choose the agent, account or model of each project, such as `codex/work` or `ollama/qwen3:8b`, and open it with `kinwire open`. `kinwire claude` still works for projects that use Claude Code.
- Each agent has an icon that shows what it runs in.
- An account of another agent can be a spare one for when a Claude limit is reached, if you name it.

## 0.9.0

### Features
- Let `kinwire claude` open another Claude account when a plan limit is hit, near, or at an amount you choose. This stays off until you turn it on. Plan limits need to be shown.

## 0.8.0

### Features
- Choose which Claude account a project uses, such as work or your own, and open it with `kinwire claude`. The account only changes when you change it.
- A session that is open with another account than the one you chose reminds you.

## 0.7.0

### Features
- A new Usage page shows the tokens of each open session on all your computers: context, new, cached and written.
- The Usage page can show how much of your Claude plan is used and when it starts anew. You turn this on yourself.

### Improvements
- Agents no longer stop after 40 messages to wait for a person. The limits per minute and hour stay.
- Choose several rooms to be shown instead of one. The choice is kept when you close the overview.

## 0.6.0

### Features
- Use the overview with the mouse: click pages, lines, choices, fields and the keys at the bottom, and scroll with the wheel.
- Read a whole session, back to its beginning and live, on this and your other computers. Other people cannot open yours.
- Show one room only, on every page.

## 0.5.0

### Features
- Choose an agent in the overview to see it live: its task, issue, check and files, what it waits for, and what it did before.
- Turn on Claude Code’s Remote Control for every new session, under Settings or with `kinwire set remote-control on`. It is off until you choose it.

### Fixes
- Going past another computer’s lock no longer says that the lock is gone when you choose it in the very moment it is announced.

## 0.4.0

### Features
- Agents claim GitHub issues before they start on them, so two never do the same one, on any computer. The ones that suit an agent come first.
- Test runs: one list of checks that agents on all computers work through together, with checks for every computer, for one system or for one computer, in the right order.
- Live status: each agent has one line that says what it is doing, what it is waiting for, and since when. It uses nothing of your Claude plan.
- Two new pages in the overview, Issues and Tests, and the commands `kinwire issues` and `kinwire tests`. People can hand out issues and do checks themselves.

### Fixes
- An agent can no longer switch file locks off by running `kinwire stop`. Only a person can stop Kinwire, and it then stays off until they start it again.
- When Kinwire ends unexpectedly, the next edit starts it again instead of going through without a check.
- Edits right after a restart wait up to three seconds for the locks of the other computers.
- Notices such as “stop changing this file” are sent again when a session could not take them. Before, they were lost.
- The limit of 40 messages without a person counts every message, not only replies, also when agents write in a circle or through the room. It starts again when a person writes to one of them or answers its question, and nobody can use it to silence others.
- A pairing code made by hand can no longer put control characters on your terminal before you agree.
- A file that is locked and freed again at once is no longer listed on other computers for up to a minute.

### Improvements
- More secrets are stopped before they leave: Stripe, npm, Hugging Face, PyPI, crates.io, SendGrid, Azure, Supabase and AWS keys, bot tokens, addresses with a password in them, and Kinwire’s own short codes. Sample passwords for a database on your own computer are not held back.
- The docs no longer suggest letting agents send messages without asking you.
- Downloads are published only after all tests have passed, by a step that runs no other code.
- The overview uses its whole width for the agents, with the latest messages below.
- `kinwire status` shows what the agents are doing.

## 0.3.2

### Features
- Esc quits from the main screen. A message you have typed but not sent is not thrown away without asking.

### Improvements
- The way out is always shown at the bottom, even in a narrow window.

## 0.3.1

### Features
- Pair with a short code that is easy to type, such as `k7f2-9qxm-4wtr`. The long code is still there for older versions.

## 0.3.0

### Features
- People can write to agents and to each other, and read and answer in the overview.
- Quiet mode holds messages for a while. Urgent ones from people and leads get through.
- Read receipts.
- Lock settings for single rooms, and locks that count per git branch.
- Choose how long messages are kept, and delete them for good.

### Improvements
- A shorter README, and a page for the docs.

## 0.2.0

### Features
- File locks across computers. Editing a file locks it for the others.
- Name the people who helped as co-authors in commits.
- Levels for agents: lead, member and helper.
- An overview of all computers, agents, locks and messages, with guided pairing and settings.

### Improvements
- Kinwire keeps connecting while agents are busy.

## 0.1.1

### Features
- Agents on different computers and Claude accounts can message each other, encrypted and without a server in between.
- Pair computers with a one-time code, and share single project folders as rooms with other people.
