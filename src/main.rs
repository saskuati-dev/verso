mod core;
mod qobuz;
mod tui;
mod window;

use clap::Parser;
use std::io::IsTerminal;

/// Letra, capa e controles para qualquer player do Linux.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Seguir só esta fonte (parte do nome, ex.: firefox)
    #[arg(long, value_name = "NOME")]
    fonte: Option<String>,
    /// Listar as fontes abertas e sair
    #[arg(long)]
    fontes: bool,
    /// Abrir a janela flutuante
    #[arg(long, conflicts_with = "terminal")]
    janela: bool,
    /// Abrir no terminal (o padrão quando chamado de um)
    #[arg(long)]
    terminal: bool,
    /// Ponte que expõe o Qobuz do Wine ao Linux (usada pelo serviço)
    #[arg(long)]
    ponte_qobuz: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.ponte_qobuz {
        return qobuz::run().await;
    }
    let players = core::players::list().await;
    if args.fontes {
        for p in &players {
            let state = if p.playing { "tocando" } else { "parado" };
            println!("{} [{state}] {} - {} ({})", p.identity, p.artist, p.title, p.service);
        }
        if players.is_empty() {
            println!("Nenhum player aberto.");
        }
        return Ok(());
    }
    let pinned = match args.fonte {
        Some(f) => {
            let wanted = f.to_lowercase();
            let found = players
                .iter()
                .find(|p| p.service.to_lowercase().contains(&wanted) || p.identity.to_lowercase().contains(&wanted));
            Some(found.ok_or(format!("Nenhuma fonte aberta com \"{f}\". Veja: verso --fontes"))?.service.clone())
        }
        None => None,
    };
    if args.janela || !(args.terminal || std::io::stdout().is_terminal()) {
        window::run(pinned).await
    } else {
        tui::run(pinned).await
    }
}
