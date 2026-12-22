//! Letra e sincronia: o motor do LyricsMPRIS preso a uma fonte.

use lyricsmpris::pool::{UiCommand, listen_with_commands};
use lyricsmpris::state::Update;
use lyricsmpris::{Config, apply_toml_and_env};
use tokio::sync::mpsc;

pub struct Engine {
    pub updates: mpsc::Receiver<Update>,
    commands: mpsc::Sender<UiCommand>,
    shutdown: mpsc::Sender<()>,
}

/// Configuração do LyricsMPRIS do usuário (`~/.config/lyricsmpris/config.toml`), se houver.
pub fn config() -> Result<Config, String> {
    let mut c = Config { providers: vec![], ..Default::default() };
    apply_toml_and_env(&mut c)?;
    Ok(c)
}

impl Engine {
    pub fn start(service: &str, mut config: Config) -> Self {
        config.target = vec![service.to_string()];
        config.block = vec![];
        let (tx, updates) = mpsc::channel(32);
        let (commands, cmd_rx) = mpsc::channel(4);
        let (shutdown, shutdown_rx) = mpsc::channel(1);
        tokio::spawn(listen_with_commands(tx, shutdown_rx, Some(cmd_rx), config));
        Self { updates, commands, shutdown }
    }

    /// Mostra uma das versões listadas em `Update::sources`.
    pub fn show(&self, fingerprint: u64) {
        let _ = self.commands.try_send(UiCommand::Show(fingerprint));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.shutdown.try_send(());
    }
}
