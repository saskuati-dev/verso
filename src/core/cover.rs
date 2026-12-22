//! Capa do álbum: arquivo local, http(s) ou `data:`.

use base64::Engine as _;
use image::RgbImage;
use std::time::Duration;

const MAX_BYTES: usize = 12 << 20;

async fn bytes(url: &str) -> Option<Vec<u8>> {
    #[cfg(windows)]
    if let Some(key) = url.strip_prefix("smtc:") {
        return lyricsmpris::mpris::windows::art(key);
    }
    if let Some(path) = url.strip_prefix("file://") {
        let path = urlencoding::decode(path).ok()?.into_owned();
        // A capa pode ser anunciada um instante antes de o arquivo ficar pronto.
        for _ in 0..10 {
            if let Ok(b) = tokio::fs::read(&path).await
                && !b.is_empty()
            {
                return Some(b);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        return None;
    }
    if let Some(data) = url.strip_prefix("data:") {
        let (head, body) = data.split_once(',')?;
        return head.ends_with(";base64").then(|| base64::engine::general_purpose::STANDARD.decode(body).ok())?;
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().ok()?;
        let mut r = client.get(url).send().await.ok()?.error_for_status().ok()?;
        let mut out = Vec::new();
        while let Some(chunk) = r.chunk().await.ok()? {
            out.extend_from_slice(&chunk);
            if out.len() > MAX_BYTES {
                return None;
            }
        }
        return Some(out);
    }
    None
}

/// Capa quadrada (recorte central), com no máximo 512 px.
pub async fn load(url: &str) -> Option<RgbImage> {
    let b = bytes(url).await?;
    tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory(&b).ok()?;
        let side = img.width().min(img.height());
        let (x, y) = ((img.width() - side) / 2, (img.height() - side) / 2);
        let img = img.crop_imm(x, y, side, side);
        let size = side.min(512);
        Some(img.resize_exact(size, size, image::imageops::FilterType::Triangle).to_rgb8())
    })
    .await
    .ok()?
}
