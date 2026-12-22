//! Windows: programas que aparecem nos controles de mídia do sistema.

use super::Player;
use lyricsmpris::mpris::windows as system;
use tokio::task::spawn_blocking;

pub async fn list() -> Vec<Player> {
    let sessions = spawn_blocking(system::sessions).await.unwrap_or_default();
    let player = |s: system::Session| Player {
        service: s.id,
        identity: s.name,
        playing: s.playing,
        // O motor de letras também tira os espaços das pontas.
        title: s.title.trim().into(),
        artist: s.artist.trim().into(),
        album: s.album.trim().into(),
        art_url: if s.art.is_empty() { String::new() } else { format!("smtc:{}", s.art) },
        track_id: String::new(),
        length: s.length,
        can_seek: s.can_seek,
    };
    sessions.into_iter().map(player).collect()
}

/// Comandos simples: `PlayPause`, `Next`, `Previous`.
pub async fn command(service: &str, member: &str) -> Result<(), String> {
    let (id, member) = (service.to_string(), member.to_string());
    spawn_blocking(move || system::command(&id, &member)).await.map_err(|e| e.to_string())?
}

/// Vai para `to` segundos.
pub async fn seek(p: &Player, _from: f64, to: f64) -> Result<(), String> {
    let id = p.service.clone();
    spawn_blocking(move || system::seek(&id, to)).await.map_err(|e| e.to_string())?
}
