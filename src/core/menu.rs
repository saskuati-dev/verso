//! Menus que o terminal e a janela desenham do mesmo jeito.

use super::app::App;
use super::settings::Item;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Settings,
    /// Versões da letra desta música.
    Sources,
    /// Onde procurar letras; fica dentro dos ajustes.
    Providers,
}

#[derive(Debug, Clone, Copy)]
pub struct Menu {
    pub kind: Kind,
    pub selected: usize,
}

pub struct Row {
    pub label: String,
    pub value: String,
    pub current: bool,
    /// Faz algo em vez de mudar um valor.
    pub action: bool,
}

impl App {
    /// Abre o menu, ou fecha se ele já estiver aberto.
    pub fn toggle_menu(&mut self, kind: Kind) {
        let open = self.menu.is_some_and(|m| m.kind == kind);
        let selected = match kind {
            Kind::Sources => self.source_index().unwrap_or(0),
            Kind::Settings | Kind::Providers => 0,
        };
        self.menu = (!open).then_some(Menu { kind, selected });
        self.hush();
    }

    /// Volta ao menu de onde este saiu, ou fecha.
    pub fn menu_back(&mut self) {
        let inner = self.menu.is_some_and(|m| m.kind == Kind::Providers);
        let selected = Item::shown(&self.settings.now).iter().position(|i| *i == Item::Fontes).unwrap_or(0);
        self.menu = inner.then_some(Menu { kind: Kind::Settings, selected });
        self.hush();
    }

    pub fn menu_title(&self) -> &'static str {
        match self.menu.map(|m| m.kind) {
            Some(Kind::Sources) => "Letra desta música",
            Some(Kind::Providers) => "Fontes da letra",
            _ => "Ajustes",
        }
    }

    pub fn menu_rows(&self) -> Vec<Row> {
        match self.menu.map(|m| m.kind) {
            Some(Kind::Settings) => Item::shown(&self.settings.now)
                .into_iter()
                .map(|i| match i {
                    Item::Procurar => {
                        let (label, value) = self.update_row();
                        Row { label, value, current: false, action: true }
                    }
                    Item::Fontes => Row {
                        label: i.label(),
                        value: format!("{} ›", self.settings.now.value(i)),
                        current: false,
                        action: true,
                    },
                    Item::Sair => Row { label: i.label(), value: String::new(), current: false, action: true },
                    _ => Row { label: i.label(), value: self.settings.now.value(i), current: false, action: false },
                })
                .collect(),
            Some(Kind::Providers) => Item::providers()
                .into_iter()
                .map(|i| Row { label: i.label(), value: self.settings.now.value(i), current: false, action: false })
                .collect(),
            Some(Kind::Sources) => self
                .sources()
                .iter()
                .map(|s| Row {
                    label: s.provider.clone(),
                    value: match (s.word_synced, s.synced) {
                        (true, _) => "por palavra",
                        (_, true) => "por verso",
                        _ => "sem tempo",
                    }
                    .into(),
                    current: Some(s.fingerprint) == self.lyrics.source,
                    action: false,
                })
                .collect(),
            None => vec![],
        }
    }

    pub fn menu_move(&mut self, by: isize) {
        let last = self.menu_rows().len().saturating_sub(1);
        if let Some(m) = &mut self.menu {
            m.selected = m.selected.saturating_add_signed(by).min(last);
        }
    }

    /// Aciona uma linha: `dir` é +1 (avançar) ou -1 (voltar).
    pub fn menu_act(&mut self, row: usize, dir: i32) {
        let Some(m) = &mut self.menu else { return };
        m.selected = row;
        match m.kind {
            Kind::Settings => match Item::shown(&self.settings.now).get(row) {
                Some(Item::Procurar) => self.ask_update(),
                Some(Item::Fontes) => self.toggle_menu(Kind::Providers),
                Some(Item::Sair) => self.quit = true,
                Some(i) => self.change_setting(*i, dir),
                None => {}
            },
            Kind::Providers => {
                if let Some(i) = Item::providers().get(row) {
                    self.change_setting(*i, dir);
                }
            }
            Kind::Sources => {
                if let Some(f) = self.sources().get(row).map(|s| s.fingerprint) {
                    self.show_source(f);
                }
            }
        }
    }
}
