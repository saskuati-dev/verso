//! O que o Qobuz está tocando, lido só dos arquivos que ele mesmo grava.

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: String,
    pub length_ms: f64,
    pub number: i32,
}

pub struct State {
    drive: PathBuf,
    data: PathBuf,
    pub track: Option<String>,
    pub playing: bool,
    pub meta: Option<Meta>,
    /// Posição (ms) válida no instante `ts` (ms desde 1970).
    pos: f64,
    ts: f64,
    log: Option<PathBuf>,
    offset: u64,
    rest: Vec<u8>,
    json_time: Option<SystemTime>,
    retry: Option<Instant>,
}

#[derive(Debug, PartialEq)]
enum Entry<'a> {
    Track { id: &'a str, playing: bool },
    Status(&'a str),
    Loading(&'a str),
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// `2026-12-22T14:26:32.233Z` em ms desde 1970.
fn timestamp(s: &str) -> Option<f64> {
    let (date, time) = s.strip_suffix('Z')?.split_once('T')?;
    let mut d = date.split('-').map(|v| v.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':');
    let (h, min) = (t.next()?.parse::<f64>().ok()?, t.next()?.parse::<f64>().ok()?);
    let sec = t.next()?.parse::<f64>().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some((days as f64 * 86_400.0 + h * 3600.0 + min * 60.0 + sec) * 1000.0)
}

fn parse(line: &str) -> Option<(f64, Entry<'_>)> {
    let (time, what) = line.trim_end().split_once(": ")?;
    let id = |s: &'_ str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let first = |s| str::split_whitespace(s).next().unwrap_or("");
    let entry = if let Some(t) = what.strip_prefix("Play track ") {
        Entry::Track { id: first(t), playing: true }
    } else if let Some(t) = what.strip_prefix("Pause track ") {
        Entry::Track { id: first(t), playing: false }
    } else if let Some(s) = what.strip_prefix("Status has changed to ") {
        Entry::Status(first(s))
    } else {
        Entry::Loading(what.strip_prefix("Start loading track ")?.strip_suffix(" on player current")?)
    };
    match entry {
        Entry::Track { id: t, .. } | Entry::Loading(t) if !id(t) => None,
        e => Some((timestamp(time)?, e)),
    }
}

impl State {
    pub fn new(prefix: &Path, user: &str) -> Self {
        let drive = prefix.join("drive_c");
        Self {
            data: drive.join(format!("users/{user}/AppData/Roaming/Qobuz")),
            drive,
            track: None,
            playing: false,
            meta: None,
            pos: 0.0,
            ts: 0.0,
            log: None,
            offset: 0,
            rest: vec![],
            json_time: None,
            retry: None,
        }
    }

    pub fn position_at(&self, now: f64) -> f64 {
        let p = self.pos + if self.playing { (now - self.ts).max(0.0) } else { 0.0 };
        self.length().map_or(p, |l| p.min(l)).max(0.0)
    }

    pub fn position(&self) -> f64 {
        self.position_at(now_ms())
    }

    pub fn length(&self) -> Option<f64> {
        self.meta.as_ref().map(|m| m.length_ms).filter(|l| *l > 0.0)
    }

    fn anchor(&mut self, ts: f64) {
        self.pos = self.position_at(ts);
        self.ts = ts;
    }

    fn set_track(&mut self, id: &str, ts: f64) {
        if self.track.as_deref() != Some(id) {
            self.track = Some(id.into());
            self.meta = None;
            self.retry = None;
            self.pos = 0.0;
            self.ts = ts;
            // A posição da faixa nova pode já estar gravada: relê o arquivo.
            self.json_time = None;
        }
    }

    fn apply(&mut self, ts: f64, e: Entry) {
        match e {
            Entry::Track { id, playing } => {
                self.set_track(id, ts);
                self.anchor(ts);
                self.playing = playing;
            }
            Entry::Status(s) => {
                self.anchor(ts);
                self.playing = matches!(s, "Playing" | "Buffering");
            }
            Entry::Loading(id) => self.set_track(id, ts),
        }
    }

    pub fn refresh(&mut self) {
        let _ = self.read_log();
        let _ = self.read_player();
        self.read_meta();
    }

    fn read_log(&mut self) -> Option<()> {
        let newest = std::fs::read_dir(self.data.join("logs"))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "txt"))
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())?;
        let size = newest.metadata().ok()?.len();
        if self.log.as_ref() != Some(&newest) || size < self.offset {
            self.log = Some(newest.clone());
            self.offset = 0;
            self.rest.clear();
        }
        if size == self.offset {
            return None;
        }
        let mut f = File::open(newest).ok()?;
        f.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut b = std::mem::take(&mut self.rest);
        self.offset += f.read_to_end(&mut b).ok()? as u64;
        let end = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
        self.rest = b.split_off(end);
        for line in String::from_utf8_lossy(&b).lines() {
            if let Some((ts, e)) = parse(line) {
                self.apply(ts, e);
            }
        }
        Some(())
    }

    fn read_player(&mut self) -> Option<()> {
        let f = self.data.join("player-0.json");
        let time = f.metadata().ok()?.modified().ok()?;
        if self.json_time == Some(time) {
            return None;
        }
        let d: Value = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
        self.json_time = Some(time);
        let q = &d["playqueue"]["data"];
        let list = if q["shuffled"].as_bool() == Some(true) { "shuffledItems" } else { "items" };
        let id = &q[list][q["currentIndex"].as_u64()? as usize]["trackId"];
        let id = id.as_str().map_or_else(|| id.to_string(), Into::into);
        let p = &d["player"]["data"]["position"];
        let (value, ts) = (p["value"].as_f64()?, p["timestamp"].as_f64()?);
        if self.track.as_deref() == Some(&id) && ts >= self.ts {
            self.pos = value;
            self.ts = ts;
        }
        Some(())
    }

    fn read_meta(&mut self) {
        if self.meta.is_some() || self.retry.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        let Some(track) = &self.track else { return };
        self.retry = Some(Instant::now());
        self.meta = self.query(track);
    }

    fn query(&self, track: &str) -> Option<Meta> {
        let db = Connection::open_with_flags(self.data.join("qobuz.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        db.busy_timeout(Duration::from_millis(500)).ok()?;
        let (data, duration) = db
            .query_row("select data, duration from L_Track where track_id = ?1 limit 1", [track], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1).unwrap_or(None)))
            })
            .ok()?;
        let d: Value = serde_json::from_str(&data).ok()?;
        let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let album = &d["album"];
        let title = text(&d["title"])?;
        let art = text(&album["image"]["large"]).unwrap_or_default();
        Some(Meta {
            title: text(&d["version"]).map_or_else(|| title.clone(), |v| format!("{title} ({v})")),
            artist: text(&d["performer"]["name"]).or_else(|| text(&album["artist"]["name"])).unwrap_or_default(),
            album: text(&album["title"]).unwrap_or_default(),
            art: self.local_art(&art),
            length_ms: duration.filter(|s| *s > 0.0).or(d["duration"].as_f64()).unwrap_or(0.0) * 1000.0,
            number: d["track_number"].as_i64().unwrap_or(0) as i32,
        })
    }

    /// `C:\...` vira `file://...`; endereços da internet passam direto.
    fn local_art(&self, art: &str) -> String {
        match art.get(..2) {
            Some(c) if c.eq_ignore_ascii_case("c:") => {
                let p = format!("{}{}", self.drive.display(), art[2..].replace('\\', "/"));
                let parts: Vec<_> = p.split('/').map(urlencoding::encode).collect();
                format!("file://{}", parts.join("/"))
            }
            _ => art.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_log_lines() {
        assert_eq!(timestamp("1970-01-02T00:00:01.500Z"), Some(86_401_500.0));
        assert_eq!(timestamp("2024-02-29T12:00:00.000Z"), Some(1_709_208_000_000.0));
        let e = |l| parse(l).map(|(_, e)| e);
        assert_eq!(
            e("2026-12-22T14:28:21.459Z: Pause track 27223248 "),
            Some(Entry::Track { id: "27223248", playing: false })
        );
        assert_eq!(e("2026-12-22T14:28:21.459Z: Status has changed to Stopped"), Some(Entry::Status("Stopped")));
        assert_eq!(e("2026-12-22T14:28:21.459Z: Start loading track 5 on player current"), Some(Entry::Loading("5")));
        assert_eq!(e("2026-12-22T14:28:21.459Z: Start loading track 5 on player next "), None);
        assert_eq!(e("lixo"), None);
    }

    #[test]
    fn position_runs_only_while_playing() {
        let mut s = State::new(Path::new("/x"), "u");
        s.apply(1000.0, Entry::Track { id: "1", playing: true });
        assert_eq!(s.position_at(4000.0), 3000.0);
        s.apply(5000.0, Entry::Status("Paused"));
        assert_eq!(s.position_at(9000.0), 4000.0);
        s.apply(9000.0, Entry::Track { id: "2", playing: true });
        assert_eq!(s.position_at(9500.0), 500.0);
    }

    #[test]
    fn windows_paths_become_urls() {
        let s = State::new(Path::new("/h/.wine"), "u");
        assert_eq!(s.local_art("C:\\a b\\c.png"), "file:///h/.wine/drive_c/a%20b/c.png");
        assert_eq!(s.local_art("https://x/y.jpg"), "https://x/y.jpg");
    }
}
