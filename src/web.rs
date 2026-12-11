//! Small, buildless frontend embedded in the binary for single-file deployment.
use axum::{
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
    },
    response::{IntoResponse, Response},
};
use std::sync::OnceLock;

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_CSS: &str = include_str!("../web/app.css");
const APP_JS: &str = include_str!("../web/app.js");
const FAVICON_SVG: &str = include_str!("../web/favicon.svg");

const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x100000001b3);
        i += 1;
    }
    hash
}

fn format_etag(bytes: &[u8]) -> HeaderValue {
    let tag = format!("\"{:016x}\"", fnv1a_64(bytes));
    HeaderValue::from_str(&tag).expect("hex ETag is valid ASCII")
}

fn etag_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let Ok(expected) = etag.to_str() else {
        return false;
    };
    let expected = expected.strip_prefix("W/").unwrap_or(expected);
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == expected
        })
}

fn serve_asset(
    headers: &HeaderMap,
    content_type: &'static str,
    body: &'static str,
    etag_cell: &OnceLock<HeaderValue>,
) -> Response {
    let etag = etag_cell.get_or_init(|| format_etag(body.as_bytes()));
    if etag_matches(headers, etag) {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                (ETAG, etag.clone()),
            ],
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (ETAG, etag.clone()),
        ],
        body,
    )
        .into_response()
}

pub async fn index(headers: HeaderMap) -> Response {
    static ETAG_VAL: OnceLock<HeaderValue> = OnceLock::new();
    serve_asset(&headers, "text/html; charset=utf-8", INDEX_HTML, &ETAG_VAL)
}

pub async fn stylesheet(headers: HeaderMap) -> Response {
    static ETAG_VAL: OnceLock<HeaderValue> = OnceLock::new();
    serve_asset(&headers, "text/css; charset=utf-8", APP_CSS, &ETAG_VAL)
}

pub async fn javascript(headers: HeaderMap) -> Response {
    static ETAG_VAL: OnceLock<HeaderValue> = OnceLock::new();
    serve_asset(
        &headers,
        "text/javascript; charset=utf-8",
        APP_JS,
        &ETAG_VAL,
    )
}

pub async fn favicon(headers: HeaderMap) -> Response {
    static ETAG_VAL: OnceLock<HeaderValue> = OnceLock::new();
    serve_asset(
        &headers,
        "image/svg+xml; charset=utf-8",
        FAVICON_SVG,
        &ETAG_VAL,
    )
}
