use std::path::Path;

use crate::downloader::client::{Result, YtdlError};
use futures_util::StreamExt;
use reqwest::{
    Client, StatusCode,
    header::{HeaderMap, HeaderValue, REFERER, USER_AGENT},
};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

/// Bytes per range request. googlevideo refuses a whole adaptive stream in one GET.
const CHUNK_SIZE: u64 = 1 << 20;
/// Tries per range before giving up.
const MAX_RETRIES: u32 = 3;

pub struct Downloader {
    client: Client,
}

impl Downloader {
    pub fn new() -> Self {
        let client = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(600))
            .build()
            .expect("Failed to build HTTP client");
        Self { client }
    }
    /// Saves `url` to `output_path`; a partial file is removed on failure. `user_agent`
    /// must be the one the player was asked with: the stream URL is bound to it.
    pub async fn download(
        &self,
        url: &str,
        size: Option<u64>,
        output_path: &Path,
        user_agent: &str,
    ) -> Result<()> {
        if let Some(parent) = output_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(user_agent)
                .map_err(|e| YtdlError::DownloadFailed(e.to_string()))?,
        );
        headers.insert(REFERER, HeaderValue::from_static("https://www.youtube.com"));

        let result = match size {
            Some(total) => self.download_ranges(url, headers, total, output_path).await,
            None => self.download_whole(url, headers, output_path).await,
        };
        if result.is_err() {
            let _ = tokio::fs::remove_file(output_path).await;
        }
        result
    }

    async fn download_whole(
        &self,
        url: &str,
        headers: HeaderMap,
        output_path: &Path,
    ) -> Result<()> {
        let response = self.client.get(url).headers(headers).send().await?;
        response.error_for_status_ref()?;
        let mut file = File::create(output_path).await?;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            file.write_all(&chunk?).await?;
        }
        file.flush().await?;
        Ok(())
    }

    /// Fetches the stream in `CHUNK_SIZE` ranges, each tried up to `MAX_RETRIES` times.
    async fn download_ranges(
        &self,
        url: &str,
        headers: HeaderMap,
        total: u64,
        output_path: &Path,
    ) -> Result<()> {
        let mut file = File::create(output_path).await?;
        let mut start = 0;
        while start < total {
            let end = (start + CHUNK_SIZE).min(total) - 1;
            let ranged = format!("{url}&range={start}-{end}");
            let mut attempt = 0;
            let bytes = loop {
                attempt += 1;
                let sent = self
                    .client
                    .get(&ranged)
                    .headers(headers.clone())
                    .send()
                    .await;
                match sent.and_then(|r| r.error_for_status()) {
                    Ok(response) => match response.bytes().await {
                        Ok(bytes) => break bytes,
                        Err(e) if attempt >= MAX_RETRIES => {
                            return Err(e.into());
                        }
                        Err(_) => {}
                    },
                    // A refused URL stays refused: the caller asks for a new one.
                    Err(e)
                        if attempt >= MAX_RETRIES || e.status() == Some(StatusCode::FORBIDDEN) =>
                    {
                        return Err(e.into());
                    }
                    Err(_) => {}
                }
            };
            if bytes.len() as u64 != end - start + 1 {
                return Err(YtdlError::DownloadFailed(format!(
                    "got {} bytes of range {start}-{end}",
                    bytes.len()
                )));
            }
            file.write_all(&bytes).await?;
            start = end + 1;
        }
        file.flush().await?;
        Ok(())
    }
}

fn sanitize_filename(filename: &str) -> String {
    filename
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn generate_filename(filename: &str, extension: &str) -> String {
    format!("{}.{}", sanitize_filename(filename), extension)
}
