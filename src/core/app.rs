//! Estado comum às interfaces. Elas só desenham o que está aqui e chamam as ações.

use super::color::{self, Rgb};
use super::cover;
use super::engine::Engine;
use super::offsets::Offsets;
use super::players::{self, Player, Selector};
use image::RgbImage;
use lyricsmpris::lyrics::LyricLine;
use lyricsmpris::lyrics::types::active_line_index;
use lyricsmpris::state::Update;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Depois disso sem achar letra, avisamos que não há.
const SEARCH_LIMIT: Duration = Duration::from_secs(20);
/// Por quanto tempo confiar no pulo pedido, até o player confirmar.
const SEEK_TRUST: Duration = Duration::from_secs(4);

pub enum Event {
    Players(Vec<Player>),
    Cover(String, Option<RgbImage>),
    Error(String),
}

pub struct App {
    pub players: Vec<Player>,
    pub selector: Selector,
    pub player: Option<Player>,
    pub lyrics: Update,
    pub cover: Option<RgbImage>,
    /// Muda sempre que a capa muda, para a interface saber quando redesenhar.
    pub cover_id: u64,
    pub accent: Rgb,
    pub offset: f64,
    background: Rgb,
    config: lyricsmpris::Config,
    engine: Option<Engine>,
    engine_service: Option<String>,
    offsets: Offsets,
    cover_url: String,
    track_since: Instant,
    seek: Option<(f64, Instant)>,
    message: Option<(String, Instant)>,
    tx: mpsc::Sender<Event>,
}

impl App {
    /// `background`: fundo mais claro sobre o qual a cor de destaque precisa ser legível.
    pub fn new(background: Rgb, pinned: Option<String>) -> Result<(Self, mpsc::Receiver<Event>), String> {
        let (tx, rx) = mpsc::channel(32);
        let poll = tx.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_millis(500));
            loop {
                every.tick().await;
                if poll.send(Event::Players(players::list().await)).await.is_err() {
                    break;
                }
            }
        });
        let app = Self {
            players: vec![],
            selector: Selector::new(pinned),
            player: None,
            lyrics: Update::default(),
            cover: None,
            cover_id: 0,
            accent: color::DEFAULT,
            offset: 0.0,
            background,
            config: super::engine::config()?,
            engine: None,
            engine_service: None,
            offsets: Offsets::load(),
            cover_url: String::new(),
            track_since: Instant::now(),
            seek: None,
            message: None,
            tx,
        };
        Ok((app, rx))
    }

    /// Próxima novidade do motor de letras (fica pendente se não houver fonte).
    pub async fn next_lyrics(&mut self) -> Update {
        if let Some(e) = &mut self.engine
            && let Some(u) = e.updates.recv().await
        {
            return u;
        }
        std::future::pending().await
    }

    pub fn on_lyrics(&mut self, u: Update) {
        self.lyrics = u;
        if let Some((_, at)) = self.seek {
            let (asked, real) = (self.position(), self.lyrics.current_position());
            if at.elapsed() > SEEK_TRUST || (asked - real).abs() < 1.5 {
                self.seek = None;
            }
        }
    }

    pub fn on_event(&mut self, e: Event) {
        match e {
            Event::Players(list) => self.on_players(list),
            Event::Cover(url, img) if url == self.cover_url => {
                self.accent = img.as_ref().map_or(color::DEFAULT, |i| {
                    let small = image::imageops::thumbnail(i, 64, 64);
                    color::accent(&small, self.background)
                });
                self.cover = img;
                self.cover_id += 1;
            }
            Event::Cover(..) => {}
            Event::Error(m) => self.say(m),
        }
    }

    fn on_players(&mut self, list: Vec<Player>) {
        self.players = list;
        let service = self.selector.pick(&self.players);
        let new = service.and_then(|s| self.players.iter().find(|p| p.service == s).cloned());
        let changed = new.as_ref().map(Player::track_key) != self.player.as_ref().map(Player::track_key);
        if changed {
            self.track_since = Instant::now();
            self.seek = None;
            self.offset = new.as_ref().map_or(0.0, |p| self.offsets.get(&p.artist, &p.title));
        }
        let service = new.as_ref().map(|p| p.service.clone());
        if service != self.engine_service {
            self.lyrics = Update::default();
            self.engine = service.as_ref().map(|s| Engine::start(s, self.config.clone()));
            self.engine_service = service;
        }
        let url = new.as_ref().map(|p| p.art_url.clone()).unwrap_or_default();
        if url != self.cover_url {
            self.cover_url = url.clone();
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let img = cover::load(&url).await;
                let _ = tx.send(Event::Cover(url, img)).await;
            });
        }
        self.player = new;
        if let Some((_, at)) = self.seek
            && at.elapsed() > SEEK_TRUST
        {
            self.seek = None;
        }
    }

    pub fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.playing)
    }

    pub fn length(&self) -> Option<f64> {
        self.player.as_ref().and_then(|p| p.length)
    }

    /// Posição da música em segundos. Logo após um pulo, já mostra o destino.
    pub fn position(&self) -> f64 {
        let pos = match self.seek {
            Some((to, at)) if self.playing() => to + at.elapsed().as_secs_f64(),
            Some((to, _)) => to,
            None => self.lyrics.current_position(),
        };
        self.length().map_or(pos, |l| pos.min(l)).max(0.0)
    }

    /// A letra só vale se for da música que está na tela.
    pub fn lines(&self) -> &[LyricLine] {
        match &self.player {
            Some(p) if p.title.trim() == self.lyrics.title => &self.lyrics.lines,
            _ => &[],
        }
    }

    /// Momento da letra, já com o atraso ajustado.
    pub fn lyric_time(&self) -> f64 {
        self.position() - self.offset
    }

    pub fn active_line(&self) -> Option<usize> {
        active_line_index(self.lines(), self.lyric_time())
    }

    pub fn searching(&self) -> bool {
        self.lines().is_empty() && self.lyrics.err.is_none() && self.track_since.elapsed() < SEARCH_LIMIT
    }

    pub fn say(&mut self, m: impl Into<String>) {
        self.message = Some((m.into(), Instant::now()));
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(3)).map(|(m, _)| m.as_str())
    }

    pub fn command(&mut self, member: &'static str) {
        let Some(p) = &self.player else { return };
        if member == "PlayPause" {
            self.selector.hold_current();
        }
        let (service, tx) = (p.service.clone(), self.tx.clone());
        tokio::spawn(async move {
            if let Err(e) = players::command(&service, member).await {
                let _ = tx.send(Event::Error(format!("O player recusou: {e}"))).await;
            }
            let _ = tx.send(Event::Players(players::list().await)).await;
        });
    }

    pub fn seek_to(&mut self, to: f64) {
        let Some(p) = self.player.clone() else { return };
        if !p.can_seek {
            self.say(format!("{} não permite pular", p.identity));
            return;
        }
        let from = self.position();
        let to = to.clamp(0.0, p.length.map_or(f64::MAX, |l| (l - 1.0).max(0.0)));
        self.seek = Some((to, Instant::now()));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = players::seek(&p, from, to).await {
                let _ = tx.send(Event::Error(format!("Não deu para pular: {e}"))).await;
            }
        });
    }

    pub fn seek_to_line(&mut self, i: usize) {
        if let Some(t) = self.lines().get(i).map(|l| l.time) {
            self.seek_to(t + self.offset);
        }
    }

    pub fn change_offset(&mut self, by: f64) {
        let Some(p) = &self.player else { return };
        self.offset = ((self.offset + by) * 10.0).round() / 10.0;
        let saved = self.offsets.set(&p.artist, &p.title, self.offset);
        self.say(match saved {
            Ok(()) => format!("Atraso da letra: {:+.1} s", self.offset),
            Err(e) => format!("Não consegui salvar o atraso: {e}"),
        });
    }

    pub fn next_candidate(&mut self) {
        if let Some(e) = &self.engine {
            e.next_candidate();
            self.say("Procurando outra versão da letra");
        }
    }

    pub fn cycle_source(&mut self) {
        self.selector.cycle(&self.players);
        let name = self.selector.pinned.as_ref().and_then(|s| self.players.iter().find(|p| p.service == *s));
        self.say(match name {
            Some(p) => format!("Fonte fixa: {}", p.identity),
            None => "Fonte: automática".to_string(),
        });
        let list = std::mem::take(&mut self.players);
        self.on_players(list);
    }
}
