//! Fontes de áudio: qualquer programa que fale MPRIS no D-Bus.

use futures_util::future::join_all;
use lyricsmpris::mpris::connection::get_dbus_conn;
use lyricsmpris::mpris::metadata::{extract_length_seconds, extract_string_or_first_item};
use std::collections::HashMap;
use std::time::Duration;
use zbus::OwnedVariant;

const PATH: &str = "/org/mpris/MediaPlayer2";
const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const TIMEOUT: Duration = Duration::from_millis(400);

type Props = HashMap<String, OwnedVariant>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Player {
    pub service: String,
    pub identity: String,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub track_id: String,
    pub length: Option<f64>,
    pub can_seek: bool,
}

impl Player {
    /// Identifica a música (o id sozinho não serve: navegadores repetem sempre o mesmo).
    pub fn track_key(&self) -> String {
        format!("{}\n{}\n{}\n{}", self.service, self.track_id, self.artist, self.title)
    }
}

fn flag(p: &Props, key: &str) -> bool {
    p.get(key).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn text(p: &Props, key: &str) -> String {
    p.get(key).and_then(extract_string_or_first_item).unwrap_or_default()
}

async fn get_all(conn: &zbus::Connection, service: &str, iface: &str) -> Option<Props> {
    let body = (iface,);
    let call = conn.call_method(Some(service), PATH, Some(PROPS), "GetAll", &body);
    let reply = tokio::time::timeout(TIMEOUT, call).await.ok()?.ok()?;
    reply.body().deserialize::<Props>().ok()
}

async fn read(conn: &zbus::Connection, service: String) -> Option<Player> {
    let (player, root) =
        tokio::join!(get_all(conn, &service, PLAYER), get_all(conn, &service, "org.mpris.MediaPlayer2"));
    let player = player?;
    let meta: Props = player
        .get("Metadata")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Props::try_from(v).ok())
        .unwrap_or_default();
    let identity = root.map(|r| text(&r, "Identity")).unwrap_or_default();
    Some(Player {
        identity: if identity.is_empty() { service.trim_start_matches(PREFIX).to_string() } else { identity },
        playing: text(&player, "PlaybackStatus") == "Playing",
        title: text(&meta, "xesam:title"),
        artist: text(&meta, "xesam:artist"),
        album: text(&meta, "xesam:album"),
        art_url: text(&meta, "mpris:artUrl"),
        track_id: text(&meta, "mpris:trackid"),
        length: meta.get("mpris:length").and_then(extract_length_seconds).filter(|l| *l > 0.0),
        can_seek: flag(&player, "CanSeek"),
        service,
    })
}

/// Todas as fontes abertas agora.
pub async fn list() -> Vec<Player> {
    let Ok(conn) = get_dbus_conn().await else {
        return vec![];
    };
    let call = conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "ListNames",
        &(),
    );
    let names: Vec<String> = match call.await {
        Ok(r) => r.body().deserialize().unwrap_or_default(),
        Err(_) => vec![],
    };
    let mut names: Vec<String> =
        names.into_iter().filter(|n| n.starts_with(PREFIX) && !n.ends_with(".playerctld")).collect();
    names.sort();
    join_all(names.into_iter().map(|n| read(&conn, n))).await.into_iter().flatten().collect()
}

/// Comandos simples: `PlayPause`, `Next`, `Previous`.
pub async fn command(service: &str, member: &str) -> Result<(), String> {
    let conn = get_dbus_conn().await.map_err(|e| e.to_string())?;
    let r = conn.call_method(Some(service), PATH, Some(PLAYER), member, &()).await;
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// Vai para `to` segundos. Sem id de faixa válido, usa o salto relativo.
pub async fn seek(p: &Player, from: f64, to: f64) -> Result<(), String> {
    let conn = get_dbus_conn().await.map_err(|e| e.to_string())?;
    let us = |s: f64| (s * 1e6) as i64;
    let dest = Some(p.service.as_str());
    let r = match zbus::ObjectPath::try_from(p.track_id.as_str()) {
        Ok(id) if p.track_id != "/" => conn.call_method(dest, PATH, Some(PLAYER), "SetPosition", &(id, us(to))).await,
        _ => conn.call_method(dest, PATH, Some(PLAYER), "Seek", &(us(to - from),)).await,
    };
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// Decide qual fonte seguir: a fixada; senão a que toca; entre várias, a que começou por último.
#[derive(Debug, Default)]
pub struct Selector {
    pub pinned: Option<String>,
    current: Option<String>,
    /// Pausada por aqui: continua na tela até outra fonte começar.
    held: Option<String>,
    started: HashMap<String, u64>,
    clock: u64,
}

impl Selector {
    pub fn new(pinned: Option<String>) -> Self {
        Self { pinned, ..Default::default() }
    }

    pub fn pick(&mut self, players: &[Player]) -> Option<String> {
        self.started.retain(|s, _| players.iter().any(|p| p.service == *s && p.playing));
        for p in players.iter().filter(|p| p.playing) {
            if !self.started.contains_key(&p.service) {
                self.clock += 1;
                self.started.insert(p.service.clone(), self.clock);
                self.held.take_if(|h| *h != p.service);
            }
        }
        let open = |s: &String| players.iter().any(|p| p.service == *s);
        self.current = self
            .pinned
            .clone()
            .filter(|s| open(s))
            .or_else(|| self.held.clone().filter(|s| open(s)))
            .or_else(|| self.started.iter().max_by_key(|(_, t)| **t).map(|(s, _)| s.clone()))
            .or_else(|| self.current.take().filter(|s| open(s)))
            .or_else(|| players.iter().find(|p| !p.title.is_empty()).map(|p| p.service.clone()))
            .or_else(|| players.first().map(|p| p.service.clone()));
        self.current.clone()
    }

    /// Chamada quando o usuário pausa ou retoma pela interface.
    pub fn hold_current(&mut self) {
        self.held = self.current.clone();
    }

    /// Automática → cada fonte → automática.
    pub fn cycle(&mut self, players: &[Player]) {
        let at = self.pinned.as_ref().and_then(|s| players.iter().position(|p| p.service == *s));
        self.pinned = players.get(at.map_or(0, |i| i + 1)).map(|p| p.service.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(service: &str, playing: bool) -> Player {
        Player { service: service.into(), playing, title: "x".into(), ..Default::default() }
    }

    #[test]
    fn follows_last_started_and_stays_when_all_pause() {
        let mut s = Selector::default();
        assert_eq!(s.pick(&[p("a", true), p("b", false)]).as_deref(), Some("a"));
        assert_eq!(s.pick(&[p("a", true), p("b", true)]).as_deref(), Some("b"));
        assert_eq!(s.pick(&[p("a", true), p("b", false)]).as_deref(), Some("a"));
        assert_eq!(s.pick(&[p("b", false), p("a", false)]).as_deref(), Some("a"));
        assert_eq!(s.pick(&[p("b", false)]).as_deref(), Some("b"));
        assert_eq!(s.pick(&[]), None);
    }

    #[test]
    fn pausing_here_does_not_jump_to_another_source() {
        let mut s = Selector::default();
        s.pick(&[p("a", true), p("b", false)]);
        s.pick(&[p("a", true), p("b", true)]);
        s.hold_current();
        assert_eq!(s.pick(&[p("a", true), p("b", false)]).as_deref(), Some("b"));
        s.pick(&[p("a", false), p("b", false)]);
        assert_eq!(s.pick(&[p("a", true), p("b", false)]).as_deref(), Some("a"));
    }

    #[test]
    fn pin_wins_and_cycles_back_to_auto() {
        let l = [p("a", true), p("b", false)];
        let mut s = Selector::default();
        s.cycle(&l);
        s.cycle(&l);
        assert_eq!(s.pick(&l).as_deref(), Some("b"));
        assert_eq!(s.pick(&l[..1]).as_deref(), Some("a")); // a fixada fechou
        s.cycle(&l);
        assert_eq!(s.pinned, None);
    }
}
