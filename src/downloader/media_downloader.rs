use std::path::{Path, PathBuf};

use crate::downloader::client::{FormatResponse, Result, YtdlError};
use futures_util::StreamExt;
use reqwest::{
    Client, StatusCode,
    header::{HeaderMap, HeaderValue, REFERER, USER_AGENT},
};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone)]
struct DownloaderConfig {
    /// Bytes per range request. googlevideo refuses a whole adaptive stream in one GET.
    chunked_size: usize,
    user_agent: String,
    max_retries: u32,
}

impl Default for DownloaderConfig {
    fn default() -> Self {
        DownloaderConfig {
            chunked_size: 1 << 20,
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36".to_string(),
            max_retries: 3,
        }
    }
}

struct DownloadBuilder {
    download_config: DownloaderConfig,
}

impl DownloadBuilder {
    fn new() -> Self {
        DownloadBuilder {
            download_config: DownloaderConfig::default(),
        }
    }
    fn chunk_size(mut self, chunk_size: usize) -> Self {
        self.download_config.chunked_size = chunk_size;
        self
    }
    fn max_retries(mut self, max_retries: u32) -> Self {
        self.download_config.max_retries = max_retries;
        self
    }
    fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.download_config.user_agent = user_agent.into();
        self
    }
}

pub struct Downloader {
    client: Client,
    download_config: DownloaderConfig,
}

impl Downloader {
    pub fn new() -> Self {
        let client = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(600))
            .build()
            .expect("Failed to build HTTP client");
        let download_config = DownloaderConfig::default();
        Downloader {
            client,
            download_config,
        }
    }
    /// `user_agent` must be the one the player was asked with: the stream URL is bound to it.
    pub async fn download(
        &self,
        format_response: &FormatResponse,
        output_path: &Path,
        user_agent: &str,
    ) -> Result<PathBuf> {
        let url = format_response
            .url
            .as_ref()
            .ok_or(YtdlError::FormatNotAvailable(18))?;
        if let Some(parent) = output_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut headers = HeaderMap::new();
        let user_agent = HeaderValue::from_str(user_agent)
            .unwrap_or_else(|_| HeaderValue::from_str(&self.download_config.user_agent).unwrap());
        headers.insert(USER_AGENT, user_agent);
        headers.insert(REFERER, HeaderValue::from_static("https://www.youtube.com"));

        let result = match format_response.content_length() {
            Some(total) => self.download_ranges(url, headers, total, output_path).await,
            None => self.download_whole(url, headers, output_path).await,
        };
        if result.is_err() {
            let _ = tokio::fs::remove_file(output_path).await;
        }
        result?;
        Ok(output_path.to_path_buf())
    }

    async fn download_whole(
        &self,
        url: &str,
        headers: HeaderMap,
        output_path: &Path,
    ) -> Result<()> {
        let response = self.client.get(url).headers(headers).send().await?;
        response.error_for_status_ref()?;
        Self::write_response_to_file(response, output_path).await
    }

    /// Fetches the stream in `chunked_size` ranges, each tried up to `max_retries` times.
    async fn download_ranges(
        &self,
        url: &str,
        headers: HeaderMap,
        total: u64,
        output_path: &Path,
    ) -> Result<()> {
        let mut file = File::create(output_path).await?;
        let chunk = self.download_config.chunked_size as u64;
        let mut start = 0;
        while start < total {
            let end = (start + chunk).min(total) - 1;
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
                        Err(e) if attempt >= self.download_config.max_retries => {
                            return Err(e.into());
                        }
                        Err(_) => {}
                    },
                    // A refused URL stays refused: the caller asks for a new one.
                    Err(e)
                        if attempt >= self.download_config.max_retries
                            || e.status() == Some(StatusCode::FORBIDDEN) =>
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

    async fn write_response_to_file(response: reqwest::Response, output_path: &Path) -> Result<()> {
        let mut file = File::create(output_path).await?;
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            file.write_all(&chunk).await?;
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
