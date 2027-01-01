use crate::guard::{self, Limit};
use crate::node::{Node, Outcome, QUIET_NOTE, free_name, lock};
use crate::runs::About;
use crate::store::Peer;
use crate::wire::{
    Agent, Answer, Frame, Invite, Level, MAIN, MAX_FRAME, PAIR, PairAnswer, PairRequest, ReadMark, SPEAKS, Status, now, random,
    valid_id,
};
use anyhow::{Context, Result, bail, ensure};
use iroh::endpoint::{Connection, Incoming, QuicTransportConfig, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

const ANSWER_WAIT: Duration = Duration::from_secs(5);
const DIAL_WAIT: Duration = Duration::from_secs(12);
const FIRST_PAUSE: Duration = Duration::from_millis(500);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A connection that held this long was a good one, so the next call may follow at once.
const STEADY: Duration = Duration::from_secs(10);
const PAIR_WAIT: Duration = Duration::from_secs(5);
const MEASURE_AGAIN: Duration = Duration::from_secs(4);
const MAX_CONNECTIONS: usize = 3;
const MAX_PAIRING: usize = 32;
const MAX_AGENTS: usize = 30;
const MAX_FILES: usize = 20;
const NOT_PAIRED: u32 = 403;

#[derive(Debug, Clone)]
pub enum Network {
    /// Finds computers anywhere, with iroh's public relays when no direct path exists.
    Public,
    /// Only addresses learned while pairing: same network, VPN or Tailscale. Contacts no third party.
    Direct,
    /// Like `Direct`, plus the user's own relay for computers with no direct path.
    Relay(RelayUrl),
}

impl Network {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "public" => Ok(Self::Public),
            "direct" => Ok(Self::Direct),
            url if url.starts_with("https://") => Ok(Self::Relay(url.parse().context("that relay address is not valid")?)),
            _ => bail!("network is `public`, `direct`, or the https:// address of your own iroh relay"),
        }
    }

    pub async fn bind(&self, key: SecretKey, port: u16) -> Result<Endpoint> {
        let build = |port: u16| {
            let builder = match self {
                Self::Public => Endpoint::builder(presets::N0),
                Self::Direct => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
                Self::Relay(url) => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::custom([url.clone()])),
            };
            let transport = QuicTransportConfig::builder()
                .max_concurrent_bidi_streams(VarInt::from_u32(16))
                .max_concurrent_uni_streams(VarInt::from_u32(0))
                .build();
            anyhow::Ok(
                builder
                    .secret_key(key.clone())
                    .alpns(vec![MAIN.to_vec()])
                    .transport_config(transport)
                    .bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?,
            )
        };
        // Keeping the port means addresses learned earlier still work after a restart.
        match build(port)?.bind().await {
            Ok(endpoint) => Ok(endpoint),
            Err(_) if port != 0 => Ok(build(0)?.bind().await?),
            Err(error) => Err(error.into()),
        }
    }
}

pub(crate) struct Link {
    pub peer: EndpointId,
    conns: Mutex<Vec<Connection>>,
    /// With the moment they were named.
    agents: Mutex<Option<(Instant, Vec<Agent>)>>,
    speaks: AtomicU32,
    about: Mutex<About>,
    runs_due: AtomicBool,
    /// Which test runs the other computer has, and how they looked when it got them. Nothing is known of a new connection.
    runs_sent: Mutex<HashMap<String, u64>>,
    runs_listed: Mutex<Option<Vec<String>>>,
    pub wake: Notify,
    pub hello_due: AtomicBool,
    /// Someone here wants to reach the other computer, so the next call need not wait.
    pub call_now: AtomicBool,
    closed: AtomicBool,
    problem: Mutex<Option<String>>,
    /// The last measured round trip, and when it was begun. The transport's own estimate can be far off while little is sent.
    trip: Mutex<(Option<Duration>, Option<Instant>)>,
}

impl Link {
    pub fn live(&self) -> Option<Connection> {
        let mut conns = lock(&self.conns);
        conns.retain(|c| c.close_reason().is_none());
        conns.last().cloned()
    }

    /// Which version of the language the other computer understands.
    pub fn speaks(&self) -> u32 {
        self.speaks.load(Ordering::Relaxed)
    }

    pub(crate) fn about(&self) -> About {
        lock(&self.about).clone()
    }

    pub(crate) fn runs_changed(&self) {
        self.runs_due.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    pub fn agents(&self) -> Option<Vec<Agent>> {
        self.live()?;
        let (heard, mut agents) = lock(&self.agents).clone()?;
        for a in &mut agents {
            a.status.age_seconds += heard.elapsed().as_secs();
        }
        Some(agents)
    }

    /// The kind of path and the round trip. Asking also measures anew, so it costs nothing while nobody looks.
    fn path(self: &Arc<Self>) -> Option<(String, Duration)> {
        let conn = self.live()?;
        let known = lock(&self.conns).iter().rev().find_map(path_of)?;
        let mut trip = lock(&self.trip);
        if trip.1.is_none_or(|begun| begun.elapsed() > MEASURE_AGAIN) {
            trip.1 = Some(Instant::now());
            let link = self.clone();
            tokio::spawn(async move {
                let start = Instant::now();
                if ask(&conn, &Frame::Ping).await.is_ok_and(|answer| answer == Answer::Ok) {
                    lock(&link.trip).0 = Some(start.elapsed());
                }
            });
        }
        Some((known.0, trip.0.unwrap_or(known.1)))
    }

    fn close(&self, why: &[u8]) {
        for conn in lock(&self.conns).drain(..) {
            conn.close(VarInt::from_u32(NOT_PAIRED), why);
        }
        *lock(&self.agents) = None;
        self.wake.notify_one();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerStatus {
    pub name: String,
    pub person: String,
    pub mine: bool,
    pub rooms: Vec<String>,
    /// The most say its agents can have here. `None` is undecided: never more than anyone here.
    pub trust: Option<Level>,
    pub paused: bool,
    pub online: bool,
    /// Whether its sessions can be read from here.
    #[serde(default)]
    pub readable: bool,
    pub agents: usize,
    pub fingerprint: String,
    pub path: Option<String>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Paired {
    pub name: String,
    pub person: String,
    pub mine: bool,
    pub unlinked_rooms: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerChange {
    Pause,
    Resume,
    Remove,
    Rename(String),
    Rooms(Vec<String>),
}

pub(crate) async fn ask(conn: &Connection, frame: &Frame) -> Result<Answer> {
    ask_for(conn, frame, 16 * 1024).await
}

/// With an answer that may be this long.
pub(crate) async fn ask_for(conn: &Connection, frame: &Frame, most: usize) -> Result<Answer> {
    timeout(ANSWER_WAIT, async {
        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(&serde_json::to_vec(frame)?).await?;
        send.finish()?;
        Ok(serde_json::from_slice(&recv.read_to_end(most).await?)?)
    })
    .await
    .context("no answer in time")?
}

/// Waits before the next call, and longer each time. Only a connection from the other side or a wish to call now ends it early:
/// news to pass on comes all the time, and must not turn a refusal into calls without end.
async fn rest(link: &Link, pause: Duration) -> Duration {
    let end = tokio::time::Instant::now() + pause;
    while tokio::time::timeout_at(end, link.wake.notified()).await.is_ok() {
        if link.call_now.swap(false, Ordering::Relaxed) {
            return FIRST_PAUSE;
        }
        if link.live().is_some() || link.closed.load(Ordering::Relaxed) {
            break;
        }
    }
    (pause * 2).min(LONGEST_PAUSE)
}

fn path_of(conn: &Connection) -> Option<(String, Duration)> {
    let paths = conn.paths();
    let path = paths.iter().find(|p| p.is_selected()).or_else(|| paths.iter().next())?;
    Some((if path.is_relay() { "through a relay" } else { "direct" }.to_string(), path.rtt()))
}

impl Node {
    pub(crate) fn link(&self, peer: EndpointId) -> Option<Arc<Link>> {
        lock(&self.0.links).get(&peer).cloned()
    }

    /// For tests of what happens when computers are met while others are changed.
    #[doc(hidden)]
    pub fn meet(&self, peer: EndpointId) {
        self.open_link(peer);
    }

    pub(crate) fn open_link(&self, peer: EndpointId) -> Arc<Link> {
        // Read before `links` is taken: whoever holds the store may ask for a link.
        let about = lock(&self.0.store).setting(&format!("about:{peer}")).ok().flatten();
        let mut links = lock(&self.0.links);
        if let Some(link) = links.get(&peer) {
            return link.clone();
        }
        let link = Arc::new(Link {
            peer,
            about: Mutex::new(about.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()),
            runs_due: AtomicBool::new(true),
            runs_sent: Mutex::default(),
            runs_listed: Mutex::default(),
            conns: Mutex::default(),
            agents: Mutex::default(),
            speaks: AtomicU32::new(0),
            wake: Notify::new(),
            hello_due: AtomicBool::new(true),
            call_now: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            problem: Mutex::default(),
            trip: Mutex::default(),
        });
        links.insert(peer, link.clone());
        tokio::spawn(self.clone().run_link(link.clone()));
        link
    }

    fn known(&self, peer: EndpointId) -> Option<Peer> {
        lock(&self.0.store).peer(peer).ok().flatten()
    }

    async fn run_link(self, link: Arc<Link>) {
        let mut pause = FIRST_PAUSE;
        let mut good_since: Option<Instant> = None;
        let mut called = false;
        let mut last: Option<Connection> = None;
        // Both sides dial. Letting one go first avoids a second connection most of the time.
        if self.id().as_bytes() > link.peer.as_bytes() {
            let _ = timeout(Duration::from_millis(800), link.wake.notified()).await;
        }
        'link: while !link.closed.load(Ordering::Relaxed) && !self.0.endpoint.is_closed() {
            let Some(peer) = self.known(link.peer) else { return };
            if peer.paused {
                link.wake.notified().await;
                continue;
            }
            let Some(conn) = link.live() else {
                *lock(&link.agents) = None;
                if last.take().and_then(|c| c.close_reason()).is_some_and(|r| r.to_string().contains("not paired")) {
                    *lock(&link.problem) = Some("they paused or removed this computer".into());
                }
                if good_since.take().is_some_and(|since| since.elapsed() > STEADY) {
                    (pause, called) = (FIRST_PAUSE, false);
                }
                if std::mem::replace(&mut called, true) {
                    pause = rest(&link, pause).await;
                    called = false;
                    continue;
                }
                let mut dial = std::pin::pin!(timeout(DIAL_WAIT, self.0.endpoint.connect(peer.addr.clone(), MAIN)));
                // Being woken is no reason to give up a call that is on its way, unless it is no longer wanted.
                let dialled = loop {
                    tokio::select! {
                        dialled = &mut dial => break dialled,
                        _ = link.wake.notified() => {
                            let unwanted = link.closed.load(Ordering::Relaxed) || self.known(link.peer).is_none_or(|p| p.paused);
                            if unwanted || link.live().is_some() {
                                continue 'link;
                            }
                        }
                    }
                };
                match dialled {
                    Ok(Ok(conn)) => {
                        last = Some(conn.clone());
                        self.adopt(&link, conn);
                    }
                    Ok(Err(error)) => tracing::debug!("{}: {error:#}", peer.name),
                    Err(_) => tracing::debug!("{}: no answer", peer.name),
                }
                continue;
            };
            match self.work(&link, &peer, &conn).await {
                Ok(again) => {
                    good_since.get_or_insert_with(Instant::now);
                    *lock(&link.problem) = None;
                    tokio::select! {
                        _ = link.wake.notified() => {}
                        _ = conn.closed() => {}
                        _ = tokio::time::sleep(again.unwrap_or(Duration::MAX)), if again.is_some() => {}
                    }
                }
                Err(error) => {
                    let refused = conn.close_reason().is_some_and(|r| r.to_string().contains("not paired"));
                    if refused {
                        *lock(&link.problem) = Some("they paused or removed this computer".into());
                    }
                    tracing::debug!("{}: {error:#}", peer.name);
                    conn.close(VarInt::from_u32(0), b"starting over");
                    called = true;
                }
            }
        }
    }

    /// Sends what is due: who is here, then queued messages in order. Returns when to try again if some must wait.
    async fn work(&self, link: &Link, peer: &Peer, conn: &Connection) -> Result<Option<Duration>> {
        let mut later: Option<u64> = None;
        if link.hello_due.swap(false, Ordering::Relaxed) {
            let rooms = self.rooms()?.into_iter().map(|(name, _)| name).filter(|name| peer.may_use(Some(name))).collect();
            let (helps, open, idle) = if peer.mine { self.helping()? } else { Default::default() };
            let has = if peer.mine { tokio::task::block_in_place(|| self.lent()) } else { Vec::new() };
            let contact = if peer.mine { self.contact()? } else { String::new() };
            let specs = if peer.mine { tokio::task::block_in_place(|| self.machine_here()).specs() } else { String::new() };
            let hello = Frame::Hello {
                helps,
                open,
                idle,
                specs,
                has,
                contact,
                system: Some(self.system()?),
                rooms,
                agents: self.visible_to(peer),
                addr: Some(self.0.endpoint.addr()),
                locks: self.locks_for(peer),
                credit: self.my_credit()?,
                speaks: SPEAKS,
            };
            match ask(conn, &hello).await {
                Ok(Answer::Later { seconds }) => {
                    link.hello_due.store(true, Ordering::Relaxed);
                    later = Some(seconds.clamp(5, 900));
                }
                Ok(_) => {}
                Err(error) => {
                    link.hello_due.store(true, Ordering::Relaxed);
                    return Err(error);
                }
            }
        }
        if link.speaks() >= 4 {
            later = match self.share_runs(link, peer, conn).await? {
                Some(seconds) => Some(later.unwrap_or(900).min(seconds.clamp(5, 900))),
                None => later,
            };
        }
        loop {
            while link.speaks() >= 3 {
                let (seqs, marks): (Vec<i64>, Vec<ReadMark>) = lock(&self.0.store).receipts_due(peer.id)?.into_iter().unzip();
                if marks.is_empty() {
                    break;
                }
                match ask(conn, &Frame::Read { marks }).await? {
                    Answer::Later { seconds } => {
                        later = Some(later.unwrap_or(900).min(seconds.clamp(5, 900)));
                        break;
                    }
                    _ => lock(&self.0.store).receipts_told(&seqs)?,
                }
            }
            let queued = lock(&self.0.store).queued(peer.id)?;
            if queued.is_empty() {
                return Ok(later.map(Duration::from_secs));
            }
            let mut held: Vec<(Option<String>, Option<String>)> = Vec::new();
            let mut again: Option<u64> = later;
            for mail in queued {
                // Access may have been taken away while the message was waiting.
                let Some(peer_now) = self.known(peer.id).filter(|p| !p.paused) else { return Ok(None) };
                let target = (mail.envelope.to.clone(), mail.envelope.room.clone());
                // Deleted, or known to have arrived, since the list was read.
                if held.contains(&target) || !lock(&self.0.store).still_queued(mail.seq)? {
                    continue;
                }
                let answer = if peer_now.may_use(mail.envelope.room.as_deref()) {
                    ask(conn, &Frame::Message(mail.envelope.clone())).await?
                } else {
                    Answer::Refused { reason: "that room is no longer shared".into() }
                };
                let answer = match answer {
                    Answer::Refused { reason } => Answer::Refused { reason: guard::one_line(&reason, 200) },
                    Answer::Held { .. } | Answer::Page(_) | Answer::Usage(_) | Answer::Machine(_) => {
                        Answer::Refused { reason: "it gave an answer that makes no sense".into() }
                    }
                    other => other,
                };
                match &answer {
                    // Holds back this addressee only, so its messages stay in order and others still move.
                    Answer::Later { seconds } => {
                        again = Some(again.unwrap_or(900).min((*seconds).clamp(5, 900)));
                        held.push(target);
                    }
                    Answer::Refused { reason } => lock(&self.0.store).settle(mail.seq, "refused", reason)?,
                    Answer::Stored => lock(&self.0.store).settle(mail.seq, "stored", "")?,
                    Answer::Quiet { minutes } => {
                        let note = format!("{QUIET_NOTE}{}", now() + (*minutes).min(10_080) as i64 * 60_000);
                        lock(&self.0.store).settle(mail.seq, "stored", &note)?
                    }
                    _ => lock(&self.0.store).settle(mail.seq, "sent", "")?,
                }
                let _ = self.0.outcomes.send(Outcome { id: mail.envelope.id, peer: peer.id, answer });
            }
            if let Some(seconds) = again {
                return Ok(Some(Duration::from_secs(seconds)));
            }
        }
    }

    /// Sends the test runs that changed, and what was written into the other computer's runs while it was away.
    async fn share_runs(&self, link: &Link, peer: &Peer, conn: &Connection) -> Result<Option<u64>> {
        if link.runs_due.swap(false, Ordering::Relaxed) {
            let again = || link.runs_due.store(true, Ordering::Relaxed);
            let runs = self.runs_for(peer)?;
            // First what there is, so that the other side drops what is gone and has room for what is new.
            let ids: Vec<String> = runs.iter().map(|r| r.id.clone()).collect();
            if lock(&link.runs_listed).as_ref() != Some(&ids) {
                ask(conn, &Frame::Runs { ids: ids.clone() }).await.inspect_err(|_| again())?;
                lock(&link.runs_sent).retain(|known, _| ids.contains(known));
                *lock(&link.runs_listed) = Some(ids);
            }
            for run in &runs {
                if lock(&link.runs_sent).get(&run.id) == Some(&run.print()) {
                    continue;
                }
                match ask(conn, &Frame::Run(run.clone())).await.inspect_err(|_| again())? {
                    Answer::Later { seconds } => {
                        again();
                        return Ok(Some(seconds));
                    }
                    Answer::Refused { .. } => {}
                    _ => drop(lock(&link.runs_sent).insert(run.id.clone(), run.print())),
                }
            }
        }
        let keeper = peer.id.to_string();
        loop {
            let Some((seq, body)) = lock(&self.0.store).next_report(&keeper)? else { return Ok(None) };
            if let Ok((room, frame)) = serde_json::from_str::<(String, Frame)>(&body) {
                // Access may have been taken away while it was waiting. What only gives a check back tells nothing.
                let allowed = self.known(peer.id).is_some_and(|p| !p.paused && p.may_use(Some(&room)));
                let silent = matches!(&frame, Frame::Mark { state, .. } if state == "free");
                let answer = match &frame {
                    Frame::Job(_) | Frame::JobNow { .. } if link.speaks() < 7 => {
                        Some(Answer::Refused { reason: "its Kinwire has to be updated first".into() })
                    }
                    Frame::Job(job) if !job.with.is_empty() && link.speaks() < 8 => Some(Answer::Refused {
                        reason: "its Kinwire has to be updated before an agent can be chosen there".into(),
                    }),
                    _ if allowed || silent => Some(ask(conn, &frame).await?),
                    _ => None,
                };
                match answer {
                    Some(Answer::Refused { reason }) if matches!(frame, Frame::Job(_)) => {
                        if let Frame::Job(job) = &frame {
                            self.job_refused(peer, &job.id, &reason);
                        }
                    }
                    Some(Answer::Later { seconds }) => return Ok(Some(seconds)),
                    Some(Answer::Refused { reason }) => {
                        tracing::info!("{} did not take a test result: {}", peer.name, guard::one_line(&reason, 200))
                    }
                    _ => {}
                }
            }
            lock(&self.0.store).drop_report(seq)?;
        }
    }

    fn adopt(&self, link: &Arc<Link>, conn: Connection) {
        {
            let mut conns = lock(&link.conns);
            conns.retain(|c| c.close_reason().is_none());
            conns.push(conn.clone());
            while conns.len() > MAX_CONNECTIONS {
                conns.remove(0).close(VarInt::from_u32(0), b"too many connections");
            }
        }
        link.hello_due.store(true, Ordering::Relaxed);
        // It may have been restarted, and then knows no test runs.
        lock(&link.runs_sent).clear();
        *lock(&link.runs_listed) = None;
        link.runs_changed();
        let (node, link) = (self.clone(), link.clone());
        tokio::spawn(async move {
            while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                let (node, link) = (node.clone(), link.clone());
                tokio::spawn(async move {
                    let bytes = timeout(ANSWER_WAIT, recv.read_to_end(MAX_FRAME)).await??;
                    let answer = node.answer(&link, &bytes);
                    send.write_all(&serde_json::to_vec(&answer)?).await?;
                    send.finish()?;
                    anyhow::Ok(())
                });
            }
            link.wake.notify_one();
        });
    }

    fn answer(&self, link: &Link, bytes: &[u8]) -> Answer {
        let refuse = |reason: &str| Answer::Refused { reason: reason.into() };
        let frame = serde_json::from_slice(bytes);
        // Read after the slow part, so that a computer removed meanwhile is already unknown here.
        let Some(peer) = self.known(link.peer).filter(|p| !p.paused) else {
            return Answer::Later { seconds: 60 };
        };
        match frame {
            Ok(Frame::Ping) => Answer::Ok,
            Ok(Frame::Message(envelope)) => self.receive(&peer, envelope).unwrap_or_else(|error| {
                tracing::error!("could not take a message: {error:#}");
                Answer::Later { seconds: 60 }
            }),
            Ok(Frame::Claim(claim)) => self.asked(&peer, claim).unwrap_or_else(|error| {
                tracing::error!("could not answer about locks: {error:#}");
                Answer::Later { seconds: 60 }
            }),
            Ok(Frame::Read { marks }) => {
                let limit = Limit { key: format!("read:{}", peer.id), cost: 1, per_minute: 120, per_hour: 3000 };
                if !lock(&self.0.rates).allow(&[limit]) {
                    return Answer::Later { seconds: 30 };
                }
                for mark in marks.iter().take(100).filter(|m| valid_id(&m.id) && guard::is_slug(&m.by)) {
                    if let Err(error) = lock(&self.0.store).was_read(&peer.id.to_string(), mark) {
                        tracing::error!("could not note that a message was read: {error:#}");
                    }
                }
                Answer::Ok
            }
            Ok(Frame::Session { agent, at, back }) => {
                if !peer.mine {
                    return refuse("conversations are only shown on their owner’s computers");
                }
                let limit = Limit { key: format!("session:{}", peer.id), cost: 1, per_minute: 300, per_hour: 12_000 };
                if !lock(&self.0.rates).allow(&[limit]) {
                    return Answer::Later { seconds: 10 };
                }
                self.page_here(&agent, at, back).map_or_else(|error| refuse(&format!("{error:#}")), Answer::Page)
            }
            Ok(Frame::Usage) => {
                if !peer.mine {
                    return refuse("usage is only shown on its owner’s computers");
                }
                let limit = Limit { key: format!("usage:{}", peer.id), cost: 1, per_minute: 60, per_hour: 2000 };
                if !lock(&self.0.rates).allow(&[limit]) {
                    return Answer::Later { seconds: 10 };
                }
                Answer::Usage(tokio::task::block_in_place(|| self.usage_here()))
            }
            Ok(Frame::Machine) => {
                if !peer.mine {
                    return refuse("how busy a computer is, is only shown on its owner’s computers");
                }
                let limit = Limit { key: format!("machine:{}", peer.id), cost: 1, per_minute: 90, per_hour: 4000 };
                if !lock(&self.0.rates).allow(&[limit]) {
                    return Answer::Later { seconds: 10 };
                }
                Answer::Machine(tokio::task::block_in_place(|| self.machine_here()))
            }
            Ok(Frame::Job(job)) => self.heard_job(&peer, job),
            Ok(Frame::JobNow { id, state, note, agent }) => self.heard_job_now(&peer, &id, &state, &note, &agent),
            Ok(Frame::Run(run)) => self.heard_run(&peer, run),
            Ok(Frame::Runs { ids }) => {
                self.heard_runs(&peer, &ids);
                Answer::Ok
            }
            Ok(Frame::Mark { run, check, agent, state, note, commit }) => {
                self.marked(&peer, &run, check, &agent, &state, note, commit)
            }
            Ok(Frame::Hello { agents, addr, locks, credit, speaks, system, rooms, helps, open, idle, specs, has, contact }) => {
                let limit = Limit { key: format!("hello:{}", peer.id), cost: 1, per_minute: 120, per_hour: 3000 };
                if !lock(&self.0.rates).allow(&[limit]) {
                    return Answer::Later { seconds: 20 };
                }
                let mut seen = HashSet::new();
                let agents = agents
                    .into_iter()
                    .take(MAX_AGENTS)
                    .filter(|a| guard::is_slug(&a.name) && peer.may_use(a.room.as_deref()))
                    .filter(|a| a.room.as_deref().is_none_or(guard::is_slug) && seen.insert(a.name.clone()))
                    .map(|a| Agent {
                        working_on: a.working_on.map(|t| guard::quotable(&t, 200)),
                        files: a.files.iter().take(MAX_FILES).map(|f| guard::file_name(f)).collect(),
                        status: Status {
                            state: if guard::is_slug(&a.status.state) { a.status.state } else { String::new() },
                            doing: a.status.doing.map(|t| guard::quotable(&t, 200)),
                            waits_for: a.status.waits_for.map(|t| guard::quotable(&t, 200)),
                            file: a.status.file.map(|f| guard::file_name(&f)),
                            age_seconds: a.status.age_seconds.min(366 * 24 * 3600),
                        },
                        program: if crate::providers::find(&a.program).is_some() { a.program } else { String::new() },
                        ..a
                    })
                    .collect::<Vec<Agent>>();
                self.note_steps(&format!("{}/", peer.id), agents.iter().map(|a| (a.name.as_str(), &a.status)));
                *lock(&link.agents) = Some((Instant::now(), agents));
                // Receipts may have waited to learn whether the other side understands them.
                if link.speaks.swap(speaks, Ordering::Relaxed) != speaks {
                    link.runs_changed();
                }
                let rooms = rooms.into_iter().take(100).filter(|r| guard::is_slug(r) && peer.may_use(Some(r))).collect();
                let helps =
                    crate::jobs::HELPS.iter().find(|h| peer.mine && **h == helps).map_or(String::new(), |h| h.to_string());
                let specs = if peer.mine { guard::one_line(&specs, 200) } else { String::new() };
                let (open, idle) = (open && !helps.is_empty(), idle && helps == "idle");
                let has =
                    has.into_iter().filter(|h| peer.mine && h.len() <= 80 && guard::one_line(h, 80) == *h).take(30).collect();
                let contact = if peer.mine { guard::one_line(&contact, 80) } else { String::new() };
                let about = About { system: system.filter(|s| guard::is_slug(s)), rooms, helps, open, idle, specs, has, contact };
                if std::mem::replace(&mut *lock(&link.about), about.clone()) != about {
                    if let Ok(text) = serde_json::to_string(&about) {
                        let _ = lock(&self.0.store).set(&format!("about:{}", peer.id), &text);
                    }
                    if let Err(error) = self.give_to_idle() {
                        tracing::error!("could not hand out a task: {error:#}");
                    }
                    if let Err(error) = self.look_after_runs() {
                        tracing::error!("could not look after the test runs: {error:#}");
                    }
                }
                self.heard_locks(&peer, locks);
                if let Err(error) = self.heard_credit(&peer, credit) {
                    tracing::error!("could not keep a name for commits: {error:#}");
                }
                if let Some(addr) = addr.filter(|a| a.id == peer.id && !a.is_empty() && a.addrs.len() <= 32 && *a != peer.addr) {
                    let _ = lock(&self.0.store).save_addr(peer.id, &addr);
                }
                Answer::Ok
            }
            Err(_) => refuse("this version of kinwire does not understand that; update it"),
        }
    }

    pub(crate) async fn accept_loop(self) {
        let handshakes = Arc::new(Semaphore::new(128));
        while let Some(incoming) = self.0.endpoint.accept().await {
            let Ok(permit) = handshakes.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let node = self.clone();
            tokio::spawn(async move {
                if let Err(error) = node.welcome(incoming, permit).await {
                    tracing::debug!("incoming connection: {error:#}");
                }
            });
        }
    }

    async fn welcome(&self, incoming: Incoming, handshake: OwnedSemaphorePermit) -> Result<()> {
        let conn = timeout(PAIR_WAIT, incoming).await??;
        drop(handshake);
        match conn.alpn() {
            PAIR => {
                {
                    // The newest gets the place: a real invite speaks at once, strangers can only sit there.
                    let mut pairing = lock(&self.0.pairing);
                    pairing.retain(|c| c.close_reason().is_none());
                    pairing.push(conn.clone());
                    while pairing.len() > MAX_PAIRING {
                        pairing.remove(0).close(VarInt::from_u32(0), b"too many are pairing");
                    }
                }
                let id = conn.stable_id();
                let result = self.pair_as_host(conn.clone()).await;
                lock(&self.0.pairing).retain(|c| c.stable_id() != id);
                conn.close(VarInt::from_u32(0), b"done");
                result
            }
            _ => {
                if self.known(conn.remote_id()).is_none_or(|p| p.paused) {
                    conn.close(VarInt::from_u32(NOT_PAIRED), b"not paired");
                    return Ok(());
                }
                let link = self.open_link(conn.remote_id());
                self.adopt(&link, conn);
                Ok(())
            }
        }
    }

    pub async fn invite(&self, mine: bool, rooms: Vec<String>, minutes: i64) -> Result<Invite> {
        ensure!(mine != !rooms.is_empty(), "invite either one of your own computers, or someone else to named rooms");
        ensure!((1..=1440).contains(&minutes), "an invite can last from 1 minute to a day");
        let linked = self.rooms()?;
        if let Some(room) = rooms.iter().find(|r| !linked.iter().any(|(name, _)| name == *r)) {
            bail!("there is no room called {room} here; add it first with: kinwire room add {room} <folder>");
        }
        if lock(&self.0.store).setting("network")?.as_deref() != Some("direct") {
            let _ = timeout(Duration::from_secs(6), self.0.endpoint.online()).await;
        }
        let invite = Invite {
            addr: self.0.endpoint.addr(),
            secret: random(),
            device: self.device()?,
            person: self.person()?,
            mine,
            rooms,
            expires: now() + minutes * 60_000,
        };
        lock(&self.0.invites).push(invite.clone());
        self.0.endpoint.set_alpns(vec![MAIN.to_vec(), PAIR.to_vec()]);
        Ok(invite)
    }

    pub(crate) fn expire_invites(&self) {
        let mut invites = lock(&self.0.invites);
        let before = invites.len();
        invites.retain(|i| i.expires > now());
        lock(&self.0.joins).retain(|(secret, _)| invites.iter().any(|i| i.secret == *secret));
        if invites.is_empty() && before > 0 {
            self.0.endpoint.set_alpns(vec![MAIN.to_vec()]);
        }
    }

    pub fn invite_open(&self, secret: &[u8; 16]) -> bool {
        lock(&self.0.invites).iter().any(|i| i.secret == *secret && i.expires > now())
    }

    async fn pair_as_host(&self, conn: Connection) -> Result<()> {
        let (mut send, request) = timeout(PAIR_WAIT, async {
            let (send, mut recv) = conn.accept_bi().await?;
            anyhow::Ok((send, postcard::from_bytes::<PairRequest>(&recv.read_to_end(8 * 1024).await?)?))
        })
        .await??;
        let invite = {
            let mut invites = lock(&self.0.invites);
            invites
                .iter()
                .position(|i| i.expires > now() && bool::from(i.secret.ct_eq(&request.secret)))
                .map(|at| invites.remove(at))
        };
        let answer = match &invite {
            None => PairAnswer::Refused { reason: "that invite was used already, or it has expired".into() },
            Some(_) if request.addr.id != conn.remote_id() => PairAnswer::Refused { reason: "wrong key".into() },
            Some(invite) => {
                let paired = self.save_paired(request.addr, &request.device, &request.person, invite.mine, &invite.rooms)?;
                self.joined_cluster(&invite.secret, &conn.remote_id().to_string())?;
                *lock(&self.0.last_paired) = Some((paired.name, now()));
                PairAnswer::Paired { device: self.device()?, person: self.person()? }
            }
        };
        let paired = matches!(answer, PairAnswer::Paired { .. });
        send.write_all(&postcard::to_stdvec(&answer)?).await?;
        send.finish()?;
        let _ = timeout(ANSWER_WAIT, conn.closed()).await;
        if paired {
            self.reopen(conn.remote_id());
        }
        self.expire_invites();
        if lock(&self.0.invites).is_empty() {
            self.0.endpoint.set_alpns(vec![MAIN.to_vec()]);
        }
        Ok(())
    }

    pub async fn join(&self, code: &str) -> Result<Paired> {
        let invite = Invite::decode(code)?;
        ensure!(invite.expires > now(), "that invite has expired; ask for a new one");
        ensure!(invite.addr.id != self.id(), "that invite was made on this computer; use it on the other one");
        ensure!(invite.mine != !invite.rooms.is_empty(), "that invite is not valid");
        ensure!(invite.rooms.iter().all(|r| guard::is_slug(r)), "that invite is not valid");
        let request =
            PairRequest { secret: invite.secret, device: self.device()?, person: self.person()?, addr: self.0.endpoint.addr() };
        let conn = timeout(Duration::from_secs(20), self.0.endpoint.connect(invite.addr.clone(), PAIR))
            .await
            .ok()
            .and_then(Result::ok)
            .context("could not reach the other computer. Is kinwire running there, and is the invite still open?")?;
        let answer = timeout(DIAL_WAIT, async {
            let (mut send, mut recv) = conn.open_bi().await?;
            send.write_all(&postcard::to_stdvec(&request)?).await?;
            send.finish()?;
            anyhow::Ok(postcard::from_bytes::<PairAnswer>(&recv.read_to_end(8 * 1024).await?)?)
        })
        .await
        .context("the other computer did not answer")??;
        let paired = match answer {
            PairAnswer::Refused { reason } => bail!("the other computer said no: {}", guard::one_line(&reason, 200)),
            PairAnswer::Paired { device, person } => {
                self.save_paired(invite.addr.clone(), &device, &person, invite.mine, &invite.rooms)?
            }
        };
        conn.close(VarInt::from_u32(0), b"paired");
        self.reopen(invite.addr.id);
        Ok(paired)
    }

    fn save_paired(&self, addr: EndpointAddr, device: &str, person: &str, mine: bool, rooms: &[String]) -> Result<Paired> {
        let here = self.device()?;
        let store = lock(&self.0.store);
        let peers = store.peers()?;
        let known = peers.iter().find(|p| p.id == addr.id);
        let name = match known {
            Some(peer) => peer.name.clone(),
            None => free_name(&guard::slug(device), |n| n == here || peers.iter().any(|p| p.name == n)),
        };
        let mut all = known.map(|p| p.rooms.clone()).unwrap_or_default();
        all.extend(rooms.iter().cloned());
        all.sort();
        all.dedup();
        let person = guard::person(person);
        let linked = store.rooms()?;
        let unlinked = all.iter().filter(|r| !linked.iter().any(|(n, _)| n == *r)).cloned().collect();
        store.save_peer(&Peer {
            id: addr.id,
            name: name.clone(),
            person: person.clone(),
            mine,
            rooms: all,
            addr,
            paused: false,
        })?;
        Ok(Paired { name, person, mine, unlinked_rooms: unlinked })
    }

    fn reopen(&self, peer: EndpointId) {
        let link = self.open_link(peer);
        link.hello_due.store(true, Ordering::Relaxed);
        link.call_now.store(true, Ordering::Relaxed);
        link.wake.notify_one();
    }

    pub fn peers(&self) -> Result<Vec<PeerStatus>> {
        let peers = lock(&self.0.store).peers()?;
        Ok(peers
            .into_iter()
            .map(|p| {
                let link = self.link(p.id);
                let conn = link.as_ref().and_then(|l| l.live());
                PeerStatus {
                    online: conn.is_some() && !p.paused,
                    readable: p.mine && !p.paused && conn.is_some() && link.as_ref().is_some_and(|l| l.speaks() >= 5),
                    agents: link.as_ref().and_then(|l| l.agents()).map_or(0, |a| a.len()),
                    path: link
                        .as_ref()
                        .and_then(|l| l.path())
                        .map(|(kind, rtt)| format!("{kind}, {:.1} ms", rtt.as_secs_f64() * 1000.0)),
                    problem: link.and_then(|l| lock(&l.problem).clone()),
                    fingerprint: p.id.fmt_short().to_string(),
                    trust: lock(&self.0.store).trust(&p).ok().flatten(),
                    name: p.name,
                    person: p.person,
                    mine: p.mine,
                    rooms: p.rooms,
                    paused: p.paused,
                }
            })
            .collect())
    }

    pub fn change_peer(&self, name: &str, change: PeerChange) -> Result<()> {
        let here = self.device()?;
        let unknown = || format!("there is no paired computer called {name}");
        let id = lock(&self.0.store).peers()?.into_iter().find(|p| p.name == name).with_context(unknown)?.id;
        let link = self.link(id);
        let store = lock(&self.0.store);
        let peers = store.peers()?;
        let mut peer = peers.iter().find(|p| p.id == id).cloned().with_context(unknown)?;
        match change {
            PeerChange::Remove => {
                store.remove_peer(peer.id)?;
                drop(store);
                lock(&self.0.links).remove(&peer.id);
                if let Some(link) = link {
                    link.closed.store(true, Ordering::Relaxed);
                    link.close(b"not paired");
                }
                self.forget_locks_of(peer.id);
                self.forget_runs_of(peer.id);
                self.look_after_runs()?;
                return Ok(());
            }
            PeerChange::Pause => peer.paused = true,
            PeerChange::Resume => peer.paused = false,
            PeerChange::Rename(new) => {
                ensure!(guard::is_slug(&new), "a computer name can use a-z, 0-9, - and _, up to 32 characters");
                ensure!(new != here && !peers.iter().any(|p| p.name == new), "{new} is already taken");
                peer.name = new;
            }
            PeerChange::Rooms(rooms) => {
                ensure!(!peer.mine, "{name} is your own computer and can use every room");
                ensure!(rooms.iter().all(|r| guard::is_slug(r)), "a room name can use a-z, 0-9, - and _");
                store.drop_revoked(peer.id, &rooms)?;
                peer.rooms = rooms;
            }
        }
        store.save_peer(&peer)?;
        drop(store);
        if peer.paused {
            self.forget_locks_of(peer.id);
        }
        self.locks_changed();
        self.look_after_runs()?;
        for s in lock(&self.0.sessions).iter() {
            s.wake.notify_one();
        }
        if let Some(link) = link {
            if peer.paused {
                link.close(b"not paired");
            }
            link.hello_due.store(true, Ordering::Relaxed);
            link.call_now.store(!peer.paused, Ordering::Relaxed);
            link.wake.notify_one();
        }
        Ok(())
    }

    pub async fn ping(&self, name: &str, count: usize) -> Result<(String, Vec<Duration>)> {
        let peer = lock(&self.0.store)
            .peers()?
            .into_iter()
            .find(|p| p.name == name)
            .with_context(|| format!("there is no paired computer called {name}"))?;
        let conn = self.link(peer.id).and_then(|l| l.live()).with_context(|| format!("{name} is not connected right now"))?;
        let mut times = Vec::new();
        for _ in 0..count.clamp(1, 200) {
            let start = Instant::now();
            ensure!(ask(&conn, &Frame::Ping).await? == Answer::Ok, "{name} did not accept the ping");
            times.push(start.elapsed());
        }
        Ok((path_of(&conn).map_or("unknown path".into(), |(kind, _)| kind), times))
    }
}
