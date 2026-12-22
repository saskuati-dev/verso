//! O que o usuário ajustou em cada música: atraso da letra e fonte escolhida.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub atraso: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fonte: Option<String>,
    /// Versão exata: a mesma fonte pode ter várias.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub versao: Option<u64>,
}

#[derive(Default)]
pub struct Songs {
    file: Option<PathBuf>,
    map: BTreeMap<String, Song>,
}

impl Songs {
    pub fn load() -> Self {
        let dir = dirs::data_dir().map(|d| d.join("verso"));
        let read = |name: &str| std::fs::read_to_string(dir.as_ref()?.join(name)).ok();
        let map = read("musicas.json").and_then(|s| serde_json::from_str(&s).ok()).or_else(|| {
            // Formato da versão 0.1: só o atraso.
            let old: BTreeMap<String, f64> = serde_json::from_str(&read("atrasos.json")?).ok()?;
            Some(old.into_iter().map(|(k, atraso)| (k, Song { atraso, ..Song::default() })).collect())
        });
        Self { file: dir.map(|d| d.join("musicas.json")), map: map.unwrap_or_default() }
    }

    fn key(artist: &str, title: &str) -> String {
        format!("{} - {}", artist.trim().to_lowercase(), title.trim().to_lowercase())
    }

    pub fn get(&self, artist: &str, title: &str) -> Song {
        self.map.get(&Self::key(artist, title)).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, artist: &str, title: &str, song: Song) -> std::io::Result<()> {
        let key = Self::key(artist, title);
        if song == Song::default() {
            self.map.remove(&key);
        } else {
            self.map.insert(key, song);
        }
        let Some(file) = &self.file else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_string_pretty(&self.map)?)
    }
}
