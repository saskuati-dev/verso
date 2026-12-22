//! Ajuste de atraso da letra, guardado por música (clipes costumam ter introdução).

use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct Offsets {
    file: Option<PathBuf>,
    map: BTreeMap<String, f64>,
}

impl Offsets {
    pub fn load() -> Self {
        let file = dirs::data_dir().map(|d| d.join("verso/atrasos.json"));
        let map = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { file, map }
    }

    fn key(artist: &str, title: &str) -> String {
        format!("{} - {}", artist.trim().to_lowercase(), title.trim().to_lowercase())
    }

    pub fn get(&self, artist: &str, title: &str) -> f64 {
        self.map.get(&Self::key(artist, title)).copied().unwrap_or(0.0)
    }

    pub fn set(&mut self, artist: &str, title: &str, v: f64) -> std::io::Result<()> {
        let key = Self::key(artist, title);
        if v.abs() < 0.01 {
            self.map.remove(&key);
        } else {
            self.map.insert(key, v);
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_string_pretty(&self.map)?)
    }
}
