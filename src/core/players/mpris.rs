//! Linux: qualquer programa que fale MPRIS no D-Bus.

use super::Player;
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
