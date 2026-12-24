//! Answers the reading pane's picture requests.

use crate::state::{App, Picture};
use mailcore::images::{is_raster, Image};
use mailcore::{Error, Result};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::http::{Response, StatusCode};

pub async fn respond(app: Arc<App>, path: String) -> Response<Vec<u8>> {
    let reply = Response::builder()
        // The page's own cache must not write mail content anywhere.
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");
    match load(&app, &path).await {
        Ok(image) => reply.header("Content-Type", image.mime).body(image.data),
        Err(_) => reply.status(StatusCode::NOT_FOUND).body(Vec::new()),
    }
    .unwrap_or_default()
}

async fn load(app: &App, path: &str) -> Result<Image> {
    let missing = || Error::invalid("no such picture");
    let id = path.trim_start_matches('/').parse().map_err(|_| missing())?;
    // A photo in the message being written.
    if let Some(f) = app.file(id).filter(|f| is_raster(&f.mime)) {
        return Ok(Image { mime: f.mime.clone(), data: f.data.clone() });
    }
    match app.picture(id).ok_or_else(missing)? {
        // The sample mailbox never touches the network.
        Picture::Remote(_) if app.sample.load(Ordering::SeqCst) => Ok(Image {
            mime: "image/png".into(),
            data: include_bytes!("../icons/128x128.png").to_vec(),
        }),
        Picture::Remote(url) => app.fetcher.fetch(&url).await,
        Picture::Inline { client, message, part } => {
            let (a, data) = client.attachment(&message, &part).await?;
            if !is_raster(&a.mime) {
                return Err(missing());
            }
            Ok(Image { mime: a.mime, data })
        }
    }
}
