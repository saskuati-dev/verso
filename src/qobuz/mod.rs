//! Ponte do Qobuz (Wine): faz ele aparecer no Linux como qualquer outro player (MPRIS).

mod state;

use state::State;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use zbus::{ObjectPath, OwnedVariant, Variant, interface, object_server::SignalEmitter};

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/keys.exe"));
const PATH: &str = "/org/mpris/MediaPlayer2";

/// Ajudante dentro do Wine. Fica aberto para o primeiro comando já sair rápido.
struct Keys {
    prefix: PathBuf,
    user: String,
    child: Option<Child>,
}

impl Keys {
    fn send(&mut self, cmd: &str) {
        let dead = self.child.as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None)));
        if dead && let Err(e) = self.start() {
            eprintln!("ajudante do Wine: {e}");
            return;
        }
        if self.write(cmd).is_err() {
            self.child = None;
        }
    }

    fn write(&mut self, cmd: &str) -> std::io::Result<()> {
        let pipe = self.child.as_mut().and_then(|c| c.stdin.as_mut());
        let pipe = pipe.ok_or(std::io::ErrorKind::BrokenPipe)?;
        writeln!(pipe, "{cmd}")?;
        pipe.flush()
    }

    fn start(&mut self) -> std::io::Result<()> {
        let dir = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir).join("verso");
        std::fs::create_dir_all(&dir)?;
        let exe = dir.join("qobuz-keys.exe");
        if std::fs::read(&exe).ok().as_deref() != Some(HELPER) {
            let new = dir.join("qobuz-keys.new");
            std::fs::write(&new, HELPER)?;
            std::fs::rename(new, &exe)?;
        }
        self.child = Some(
            Command::new("wine")
                .arg(exe)
                .env("WINEPREFIX", &self.prefix)
                .env("WINEDEBUG", "-all")
                .stdin(Stdio::piped())
                .stdout(Stdio::inherit())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let json = format!("C:\\users\\{}\\AppData\\Roaming\\Qobuz\\player-0.json", self.user);
        self.write(&format!("file {json}"))
    }
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<State>>,
    keys: Arc<Mutex<Keys>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, cmd: &str) {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).send(cmd);
    }

    fn seek(&self, ms: f64) {
        let length = self.state().length();
        if let Some(l) = length {
            self.send(&format!("seek {}", ((ms / l).clamp(0.0, 0.999) * 100_000.0).round() as u32));
        }
    }
}

struct Root;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}
    fn quit(&self) {}
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        "Qobuz"
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "Qobuz"
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec![]
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        vec![]
    }
}

struct Player(Shared);

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn play_pause(&self) {
        self.0.send("toggle");
    }
    fn play(&self) {
        if !self.0.state().playing {
            self.0.send("toggle");
        }
    }
    fn pause(&self) {
        if self.0.state().playing {
            self.0.send("toggle");
        }
    }
    fn stop(&self) {
        self.pause();
    }
    fn next(&self) {
        self.0.send("next");
    }
    fn previous(&self) {
        self.0.send("prev");
    }
    fn seek(&self, offset: i64) {
        let to = self.0.state().position() + offset as f64 / 1000.0;
        self.0.seek(to);
    }
    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        let id = self.0.state().track.clone();
        if id.is_some_and(|id| track.as_str().ends_with(&format!("/{id}"))) {
            self.0.seek(position as f64 / 1000.0);
        }
    }
    fn open_uri(&self, _uri: &str) {}
    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        let s = self.0.state();
        match (&s.track, s.playing) {
            (None, _) => "Stopped",
            (_, true) => "Playing",
            _ => "Paused",
        }
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let s = self.0.state();
        let mut out = HashMap::new();
        let mut put = |k: &str, v: Variant<'_>| {
            if let Ok(v) = v.try_to_owned() {
                out.insert(k.to_string(), v);
            }
        };
        let Some(id) = &s.track else { return out };
        if let Ok(p) = ObjectPath::try_from(format!("/com/qobuz/track/{id}")) {
            put("mpris:trackid", p.into());
        }
        if let Some(m) = &s.meta {
            put("mpris:length", ((m.length_ms * 1000.0) as i64).into());
            put("xesam:title", m.title.as_str().into());
            put("xesam:artist", vec![m.artist.as_str()].into());
            put("xesam:album", m.album.as_str().into());
            put("xesam:trackNumber", m.number.into());
            if !m.art.is_empty() {
                put("mpris:artUrl", m.art.as_str().into());
            }
        }
        out
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        (self.0.state().position() * 1000.0) as i64
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

/// O Qobuz deste prefixo do Wine está aberto?
fn running(prefix: &Path) -> bool {
    let wanted = format!("WINEPREFIX={}", prefix.display());
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else { return false };
        let has = |s: &[u8]| cmd.windows(s.len()).any(|w| w == s);
        (cmd.starts_with(b"C:") || cmd.starts_with(b"/h"))
            && has(b"Qobuz.exe")
            && !has(b"--type=")
            && std::fs::read(e.path().join("environ"))
                .is_ok_and(|env| env.split(|c| *c == 0).any(|v| v == wanted.as_bytes()))
    })
}

/// Espera o Qobuz abrir, serve o MPRIS e termina quando ele fecha.
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let home = dirs::home_dir().ok_or("sem pasta pessoal")?;
    let prefix = std::env::var_os("WINEPREFIX").map_or_else(|| home.join(".wine"), PathBuf::from);
    let user = std::env::var("USER")?;
    let mut tries = 0;
    while !running(&prefix) {
        tries += 1;
        if tries > 40 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    let mut state = State::new(&prefix, &user);
    state.refresh();
    let shared = Shared {
        state: Arc::new(Mutex::new(state)),
        keys: Arc::new(Mutex::new(Keys { prefix: prefix.clone(), user, child: None })),
    };
    let conn = zbus::connection::Builder::session()
        .serve_at(PATH, Root)
        .serve_at(PATH, Player(shared.clone()))
        .name("org.mpris.MediaPlayer2.qobuz")
        .build()
        .await?;
    let player = conn.object_server().interface::<_, Player>(PATH).await?;
    shared.send("");

    let snapshot = |s: &State| (s.track.clone(), s.playing, s.meta.clone());
    let mut last = snapshot(&shared.state());
    let (mut n, mut gone) = (0u32, 0);
    while gone < 3 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        n += 1;
        let (now, jumped) = {
            let mut s = shared.state();
            let (before, track) = (s.position(), s.track.clone());
            s.refresh();
            let after = s.position();
            let jumped = track == s.track && (after - before).abs() > 1500.0;
            (snapshot(&s), jumped.then_some((after * 1000.0) as i64))
        };
        if now != last {
            last = now;
            let p = player.get().await;
            p.metadata_changed(player.signal_emitter()).await?;
            p.playback_status_changed(player.signal_emitter()).await?;
        }
        if let Some(us) = jumped {
            Player::seeked(player.signal_emitter(), us).await?;
        }
        if n % 12 == 0 {
            gone = if running(&prefix) { 0 } else { gone + 1 };
        }
    }
    Ok(())
}
