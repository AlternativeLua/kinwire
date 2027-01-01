//! Commands that an agent gives the person: each has a button that runs it in the terminal of the session, and what came of it
//! goes back into the message with another one.

use super::terminal::Terminal;
use super::{Place, Shell};
use gpui_kit::{Context, Window};

/// How much of what a command wrote goes into a message. The end is what counts.
const MOST_LINES: usize = 200;
const MOST_LETTERS: usize = 16_000;

/// What the agent is told of it, as it cannot see the window.
pub fn hint(shell: &str) -> String {
    let shell = shell.rsplit('/').next().unwrap_or(shell);
    format!(
        "The person reads your answers in the window of Kinwire. Do yourself what you can do yourself. When they have to run a \
         command themselves, for example to sign in, to enter a password or to start something that goes on running, give it in a \
         code block of its own that is marked `sh` and has nothing in it but that command, without a prompt or comments. Such a \
         block has a button that runs it in a terminal in the folder of this session, where their shell is {shell}. They can \
         send you what it wrote with another button."
    )
}

/// The command in a block of code, if that is what the block is.
pub fn command_in(language: &str, code: &str) -> Option<String> {
    let typed = |line: &str| line.trim_start().strip_prefix("$ ").map(String::from);
    let lines: Vec<&str> = code.lines().collect();
    let command = match language.trim().to_lowercase().as_str() {
        "sh" | "bash" | "zsh" | "fish" | "shell" | "terminal" => {
            // Some write a prompt in front of each. Then only those lines are typed, and the rest is what they give back.
            let some: Vec<String> = lines.iter().filter_map(|l| typed(l)).collect();
            if some.is_empty() { lines.join("\n") } else { some.join("\n") }
        }
        "console" | "shell-session" | "shellsession" => lines.iter().filter_map(|l| typed(l)).collect::<Vec<_>>().join("\n"),
        _ => return None,
    };
    let command = command.trim().to_string();
    // In a shell that is not ready yet, a tab would ask for names of files.
    let command = command.replace('\t', "    ");
    // What cannot be seen is not run either.
    (!command.is_empty() && !crate::guard::has_hidden(&command)).then_some(command)
}

/// The end of a long text, by whole lines.
fn end_of(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
    let (mut from, mut letters) = (lines.len(), 0);
    while from > 0 && lines.len() - from < MOST_LINES {
        letters += lines[from - 1].len() + 1;
        if letters > MOST_LETTERS {
            break;
        }
        from -= 1;
    }
    let left = if from > 0 { format!("({from} lines before this)\n") } else { String::new() };
    format!("{left}{}", lines[from..].join("\n"))
}

/// It as a block of code, with a fence that is not in it.
fn fenced(text: &str) -> String {
    let longest = text.lines().map(|l| l.trim_start().chars().take_while(|c| *c == '`').count()).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}\n")
}

impl Shell {
    /// Runs a command of the open conversation in its terminal, where the person sees it and can go on.
    pub(super) fn run_here(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        self.chats.drawers.insert(id.clone());
        self.open_shell(&id, window, cx);
        let view = self.chats.shells.get(&id).map(|(view, _)| view.clone());
        if let Some(Err(why)) = view.map(|view| view.update(cx, |view, cx| view.run(command, cx))) {
            self.say(false, why.into());
        }
        cx.notify();
    }

    /// Puts what the last command wrote into the message, or what is marked in the terminal.
    pub(super) fn add_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Place::Talk(id) = &self.place else { return };
        let Some((view, _)) = self.chats.shells.get(id) else { return };
        let text = end_of(&view.read(cx).output());
        if text.trim().is_empty() {
            self.say(false, "There is nothing in the terminal yet".into());
            return cx.notify();
        }
        self.put_in_message(&format!("From the terminal:\n{}", fenced(&text)), window, cx);
    }
}

impl Terminal {
    /// Types a command and runs it, once the shell is ready for one.
    pub fn run(&mut self, command: &str, cx: &mut Context<Self>) -> Result<(), &'static str> {
        match self.is_busy() {
            None => self.wants = Some(command.into()),
            Some(true) => return Err("Something still runs in the terminal. Wait for it, or end it with Ctrl C"),
            Some(false) => self.type_command(command, cx),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_commands_can_be_run() {
        let found = |language: &str, code: &str| command_in(language, code);
        assert_eq!(found("sh", "gh auth login\n").as_deref(), Some("gh auth login"));
        assert_eq!(found("Bash", "$ npm i\nadded 3\n$ npm start").as_deref(), Some("npm i\nnpm start"));
        assert_eq!(found("console", "$ ls\na.rs").as_deref(), Some("ls"));
        assert!(found("console", "a.rs").is_none() && found("rust", "fn a() {}").is_none() && found("", "ls").is_none());
        assert!(found("sh", " \n").is_none());
        // A letter that nobody sees could make it another command.
        assert_eq!(found("sh", "if x\n\tthen").as_deref(), Some("if x\n    then"));
        assert!(["\u{ad}", "\u{3164}", "\u{e0041}", "\u{2028}", "\r"].iter().all(|c| found("sh", &format!("ls {c}x")).is_none()));
        assert!(found("sh", "ls\u{1b}[2K").is_none() && found("sh", "ls \u{202e}x").is_none());
    }

    #[test]
    fn the_end_of_what_came_out_fits_into_a_message() {
        assert_eq!(end_of("a  \nb\n\n"), "a\nb");
        let long = (0..500).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        let end = end_of(&long);
        assert!(end.starts_with("(300 lines before this)\n300\n") && end.ends_with("\n499"));
        assert_eq!(fenced("a\n```\nb"), "````\na\n```\nb\n````\n");
    }
}
