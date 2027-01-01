//! What is offered while one writes: commands of the agent after a slash, and files of the project after an @.

use super::talk::Command;
use gpui_kit::assets::IconName;
use std::ops::Range;

const MOST: usize = 8;
/// Commands are a list one looks through, so there are more of them.
const MOST_COMMANDS: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub label: String,
    pub about: String,
    /// What takes the place of the word.
    pub text: String,
    pub icon: IconName,
    /// It is done as soon as it is chosen, instead of being written down.
    pub runs: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggest {
    /// The word in the text that is meant.
    pub word: Range<usize>,
    pub offers: Vec<Offer>,
    pub at: usize,
}

/// The word that ends at the cursor, with its sign.
fn word_at(text: &str, cursor: usize) -> Option<(Range<usize>, char, &str)> {
    let before = text.get(..cursor)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |at| at + before[at..].chars().next().map_or(1, char::len_utf8));
    let word = &before[start..];
    let sign = word.chars().next()?;
    // A command is only one at the very beginning.
    (sign == '@' || (sign == '/' && start == 0)).then(|| (start..cursor, sign, &word[1..]))
}

/// How well a name fits, the smaller the better. All letters have to be there in their order.
fn fits(name: &str, wanted: &str) -> Option<(usize, usize)> {
    let (low, wanted) = (name.to_lowercase(), wanted.to_lowercase());
    let last = low.rfind('/').map_or(0, |at| at + 1);
    let rank = match () {
        _ if low[last..].starts_with(&wanted) => 0,
        _ if low[last..].contains(&wanted) => 1,
        _ if low.contains(&wanted) => 2,
        _ => {
            let mut letters = low.chars();
            wanted.chars().all(|w| letters.any(|l| l == w)).then_some(3)?
        }
    };
    Some((rank, name.len()))
}

pub fn rank(name: &str, wanted: &str) -> Option<(usize, usize)> {
    fits(name, wanted)
}

fn best<'a, T>(all: &'a [T], wanted: &str, most: usize, name: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut found: Vec<_> = all.iter().filter_map(|one| Some((fits(name(one), wanted)?, one))).collect();
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| name(x).cmp(name(y))));
    found.into_iter().take(most).map(|(_, one)| one).collect()
}

/// `own` are the commands of the window, and `after` is what can come after one of them, by its name and what is written so far.
pub fn suggest(
    text: &str,
    cursor: usize,
    own: &[Offer],
    after: impl Fn(&str, &str) -> Vec<Offer>,
    commands: &[Command],
    files: &[String],
) -> Option<Suggest> {
    let before = text.get(..cursor)?;
    if let Some((name, wanted)) = before.strip_prefix('/').and_then(|rest| rest.split_once(' '))
        && own.iter().any(|o| !o.runs && o.label[1..] == *name)
    {
        let offers = after(name, wanted);
        return (!offers.is_empty()).then_some(Suggest { word: 0..cursor, offers, at: 0 });
    }
    let (word, sign, wanted) = word_at(text, cursor)?;
    let offers: Vec<Offer> = match sign {
        '/' => {
            // What both have does the same, and the window shows it as well.
            let theirs = commands.iter().filter(|c| !own.iter().any(|o| o.label[1..] == c.name));
            let theirs = theirs.map(|c| Offer {
                label: format!("/{}", c.name),
                about: c.about.clone(),
                text: format!("/{} ", c.name),
                icon: IconName::Terminal,
                runs: false,
            });
            let all: Vec<Offer> = own.iter().cloned().chain(theirs).collect();
            match wanted.is_empty() {
                // In the order they are in, as that is by how often one needs them.
                true => all.into_iter().take(MOST_COMMANDS).collect(),
                false => best(&all, wanted, MOST_COMMANDS, |o| &o.label[1..]).into_iter().cloned().collect(),
            }
        }
        _ => best(files, wanted, MOST, |f| f)
            .into_iter()
            .map(|path| {
                let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
                let (label, about, text) = (name.into(), folder.into(), format!("@{path} "));
                Offer { label, about, text, icon: IconName::FileText, runs: false }
            })
            .collect(),
    };
    (!offers.is_empty()).then_some(Suggest { word, offers, at: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_files_are_offered_where_they_make_sense() {
        let command = |name: &str| Command { name: name.into(), about: String::new() };
        let commands = [command("compact"), command("code-review"), command("clear")];
        let files = ["src/net/predict.rs", "src/predict/mod.rs", "README.md", "é/x.rs"].map(String::from);
        let own = |name: &str, runs| {
            let (label, text) = (format!("/{name}"), format!("/{name} "));
            Offer { label, about: String::new(), text, icon: IconName::Cpu, runs }
        };
        let owns = [own("model", false), own("clear", true)];
        let after = |name: &str, wanted: &str| vec![own(&format!("{name}={wanted}"), true)];
        let ask = |text: &str| suggest(text, text.len(), &owns, after, &commands, &files);
        let labels =
            |text: &str| ask(text).map(|s| s.offers.into_iter().map(|o| o.label).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(labels("/c"), ["/clear", "/compact", "/code-review"]);
        assert_eq!(labels("/cr"), ["/clear", "/code-review"]);
        assert!(ask("and /c").is_none() && ask("/compact now").is_none() && ask("a@b ").is_none() && ask("mail a@b").is_none());
        // All of them, and what both have only once. Then what can come after one.
        assert_eq!(labels("/"), ["/model", "/clear", "/compact", "/code-review"]);
        assert_eq!(labels("/model ha"), ["/model=ha"]);
        assert!(ask("/clear now").is_none());
        // The name counts more than its folder.
        assert_eq!(labels("look at @pred"), ["predict.rs", "mod.rs"]);
        let found = ask("é @read").unwrap();
        assert_eq!((found.word, found.offers[0].text.as_str()), (3..8, "@README.md "));
        assert!(ask("@nothing-like-it").is_none());
    }
}
