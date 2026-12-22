//! Atualização pelo GitHub: procura a última versão, baixa, confere e troca o programa.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const REPO: &str = "https://github.com/saskuati-dev/verso/";
/// Só muda em compilações de teste.
const API: &str = match option_env!("VERSO_TESTE_API") {
    Some(url) => url,
    None => "https://api.github.com/repos/saskuati-dev/verso/releases/latest",
};
const TESTING: bool = option_env!("VERSO_TESTE_API").is_some();
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_BYTES: usize = 150 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// Como este programa foi instalado, o que decide como trocá-lo.
#[derive(Debug, PartialEq)]
enum Install {
    /// Arquivo que é o próprio pacote (`.exe` ou AppImage).
    Whole(PathBuf),
    /// Executável solto, tirado do `.tar.gz`.
    #[cfg_attr(windows, allow(dead_code))]
    Binary(PathBuf),
    /// Instalado pelo sistema, ou em pasta sem permissão: só avisa.
    System,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Já é a última.
    Latest,
    /// Trocado; vale ao abrir de novo.
    Installed(String),
    /// Há uma nova, mas não foi instalada.
    Available(String),
}

impl Outcome {
    pub fn text(&self) -> String {
        match self {
            Self::Latest => format!("Você já tem a última versão ({CURRENT})"),
            Self::Installed(v) => format!("Verso {v} instalado. Vale quando abrir de novo"),
            Self::Available(v) => match install() {
                Install::System => format!("Verso {v} disponível em {REPO}releases"),
                _ => format!("Verso {v} disponível. Instale pelos ajustes"),
            },
        }
    }
}

/// Versão já instalada por este processo, que continua rodando a antiga.
static DONE: OnceLock<String> = OnceLock::new();

fn numbers(v: &str) -> Option<Vec<u64>> {
    v.split('.').map(|n| n.parse().ok()).collect()
}

fn newer(found: &str, current: &str) -> bool {
    matches!((numbers(found), numbers(current)), (Some(a), Some(b)) if a > b)
}

fn can_write(dir: &Path) -> bool {
    let probe = dir.join(format!(".verso-{}.teste", std::process::id()));
    let ok = std::fs::write(&probe, "").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

fn install() -> Install {
    let Ok(exe) = std::env::current_exe().and_then(|e| e.canonicalize()) else { return Install::System };
    #[cfg(unix)]
    let var = |k| std::env::var_os(k).map(PathBuf::from);
    #[cfg(unix)]
    let kind = match (var("APPIMAGE"), var("APPDIR").and_then(|d| d.canonicalize().ok())) {
        // As variáveis passam para programas abertos por outro AppImage: confere que é este.
        (Some(file), Some(dir)) if exe.starts_with(&dir) => Install::Whole(file),
        _ if exe.starts_with("/usr") && !exe.starts_with("/usr/local") => return Install::System,
        _ => Install::Binary(exe),
    };
    #[cfg(windows)]
    let kind = Install::Whole(exe);
    let (Install::Whole(p) | Install::Binary(p)) = &kind else { return kind };
    // Compilado aqui mesmo: não se troca.
    let built = p.components().any(|c| c.as_os_str() == "target") && !TESTING;
    if built || !p.parent().is_some_and(can_write) { Install::System } else { kind }
}

/// Este programa pode trocar a si mesmo?
pub fn can_install() -> bool {
    install() != Install::System
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("verso/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .https_only(!TESTING)
        .build()
        .map_err(|e| e.to_string())
}

async fn download(c: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let why = |e: reqwest::Error| format!("Não consegui baixar a atualização: {}", e.without_url());
    let mut r = c.get(url).send().await.and_then(|r| r.error_for_status()).map_err(why)?;
    let mut out = vec![];
    while let Some(chunk) = r.chunk().await.map_err(why)? {
        out.extend_from_slice(&chunk);
        if out.len() > MAX_BYTES {
            return Err("O arquivo da atualização é grande demais".into());
        }
    }
    Ok(out)
}

/// Soma de `name` na lista gerada pelo `sha256sum`.
fn expected_sum<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    list.lines().filter_map(|l| l.split_once(char::is_whitespace)).find(|(_, n)| n.trim() == name).map(|(s, _)| s)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unpack(gz: &[u8]) -> Result<Vec<u8>, String> {
    let read = || -> std::io::Result<Option<Vec<u8>>> {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(gz));
        for e in tar.entries()? {
            let mut e = e?;
            if e.header().entry_type().is_file() && e.path()?.file_name().is_some_and(|n| n == "verso") {
                let mut out = vec![];
                std::io::Read::read_to_end(&mut e, &mut out)?;
                return Ok(Some(out));
            }
        }
        Ok(None)
    };
    read().map_err(|e| e.to_string())?.ok_or("O pacote baixado não tem o programa".into())
}

/// Grava ao lado, confere que abre e só então troca.
fn replace(target: &Path, bytes: &[u8], version: &str) -> Result<(), String> {
    let dir = target.parent().ok_or("Pasta inválida")?;
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let new = dir.join(format!(".verso-{}-novo{ext}", std::process::id()));
    let run = || -> Result<(), String> {
        let text = |e: std::io::Error| format!("Não consegui instalar a atualização: {e}");
        {
            let mut f = std::fs::File::create(&new).map_err(text)?;
            std::io::Write::write_all(&mut f, bytes).map_err(text)?;
            f.sync_all().map_err(text)?;
        }
        #[cfg(unix)]
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(text)?;
        let out = std::process::Command::new(&new).arg("--version").output().map_err(text)?;
        if String::from_utf8_lossy(&out.stdout).trim() != format!("verso {version}") {
            return Err("A versão nova não abre neste computador; mantive a atual".into());
        }
        // O Windows não deixa sobrescrever um programa aberto, mas deixa renomear.
        #[cfg(windows)]
        {
            let old = old_file(target);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(target, &old).map_err(text)?;
            if let Err(e) = std::fs::rename(&new, target) {
                let _ = std::fs::rename(&old, target);
                return Err(text(e));
            }
        }
        #[cfg(unix)]
        std::fs::rename(&new, target).map_err(text)?;
        Ok(())
    };
    let r = run();
    let _ = std::fs::remove_file(&new);
    r
}

#[cfg(windows)]
fn old_file(exe: &Path) -> PathBuf {
    exe.with_extension("exe.antigo")
}

/// Apaga a versão trocada na vez anterior.
#[cfg(windows)]
pub fn clean() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_file(&exe));
    }
}

/// Procura a última versão e, com `apply`, instala.
pub async fn check(apply: bool) -> Result<Outcome, String> {
    let c = client()?;
    let why = |e: reqwest::Error| format!("Não consegui procurar atualizações: {}", e.without_url());
    let r = c.get(API).send().await.and_then(|r| r.error_for_status()).map_err(why)?;
    let body = r.text().await.map_err(why)?;
    let release: Release = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let v = release.tag_name.trim_start_matches('v').to_string();
    if !newer(&v, DONE.get().map_or(CURRENT, String::as_str)) {
        return Ok(Outcome::Latest);
    }
    let (target, name, packed) = match install() {
        Install::System => return Ok(Outcome::Available(v)),
        _ if !apply => return Ok(Outcome::Available(v)),
        Install::Whole(p) if cfg!(windows) => (p, format!("verso-{v}-windows-x86_64.exe"), false),
        Install::Whole(p) => (p, format!("verso-{v}-x86_64.AppImage"), false),
        Install::Binary(p) => (p, format!("verso-{v}-linux-x86_64.tar.gz"), true),
    };
    let url = |n: &str| {
        let a = release.assets.iter().find(|a| a.name == n);
        a.map(|a| a.browser_download_url.as_str())
            .filter(|u| TESTING || u.starts_with(REPO))
            .ok_or(format!("A versão {v} não tem o arquivo {n}"))
    };
    let sums = String::from_utf8_lossy(&download(&c, url("SHA256SUMS")?).await?).into_owned();
    let want = expected_sum(&sums, &name).ok_or("A versão nova não tem a soma de verificação")?.to_string();
    let bytes = download(&c, url(&name)?).await?;
    let version = v.clone();
    tokio::task::spawn_blocking(move || {
        if hex(&Sha256::digest(&bytes)) != want {
            return Err("O arquivo baixado veio corrompido; mantive a versão atual".to_string());
        }
        let bytes = if packed { unpack(&bytes)? } else { bytes };
        replace(&target, &bytes, &version)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = DONE.set(v.clone());
    Ok(Outcome::Installed(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.1.9", "0.2.0"));
        assert!(!newer("1.0-beta", "0.2.0"));
    }

    #[test]
    fn finds_the_sum_of_the_right_file() {
        let list = "aa  verso-1.exe\nbb  verso-1.AppImage\n";
        assert_eq!(expected_sum(list, "verso-1.AppImage"), Some("bb"));
        assert_eq!(expected_sum(list, "verso-1"), None);
        assert_eq!(hex(&[0, 255]), "00ff");
    }
}
