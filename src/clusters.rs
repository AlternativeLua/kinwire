//! Several computers of one person under one name. Whoever gives it work does not choose between them: the one that has the least to
//! do gets it. Each of them still decides for itself whether it takes work at all.

use crate::guard;
use crate::jobs::{ANY, HERE, Helper};
use crate::node::{Node, lock};
use crate::wire::Invite;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

const SETTING: &str = "clusters";
const MOST: usize = 20;
/// With one code.
pub const MOST_INVITED: usize = 20;

/// As others see it, with the names that its computers have now.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cluster {
    pub name: String,
    pub computers: Vec<String>,
}

/// As it is kept: computers can be given another name, and their keys stay.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    name: String,
    keys: Vec<String>,
}

/// The one that should do it: an idle one first, then the one with the least to do. `open` counts the tasks that a computer has from
/// here. Otherwise why none of them can.
fn choose<'a>(all: &'a [Helper], of: &Cluster, room: &str, open: impl Fn(&str) -> usize) -> std::result::Result<&'a str, String> {
    let those = || all.iter().filter(|h| of.computers.contains(&h.name));
    let able = those().filter(|h| h.trouble(room).is_none());
    if let Some(best) = able.min_by_key(|h| (open(&h.name), !h.idle)) {
        return Ok(&best.name);
    }
    let why: Vec<String> = those().filter_map(|h| Some(format!("{} {}", h.name, h.trouble(room)?))).collect();
    Err(match why.is_empty() {
        true => "it has no computers that are paired and not paused".into(),
        false => why.join("; "),
    })
}

impl Node {
    fn kept_clusters(&self) -> Result<Vec<Kept>> {
        let text = lock(&self.0.store).setting(SETTING)?.unwrap_or_default();
        Ok(serde_json::from_str(&text).unwrap_or_default())
    }

    fn keep_clusters(&self, all: &[Kept]) -> Result<()> {
        lock(&self.0.store).set(SETTING, &serde_json::to_string(all)?)
    }

    pub fn clusters(&self) -> Result<Vec<Cluster>> {
        let kept = self.kept_clusters()?;
        if kept.is_empty() {
            return Ok(Vec::new());
        }
        let peers = lock(&self.0.store).peers()?;
        let name = |key: &String| peers.iter().find(|p| p.mine && p.id.to_string() == *key).map(|p| p.name.clone());
        Ok(kept.into_iter().map(|c| Cluster { computers: c.keys.iter().filter_map(name).collect(), name: c.name }).collect())
    }

    /// Makes one, or gives one that is there other computers.
    pub fn save_cluster(&self, name: &str, computers: &[String]) -> Result<()> {
        ensure!(guard::is_slug(name), "the name of a cluster can use a-z, 0-9, - and _, up to 32 characters");
        ensure!(name != ANY && name != HERE && name != "all", "a cluster cannot be called {name}");
        let peers = lock(&self.0.store).peers()?;
        // Work is given to either of them by name.
        let taken = self.device()? == name || peers.iter().any(|p| p.name == name);
        ensure!(!taken, "a computer is called {name} already");
        let mut keys: Vec<String> = Vec::new();
        for computer in computers {
            let Some(peer) = peers.iter().find(|p| p.name == *computer) else {
                bail!("there is no other computer called {computer}")
            };
            ensure!(peer.mine, "{computer} belongs to {}, and a cluster has only your own computers", peer.person);
            let key = peer.id.to_string();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        let mut all = self.kept_clusters()?;
        match all.iter_mut().find(|c| c.name == name) {
            Some(known) => known.keys = keys,
            None => {
                ensure!(all.len() < MOST, "there are {MOST} clusters already");
                all.push(Kept { name: name.into(), keys });
            }
        }
        self.keep_clusters(&all)
    }

    /// Its computers stay paired.
    pub fn remove_cluster(&self, name: &str) -> Result<()> {
        let mut all = self.kept_clusters()?;
        let before = all.len();
        all.retain(|c| c.name != name);
        ensure!(all.len() < before, "there is no cluster called {name}");
        self.keep_clusters(&all)
    }

    /// One code for several computers of this person. Each that joins with it is paired, and becomes a part of the cluster.
    pub async fn invite_to_cluster(&self, name: &str, count: usize, minutes: i64) -> Result<Invite> {
        ensure!((1..=MOST_INVITED).contains(&count), "one code can add 1 to {MOST_INVITED} computers");
        ensure!(self.kept_clusters()?.iter().any(|c| c.name == name), "there is no cluster called {name}");
        let invite = self.invite(true, Vec::new(), minutes).await?;
        // Each use takes one of them away, as with any other invite.
        lock(&self.0.invites).extend(std::iter::repeat_n(invite.clone(), count - 1));
        lock(&self.0.joins).push((invite.secret, name.into()));
        Ok(invite)
    }

    /// A computer was paired with this invite.
    pub(crate) fn joined_cluster(&self, secret: &[u8; 16], key: &str) -> Result<()> {
        let of = lock(&self.0.joins).iter().find(|(s, _)| s == secret).map(|(_, name)| name.clone());
        let Some(name) = of else { return Ok(()) };
        let mut all = self.kept_clusters()?;
        if let Some(cluster) = all.iter_mut().find(|c| c.name == name && !c.keys.iter().any(|k| k == key)) {
            cluster.keys.push(key.into());
        }
        self.keep_clusters(&all)
    }

    /// Which computer of this cluster is to do something, or nothing where no cluster is called that.
    pub(crate) fn one_of_cluster(&self, name: &str, room: &str) -> Result<Option<String>> {
        let Some(cluster) = self.clusters()?.into_iter().find(|c| c.name == name) else { return Ok(None) };
        let jobs = self.jobs()?;
        let open = |computer: &str| jobs.iter().filter(|j| !j.here && j.to == computer && !j.is_over()).count();
        match choose(&self.helpers()?, &cluster, room, open) {
            Ok(computer) => Ok(Some(computer.into())),
            Err(why) => bail!("no computer of the cluster {name} can take it now: {why}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_one_with_the_least_to_do_gets_it() {
        let helper = |name: &str, idle: bool, online: bool| Helper {
            name: name.into(),
            online,
            helps: "idle".into(),
            open: true,
            idle,
            rooms: vec!["game".into()],
            ..Helper::default()
        };
        let all = [helper("a", false, true), helper("b", true, true), helper("c", true, false), helper("other", true, true)];
        let of = |names: &[&str]| Cluster { name: "rack".into(), computers: names.iter().map(|n| n.to_string()).collect() };
        assert_eq!(choose(&all, &of(&["a", "b", "c"]), "game", |_| 0), Ok("b"));
        // One that has a task from here already comes after one that only is not idle.
        assert_eq!(choose(&all, &of(&["a", "b", "c"]), "game", |name| usize::from(name == "b")), Ok("a"));
        assert!(choose(&all, &of(&["c"]), "game", |_| 0).unwrap_err().contains("c is not connected"));
        assert!(choose(&all, &of(&["a"]), "site", |_| 0).unwrap_err().contains("no folder"));
        assert!(choose(&all, &of(&[]), "game", |_| 0).unwrap_err().contains("no computers"));
    }
}
