//! Keeping sessions within reach, and getting rid of them: favourites, those that were settled, and those that Claude Code
//! keeps itself.

use super::parts;
use super::talk::past::{self, Past};
use super::{Front, Shell};
use crate::providers;
use anyhow::{Context as _, Result};
use gpui_kit::{AnyElement, AppContext as _, Context, IntoElement as _, Window, assets::IconName};
use std::path::{Path, PathBuf};

/// Puts files where the system keeps what was deleted, from where a person can take them back.
#[cfg(target_os = "macos")]
fn to_trash(path: &Path) -> Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let text = path.to_str().context("it has a name that the system does not take")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    let moved = NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None);
    moved.map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))
}

#[cfg(not(target_os = "macos"))]
fn to_trash(path: &Path) -> Result<()> {
    let out = std::process::Command::new("gio").arg("trash").arg("--").arg(path).stdin(std::process::Stdio::null()).output();
    let out = out.context("the program gio is needed to put it into the trash")?;
    anyhow::ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(())
}

/// All of them, or the first that did not go. With `gone`, they are deleted for good, as tests have no trash.
fn away(files: &[PathBuf], gone: bool) -> Result<()> {
    for file in files.iter().filter(|f| f.exists()) {
        match gone {
            true if file.is_dir() => std::fs::remove_dir_all(file)?,
            true => std::fs::remove_file(file)?,
            false => to_trash(file)?,
        }
    }
    Ok(())
}

impl Shell {
    pub(super) fn favour_talk(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(talk) = self.chats.talk_mut(id) {
            talk.thread.favourite = !talk.thread.favourite;
        }
        self.save(id);
        cx.notify();
    }

    /// Whether Claude Code keeps what was said in it as well, so that it would still be one of the earlier sessions.
    pub(super) fn is_kept_elsewhere(&self, id: &str) -> bool {
        let thread = self.chats.talk(id).map(|t| &t.thread);
        thread.is_some_and(|t| {
            t.session.is_some() && providers::parse(&t.login).is_ok_and(|l| l.provider.is_claude() || l.provider.is_local())
        })
    }

    /// Deletes what Claude Code keeps of a session. The conversation itself is deleted by whoever calls this.
    pub(super) fn forget_kept(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk(id) else { return };
        let Some(session) = talk.thread.session.clone() else { return };
        // A model on this computer has its sessions where the usual account has them.
        let login = match providers::parse(&talk.thread.login) {
            Ok(login) if login.provider.is_claude() => talk.thread.login.clone(),
            _ => String::new(),
        };
        let turn = talk.one_at_a_time.clone();
        let gone = self.chats.engine.stand_in.is_some();
        self.chats.past.iter_mut().for_each(|past| past.retain(|p| p.session != session));
        let done = cx.background_spawn(async move {
            // Its program writes down the end of it first.
            let _turn = turn.lock_owned().await;
            away(&past::files_of(&login, &session), gone)
        });
        self.tell_if_kept(done, cx);
    }

    fn tell_if_kept(&self, done: gpui_kit::Task<Result<()>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Err(error) = done.await {
                super::reach(&this, cx, |this, _, cx| {
                    this.say(false, format!("Claude Code still has it: {error:#}"));
                    cx.notify();
                })
                .await;
            }
        })
        .detach();
    }

    /// Asks before these earlier sessions go. Those that are open in another program stay.
    pub(super) fn ask_to_forget(&mut self, sessions: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let open = |p: &Past| {
            let agents = self.brain.data.iter().flat_map(|d| &d.agents);
            agents.into_iter().any(|a| a.session.as_deref() == Some(p.session.as_str()))
        };
        let all: Vec<Past> = self.chats.past.iter().flatten().filter(|p| sessions.contains(&p.session)).cloned().collect();
        let free: Vec<Past> = all.iter().filter(|p| !open(p)).cloned().collect();
        if free.is_empty() {
            self.say(false, "It is still open in another program. Close it there first".into());
            return cx.notify();
        }
        let back = match &self.front {
            Some(Front::Search(palette)) => palette.earlier(),
            _ => None,
        };
        self.front = Some(Front::Forget(free, back));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn forget(&mut self, all: &[Past], back: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = all.iter().flat_map(Past::files).collect();
        let gone = self.chats.engine.stand_in.is_some();
        let done = cx.background_spawn(async move { away(&files, gone) });
        self.chats.past.iter_mut().for_each(|past| past.retain(|p| !all.iter().any(|a| a.session == p.session)));
        self.front = None;
        match back {
            // One after the other can go without beginning anew. What is being deleted must not be found again meanwhile.
            Some(folder) => self.earlier_again(folder, window, cx),
            None => self.focus_back(window, cx),
        }
        self.tell_if_kept(done, cx);
        cx.notify();
    }

    /// Asks before every settled session of an environment goes.
    pub(super) fn ask_to_clear(&mut self, name: &str, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.front = Some(Front::Clear(name.into(), ids));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn clear_settled(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        for id in ids {
            // One can have been brought back while the question stood there.
            if self.chats.talk(id).is_some_and(|t| t.thread.settled && !t.runs()) {
                self.delete_talk(id, window, cx);
            }
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    pub(super) fn star(&self, id: &str, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let (icon, name) = match on {
            true => (IconName::StarOff, "Remove from favourites"),
            false => (IconName::Star, "Add to favourites"),
        };
        let to = id.to_string();
        let button = parts::icon_button(format!("star-{id}"), icon, name);
        let button = button.on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.favour_talk(&to, cx);
        }));
        button.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_named_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (file, folder, other) = (dir.path().join("a.jsonl"), dir.path().join("a"), dir.path().join("b.jsonl"));
        std::fs::create_dir(&folder).unwrap();
        for path in [&file, &other, &folder.join("more")] {
            std::fs::write(path, "x").unwrap();
        }
        away(&[file.clone(), folder.clone(), dir.path().join("never-there")], true).unwrap();
        assert!(!file.exists() && !folder.exists() && other.exists());
    }
}
