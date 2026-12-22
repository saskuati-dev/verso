//! Windows: o mesmo papel do MPRIS, pela API de mídia do sistema (SMTC).
//!
//! Uma thread lê todas as sessões algumas vezes por segundo e guarda um retrato;
//! o motor de letras e a interface consultam esse retrato.

use crate::mpris::TrackMetadata;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

/// Intervalo entre leituras.
const EVERY: Duration = Duration::from_millis(250);
/// Diferença entre a posição lida e a esperada que conta como um pulo.
const JUMP: f64 = 0.8;

#[derive(thiserror::Error, Debug)]
pub enum MprisError {
    #[error("{0}")]
    System(String),
}

/// Um programa tocando (ou pausado).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub position: f64,
    pub length: Option<f64>,
    pub can_seek: bool,
    /// Identifica a capa, para [`art`]; vazio se não há.
    pub art: String,
}

impl Session {
    fn track(&self) -> TrackMetadata {
        TrackMetadata {
            title: self.title.trim().into(),
            artist: self.artist.trim().into(),
            album: self.album.trim().into(),
            length: self.length,
            ..Default::default()
        }
    }
}

struct Shot {
    at: Instant,
    sessions: Vec<Session>,
    art: HashMap<String, Vec<u8>>,
}

static SHOT: LazyLock<Mutex<Shot>> =
    LazyLock::new(|| Mutex::new(Shot { at: Instant::now(), sessions: vec![], art: HashMap::new() }));
static START: Once = Once::new();

/// Sessões abertas agora, com a posição já corrigida para este instante.
pub fn sessions() -> Vec<Session> {
    START.call_once(|| {
        let (first, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            source::init();
            let mut reader = source::Reader::default();
            loop {
                let (sessions, art) = reader.read();
                *SHOT.lock().unwrap() = Shot { at: Instant::now(), sessions, art };
                let _ = first.send(());
                std::thread::sleep(EVERY);
            }
        });
        // Espera a primeira leitura.
        let _ = done.recv_timeout(Duration::from_secs(3));
    });
    let shot = SHOT.lock().unwrap();
    let ago = shot.at.elapsed().as_secs_f64();
    let mut list = shot.sessions.clone();
    for s in list.iter_mut().filter(|s| s.playing) {
        s.position += ago;
    }
    list
}

/// Bytes da imagem da capa.
pub fn art(key: &str) -> Option<Vec<u8>> {
    SHOT.lock().unwrap().art.get(key).cloned()
}

/// `PlayPause`, `Next` ou `Previous`. Bloqueia até o programa responder.
pub fn command(id: &str, member: &str) -> Result<(), String> {
    source::command(id, member)
}

/// Vai para `to` segundos. Bloqueia até o programa responder.
pub fn seek(id: &str, to: f64) -> Result<(), String> {
    source::seek(id, to)
}

fn find(id: &str) -> Option<Session> {
    sessions().into_iter().find(|s| s.id == id)
}

fn status(s: &Session) -> &'static str {
    if s.playing { "Playing" } else { "Paused" }
}

pub async fn find_active_service(_block: &[String], target: &[String]) -> Result<Option<String>, MprisError> {
    let list = sessions();
    let wanted = |s: &&Session| target.is_empty() || target.contains(&s.id);
    let best = list.iter().filter(wanted).max_by_key(|s| s.playing);
    Ok(best.map(|s| s.id.clone()))
}

pub async fn get_playback_status(id: &str) -> String {
    find(id).map_or("Stopped", |s| status(&s)).into()
}

pub async fn get_position(id: &str) -> Result<f64, MprisError> {
    Ok(find(id).map_or(0.0, |s| s.position))
}

pub async fn get_metadata(id: &str) -> Result<TrackMetadata, MprisError> {
    Ok(find(id).map(|s| s.track()).unwrap_or_default())
}

/// Avisa o motor de letras do que mudou no programa seguido.
pub struct MprisEventHandler {
    events: tokio::sync::mpsc::Sender<crate::event::Event>,
    target: Vec<String>,
}

impl MprisEventHandler {
    pub async fn new(
        events: tokio::sync::mpsc::Sender<crate::event::Event>,
        _block: Vec<String>,
        target: Vec<String>,
    ) -> Result<Self, MprisError> {
        Ok(Self { events, target })
    }

    pub async fn handle_events(&mut self) -> Result<(), MprisError> {
        use crate::event::Event;
        let mut last: Option<(Session, Instant)> = None;
        let mut every = tokio::time::interval(EVERY);
        loop {
            every.tick().await;
            let id = find_active_service(&[], &self.target).await?;
            let now = id.as_deref().and_then(find);
            let at = Instant::now();
            let same = match (&last, &now) {
                (Some((a, _)), Some(b)) => a.id == b.id && a.playing == b.playing && a.track() == b.track(),
                (None, None) => true,
                _ => false,
            };
            let event = match &now {
                Some(s) if !same => {
                    Some(Event::PlayerUpdate(s.track(), s.position, s.id.clone(), Some(status(s).into()), at))
                }
                None if !same => Some(Event::PlayerUpdate(
                    TrackMetadata::default(),
                    0.0,
                    String::new(),
                    Some("Stopped".into()),
                    at,
                )),
                Some(s) => last.as_ref().and_then(|(old, t)| {
                    let expected = old.position + if old.playing { t.elapsed().as_secs_f64() } else { 0.0 };
                    let jumped = (s.position - expected).abs() > JUMP;
                    jumped.then(|| Event::Seeked(s.track(), s.position, s.id.clone(), at))
                }),
                None => None,
            };
            if let Some(e) = event
                && self.events.send(e).await.is_err()
            {
                return Ok(());
            }
            last = now.map(|s| (s, at));
        }
    }
}

#[cfg(not(feature = "player-falso"))]
mod source {
    use super::Session;
    use std::collections::HashMap;
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::time::{Duration, Instant, SystemTime};
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Raw, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::Result;

    /// Segundos entre 1601 (época do Windows) e 1970.
    const EPOCH: f64 = 11_644_473_600.0;
    /// A capa costuma chegar depois do título: relê de tempos em tempos.
    const ART_EVERY: Duration = Duration::from_secs(3);

    pub fn init() {
        // SAFETY: prepara só a thread atual; repetir não tem efeito.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    }

    struct Art {
        title: String,
        at: Instant,
        key: String,
        bytes: Vec<u8>,
    }

    #[derive(Default)]
    pub struct Reader {
        manager: Option<Manager>,
        art: HashMap<String, Art>,
    }

    /// Cada sessão com seu nome único (dois programas iguais ganham `#2`).
    fn named(m: &Manager) -> Result<Vec<(String, Raw)>> {
        let mut out: Vec<(String, Raw)> = vec![];
        for s in m.GetSessions()? {
            let app = s.SourceAppUserModelId()?.to_string();
            let n = out.iter().filter(|(id, _)| id.split('#').next() == Some(&app)).count();
            out.push((if n == 0 { app } else { format!("{app}#{}", n + 1) }, s));
        }
        Ok(out)
    }

    /// `Spotify.exe`, `Autor.App_x1y2!Spotify`... para um nome legível.
    fn pretty(id: &str) -> String {
        if id.starts_with("308046B0AF4A39CB") {
            return "Firefox".into();
        }
        let s = id.rsplit(['!', '\\']).next().unwrap_or(id);
        let s = s.split('#').next().unwrap_or(s);
        let s = s.strip_suffix(".exe").or_else(|| s.strip_suffix(".EXE")).unwrap_or(s);
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
    }

    fn picture(r: &IRandomAccessStreamReference) -> Result<Vec<u8>> {
        let stream = r.OpenReadAsync()?.join()?;
        let size = stream.Size()?.min(12 << 20) as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let got = reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0; got as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(bytes)
    }

    impl Reader {
        pub fn read(&mut self) -> (Vec<Session>, HashMap<String, Vec<u8>>) {
            if self.manager.is_none() {
                self.manager = Manager::RequestAsync().and_then(|o| o.join()).ok();
            }
            let list = match self.manager.as_ref().map(named) {
                Some(Ok(l)) => l,
                _ => {
                    self.manager = None;
                    vec![]
                }
            };
            self.art.retain(|id, _| list.iter().any(|(i, _)| i == id));
            let sessions: Vec<_> = list.into_iter().filter_map(|(id, raw)| self.session(id, &raw).ok()).collect();
            let art = self.art.values().filter(|a| !a.key.is_empty()).map(|a| (a.key.clone(), a.bytes.clone()));
            (sessions, art.collect())
        }

        fn session(&mut self, id: String, raw: &Raw) -> Result<Session> {
            let props = raw.TryGetMediaPropertiesAsync()?.join()?;
            let play = raw.GetPlaybackInfo()?;
            let time = raw.GetTimelineProperties()?;
            let text = |s: Result<windows::core::HSTRING>| s.map(|s| s.to_string()).unwrap_or_default();
            let secs = |t: windows::Foundation::TimeSpan| t.Duration as f64 / 1e7;

            let playing = play.PlaybackStatus()? == Status::Playing;
            let start = secs(time.StartTime()?);
            let length = Some(secs(time.EndTime()?) - start).filter(|l| *l > 0.0);
            let mut position = secs(time.Position()?) - start;
            // O programa só informa a posição de vez em quando; o resto é o relógio.
            let updated = time.LastUpdatedTime()?.UniversalTime as f64 / 1e7 - EPOCH;
            if playing && updated > 0.0 {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
                let rate = play.PlaybackRate().and_then(|r| r.Value()).unwrap_or(1.0);
                position += (now - updated).max(0.0) * rate;
            }
            let title = text(props.Title());
            let mut artist = text(props.Artist());
            if artist.is_empty() {
                artist = text(props.AlbumArtist());
            }

            let old = self.art.get(&id);
            if old.is_none_or(|a| a.title != title || a.at.elapsed() > ART_EVERY) {
                let bytes = props.Thumbnail().and_then(|r| picture(&r)).unwrap_or_default();
                let mut h = DefaultHasher::new();
                bytes.hash(&mut h);
                let key = if bytes.is_empty() { String::new() } else { format!("{:x}", h.finish()) };
                self.art.insert(id.clone(), Art { title: title.clone(), at: Instant::now(), key, bytes });
            }
            Ok(Session {
                name: pretty(&id),
                playing,
                title,
                artist,
                album: text(props.AlbumTitle()),
                position: position.clamp(0.0, length.unwrap_or(f64::MAX)),
                length,
                can_seek: play.Controls().and_then(|c| c.IsPlaybackPositionEnabled()).unwrap_or(false),
                art: self.art.get(&id).map(|a| a.key.clone()).unwrap_or_default(),
                id,
            })
        }
    }

    fn with(id: &str, f: impl Fn(&Raw) -> Result<bool>) -> std::result::Result<(), String> {
        init();
        let run = || -> Result<Option<bool>> {
            let list = named(&Manager::RequestAsync()?.join()?)?;
            list.iter().find(|(i, _)| i == id).map(|(_, s)| f(s)).transpose()
        };
        match run() {
            Ok(Some(true)) => Ok(()),
            Ok(Some(false)) => Err("O programa recusou o comando".into()),
            Ok(None) => Err("O programa fechou".into()),
            Err(e) => Err(e.message()),
        }
    }

    pub fn command(id: &str, member: &str) -> std::result::Result<(), String> {
        with(id, |s| match member {
            "Next" => s.TrySkipNextAsync()?.join(),
            "Previous" => s.TrySkipPreviousAsync()?.join(),
            _ => s.TryTogglePlayPauseAsync()?.join(),
        })
    }

    pub fn seek(id: &str, to: f64) -> std::result::Result<(), String> {
        with(id, |s| s.TryChangePlaybackPositionAsync((to * 1e7) as i64)?.join())
    }

    #[cfg(test)]
    mod tests {
        /// Precisa de um Windows de verdade: `cargo test -- --ignored sessao_real`.
        #[test]
        #[ignore = "cria uma sessão de mídia no sistema"]
        fn sessao_real() -> windows::core::Result<()> {
            use windows::Media::{MediaPlaybackStatus, MediaPlaybackType, Playback::MediaPlayer};
            super::init();
            let player = MediaPlayer::new()?;
            player.CommandManager()?.SetIsEnabled(false)?;
            let c = player.SystemMediaTransportControls()?;
            c.SetIsEnabled(true)?;
            c.SetIsPlayEnabled(true)?;
            c.SetIsPauseEnabled(true)?;
            let d = c.DisplayUpdater()?;
            d.SetType(MediaPlaybackType::Music)?;
            d.MusicProperties()?.SetTitle(&"Título".into())?;
            d.MusicProperties()?.SetArtist(&"Artista".into())?;
            d.Update()?;
            c.SetPlaybackStatus(MediaPlaybackStatus::Playing)?;
            std::thread::sleep(std::time::Duration::from_secs(2));
            let all = crate::mpris::windows::sessions();
            let found = all.iter().find(|s| s.title == "Título");
            assert!(found.is_some_and(|s| s.artist == "Artista" && s.playing), "{all:?}");
            Ok(())
        }

        #[test]
        fn names() {
            for (id, name) in [
                ("Spotify.exe", "Spotify"),
                ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
                ("308046B0AF4A39CB", "Firefox"),
                ("chrome#2", "Chrome"),
            ] {
                assert_eq!(super::pretty(id), name);
            }
        }
    }
}

/// Só para testes sem um player de verdade (o Wine não oferece a API de mídia).
#[cfg(feature = "player-falso")]
mod source {
    use super::Session;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    use std::time::Instant;

    /// (tocando, posição, desde quando)
    static STATE: LazyLock<Mutex<(bool, f64, Instant)>> = LazyLock::new(|| Mutex::new((true, 60.0, Instant::now())));

    pub fn init() {}

    #[derive(Default)]
    pub struct Reader;

    fn position() -> f64 {
        let s = STATE.lock().unwrap();
        s.1 + if s.0 { s.2.elapsed().as_secs_f64() } else { 0.0 }
    }

    impl Reader {
        pub fn read(&mut self) -> (Vec<Session>, HashMap<String, Vec<u8>>) {
            let playing = STATE.lock().unwrap().0;
            let s = Session {
                id: "falso.exe".into(),
                name: "Falso".into(),
                playing,
                title: "Uprising".into(),
                artist: "Muse".into(),
                album: "The Resistance".into(),
                position: position(),
                length: Some(304.0),
                can_seek: true,
                art: "capa".into(),
            };
            (vec![s], HashMap::from([("capa".into(), include_bytes!("capa-teste.png").to_vec())]))
        }
    }

    pub fn command(_: &str, member: &str) -> Result<(), String> {
        eprintln!("comando {member}");
        let p = position();
        let mut s = STATE.lock().unwrap();
        *s = (if member == "PlayPause" { !s.0 } else { s.0 }, p, Instant::now());
        Ok(())
    }

    pub fn seek(_: &str, to: f64) -> Result<(), String> {
        eprintln!("pulo {to:.1}");
        let mut s = STATE.lock().unwrap();
        (s.1, s.2) = (to, Instant::now());
        Ok(())
    }
}
