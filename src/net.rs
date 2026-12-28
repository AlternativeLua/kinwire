use crate::guard;
use crate::node::{Node, Outcome, free_name, lock};
use crate::store::Peer;
use crate::wire::{Agent, Answer, Frame, Invite, MAIN, MAX_FRAME, PAIR, PairAnswer, PairRequest, now, random};
use anyhow::{Context, Result, bail, ensure};
use iroh::endpoint::{Connection, Incoming, QuicTransportConfig, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, Semaphore};
use tokio::time::timeout;

const ANSWER_WAIT: Duration = Duration::from_secs(5);
const DIAL_WAIT: Duration = Duration::from_secs(12);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
const NOT_PAIRED: u32 = 403;

#[derive(Debug, Clone)]
pub enum Network {
    /// Finds computers anywhere, with iroh's public relays when no direct path exists.
    Public,
    /// Only addresses learned while pairing: same network, VPN or Tailscale. Contacts no third party.
    Direct,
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
                Self::Relay(url) => Endpoint::builder(presets::N0).relay_mode(RelayMode::custom([url.clone()])),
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
    agents: Mutex<Option<Vec<Agent>>>,
    pub wake: Notify,
    pub hello_due: AtomicBool,
    closed: AtomicBool,
    problem: Mutex<Option<String>>,
}

impl Link {
    pub fn live(&self) -> Option<Connection> {
        let mut conns = lock(&self.conns);
        conns.retain(|c| c.close_reason().is_none());
        conns.last().cloned()
    }

    pub fn agents(&self) -> Option<Vec<Agent>> {
        self.live()?;
        lock(&self.agents).clone()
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
    pub paused: bool,
    pub online: bool,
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

async fn ask(conn: &Connection, frame: &Frame) -> Result<Answer> {
    timeout(ANSWER_WAIT, async {
        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(&serde_json::to_vec(frame)?).await?;
        send.finish()?;
        Ok(serde_json::from_slice(&recv.read_to_end(16 * 1024).await?)?)
    })
    .await
    .context("no answer in time")?
}

fn path_of(conn: &Connection) -> Option<(String, Duration)> {
    let paths = conn.paths();
    let path = paths.iter().find(|p| p.is_selected())?;
    Some((if path.is_relay() { "through a relay" } else { "direct" }.to_string(), path.rtt()))
}

impl Node {
    pub(crate) fn link(&self, peer: EndpointId) -> Option<Arc<Link>> {
        lock(&self.0.links).get(&peer).cloned()
    }

    pub(crate) fn open_link(&self, peer: EndpointId) -> Arc<Link> {
        let mut links = lock(&self.0.links);
        if let Some(link) = links.get(&peer) {
            return link.clone();
        }
        let link = Arc::new(Link {
            peer,
            conns: Mutex::default(),
            agents: Mutex::default(),
            wake: Notify::new(),
            hello_due: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            problem: Mutex::default(),
        });
        links.insert(peer, link.clone());
        tokio::spawn(self.clone().run_link(link.clone()));
        link
    }

    fn known(&self, peer: EndpointId) -> Option<Peer> {
        lock(&self.0.store).peer(peer).ok().flatten()
    }

    async fn run_link(self, link: Arc<Link>) {
        let mut pause = Duration::from_millis(500);
        // Both sides dial. Letting one go first avoids a second connection most of the time.
        if self.id().as_bytes() > link.peer.as_bytes() {
            let _ = timeout(Duration::from_millis(800), link.wake.notified()).await;
        }
        while !link.closed.load(Ordering::Relaxed) && !self.0.endpoint.is_closed() {
            let Some(peer) = self.known(link.peer) else { return };
            if peer.paused {
                link.wake.notified().await;
                continue;
            }
            let Some(conn) = link.live() else {
                *lock(&link.agents) = None;
                tokio::select! {
                    dialled = timeout(DIAL_WAIT, self.0.endpoint.connect(peer.addr.clone(), MAIN)) => match dialled {
                        Ok(Ok(conn)) => {
                            self.adopt(&link, conn);
                            continue;
                        }
                        Ok(Err(error)) => tracing::debug!("{}: {error:#}", peer.name),
                        Err(_) => tracing::debug!("{}: no answer", peer.name),
                    },
                    _ = link.wake.notified() => if link.live().is_some() { continue },
                }
                let _ = timeout(pause, link.wake.notified()).await;
                pause = (pause * 2).min(LONGEST_PAUSE);
                continue;
            };
            match self.work(&link, &peer, &conn).await {
                Ok(()) => {
                    pause = Duration::from_millis(500);
                    *lock(&link.problem) = None;
                    tokio::select! {
                        _ = link.wake.notified() => {}
                        _ = conn.closed() => {}
                    }
                }
                Err(error) => {
                    let refused = conn.close_reason().is_some_and(|r| r.to_string().contains("not paired"));
                    if refused {
                        *lock(&link.problem) = Some("they paused or removed this computer".into());
                    }
                    tracing::debug!("{}: {error:#}", peer.name);
                    conn.close(VarInt::from_u32(0), b"starting over");
                    let _ = timeout(pause, link.wake.notified()).await;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
            }
        }
    }

    /// Sends what is due: who is here, then queued messages in order.
    async fn work(&self, link: &Link, peer: &Peer, conn: &Connection) -> Result<()> {
        if link.hello_due.swap(false, Ordering::Relaxed) {
            let hello = Frame::Hello { agents: self.visible_to(peer), addr: Some(self.0.endpoint.addr()) };
            if let Err(error) = ask(conn, &hello).await {
                link.hello_due.store(true, Ordering::Relaxed);
                return Err(error);
            }
        }
        loop {
            let queued = lock(&self.0.store).queued(peer.id)?;
            if queued.is_empty() {
                return Ok(());
            }
            for mail in queued {
                let answer = ask(conn, &Frame::Message(mail.envelope.clone())).await?;
                let (state, note) = match &answer {
                    Answer::Refused { reason } => ("refused", guard::one_line(reason, 200)),
                    Answer::Stored => ("stored", String::new()),
                    _ => ("sent", String::new()),
                };
                lock(&self.0.store).settle(mail.seq, state, &note)?;
                let answer = match answer {
                    Answer::Refused { .. } => Answer::Refused { reason: note },
                    other => other,
                };
                let _ = self.0.outcomes.send(Outcome { id: mail.envelope.id, peer: peer.id, answer });
            }
        }
    }

    fn adopt(&self, link: &Arc<Link>, conn: Connection) {
        lock(&link.conns).push(conn.clone());
        link.hello_due.store(true, Ordering::Relaxed);
        link.wake.notify_one();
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
        let Some(peer) = self.known(link.peer).filter(|p| !p.paused) else {
            return refuse("not paired");
        };
        match serde_json::from_slice(bytes) {
            Ok(Frame::Ping) => Answer::Ok,
            Ok(Frame::Message(envelope)) => self.receive(&peer, envelope).unwrap_or_else(|error| {
                tracing::error!("could not take a message: {error:#}");
                refuse("something went wrong on the other computer")
            }),
            Ok(Frame::Hello { agents, addr }) => {
                let agents = agents
                    .into_iter()
                    .take(100)
                    .filter(|a| guard::is_slug(&a.name) && peer.may_use(a.room.as_deref()))
                    .filter(|a| a.room.as_deref().is_none_or(guard::is_slug))
                    .map(|a| Agent {
                        working_on: a.working_on.map(|t| guard::one_line(&t, 200)),
                        files: a.files.iter().take(50).map(|f| guard::one_line(f, 200)).collect(),
                        ..a
                    })
                    .collect();
                *lock(&link.agents) = Some(agents);
                if let Some(addr) = addr.filter(|a| a.id == peer.id && !a.is_empty() && a.addrs.len() <= 32 && *a != peer.addr) {
                    let _ = lock(&self.0.store).save_peer(&Peer { addr, ..peer });
                }
                Answer::Ok
            }
            Err(_) => refuse("this version of kinwire does not understand that; update it"),
        }
    }

    pub(crate) async fn accept_loop(self) {
        let handshakes = Arc::new(Semaphore::new(32));
        while let Some(incoming) = self.0.endpoint.accept().await {
            let Ok(permit) = handshakes.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let node = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if let Err(error) = node.welcome(incoming).await {
                    tracing::debug!("incoming connection: {error:#}");
                }
            });
        }
    }

    async fn welcome(&self, incoming: Incoming) -> Result<()> {
        let conn = timeout(DIAL_WAIT, incoming).await??;
        match conn.alpn() {
            PAIR => timeout(DIAL_WAIT, self.pair_as_host(conn)).await?,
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
        if invites.is_empty() && before > 0 {
            self.0.endpoint.set_alpns(vec![MAIN.to_vec()]);
        }
    }

    pub fn invite_open(&self, secret: &[u8; 16]) -> bool {
        lock(&self.0.invites).iter().any(|i| i.secret == *secret && i.expires > now())
    }

    async fn pair_as_host(&self, conn: Connection) -> Result<()> {
        let (mut send, mut recv) = conn.accept_bi().await?;
        let request: PairRequest = postcard::from_bytes(&recv.read_to_end(8 * 1024).await?)?;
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
                self.save_paired(request.addr, &request.device, &request.person, invite.mine, &invite.rooms)?;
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
        let request = PairRequest {
            secret: invite.secret,
            device: self.device()?,
            person: self.person()?,
            addr: self.0.endpoint.addr(),
        };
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
        store.save_peer(&Peer { id: addr.id, name: name.clone(), person: person.clone(), mine, rooms: all, addr, paused: false })?;
        Ok(Paired { name, person, mine, unlinked_rooms: unlinked })
    }

    fn reopen(&self, peer: EndpointId) {
        let link = self.open_link(peer);
        link.hello_due.store(true, Ordering::Relaxed);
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
                    agents: link.as_ref().and_then(|l| l.agents()).map_or(0, |a| a.len()),
                    path: conn.as_ref().and_then(path_of).map(|(kind, rtt)| format!("{kind}, {:.1} ms", rtt.as_secs_f64() * 1000.0)),
                    problem: link.and_then(|l| lock(&l.problem).clone()),
                    fingerprint: p.id.fmt_short().to_string(),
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
        let peers = lock(&self.0.store).peers()?;
        let mut peer = peers
            .iter()
            .find(|p| p.name == name)
            .cloned()
            .with_context(|| format!("there is no paired computer called {name}"))?;
        let link = self.link(peer.id);
        match change {
            PeerChange::Remove => {
                lock(&self.0.store).remove_peer(peer.id)?;
                lock(&self.0.links).remove(&peer.id);
                if let Some(link) = link {
                    link.closed.store(true, Ordering::Relaxed);
                    link.close(b"not paired");
                }
                return Ok(());
            }
            PeerChange::Pause => peer.paused = true,
            PeerChange::Resume => peer.paused = false,
            PeerChange::Rename(new) => {
                ensure!(guard::is_slug(&new), "a computer name can use a-z, 0-9, - and _, up to 32 characters");
                ensure!(new != self.device()? && !peers.iter().any(|p| p.name == new), "{new} is already taken");
                peer.name = new;
            }
            PeerChange::Rooms(rooms) => {
                ensure!(!peer.mine, "{name} is your own computer and can use every room");
                ensure!(rooms.iter().all(|r| guard::is_slug(r)), "a room name can use a-z, 0-9, - and _");
                peer.rooms = rooms;
            }
        }
        lock(&self.0.store).save_peer(&peer)?;
        if let Some(link) = link {
            if peer.paused {
                link.close(b"not paired");
            }
            link.hello_due.store(true, Ordering::Relaxed);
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
