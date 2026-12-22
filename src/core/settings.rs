//! Configuração do verso: `~/.config/verso/config.toml`.
//!
//! O arquivo pode ser editado à mão (é relido sozinho) ou pela tela de ajustes,
//! que troca só o valor mexido e preserva comentários.

use lyricsmpris::config::SUPPORTED_PROVIDERS;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::SystemTime;

const TEMPLATE: &str = include_str!("config.toml");

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Janela {
    pub tela: String,
    pub x: i32,
    pub y: i32,
    pub largura: u32,
    pub altura: u32,
    pub sempre_visivel: bool,
    pub opacidade: f64,
    pub opacidade_mouse: f64,
    pub desfoque: bool,
    pub liquid_glass: bool,
    pub cantos: u32,
}

impl Janela {
    /// Raio dos cantos em uso; o liquid glass tem os seus.
    pub fn raio(&self) -> u32 {
        if self.liquid_glass { 22 } else { self.cantos }
    }

    #[cfg(unix)]
    pub fn fosco(&self) -> bool {
        self.liquid_glass || self.desfoque
    }

    /// Quanto o fundo escurece; `hover` vai de 0 a 1. Sem desfoque atrás, o vidro
    /// precisa de mais tinta para a letra não se misturar com o que há embaixo.
    pub fn tinta(&self, hover: f32, blur: bool) -> f32 {
        let (a, b) = match (self.liquid_glass, blur) {
            (true, true) => (0.24, 0.38),
            (true, false) => (0.55, 0.70),
            _ => (self.opacidade as f32, self.opacidade_mouse as f32),
        };
        a + (b - a) * hover
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Texto {
    pub fonte: String,
    pub tamanho: f64,
    pub alinhamento: Alinhamento,
    pub destaque: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Alinhamento {
    Esquerda,
    Centro,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Letra {
    pub karaoke: bool,
    pub sem_tempo: bool,
    pub atraso: f64,
    pub ordem: Vec<String>,
    pub desligadas: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub ignorar: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Programa {
    pub atualizar: Atualizar,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Atualizar {
    #[default]
    Sozinho,
    Avisar,
    Nunca,
}

/// (valor, no arquivo, na tela)
const ATUALIZAR: &[(Atualizar, &str, &str)] = &[
    (Atualizar::Sozinho, "sozinho", "sozinho"),
    (Atualizar::Avisar, "avisar", "só avisar"),
    (Atualizar::Nunca, "nunca", "nunca"),
];

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub janela: Janela,
    pub texto: Texto,
    pub letra: Letra,
    pub audio: Audio,
    pub programa: Programa,
}

impl Default for Janela {
    fn default() -> Self {
        Self {
            tela: String::new(),
            x: 0,
            y: 0,
            largura: 340,
            altura: 220,
            sempre_visivel: true,
            opacidade: 0.65,
            opacidade_mouse: 0.80,
            desfoque: true,
            liquid_glass: false,
            cantos: 0,
        }
    }
}

impl Default for Texto {
    fn default() -> Self {
        Self { fonte: String::new(), tamanho: 13.0, alinhamento: Alinhamento::Centro, destaque: "capa".into() }
    }
}

impl Default for Letra {
    fn default() -> Self {
        Self { karaoke: true, sem_tempo: false, atraso: 0.0, ordem: vec![], desligadas: vec![] }
    }
}

/// O que a tela de ajustes mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    SempreVisivel,
    Opacidade,
    OpacidadeMouse,
    #[cfg_attr(windows, allow(dead_code))]
    Desfoque,
    LiquidGlass,
    Cantos,
    Tamanho,
    Alinhamento,
    Destaque,
    Karaoke,
    SemTempo,
    Atraso,
    Atualizar,
    /// Não é um valor: ao acionar, procura (ou instala) uma versão nova.
    Procurar,
    /// Abre o menu das fontes de letra.
    Fontes,
    /// Fecha o programa.
    Sair,
    Provider(&'static str),
}

/// Cores oferecidas na tela de ajustes; no arquivo vale qualquer `#rrggbb`.
const CORES: &[(&str, &str)] = &[
    ("capa", "da capa"),
    ("#9cc5a1", "verde"),
    ("#8fb3e0", "azul"),
    ("#e0a3a3", "rosa"),
    ("#e2c08d", "âmbar"),
    ("#c3a6e0", "lilás"),
];

fn onoff(v: bool) -> String {
    if v { "ligado" } else { "desligado" }.into()
}

fn step(v: f64, by: f64, min: f64, max: f64) -> f64 {
    (((v + by) / by.abs()).round() * by.abs()).clamp(min, max)
}

impl Item {
    pub fn all() -> Vec<Self> {
        use Item::*;
        vec![
            SempreVisivel,
            LiquidGlass,
            Opacidade,
            OpacidadeMouse,
            #[cfg(unix)]
            Desfoque,
            Cantos,
            Tamanho,
            Alinhamento,
            Destaque,
            Karaoke,
            SemTempo,
            Atraso,
            Fontes,
            Atualizar,
            Procurar,
            Sair,
        ]
    }

    /// Os que fazem efeito agora: o liquid glass assume a aparência do fundo.
    pub fn shown(now: &Settings) -> Vec<Self> {
        let taken = |i: &Self| matches!(i, Self::Opacidade | Self::OpacidadeMouse | Self::Desfoque | Self::Cantos);
        Self::all().into_iter().filter(|i| !(now.janela.liquid_glass && taken(i))).collect()
    }

    pub fn providers() -> Vec<Self> {
        SUPPORTED_PROVIDERS.iter().map(|p| Self::Provider(p)).collect()
    }

    pub fn label(self) -> String {
        match self {
            Self::SempreVisivel => "Ficar sobre as janelas".into(),
            Self::Opacidade => "Opacidade".into(),
            Self::OpacidadeMouse => "Opacidade com o mouse".into(),
            Self::Desfoque => "Fundo fosco".into(),
            Self::LiquidGlass => "Liquid glass".into(),
            Self::Cantos => "Cantos arredondados".into(),
            Self::Tamanho => "Tamanho do texto".into(),
            Self::Alinhamento => "Alinhamento da letra".into(),
            Self::Destaque => "Cor de destaque".into(),
            Self::Karaoke => "Karaokê por palavra".into(),
            Self::SemTempo => "Aceitar letra sem tempo".into(),
            Self::Atraso => "Atraso padrão da letra".into(),
            Self::Atualizar => "Atualizar o verso".into(),
            Self::Procurar => "Procurar atualizações".into(),
            Self::Fontes => "Fontes da letra".into(),
            Self::Sair => "Sair do verso".into(),
            Self::Provider(p) => p.into(),
        }
    }
}

impl Settings {
    pub fn value(&self, i: Item) -> String {
        match i {
            Item::SempreVisivel => onoff(self.janela.sempre_visivel),
            Item::Opacidade => format!("{:.0}%", self.janela.opacidade * 100.0),
            Item::OpacidadeMouse => format!("{:.0}%", self.janela.opacidade_mouse * 100.0),
            Item::Desfoque => onoff(self.janela.desfoque),
            Item::LiquidGlass => onoff(self.janela.liquid_glass),
            Item::Cantos => format!("{} px", self.janela.cantos),
            Item::Tamanho => format!("{}", self.texto.tamanho),
            Item::Alinhamento => match self.texto.alinhamento {
                Alinhamento::Centro => "centro".into(),
                Alinhamento::Esquerda => "esquerda".into(),
            },
            Item::Destaque => {
                let c = &self.texto.destaque;
                CORES.iter().find(|(v, _)| v.eq_ignore_ascii_case(c)).map_or(c.clone(), |(_, n)| (*n).into())
            }
            Item::Karaoke => onoff(self.letra.karaoke),
            Item::SemTempo => onoff(self.letra.sem_tempo),
            Item::Atraso => format!("{:+.1} s", self.letra.atraso),
            Item::Atualizar => {
                let now = self.programa.atualizar;
                ATUALIZAR.iter().find(|(v, ..)| *v == now).map_or("", |(.., t)| t).into()
            }
            Item::Procurar => env!("CARGO_PKG_VERSION").into(),
            Item::Fontes => {
                let all = SUPPORTED_PROVIDERS.len();
                format!("{} de {all}", self.providers().len())
            }
            Item::Sair => String::new(),
            Item::Provider(p) => onoff(!self.letra.desligadas.iter().any(|d| d == p)),
        }
    }

    /// Muda um valor (`dir`: +1 ou -1) e diz onde ele fica no arquivo.
    fn change(&mut self, i: Item, dir: i32) -> Option<(&'static str, &'static str, toml_edit::Value)> {
        let d = f64::from(dir);
        let (j, t, l) = (&mut self.janela, &mut self.texto, &mut self.letra);
        fn flip(v: &mut bool) -> toml_edit::Value {
            *v = !*v;
            (*v).into()
        }
        Some(match i {
            Item::SempreVisivel => ("janela", "sempre_visivel", flip(&mut j.sempre_visivel)),
            Item::Opacidade => {
                j.opacidade = round2(step(j.opacidade, 0.05 * d, 0.2, 1.0));
                ("janela", "opacidade", j.opacidade.into())
            }
            Item::OpacidadeMouse => {
                j.opacidade_mouse = round2(step(j.opacidade_mouse, 0.05 * d, 0.2, 1.0));
                ("janela", "opacidade_mouse", j.opacidade_mouse.into())
            }
            Item::Desfoque => ("janela", "desfoque", flip(&mut j.desfoque)),
            Item::LiquidGlass => ("janela", "liquid_glass", flip(&mut j.liquid_glass)),
            Item::Cantos => {
                j.cantos = step(j.cantos.into(), 4.0 * d, 0.0, 32.0) as u32;
                ("janela", "cantos", i64::from(j.cantos).into())
            }
            Item::Tamanho => {
                t.tamanho = step(t.tamanho, d, 8.0, 40.0);
                ("texto", "tamanho", t.tamanho.into())
            }
            Item::Alinhamento => {
                t.alinhamento =
                    if t.alinhamento == Alinhamento::Centro { Alinhamento::Esquerda } else { Alinhamento::Centro };
                let name = if t.alinhamento == Alinhamento::Centro { "centro" } else { "esquerda" };
                ("texto", "alinhamento", name.into())
            }
            Item::Destaque => {
                let n = CORES.len() as i32;
                let at = CORES.iter().position(|(v, _)| v.eq_ignore_ascii_case(&t.destaque)).unwrap_or(0) as i32;
                t.destaque = CORES[(at + dir).rem_euclid(n) as usize].0.into();
                ("texto", "destaque", t.destaque.as_str().into())
            }
            Item::Karaoke => ("letra", "karaoke", flip(&mut l.karaoke)),
            Item::SemTempo => ("letra", "sem_tempo", flip(&mut l.sem_tempo)),
            Item::Atraso => {
                l.atraso = round2(step(l.atraso, 0.1 * d, -30.0, 30.0));
                ("letra", "atraso", l.atraso.into())
            }
            Item::Atualizar => {
                let n = ATUALIZAR.len() as i32;
                let now = &mut self.programa.atualizar;
                let at = ATUALIZAR.iter().position(|(v, ..)| v == now).unwrap_or(0) as i32;
                let (v, name, _) = ATUALIZAR[(at + dir).rem_euclid(n) as usize];
                *now = v;
                ("programa", "atualizar", name.into())
            }
            // São ações: não há valor a mudar.
            Item::Procurar | Item::Fontes | Item::Sair => return None,
            Item::Provider(p) => {
                match l.desligadas.iter().position(|d| d == p) {
                    Some(at) => drop(l.desligadas.remove(at)),
                    // Sem nenhuma fonte ligada não haveria letra: a última fica.
                    None if l.desligadas.len() + 1 < SUPPORTED_PROVIDERS.len() => l.desligadas.push(p.into()),
                    None => {}
                }
                ("letra", "desligadas", l.desligadas.iter().map(String::as_str).collect::<toml_edit::Array>().into())
            }
        })
    }

    /// Fontes de letra ligadas, na ordem escolhida; as não citadas vêm depois.
    pub fn providers(&self) -> Vec<String> {
        let l = &self.letra;
        let known = |p: &&String| SUPPORTED_PROVIDERS.contains(&p.as_str());
        let mut out: Vec<String> = l.ordem.iter().filter(known).cloned().collect();
        out.extend(SUPPORTED_PROVIDERS.iter().map(ToString::to_string));
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| !l.desligadas.contains(p) && seen.insert(p.clone()));
        out
    }

    /// Corrige valores fora do razoável vindos do arquivo.
    fn sane(mut self) -> Self {
        let j = &mut self.janela;
        j.opacidade = j.opacidade.clamp(0.0, 1.0);
        j.opacidade_mouse = j.opacidade_mouse.clamp(0.0, 1.0);
        j.largura = j.largura.clamp(160, 8000);
        j.altura = j.altura.clamp(40, 8000);
        j.cantos = j.cantos.min(64);
        self.texto.tamanho = self.texto.tamanho.clamp(6.0, 80.0);
        self
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `Settings` ligado ao arquivo.
pub struct Store {
    pub now: Settings,
    file: Option<PathBuf>,
    seen: Option<SystemTime>,
}

impl Store {
    pub fn open() -> (Self, Option<String>) {
        Self::at(dirs::config_dir().map(|d| d.join("verso/config.toml")))
    }

    fn at(file: Option<PathBuf>) -> (Self, Option<String>) {
        if let Some(f) = file.as_ref().filter(|f| !f.exists()) {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, TEMPLATE);
        }
        let mut s = Self { now: Settings::default(), file, seen: None };
        let err = s.reload().err();
        (s, err)
    }

    fn modified(&self) -> Option<SystemTime> {
        self.file.as_ref()?.metadata().ok()?.modified().ok()
    }

    /// Relê se o arquivo mudou. Com erro nele, mantém o que valia antes.
    pub fn reload(&mut self) -> Result<bool, String> {
        let time = self.modified();
        if time.is_none() || time == self.seen {
            return Ok(false);
        }
        self.seen = time;
        let text = std::fs::read_to_string(self.file.as_ref().unwrap()).map_err(|e| e.to_string())?;
        let new: Settings = toml::from_str(&text).map_err(|e| format!("config.toml: {}", e.message()))?;
        let new = new.sane();
        let changed = new != self.now;
        self.now = new;
        Ok(changed)
    }

    pub fn change(&mut self, i: Item, dir: i32) -> Result<(), String> {
        let Some((table, key, v)) = self.now.change(i, dir) else { return Ok(()) };
        self.save(&[(table, key, v)])
    }

    pub fn save_window(&mut self) -> Result<(), String> {
        let j = self.now.janela.clone();
        self.save(&[
            ("janela", "tela", j.tela.into()),
            ("janela", "x", i64::from(j.x).into()),
            ("janela", "y", i64::from(j.y).into()),
            ("janela", "largura", i64::from(j.largura).into()),
            ("janela", "altura", i64::from(j.altura).into()),
            ("texto", "tamanho", self.now.texto.tamanho.into()),
        ])
    }

    fn save(&mut self, values: &[(&str, &str, toml_edit::Value)]) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let text = std::fs::read_to_string(file).unwrap_or_else(|_| TEMPLATE.into());
        let mut doc: toml_edit::DocumentMut =
            text.parse().map_err(|_| "config.toml tem um erro; corrija para poder salvar".to_string())?;
        for (table, key, v) in values {
            // Arquivo de uma versão anterior pode não ter a seção.
            if doc.get(table).is_none() {
                doc.insert(table, toml_edit::table());
            }
            let slot = &mut doc[table][key];
            let mut v = v.clone();
            if let Some(old) = slot.as_value() {
                *v.decor_mut() = old.decor().clone(); // mantém o comentário da linha
            }
            *slot = toml_edit::Item::Value(v);
        }
        let new = file.with_extension("toml.novo");
        std::fs::write(&new, doc.to_string()).and_then(|()| std::fs::rename(&new, file)).map_err(|e| e.to_string())?;
        self.seen = self.modified();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_the_defaults() {
        assert_eq!(toml::from_str::<Settings>(TEMPLATE).unwrap(), Settings::default());
    }

    #[test]
    fn saving_keeps_comments_and_survives_bad_files() {
        let dir = std::env::temp_dir().join(format!("verso-teste-{}", std::process::id()));
        let file = dir.join("config.toml");
        let _ = std::fs::remove_dir_all(&dir);
        let (mut s, err) = Store::at(Some(file.clone()));
        assert_eq!(err, None);
        s.change(Item::Opacidade, 1).unwrap();
        s.change(Item::Provider("apple"), 1).unwrap();
        s.change(Item::Destaque, -1).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches('#').count(), TEMPLATE.matches('#').count() + 1, "{text}");
        let (again, _) = Store::at(Some(file.clone()));
        assert_eq!(again.now, s.now);
        assert_eq!((s.now.janela.opacidade, s.now.value(Item::Provider("apple"))), (0.7, "desligado".into()));
        assert_eq!(s.now.value(Item::Destaque), "lilás");
        assert!(!s.now.providers().contains(&"apple".to_string()));

        std::fs::write(&file, "[janela]\nopacidade = \"abc\"").unwrap();
        s.seen = None;
        assert!(s.reload().is_err());
        assert_eq!(s.now.janela.opacidade, 0.7);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn last_provider_stays_on() {
        let mut s = Settings::default();
        for p in SUPPORTED_PROVIDERS {
            s.change(Item::Provider(p), 1);
        }
        assert_eq!(s.providers().len(), 1);
    }
}
