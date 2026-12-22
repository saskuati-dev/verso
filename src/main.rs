mod core;
#[cfg(unix)]
mod qobuz;
mod tui;
mod window;

use clap::Parser;
use std::io::IsTerminal;

/// Letra, capa e controles para qualquer player.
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
    /// Procurar e instalar a versão mais nova
    #[arg(long)]
    atualizar: bool,
    /// Ponte que expõe o Qobuz do Wine ao Linux (usada pelo serviço)
    #[cfg(unix)]
    #[arg(long)]
    ponte_qobuz: bool,
}

/// Aberto por um clique, o Windows cria um terminal só para o programa: dispensa.
#[cfg(windows)]
fn drop_own_console() -> bool {
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    // SAFETY: consulta e solta o terminal deste processo.
    unsafe { GetConsoleProcessList(&mut [0; 2]) == 1 && FreeConsole().is_ok() }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.atualizar {
        println!("{}", core::update::check(true).await?.text());
        return Ok(());
    }
    #[cfg(windows)]
    core::update::clean();
    #[cfg(windows)]
    {
        let clicked = std::env::args_os().len() == 1 && (!std::io::stdout().is_terminal() || drop_own_console());
        if clicked {
            let r = window::run(None).await;
            if let Err(e) = &r {
                window::complain(&e.to_string());
            }
            return r;
        }
    }
    #[cfg(unix)]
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
