use crate::{
    api::{CareRequest, ErrorResponse, HatchRequest, Snapshot},
    pet::Action,
};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    redirect::Policy,
};
use std::{io::Read, time::Duration};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const MAX_ERROR_SNIPPET_CHARS: usize = 200;

pub struct BackendClient {
    http: Client,
    base: String,
}

impl BackendClient {
    pub fn new(base: &str) -> Result<Self> {
        let url = reqwest::Url::parse(base).context("Invalid backend URL")?;
        if url.scheme() == "https" {
            bail!(
                "HTTPS backend URLs are not supported by this client; use an http:// URL such as http://127.0.0.1:3000."
            );
        }
        if url.scheme() != "http"
            || url.host_str().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            bail!(
                "Use a backend URL such as http://127.0.0.1:3000, without a path or credentials."
            );
        }
        Ok(Self {
            http: Client::builder()
                .connect_timeout(Duration::from_secs(1))
                .timeout(Duration::from_secs(3))
                .redirect(Policy::none())
                .no_proxy()
                .build()?,
            base: url.as_str().trim_end_matches('/').to_owned(),
        })
    }

    fn send(&self, response: reqwest::Result<Response>) -> Result<(StatusCode, Vec<u8>)> {
        let response = response.map_err(|err| self.transport_error(err))?;
        let status = response.status();
        let body = read_bounded(response, MAX_RESPONSE_BYTES)?;
        Ok((status, body))
    }

    fn transport_error(&self, err: reqwest::Error) -> anyhow::Error {
        if err.is_timeout() {
            anyhow!("Backend at {} timed out.", self.base)
        } else if err.is_connect() {
            anyhow!(
                "Cannot reach backend at {}. Start it with tama-buddy --server.",
                self.base
            )
        } else {
            anyhow!("Request to backend at {} failed: {err}", self.base)
        }
    }

    fn decode(&self, response: reqwest::Result<Response>) -> Result<Snapshot> {
        let (status, body) = self.send(response)?;
        if !status.is_success() {
            return Err(decode_error(status, &body));
        }
        axum::Json::<Snapshot>::from_bytes(&body)
            .map(|json| json.0)
            .context("Backend returned an invalid pet response")
    }

    pub fn health(&self) -> Result<()> {
        let (status, body) = self.send(self.http.get(format!("{}/health", self.base)).send())?;
        if !status.is_success() {
            return Err(decode_error(status, &body));
        }
        let value = axum::Json::<String>::from_bytes(&body)
            .map(|json| json.0)
            .context("Backend returned an invalid health response")?;
        if value != "ok" {
            bail!("Backend returned unexpected health status: {value}");
        }
        Ok(())
    }

    pub fn refresh(&self) -> Result<Snapshot> {
        self.decode(self.http.get(format!("{}/api/pet", self.base)).send())
    }

    pub fn hatch(&self, name: String) -> Result<Snapshot> {
        self.decode(
            self.http
                .post(format!("{}/api/pet", self.base))
                .json(&HatchRequest { name })
                .send(),
        )
    }

    pub fn care(&self, action: Action) -> Result<Snapshot> {
        self.decode(
            self.http
                .post(format!("{}/api/pet/actions", self.base))
                .json(&CareRequest { action })
                .send(),
        )
    }
}

fn read_bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .context("Failed to read backend response")?;
    if buf.len() as u64 > limit {
        bail!("Backend response exceeded {limit} bytes");
    }
    Ok(buf)
}

fn decode_error(status: StatusCode, body: &[u8]) -> anyhow::Error {
    if let Ok(axum::Json(error)) = axum::Json::<ErrorResponse>::from_bytes(body)
        && !error.error.trim().is_empty()
    {
        return anyhow!("Backend {status}: {}", error.error);
    }
    let text = String::from_utf8_lossy(body);
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        anyhow!("Backend {status}")
    } else {
        let mut snippet: String = compact.chars().take(MAX_ERROR_SNIPPET_CHARS).collect();
        if compact.chars().count() > MAX_ERROR_SNIPPET_CHARS {
            snippet.push('…');
        }
        anyhow!("Backend {status}: {snippet}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_urls_and_rejects_invalid_ones() {
        let client = BackendClient::new("  http://127.0.0.1:3000/  ").unwrap();
        assert_eq!(client.base, "http://127.0.0.1:3000");

        let ipv6 = BackendClient::new("http://[::1]:3000/").unwrap();
        assert_eq!(ipv6.base, "http://[::1]:3000");

        let https_err = BackendClient::new("https://127.0.0.1:3000")
            .err()
            .unwrap()
            .to_string();
        assert!(https_err.contains("HTTPS"));

        for bad in [
            "http://127.0.0.1:3000/api",
            "http://user:pass@127.0.0.1:3000",
            "http://127.0.0.1:3000/?a=1",
            "http://127.0.0.1:3000/#frag",
            "ftp://127.0.0.1:3000",
            "not-a-url",
        ] {
            assert!(BackendClient::new(bad).is_err(), "expected error for {bad}");
        }
    }

    #[test]
    fn decodes_json_and_non_json_error_responses() {
        let json_err = decode_error(
            StatusCode::CONFLICT,
            br#"{"error":"A buddy is already living here."}"#,
        );
        assert_eq!(
            json_err.to_string(),
            "Backend 409 Conflict: A buddy is already living here."
        );

        let html_err = decode_error(
            StatusCode::BAD_GATEWAY,
            b"<html><body><h1>502   Bad\nGateway</h1></body></html>",
        );
        assert!(html_err.to_string().contains("502 Bad Gateway"));
        assert!(html_err.to_string().contains("502 Bad Gateway</h1>"));

        let empty_err = decode_error(StatusCode::METHOD_NOT_ALLOWED, b"");
        assert_eq!(empty_err.to_string(), "Backend 405 Method Not Allowed");

        let long_body = "x".repeat(300);
        let truncated = decode_error(StatusCode::INTERNAL_SERVER_ERROR, long_body.as_bytes());
        assert!(truncated.to_string().ends_with('…'));
        assert!(truncated.to_string().chars().count() < 260);
    }

    #[test]
    fn read_bounded_enforces_size_limit() {
        let ok = read_bounded(&b"hello"[..], 5).unwrap();
        assert_eq!(ok, b"hello");

        let err = read_bounded(&b"hello!"[..], 5).unwrap_err();
        assert!(err.to_string().contains("exceeded 5 bytes"));
    }
}
