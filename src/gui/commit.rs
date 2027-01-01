//! What a session changed and what is not committed yet, and committing it.

use super::layers::small_icon;
use super::parts::{self, Mark};
use super::talk::git::{self, Commit, Done};
use super::{Front, Place, Shell, reach, theme};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        checkbox::Checkbox,
        input::{InputEvent, Textarea, TextareaState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::{Path, PathBuf};

pub struct Committing {
    folder: PathBuf,
    /// Each file, whether it goes along, and how much changed in it.
    files: Vec<(String, bool, (usize, usize))>,
    message: Entity<TextareaState>,
    branch: String,
    /// The commit is made, and what is left did not work yet.
    made: bool,
    push: bool,
    review: bool,
    busy: bool,
    problem: String,
}

impl Committing {
    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        format!("commit: {:?}, problem: {:?}", self.files, self.problem)
    }
}

/// Reviews are asked for on a branch of its own.
pub fn is_main(branch: &str) -> bool {
    matches!(branch, "main" | "master" | "trunk" | "")
}

/// A path of the session, which counts from where it works, as git names it from the top of the project.
fn from_top(top: &Path, place: &Path, path: &str) -> String {
    let place = place.canonicalize().unwrap_or_else(|_| place.to_path_buf());
    let full = place.join(path);
    full.strip_prefix(top).map_or_else(|_| path.to_string(), |p| p.display().to_string())
}

impl Shell {
    /// Looks at what is not committed where the open session works.
    pub(super) fn look_at_changes(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.open_talk().map(|t| t.thread.place().to_path_buf()) else { return };
        let place = folder.clone();
        let found = cx.background_spawn(async move { git::uncommitted(&place).map_err(|error| format!("{error:#}")) });
        cx.spawn(async move |this, cx| {
            let changes = found.await;
            reach(&this, cx, |this, _, cx| {
                this.chats.uncommitted.insert(folder, changes);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    pub(super) fn toggle_changes(&mut self, cx: &mut Context<Self>) {
        // Where the browser stands, they are out of sight and come back in its place.
        self.chats.changes = self.hide_web() || !self.chats.changes;
        if self.chats.changes {
            self.look_at_changes(cx);
        }
        cx.notify();
    }

    /// Opens the dialog, with the files ticked that this session changed.
    pub(super) fn ask_to_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(talk) = self.open_talk() else { return };
        let folder = talk.thread.place().to_path_buf();
        let own_tree = talk.thread.worktree.is_some();
        let own: Vec<String> = talk.changes(0..talk.thread.items.len()).into_iter().map(|c| c.path).collect();
        let title = talk.thread.title.clone();
        let place = folder.clone();
        let found = cx.background_spawn(async move {
            let all = git::uncommitted(&place)?;
            let top = git::top(&place).unwrap_or_else(|| place.clone());
            let branch = super::talk::store::branch(&place).unwrap_or_default();
            anyhow::Ok((all, own.iter().map(|p| from_top(&top, &place, p)).collect::<Vec<_>>(), branch))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, window, cx| {
                let (all, own, branch) = match found {
                    Ok(found) => found,
                    Err(error) => {
                        this.say(false, format!("{error:#}"));
                        return cx.notify();
                    }
                };
                if all.is_empty() {
                    this.say(true, "Everything is committed already".into());
                    return cx.notify();
                }
                // In the project itself, others can have changed something as well, and that is theirs to commit.
                let files = all.iter().map(|c| (c.path.clone(), own_tree || own.contains(&c.path), c.count())).collect();
                let message = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8).default_value(title));
                cx.subscribe_in(&message, window, |this, _, event, _, cx| {
                    if let (InputEvent::Change, Some(Front::Commit(c))) = (event, &mut this.front) {
                        c.problem.clear();
                        cx.notify();
                    }
                })
                .detach();
                message.update(cx, |message, cx| message.focus(window, cx));
                let problem = String::new();
                let committing =
                    Committing { folder, files, message, branch, made: false, push: false, review: false, busy: false, problem };
                this.front = Some(Front::Commit(committing));
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    fn commit_now(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let Some(Front::Commit(c)) = &mut self.front else { return };
        if c.busy {
            return;
        }
        (c.busy, c.problem) = (true, String::new());
        let files = c.files.iter().filter(|(_, on, _)| *on).map(|(path, ..)| path.clone()).collect();
        let message = c.message.read(cx).value().to_string();
        let what = Commit { folder: c.folder.clone(), files, message, made: c.made, push: c.push, review: c.review, path };
        let done = cx.background_spawn(async move { git::commit(&what) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            reach(&this, cx, |this, _, cx| {
                match done {
                    Ok(Done { problem: Some(problem), .. }) => match &mut this.front {
                        Some(Front::Commit(c)) => (c.busy, c.made, c.problem) = (false, true, problem),
                        _ => this.say(false, problem),
                    },
                    Ok(done) => {
                        this.front = None;
                        if let Some(link) = &done.link {
                            parts::open_page(link, cx);
                        }
                        this.say(true, done.words);
                    }
                    Err(error) => match &mut this.front {
                        Some(Front::Commit(c)) => (c.busy, c.problem) = (false, format!("{error:#}")),
                        _ => this.say(false, format!("{error:#}")),
                    },
                }
                this.look_at_changes(cx);
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    pub(super) fn commit_dialog(&self, c: &Committing, cx: &mut Context<Self>) -> AnyElement {
        let files = c.files.iter().enumerate().map(|(n, (path, on, (more, less)))| {
            let press = cx.listener(move |this, _, _: &mut Window, cx| {
                if let Some(Front::Commit(c)) = this.front.as_mut().filter(|f| !matches!(f, Front::Commit(c) if c.made || c.busy))
                {
                    c.files[n].1 = !c.files[n].1;
                }
                cx.notify();
            });
            let name = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(path.clone());
            let name = if *on { name } else { name.text_color(theme::muted()) };
            parts::row(("commit-file", n), false)
                .min_h(px(28.0))
                .child(parts::mark(if *on { Mark::Good } else { Mark::Empty }))
                .child(parts::told("path", name, path.clone()))
                .child(parts::figures(parts::muted(format!("+{more} −{less}"))))
                .on_click(press)
                .test_support()
        });
        let files: Vec<_> = files.collect();
        let chosen = c.files.iter().filter(|(_, on, _)| *on).count();
        let main = is_main(&c.branch);
        let tick = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Committing, bool)| {
            let press = cx.listener(move |this, on: &bool, _: &mut Window, cx| {
                if let Some(Front::Commit(c)) = &mut this.front {
                    set(c, *on);
                }
                cx.notify();
            });
            Checkbox::new(id).small().checked(on).label(label).on_click(press)
        };
        let push = tick("push", "Push it", c.push || c.review, |c, on| {
            c.push = on;
            c.review &= on;
        });
        let review = tick("review", "Open a pull request", c.review, |c, on| (c.review, c.push) = (on, on || c.push));
        let label = match (c.busy, c.push || c.review) {
            (true, _) => "One moment…",
            _ if c.made => "Push again",
            (_, true) => "Commit and push",
            _ => "Commit",
        };
        let icon = if c.push || c.review || c.made { IconName::CloudUpload } else { IconName::GitCommitHorizontal };
        let go = parts::primary_button("commit-now", label).icon(icon).loading(c.busy).disabled(c.busy || !c.made && chosen == 0);
        let go = go.on_click(cx.listener(|this, _, _, cx| this.commit_now(cx)));
        let problem = (!c.problem.is_empty()).then(|| {
            let line = div().flex().items_start().gap_2().pt_3().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
            line.child(div().flex_1().min_w_0().child(c.problem.clone()))
        });
        let branch = div().flex().items_center().gap_1().pb_3().text_color(theme::muted());
        let branch = branch.child(small_icon(IconName::GitBranch)).child(c.branch.clone());
        div()
            .child(branch)
            .child(Textarea::new(&c.message).aria_label("What this commit does").disabled(c.made))
            .child(
                parts::muted(match c.files.len() {
                    1 => "1 file".to_string(),
                    all => format!("{chosen} of {all} files"),
                })
                .text_size(theme::letters(12.0))
                .pt_4()
                .pb_1(),
            )
            .child(div().id("commit-files").max_h(px(220.0)).overflow_y_scroll().px_2().mx(px(-8.0)).children(files))
            .children(problem)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .pt_6()
                    .child(push)
                    // On the main branch there is nothing to compare with.
                    .when(!main, |foot| foot.child(review))
                    .child(div().flex_1())
                    .child(go),
            )
            .into_any_element()
    }

    /// The terminal below the conversation, in the folder where it works.
    pub(super) fn toggle_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        if !self.chats.drawers.remove(&id) {
            self.chats.drawers.insert(id.clone());
            // It would open unseen behind what takes the place of the conversation in a narrow window.
            if self.wide(window).0 < super::chat_view::ROOM {
                self.chats.web_open.remove(&id);
                self.chats.changes = false;
            }
            self.open_shell(&id, window, cx);
        } else {
            self.focus_back(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_as_git_does() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        std::fs::create_dir(top.join("app")).unwrap();
        assert_eq!(from_top(&top, &dir.path().join("app"), "src/a.rs"), "app/src/a.rs");
        assert_eq!(from_top(&top, dir.path(), "a.rs"), "a.rs");
        assert!(is_main("main") && is_main("") && !is_main("kinwire/fix"));
    }
}
