//! Fontes de áudio e a escolha de qual seguir.

#[cfg(unix)]
mod mpris;
#[cfg(windows)]
mod smtc;

#[cfg(unix)]
pub use mpris::{command, list, seek};
#[cfg(windows)]
pub use smtc::{command, list, seek};
use std::collections::HashMap;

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
