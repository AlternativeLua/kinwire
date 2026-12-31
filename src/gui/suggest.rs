//! What is offered while one writes: commands of the agent after a slash, and files of the project after an @.

use super::talk::Command;
use std::ops::Range;

const MOST: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub label: String,
    pub about: String,
    /// What takes the place of the word.
    pub text: String,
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

fn best<'a, T>(all: &'a [T], wanted: &str, name: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut found: Vec<_> = all.iter().filter_map(|one| Some((fits(name(one), wanted)?, one))).collect();
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| name(x).cmp(name(y))));
    found.into_iter().take(MOST).map(|(_, one)| one).collect()
}

pub fn suggest(text: &str, cursor: usize, commands: &[Command], files: &[String]) -> Option<Suggest> {
    let (word, sign, wanted) = word_at(text, cursor)?;
    let offers: Vec<Offer> = match sign {
        '/' => best(commands, wanted, |c| &c.name)
            .into_iter()
            .map(|c| Offer { label: format!("/{}", c.name), about: c.about.clone(), text: format!("/{} ", c.name) })
            .collect(),
        _ => best(files, wanted, |f| f)
            .into_iter()
            .map(|path| {
                let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
                Offer { label: name.into(), about: folder.into(), text: format!("@{path} ") }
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
        let ask = |text: &str| suggest(text, text.len(), &commands, &files);
        let labels =
            |text: &str| ask(text).map(|s| s.offers.into_iter().map(|o| o.label).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(labels("/c"), ["/clear", "/compact", "/code-review"]);
        assert_eq!(labels("/cr"), ["/clear", "/code-review"]);
        assert!(ask("and /c").is_none() && ask("/compact now").is_none() && ask("a@b ").is_none() && ask("mail a@b").is_none());
        // The name counts more than its folder.
        assert_eq!(labels("look at @pred"), ["predict.rs", "mod.rs"]);
        let found = ask("é @read").unwrap();
        assert_eq!((found.word, found.offers[0].text.as_str()), (3..8, "@README.md "));
        assert!(ask("@nothing-like-it").is_none());
    }
}
