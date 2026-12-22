//! Estado comum às interfaces. Elas só desenham o que está aqui e chamam as ações.

use super::color::{self, Rgb};
use super::cover;
use super::engine::Engine;
use super::menu::Menu;
use super::players::{self, Player, Selector};
use super::settings::{Atualizar, Item, Settings, Store};
use super::songs::{Song, Songs};
use super::update;
use image::RgbImage;
use lyricsmpris::lyrics::LyricLine;
use lyricsmpris::lyrics::types::active_line_index;
use lyricsmpris::state::{Source, Update};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Depois disso sem achar letra, avisamos que não há.
const SEARCH_LIMIT: Duration = Duration::from_secs(20);
/// Por quanto tempo confiar no pulo pedido, até o player confirmar.
const SEEK_TRUST: Duration = Duration::from_secs(4);
/// Quanto o aviso de atualização fica a mais que os outros.
const UPDATE_NOTICE: Duration = Duration::from_secs(12);
const UPDATE_FIRST: Duration = Duration::from_secs(8);
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Espera por mais mudanças antes de buscar a letra de novo.
const RESTART_DELAY: Duration = Duration::from_millis(1500);

pub enum Event {
    Players(Vec<Player>),
    Cover(String, Option<RgbImage>),
    Error(String),
    /// Resultado da busca por atualização, e se foi o usuário que pediu.
    Update(Result<update::Outcome, String>, bool),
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
    pub settings: Store,
    pub menu: Option<Menu>,
    /// O usuário pediu para sair.
    pub quit: bool,
    song: Song,
    /// A fonte lembrada (ou escolhida agora) já foi aplicada a esta música.
    source_done: bool,
    restart: Option<Instant>,
    next_update: Instant,
    updating: bool,
    /// Versão nova encontrada e ainda não instalada.
    available: Option<String>,
    background: Rgb,
    config: lyricsmpris::Config,
    engine: Option<Engine>,
    engine_service: Option<String>,
    songs: Songs,
    cover_url: String,
    track_since: Instant,
    seek: Option<(f64, Instant)>,
    message: Option<(String, Instant)>,
    tx: mpsc::Sender<Event>,
}

impl App {
    /// `background`: fundo sobre o qual a cor de destaque precisa ser legível.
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
        let (settings, problem) = Store::open();
        let mut app = Self {
            players: vec![],
            selector: Selector::new(pinned),
            player: None,
            lyrics: Update::default(),
            cover: None,
            cover_id: 0,
            accent: color::DEFAULT,
            settings,
            menu: None,
            quit: false,
            song: Song::default(),
            source_done: false,
            restart: None,
            next_update: Instant::now() + UPDATE_FIRST,
            updating: false,
            available: None,
            background,
            config: super::engine::config()?,
            engine: None,
            engine_service: None,
            songs: Songs::load(),
            cover_url: String::new(),
            track_since: Instant::now(),
            seek: None,
            message: None,
            tx,
        };
        app.recolor();
        if let Some(p) = problem {
            app.say(p);
        }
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
        self.restore_source();
    }

    pub fn on_event(&mut self, e: Event) {
        match e {
            Event::Players(list) => self.on_players(list),
            Event::Cover(url, img) if url == self.cover_url => {
                self.cover = img;
                self.cover_id += 1;
                self.recolor();
            }
            Event::Cover(..) => {}
            Event::Error(m) => self.say(m),
            Event::Update(r, asked) => self.on_update(r, asked),
        }
    }

    fn on_players(&mut self, mut list: Vec<Player>) {
        let old = self.settings.now.clone();
        match self.settings.reload() {
            Ok(true) => self.settings_changed(&old),
            Ok(false) => {}
            Err(e) => self.say(e),
        }
        if self.restart.is_some_and(|t| t.elapsed() > RESTART_DELAY) {
            self.restart = None;
            self.engine_service = None;
        }
        self.look_for_update();
        list.retain(|p| {
            let name = format!("{} {}", p.service, p.identity).to_lowercase();
            !self.settings.now.audio.ignorar.iter().any(|i| !i.is_empty() && name.contains(&i.to_lowercase()))
        });
        self.players = list;
        let service = self.selector.pick(&self.players);
        let new = service.and_then(|s| self.players.iter().find(|p| p.service == s).cloned());
        let changed = new.as_ref().map(Player::track_key) != self.player.as_ref().map(Player::track_key);
        if changed {
            self.track_since = Instant::now();
            self.seek = None;
            self.song = new.as_ref().map(|p| self.songs.get(&p.artist, &p.title)).unwrap_or_default();
            self.source_done = false;
        }
        let service = new.as_ref().map(|p| p.service.clone());
        if service != self.engine_service {
            self.lyrics = Update::default();
            self.engine = service.as_ref().map(|s| Engine::start(s, self.engine_config()));
            self.engine_service = service;
            self.track_since = Instant::now();
            self.source_done = false;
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

    fn look_for_update(&mut self) {
        let mode = self.settings.now.programa.atualizar;
        if mode == Atualizar::Nunca || Instant::now() < self.next_update {
            return;
        }
        self.update(mode == Atualizar::Sozinho, false);
    }

    fn update(&mut self, install: bool, asked: bool) {
        self.next_update = Instant::now() + UPDATE_EVERY;
        if std::mem::replace(&mut self.updating, true) {
            return;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Event::Update(update::check(install).await, asked)).await;
        });
    }

    fn on_update(&mut self, r: Result<update::Outcome, String>, asked: bool) {
        self.updating = false;
        let text = match &r {
            Ok(o) => {
                self.available = match o {
                    update::Outcome::Available(v) => Some(v.clone()),
                    _ => None,
                };
                o.text()
            }
            Err(e) => e.clone(),
        };
        // Sem ninguém ter pedido, só interessa o que mudou; falha de rede tenta amanhã.
        if asked || matches!(r, Ok(update::Outcome::Installed(_) | update::Outcome::Available(_))) {
            self.message = Some((text, Instant::now() + UPDATE_NOTICE));
        }
    }

    /// Linha de atualização nos ajustes.
    pub fn update_row(&self) -> (String, String) {
        let label = match &self.available {
            Some(v) if update::can_install() => format!("Instalar a versão {v}"),
            _ => Item::Procurar.label(),
        };
        let value = if self.updating { "procurando…".into() } else { self.settings.now.value(Item::Procurar) };
        (label, value)
    }

    /// Procura agora; se já achou uma versão antes, instala.
    pub fn ask_update(&mut self) {
        self.hush();
        self.update(self.available.is_some() || self.settings.now.programa.atualizar == Atualizar::Sozinho, true);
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
        self.position() - self.delay()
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

    pub fn hush(&mut self) {
        self.message = None;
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
            self.seek_to(t + self.delay());
        }
    }

    /// Atraso total da letra: o padrão mais o desta música.
    fn delay(&self) -> f64 {
        self.settings.now.letra.atraso + self.song.atraso
    }

    fn save_song(&mut self) -> Result<(), String> {
        let Some(p) = &self.player else { return Ok(()) };
        self.songs.set(&p.artist, &p.title, self.song.clone()).map_err(|e| format!("Não consegui salvar: {e}"))
    }

    pub fn change_offset(&mut self, by: f64) {
        self.song.atraso = ((self.song.atraso + by) * 10.0).round() / 10.0;
        let r = self.save_song();
        self.say(r.err().unwrap_or(format!("Atraso da letra: {:+.1} s", self.song.atraso)));
    }

    /// Versões da letra encontradas para a música na tela, da melhor para a pior.
    pub fn sources(&self) -> &[Source] {
        if self.lines().is_empty() { &[] } else { &self.lyrics.sources }
    }

    pub fn source_index(&self) -> Option<usize> {
        self.sources().iter().position(|s| Some(s.fingerprint) == self.lyrics.source)
    }

    /// Mostra uma versão e lembra dela para esta música.
    pub fn show_source(&mut self, fingerprint: u64) {
        let Some(at) = self.sources().iter().position(|s| s.fingerprint == fingerprint) else { return };
        let name = self.sources()[at].provider.clone();
        let total = self.sources().len();
        if let Some(e) = &self.engine {
            e.show(fingerprint);
        }
        self.source_done = true;
        self.song.fonte = Some(name.clone());
        self.song.versao = Some(fingerprint);
        let r = self.save_song();
        match r {
            Err(e) => self.say(e),
            // Com o menu aberto a própria lista mostra a escolha.
            Ok(()) if self.menu.is_none() => self.say(format!("Letra: {name} (versão {} de {total})", at + 1)),
            Ok(()) => {}
        }
    }

    /// Uma versão por fonte (a melhor de cada), e a posição da fonte atual.
    fn distinct_sources(&self) -> (Vec<&Source>, usize) {
        let mut seen = std::collections::HashSet::new();
        let one: Vec<_> = self.sources().iter().filter(|s| seen.insert(s.provider.as_str())).collect();
        let now = self.source_index().map(|i| self.sources()[i].provider.as_str());
        let at = one.iter().position(|s| Some(s.provider.as_str()) == now).unwrap_or(0);
        (one, at)
    }

    /// Nome da fonte da letra na tela, sua posição e o total de fontes.
    pub fn source_tag(&self) -> Option<(&str, usize, usize)> {
        let (one, at) = self.distinct_sources();
        Some((one.get(at)?.provider.as_str(), at + 1, one.len()))
    }

    /// Passa para a próxima fonte diferente da atual.
    pub fn next_source(&mut self, dir: isize) {
        let (one, at) = self.distinct_sources();
        let n = one.len() as isize;
        if n < 2 {
            self.say(if n == 1 { "Só uma fonte tem esta letra" } else { "Nenhuma letra encontrada ainda" });
            return;
        }
        let next = one[(at as isize + dir).rem_euclid(n) as usize].fingerprint;
        self.show_source(next);
    }

    /// Volta à versão que o usuário escolheu da outra vez, assim que ela aparecer.
    /// Enquanto a versão exata não vem, serve outra da mesma fonte.
    fn restore_source(&mut self) {
        if self.source_done {
            return;
        }
        let Some(want) = &self.song.fonte else { return };
        let sources = self.sources();
        let exact = sources.iter().find(|s| Some(s.fingerprint) == self.song.versao);
        let same = self.source_index().is_some_and(|i| sources[i].provider == *want);
        let pick = exact.or_else(|| sources.iter().find(|s| s.provider == *want && !same)).map(|s| s.fingerprint);
        let exact = exact.is_some();
        if let Some(f) = pick
            && Some(f) != self.lyrics.source
            && let Some(e) = &self.engine
        {
            e.show(f);
        }
        self.source_done = exact;
    }

    fn engine_config(&self) -> lyricsmpris::Config {
        let l = &self.settings.now.letra;
        let mut c = self.config.clone();
        c.no_karaoke = !l.karaoke;
        c.allow_plain = l.sem_tempo;
        c.settings.allow_plain = l.sem_tempo;
        c.providers = self.settings.now.providers();
        c
    }

    pub fn change_setting(&mut self, i: Item, dir: i32) {
        let old = self.settings.now.clone();
        if let Err(e) = self.settings.change(i, dir) {
            self.say(e);
        }
        self.settings_changed(&old);
    }

    fn settings_changed(&mut self, old: &Settings) {
        let now = &self.settings.now;
        let (a, b) = (&old.letra, &now.letra);
        if (a.karaoke, a.sem_tempo) != (b.karaoke, b.sem_tempo) || old.providers() != now.providers() {
            self.restart = Some(Instant::now());
        }
        self.recolor();
    }

    fn recolor(&mut self) {
        if let Some(chosen) = color::parse(&self.settings.now.texto.destaque) {
            self.accent = chosen;
            return;
        }
        let small = self.cover.as_ref().map(|i| image::imageops::thumbnail(i, 64, 64));
        self.accent = small.map_or(color::DEFAULT, |i| color::accent(&i, self.background));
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
