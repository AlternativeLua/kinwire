//! Codes short enough to type. Both computers work out the same one-time key from one: the inviting computer can be found
//! under it, and hands the real invite to whoever proves to know the code.

use crate::guard;
use crate::net::Network;
use crate::node::{Node, lock};
use crate::wire::{Invite, now, random};
use anyhow::{Context, Result, bail, ensure};
use iroh::endpoint::{Connection, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use tokio::time::timeout;

const DOOR: &[u8] = b"kinwire/code/1";
/// Without the letters that are easily taken for a digit or for each other.
const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
const LENGTH: usize = 12;
const STEP: Duration = Duration::from_secs(5);
const FIND: Duration = Duration::from_secs(30);

pub fn new_code() -> String {
    loop {
        let letters: Vec<char> = random::<LENGTH>().iter().map(|b| LETTERS[(b % 32) as usize] as char).collect();
        let code = letters.chunks(4).map(|part| part.iter().collect::<String>()).collect::<Vec<_>>().join("-");
        // About one in fifty could pass for plain words, and agents could then send it on.
        if guard::pairing_code_in(&code) {
            return code;
        }
    }
}

/// Reads a code however it was typed: in capitals, with spaces, with an O for a zero, or as the whole command.
pub fn parse(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase();
    let text = text.strip_prefix("kinwire join").unwrap_or(&text);
    let mut code = String::new();
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        };
        if !c.is_ascii() || !LETTERS.contains(&(c as u8)) {
            return None;
        }
        code.push(c);
    }
    (code.len() == LENGTH).then_some(code)
}

/// Slow on purpose: the key is seen by the servers that help computers find each other, and must not lead back to the code.
async fn keys(code: &str) -> Result<(SecretKey, [u8; 32])> {
    let code = parse(code).context("that is not a code")?;
    tokio::task::spawn_blocking(move || {
        let cost = argon2::Params::new(64 * 1024, 3, 1, Some(64)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut out = [0u8; 64];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, cost)
            .hash_password_into(code.as_bytes(), b"kinwire short code 1", &mut out)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let (key, proof): ([u8; 32], [u8; 32]) = (out[..32].try_into()?, out[32..].try_into()?);
        Ok((SecretKey::from_bytes(&key), proof))
    })
    .await?
}

/// The other side is known to have the code already, because its key is made from it. So the proof goes to nobody else.
async fn ask(conn: &Connection, proof: &[u8; 32]) -> Result<Invite> {
    let bytes = timeout(STEP, async {
        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(proof).await?;
        send.finish()?;
        anyhow::Ok(recv.read_to_end(8 * 1024).await?)
    })
    .await
    .context("the other computer did not answer")??;
    postcard::from_bytes(&bytes).ok().context("the other computer gave an answer that makes no sense")
}

async fn answer(conn: &Connection, proof: &[u8; 32], invite: &Invite) -> Result<()> {
    timeout(STEP, async {
        let (mut send, mut recv) = conn.accept_bi().await?;
        let given = recv.read_to_end(64).await?;
        ensure!(bool::from(given.as_slice().ct_eq(proof)), "a wrong proof");
        send.write_all(&postcard::to_stdvec(invite)?).await?;
        send.finish()?;
        conn.closed().await;
        anyhow::Ok(())
    })
    .await?
}

async fn serve(door: Endpoint, proof: [u8; 32], invite: Invite, open: impl Fn() -> bool) {
    let guests = Arc::new(Semaphore::new(8));
    while open() {
        let Ok(incoming) = timeout(Duration::from_secs(1), door.accept()).await else { continue };
        let Some(incoming) = incoming else { break };
        let Ok(place) = guests.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let invite = invite.clone();
        tokio::spawn(async move {
            let _place = place;
            if let Ok(Ok(conn)) = timeout(STEP, incoming).await {
                let done = answer(&conn, &proof, &invite).await;
                conn.close(VarInt::from_u32(0), b"done");
                if let Err(error) = done {
                    tracing::debug!("a code was not used right: {error:#}");
                }
            }
        });
    }
    door.close().await;
}

impl Node {
    fn is_public(&self) -> Result<bool> {
        let network = lock(&self.0.store).setting("network")?;
        Ok(matches!(Network::parse(network.as_deref().unwrap_or("public"))?, Network::Public))
    }

    /// A short code for an invite. `None` where computers do not use the public servers, which are needed to find each other by it.
    pub async fn shorten(&self, invite: &Invite) -> Result<Option<String>> {
        if !self.is_public()? {
            return Ok(None);
        }
        let code = new_code();
        let (key, proof) = keys(&code).await?;
        let door = Endpoint::builder(presets::N0).secret_key(key).alpns(vec![DOOR.to_vec()]).bind().await?;
        if timeout(Duration::from_secs(8), door.online()).await.is_err() {
            door.close().await;
            return Ok(None);
        }
        let (node, invite) = (self.clone(), invite.clone());
        let secret = invite.secret;
        tokio::spawn(
            async move { serve(door, proof, invite, || node.invite_open(&secret) && !node.0.endpoint.is_closed()).await },
        );
        Ok(Some(code))
    }

    /// The invite behind a short code.
    pub async fn open_code(&self, code: &str) -> Result<Invite> {
        if !self.is_public()? {
            bail!("short codes need the public servers, and this computer does not use them. Ask for the long code");
        }
        let (key, proof) = keys(code).await?;
        find(&self.0.endpoint, key.public(), &proof).await
    }
}

async fn find(from: &Endpoint, at: EndpointId, proof: &[u8; 32]) -> Result<Invite> {
    let start = Instant::now();
    // The code may be typed before the servers have heard of it.
    while start.elapsed() < FIND {
        if let Ok(Ok(conn)) = timeout(Duration::from_secs(10), from.connect(EndpointAddr::new(at), DOOR)).await {
            let Ok(invite) = ask(&conn, proof).await else {
                bail!("that code was used already, or it has expired; ask for a new one")
            };
            conn.close(VarInt::from_u32(0), b"thanks");
            ensure!(invite.expires > now(), "that code has expired; ask for a new one");
            return Ok(invite);
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    bail!(
        "no computer was found under that code. Check it for typing mistakes. It works once and for a short time, and both computers have to be online"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::RelayMode;

    #[test]
    fn codes_are_easy_to_type() {
        let code = new_code();
        assert_eq!((code.len(), code.matches('-').count()), (14, 2));
        let plain = code.replace('-', "");
        for typed in [
            code.clone(),
            code.to_uppercase(),
            format!(" {} ", code.replace('-', " ")),
            format!("kinwire join {code}\n"),
            plain.clone(),
        ] {
            assert_eq!(parse(&typed), Some(plain.clone()), "{typed}");
        }
        assert_eq!(parse("O1il-abcd-efgh"), Some("0111abcdefgh".into()));
        for wrong in ["", "abcd-efgh", "abcd-efgh-jkmu", "abcd-efgh-jkm!", "kinwire-qUFjJ_5jhnfPVz594k6U", "äbcd-efgh-jkmn"] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
        assert_ne!(new_code(), new_code());
    }

    async fn endpoint(key: SecretKey) -> Endpoint {
        Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(key)
            .alpns(vec![DOOR.to_vec()])
            .bind()
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_invite_goes_only_to_who_knows_the_code() {
        let code = new_code();
        let (key, proof) = keys(&code).await.unwrap();
        assert_eq!(keys(&code.to_uppercase()).await.unwrap().1, proof);
        assert_ne!(keys(&new_code()).await.unwrap().1, proof);
        let door = endpoint(key.clone()).await;
        let port = door.bound_sockets().iter().find(|s| s.is_ipv4()).unwrap().port();
        let addr = EndpointAddr::new(key.public()).with_ip_addr(([127, 0, 0, 1], port).into());
        let invite = Invite {
            addr: EndpointAddr::new(SecretKey::generate().public()),
            secret: random(),
            device: "mac".into(),
            person: "Ann".into(),
            mine: true,
            rooms: vec![],
            expires: now() + 60_000,
        };
        let open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let still = open.clone();
        let serving = tokio::spawn(serve(door, proof, invite.clone(), move || still.load(std::sync::atomic::Ordering::Relaxed)));

        // Whoever runs the servers knows the key and can call, but has no proof.
        let guest = endpoint(SecretKey::generate()).await;
        for wrong in [[0u8; 32], random()] {
            let conn = guest.connect(addr.clone(), DOOR).await.unwrap();
            assert!(ask(&conn, &wrong).await.is_err());
        }
        let conn = guest.connect(addr.clone(), DOOR).await.unwrap();
        assert_eq!(ask(&conn, &proof).await.unwrap().secret, invite.secret);
        conn.close(VarInt::from_u32(0), b"thanks");
        open.store(false, std::sync::atomic::Ordering::Relaxed);
        timeout(Duration::from_secs(5), serving).await.expect("the door stays open").unwrap();
    }
}
