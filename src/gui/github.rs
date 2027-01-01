//! GitHub in the window: the pull request of a session, the sign-in, and getting a repository to work on.

use super::layers::small_icon;
use super::parts::{self, Mark, Tipped as _};
use super::talk::hub::{self, Pull, Repo, Went};
use super::{Front, Shell, reach, start, theme};
use crate::gui::terminal::pty::Launch;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathPromptOptions, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often it is asked about a pull request that somebody looks at, and how often while its checks run.
const LATER: Duration = Duration::from_secs(90);
const SOON: Duration = Duration::from_secs(25);

/// What is known of the branch in a folder.
#[derive(Default)]
pub struct Known {
    pub pull: Option<Pull>,
    problem: String,
    asked: Option<Instant>,
    asks: bool,
}

#[cfg(feature = "gui-preview")]
impl From<Pull> for Known {
    fn from(pull: Pull) -> Self {
        Self { pull: Some(pull), ..Self::default() }
    }
}

/// Whether somebody is signed in.
#[derive(Debug, Clone, PartialEq)]
pub enum Signed {
    In(String),
    Out,
    /// There is no `gh` here, or it does not answer.
    Problem(String),
}

/// A repository that is being chosen.
pub struct Cloning {
    search: Entity<InputState>,
    repos: Option<Result<Vec<Repo>, String>>,
    into: PathBuf,
    /// The one that is on its way.
    gets: Option<String>,
    problem: String,
}

impl Cloning {
    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        format!("clone into {}, {:?}", start::name_of(&self.into), self.problem)
    }
}

fn mark_of(went: Went) -> Mark {
    match went {
        Went::Runs => Mark::Works,
        Went::Good => Mark::Good,
        Went::Bad => Mark::Bad,
        Went::Left => Mark::Empty,
    }
}

impl Shell {
    /// Looks at the pull request of the open session, if it was not looked at just now.
    pub(super) fn look_at_pull(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(folder) = self.open_talk().map(|t| t.thread.place().to_path_buf()) else { return };
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        // The main branch has none, so GitHub is not asked about it.
        if self.chats.branches.get(&folder).is_none_or(|branch| super::commit::is_main(branch)) {
            self.chats.pulls.remove(&folder);
            return;
        }
        let known = self.chats.pulls.entry(folder.clone()).or_default();
        let wait = if known.pull.as_ref().is_some_and(|p| p.went() == Some(Went::Runs)) { SOON } else { LATER };
        if known.asks || !now && known.asked.is_some_and(|at| at.elapsed() < wait) {
            return;
        }
        (known.asks, known.asked) = (true, Some(Instant::now()));
        let (place, path) = (folder.clone(), self.path.clone());
        let found = cx.background_spawn(async move { hub::pull(&place, path.as_deref()) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, _, cx| {
                let known = this.chats.pulls.entry(folder).or_default();
                known.asks = false;
                match found {
                    Ok(pull) => (known.pull, known.problem) = (pull, String::new()),
                    // What was known stays, as the network can be away for a moment.
                    Err(error) => known.problem = super::pages::sentence(&format!("{error:#}")),
                }
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    pub(super) fn open_pull(&self) -> Option<&Pull> {
        self.chats.pulls.get(self.open_talk()?.thread.place())?.pull.as_ref()
    }

    /// Beside the name of a session: its pull request, and how the checks stand.
    pub(super) fn pull_sign(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let known = self.chats.pulls.get(self.open_talk()?.thread.place())?;
        let pull = known.pull.as_ref()?;
        // Then this is how it stood the last time.
        let old = if known.problem.is_empty() { String::new() } else { format!("\n{}", known.problem) };
        let mark = pull.went().filter(|_| pull.is_open()).map(|went| parts::mark(mark_of(went)));
        let sign = div()
            .id("pull")
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(24.0))
            .rounded(theme::corner(8.0))
            .occlude()
            .hover(|sign| sign.bg(theme::hover()))
            .font_weight(gpui_kit::FontWeight::NORMAL)
            .child(small_icon(IconName::GitPullRequest))
            .child(parts::muted(format!("#{}", pull.number)))
            .children(mark)
            .tipped(format!("{}\n{}\n{}{old}", pull.title, pull.state_words(), pull.checks_words()))
            .on_click(cx.listener(|this, _, _, cx| {
                let shown = !this.hide_web() && this.chats.changes && this.chats.shows_pull;
                (this.chats.changes, this.chats.shows_pull) = (!shown, true);
                this.look_at_pull(true, cx);
                cx.notify();
            }));
        Some(sign.test_support().into_any_element())
    }

    /// Puts this into the message. The person sends it, as parts of it can be from others.
    fn hand_to_agent(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = text {
            self.put_in_message(&text, window, cx);
        }
    }

    /// Everything about a pull request, in the panel beside the session.
    pub(super) fn pull_page(&self, pull: &Pull, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let head = |text: &'static str, button: Option<gpui_kit::component::button::Button>| {
            let line = div().flex().items_center().justify_between().px_4().pt_4().pb_1();
            line.child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(text)).children(button).into_any_element()
        };
        let link = pull.link.clone();
        let open = parts::icon_button("open-pull", IconName::ExternalLink, "Open it on GitHub")
            .on_click(move |_, _, cx: &mut App| parts::open_page(&link, cx));
        let title = div().flex().items_start().gap_2().px_4().pt_2();
        let title = title.child(div().flex_1().min_w_0().child(parts::text("pull-title", pull.title.clone()))).child(open);
        let about = parts::muted(format!("#{}, {}", pull.number, pull.state_words().to_lowercase())).px_4();
        let mut out = vec![title.into_any_element(), about.into_any_element()];
        let fix = pull.ask_about_checks().filter(|_| pull.is_open()).map(|_| {
            let button = parts::text_button("fix-checks", "Ask to fix it").icon(IconName::Wrench);
            button.tooltip("Writes what failed into your message, for the agent").on_click(cx.listener(|this, _, window, cx| {
                let text = this.open_pull().and_then(Pull::ask_about_checks);
                this.hand_to_agent(text, window, cx);
            }))
        });
        out.push(head("Checks", fix));
        out.push(parts::muted(pull.checks_words()).px_4().pb_1().into_any_element());
        for (n, check) in pull.checks.iter().enumerate() {
            let link = check.link.clone();
            let row = parts::row(("check", n), false).mx_2().min_h(px(28.0)).child(parts::lead(parts::mark(mark_of(check.went))));
            let row = row.child(div().flex_1().min_w_0().truncate().child(check.name.clone()));
            let row = row.when(!link.is_empty(), |row| row.on_click(move |_, _, cx: &mut App| parts::open_page(&link, cx)));
            out.push(row.test_support().into_any_element());
        }
        let look = pull.ask_about_remarks().filter(|_| pull.is_open()).map(|_| {
            let button = parts::text_button("fix-remarks", "Ask to answer").icon(IconName::MessageCircle);
            button.tooltip("Writes them into your message, for the agent").on_click(cx.listener(|this, _, window, cx| {
                let text = this.open_pull().and_then(Pull::ask_about_remarks);
                this.hand_to_agent(text, window, cx);
            }))
        });
        out.push(head("Open comments", look));
        if pull.remarks.is_empty() {
            out.push(parts::muted("None").px_4().into_any_element());
        }
        for (n, remark) in pull.remarks.iter().enumerate() {
            let link = remark.link.clone();
            let place = if remark.place.is_empty() { remark.by.clone() } else { format!("{}, {}", remark.by, remark.place) };
            let go = parts::icon_button(("open-remark", n), IconName::ExternalLink, "Open it on GitHub");
            let go = go.on_click(move |_, _, cx: &mut App| parts::open_page(&link, cx));
            let top = div().flex().items_center().gap_2().child(parts::muted(place).flex_1().min_w_0().truncate());
            let top = top.when(!remark.link.is_empty(), |top| top.child(go));
            let words = super::chat_view::markdown(("remark", n), &remark.text);
            let card = div().mx_4().mt_2().px_3().py_2().rounded(theme::corner(10.0)).bg(theme::raised()).child(top).child(words);
            out.push(card.into_any_element());
        }
        out
    }

    pub(super) fn look_at_github(&mut self, cx: &mut Context<Self>) {
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        let path = self.path.clone();
        let found = cx.background_spawn(async move { hub::who(path.as_deref()) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, _, cx| {
                this.chats.github = Some(match found {
                    Ok(Some(name)) => Signed::In(name),
                    Ok(None) => Signed::Out,
                    Err(error) => Signed::Problem(format!("{error:#}")),
                });
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// What the settings say about it, each with the words it is found by.
    pub(super) fn github_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        let (sign, word) = match &self.chats.github {
            None => (Mark::Works, "Looking…".to_string()),
            Some(Signed::In(name)) => (Mark::Good, format!("Signed in as {name}")),
            Some(Signed::Out) => (Mark::Empty, "Not signed in".into()),
            Some(Signed::Problem(why)) => (Mark::Bad, super::pages::sentence(why)),
        };
        let action = match &self.chats.github {
            Some(Signed::Problem(why)) if why.contains("cli.github.com") => {
                let get = parts::text_button("get-gh", "Get it").icon(IconName::ExternalLink);
                Some(get.on_click(|_, _, cx: &mut App| cx.open_url("https://cli.github.com")))
            }
            Some(Signed::Out | Signed::Problem(_)) => {
                let go = parts::text_button("github-sign-in", "Sign in…").icon(IconName::SquareTerminal);
                let go = go.tooltip("GitHub’s own program asks you in a terminal, and opens your browser");
                Some(go.on_click(cx.listener(|this, _, window, cx| this.sign_in_to_github(window, cx))))
            }
            _ => None,
        };
        let about = "Kinwire asks GitHub through its own program gh, and never sees your password or token.";
        let words = div().flex().flex_col().flex_1().min_w_0().child("Account");
        let words = words.child(parts::muted(about).text_size(theme::letters(12.0)).line_height(theme::letters(17.0)));
        let row = parts::row("github-account", false)
            .py_2()
            .child(parts::lead(parts::icon(IconName::CircleUserRound)).self_start().h(px(20.0)));
        let row = row.child(words).child(parts::state(sign, word).max_w(px(260.0))).children(action);
        let add = parts::text_button("clone", "Get a repository…").icon(IconName::FolderGit2);
        let add = add.on_click(cx.listener(|this, _, window, cx| this.ask_to_clone(window, cx)));
        vec![
            (format!("GitHub account sign in {about}"), row.test_support().into_any_element()),
            (
                "clone get a repository project GitHub".into(),
                div().flex().pt_1().ml(px(-parts::INSET)).child(add).into_any_element(),
            ),
        ]
    }

    fn sign_in_to_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let args = ["auth", "login", "--hostname", "github.com", "--git-protocol", "https", "--web"];
        let folder = std::env::home_dir().unwrap_or_else(|| "/".into());
        let launch = Launch { program: "gh".into(), args: args.map(Into::into).into(), folder, path: self.path.clone() };
        self.front = None;
        self.chats.github = None;
        self.open_session(launch, "", window, cx);
    }

    pub(super) fn ask_to_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search yours, or write owner/name"));
        cx.subscribe_in(&search, window, |this, search, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let wanted = search.read(cx).value().to_string();
                let first = this.repos_for(&wanted).first().map(|r| r.name.clone());
                match hub::name_in(&wanted).or(first) {
                    Some(name) => this.clone_repo(name, window, cx),
                    None => cx.notify(),
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        search.update(cx, |search, cx| search.focus(window, cx));
        // Beside the projects there are already.
        let beside = self.rooms().into_iter().find_map(|(_, path)| path.parent().map(PathBuf::from)).filter(|p| p.is_dir());
        let into = beside.or_else(std::env::home_dir).unwrap_or_else(|| "/".into());
        let tries = self.chats.engine.stand_in.is_some();
        let repos = tries.then(|| {
            let repo = |name: &str, about: &str, private| Repo { name: name.into(), about: about.into(), private };
            Ok(vec![repo("ann/game", "Jump and run with friends", true), repo("ann/site", "", false)])
        });
        self.front = Some(Front::Clone(Cloning { search, repos, into, gets: None, problem: String::new() }));
        cx.notify();
        if tries {
            return;
        }
        let path = self.path.clone();
        let found = cx.background_spawn(async move { hub::repos(path.as_deref()).map_err(|error| format!("{error:#}")) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, _, cx| {
                if let Some(Front::Clone(cloning)) = &mut this.front {
                    cloning.repos = Some(found);
                }
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    fn repos_for(&self, wanted: &str) -> Vec<Repo> {
        let Some(Front::Clone(Cloning { repos: Some(Ok(all)), .. })) = &self.front else { return Vec::new() };
        let words: Vec<String> = wanted.to_lowercase().split_whitespace().map(String::from).collect();
        let fits = |r: &&Repo| {
            let text = format!("{} {}", r.name, r.about).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        all.iter().filter(fits).take(40).cloned().collect()
    }

    fn clone_repo(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let (tries, path) = (self.chats.engine.stand_in.is_some(), self.path.clone());
        let Some(Front::Clone(cloning)) = &mut self.front else { return };
        if cloning.gets.is_some() {
            return;
        }
        (cloning.gets, cloning.problem) = (Some(name.clone()), String::new());
        let into = cloning.into.clone();
        let done = cx.background_spawn(async move {
            anyhow::ensure!(!tries, "Nothing is fetched in a preview");
            hub::clone(&name, &into, path.as_deref())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            reach(&this, cx, |this, window, cx| {
                match done {
                    Ok(folder) => {
                        this.say(true, format!("{} is ready", start::name_of(&folder)));
                        // Whoever closed the dialog meanwhile is not taken away from where they are.
                        if matches!(this.front, Some(Front::Clone(_))) {
                            this.new_session(window, cx);
                            this.set_project(Some(folder), cx);
                        }
                    }
                    Err(error) => match &mut this.front {
                        Some(Front::Clone(cloning)) => {
                            (cloning.gets, cloning.problem) = (None, super::pages::sentence(&format!("{error:#}")));
                        }
                        _ => this.say(false, super::pages::sentence(&format!("{error:#}"))),
                    },
                }
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    fn choose_where(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Put it in here".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            reach(&this, cx, |this, _, cx| {
                if let (Some(Front::Clone(cloning)), Some(into)) = (&mut this.front, paths.into_iter().next()) {
                    cloning.into = into;
                }
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    pub(super) fn clone_dialog(&self, cloning: &Cloning, cx: &mut Context<Self>) -> Div {
        let wanted = cloning.search.read(cx).value().to_string();
        let found = self.repos_for(&wanted);
        let named = hub::name_in(&wanted).filter(|name| !found.iter().any(|r| r.name == *name));
        let named = named.map(|name| Repo { name, about: "From GitHub".into(), private: false });
        let busy = cloning.gets.is_some();
        let rows: Vec<AnyElement> = named
            .into_iter()
            .chain(found)
            .map(|repo| {
                let name = repo.name.clone();
                let gets = cloning.gets.as_ref() == Some(&repo.name);
                let sign = if repo.private { IconName::Lock } else { IconName::FolderGit2 };
                let lead = if gets { parts::mark(Mark::Works) } else { div().child(small_icon(sign)) };
                let row = parts::row(SharedString::from(format!("repo-{name}")), false).child(parts::lead(lead));
                let row = row.child(div().flex_none().max_w(px(240.0)).truncate().child(repo.name.clone()));
                let row = row.child(parts::muted(repo.about.clone()).flex_1().min_w_0().truncate());
                let row = row.when(!busy, |row| {
                    row.on_click(cx.listener(move |this, _, window, cx| this.clone_repo(name.clone(), window, cx)))
                });
                row.test_support().into_any_element()
            })
            .collect();
        let note = match (&cloning.repos, rows.is_empty()) {
            (None, _) => Some("Asking GitHub…".to_string()),
            (Some(Err(why)), _) => Some(super::pages::sentence(why)),
            (_, true) => Some("None of yours is called that. Write owner/name to get another one".into()),
            _ => None,
        };
        let problem = (!cloning.problem.is_empty()).then(|| {
            let line = div().flex().items_start().gap_2().pt_3().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
            line.child(div().flex_1().min_w_0().child(cloning.problem.clone()))
        });
        let place = parts::text_button("clone-into", start::short(&cloning.into)).icon(IconName::Folder).disabled(busy);
        let place =
            place.tooltip("Where its folder will be").on_click(cx.listener(|this, _, window, cx| this.choose_where(window, cx)));
        let list = div().id("repos").flex().flex_col().max_h(px(320.0)).overflow_y_scroll().px_2().mx(px(-8.0)).pt_2();
        div()
            .flex()
            .flex_col()
            .child(Input::new(&cloning.search).id("repo-search").aria_label("Repository"))
            .child(list.children(rows))
            .children(note.map(|n| parts::muted(n).pt_2()))
            .children(problem)
            .child(div().flex().items_center().gap_1().pt_4().child(parts::muted("Into")).child(place))
    }
}
