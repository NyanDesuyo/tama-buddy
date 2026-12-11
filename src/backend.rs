use crate::{
    api::{CareRequest, ErrorResponse, HatchRequest, Snapshot},
    now,
    pet::Pet,
    store::{HatchOutcome, Store},
};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, StatusCode,
        header::{CACHE_CONTROL, HOST, ORIGIN},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};

const MAX_CONCURRENT_REQUESTS: usize = 64;
const MAX_DB_QUEUE: usize = 64;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

const CSP_VALUE: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'";
const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const X_FRAME_OPTIONS: HeaderName = HeaderName::from_static("x-frame-options");
const X_CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");
const CONTENT_SECURITY_POLICY: HeaderName = HeaderName::from_static("content-security-policy");
const REFERRER_POLICY: HeaderName = HeaderName::from_static("referrer-policy");

type DbJob = Box<dyn FnOnce(&mut Store) + Send + 'static>;

enum DbCommand {
    Job(DbJob),
    Shutdown,
}

#[derive(Clone)]
struct SharedStore {
    tx: mpsc::Sender<DbCommand>,
    shutdown: Arc<AtomicBool>,
}

struct DbWorker {
    tx: mpsc::Sender<DbCommand>,
    shutdown: Arc<AtomicBool>,
    handle: thread::JoinHandle<()>,
}

impl DbWorker {
    fn shutdown(self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.tx.try_send(DbCommand::Shutdown);
        drop(self.tx);
        let _ = self.handle.join();
    }
}

impl SharedStore {
    fn spawn(mut store: Store) -> Result<(Self, DbWorker)> {
        let (tx, mut rx) = mpsc::channel::<DbCommand>(MAX_DB_QUEUE);
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = Arc::clone(&shutdown);
        let handle = thread::Builder::new()
            .name("tama-db".into())
            .spawn(move || {
                while let Some(cmd) = rx.blocking_recv() {
                    if worker_shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    match cmd {
                        DbCommand::Job(job) => {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                job(&mut store);
                            }));
                        }
                        DbCommand::Shutdown => break,
                    }
                }
            })
            .context("Could not start database worker thread")?;
        let worker = DbWorker {
            tx: tx.clone(),
            shutdown: Arc::clone(&shutdown),
            handle,
        };
        Ok((Self { tx, shutdown }, worker))
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Store) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "Backend is shutting down.".into(),
            ));
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        let job: DbJob = Box::new(move |store| {
            let _ = reply_tx.send(operation(store));
        });
        match self.tx.try_send(DbCommand::Job(job)) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                return Err(ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Backend is busy. Please try again shortly.".into(),
                ));
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(ApiError::internal("database worker stopped"));
            }
        }
        reply_rx
            .await
            .map_err(|_| ApiError::internal("database worker failed to reply"))?
    }
}

struct ApiError(StatusCode, String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorResponse { error: self.1 })).into_response()
    }
}
impl ApiError {
    fn internal(error: impl std::fmt::Display) -> Self {
        eprintln!("Backend error: {error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not update the pet save.".into(),
        )
    }
    fn invalid(error: JsonRejection) -> Self {
        Self(error.status(), error.body_text())
    }
}

fn snapshot(
    store: &Store,
    pet: Option<Pet>,
    message: Option<String>,
    action_applied: Option<bool>,
    time: i64,
) -> Result<Snapshot> {
    Ok(Snapshot {
        progression: pet.as_ref().map(|p| p.progression(time)),
        pet,
        message,
        events: store.events()?,
        server_time: time,
        action_applied,
    })
}

async fn status(State(state): State<SharedStore>) -> Result<Json<Snapshot>, ApiError> {
    state
        .run(|store| {
            let time = now();
            let (pet, message) = store.refresh(time).map_err(ApiError::internal)?;
            snapshot(store, pet, message, None, time).map_err(ApiError::internal)
        })
        .await
        .map(Json)
}

async fn hatch(
    State(state): State<SharedStore>,
    body: Result<Json<HatchRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Snapshot>), ApiError> {
    let Json(body) = body.map_err(ApiError::invalid)?;
    let name = body.name.trim();
    if name.chars().count() > 20 || name.chars().any(char::is_control) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Use a name with at most 20 characters and no control characters.".into(),
        ));
    }
    let name = if name.is_empty() { "Mochi" } else { name }.to_owned();
    state
        .run(move |store| {
            let time = now();
            match store.hatch(name, time).map_err(ApiError::internal)? {
                HatchOutcome::Hatched { pet, message } => {
                    snapshot(store, Some(pet), Some(message), None, time)
                        .map_err(ApiError::internal)
                }
                HatchOutcome::AlreadyAlive(_) => Err(ApiError(
                    StatusCode::CONFLICT,
                    "A buddy is already living here.".into(),
                )),
            }
        })
        .await
        .map(|snapshot| (StatusCode::CREATED, Json(snapshot)))
}

async fn care(
    State(state): State<SharedStore>,
    body: Result<Json<CareRequest>, JsonRejection>,
) -> Result<Json<Snapshot>, ApiError> {
    let Json(body) = body.map_err(ApiError::invalid)?;
    state
        .run(move |store| {
            let time = now();
            let outcome = store.care(body.action, time).map_err(ApiError::internal)?;
            if outcome.pet.is_none() {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Hatch a buddy first.".into(),
                ));
            }
            snapshot(
                store,
                outcome.pet,
                outcome.message,
                Some(outcome.applied),
                time,
            )
            .map_err(ApiError::internal)
        })
        .await
        .map(Json)
}

fn single_header_str<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Result<Option<&'a str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    first.to_str().map(Some).map_err(|_| ())
}

fn origin_matches_host(origin: &str, host: &str) -> bool {
    let Ok(origin_url) = reqwest::Url::parse(origin) else {
        return false;
    };
    if !matches!(origin_url.scheme(), "http" | "https") || origin_url.host_str().is_none() {
        return false;
    }
    let host = host.trim();
    if host.is_empty() || host.contains('/') || host.contains('@') {
        return false;
    }
    let Ok(host_url) = reqwest::Url::parse(&format!("{}://{host}", origin_url.scheme())) else {
        return false;
    };
    if host_url.path() != "/"
        || host_url.query().is_some()
        || host_url.fragment().is_some()
        || !host_url.username().is_empty()
        || host_url.password().is_some()
    {
        return false;
    }
    origin_url.host_str() == host_url.host_str()
        && origin_url.port_or_known_default() == host_url.port_or_known_default()
}

fn check_same_origin(headers: &HeaderMap) -> bool {
    match single_header_str(headers, &SEC_FETCH_SITE) {
        Ok(Some(site)) => {
            let site = site.trim();
            if !site.eq_ignore_ascii_case("same-origin") && !site.eq_ignore_ascii_case("none") {
                return false;
            }
        }
        Ok(None) => {}
        Err(()) => return false,
    }
    match single_header_str(headers, &ORIGIN) {
        Ok(Some(origin)) => match single_header_str(headers, &HOST) {
            Ok(Some(host)) => origin_matches_host(origin.trim(), host),
            _ => false,
        },
        Ok(None) => true,
        Err(()) => false,
    }
}

async fn csrf_guard(request: Request, next: Next) -> Response {
    if request.method() == Method::POST
        && request.uri().path().starts_with("/api/")
        && !check_same_origin(request.headers())
    {
        return ApiError(
            StatusCode::FORBIDDEN,
            "Cross-origin requests are not allowed.".into(),
        )
        .into_response();
    }
    next.run(request).await
}

async fn limit_and_timeout(
    State(semaphore): State<Arc<Semaphore>>,
    request: Request,
    next: Next,
) -> Response {
    let Ok(_permit) = semaphore.try_acquire_owned() else {
        return ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Backend is busy. Please try again shortly.".into(),
        )
        .into_response();
    };
    match tokio::time::timeout(REQUEST_TIMEOUT, next.run(request)).await {
        Ok(response) => response,
        Err(_) => {
            ApiError(StatusCode::REQUEST_TIMEOUT, "Request timed out.".into()).into_response()
        }
    }
}

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP_VALUE));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

fn router(state: SharedStore) -> Router {
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS));
    Router::new()
        .route("/", get(crate::web::index))
        .route("/assets/app.css", get(crate::web::stylesheet))
        .route("/assets/app.js", get(crate::web::javascript))
        .route("/favicon.svg", get(crate::web::favicon))
        .route("/health", get(|| async { Json("ok") }))
        .route("/api/pet", get(status).post(hatch))
        .route("/api/pet/actions", axum::routing::post(care))
        .fallback(|| async { ApiError(StatusCode::NOT_FOUND, "Unknown API route.".into()) })
        .method_not_allowed_fallback(|| async {
            ApiError(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.".into())
        })
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn_with_state(semaphore, limit_and_timeout))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

#[tokio::main]
pub async fn run(path: &Path, address: SocketAddr) -> Result<()> {
    let (state, db_worker) = SharedStore::spawn(Store::open(path)?)?;
    // Catch up once before serving requests, then keep advancing without a TUI.
    state
        .run(|s| s.refresh(now()).map_err(ApiError::internal))
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;

    #[cfg(unix)]
    let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("Could not register SIGTERM handler")?;

    let listener = tokio::net::TcpListener::bind(address)
        .await
        .context("Could not bind backend address")?;
    let address = listener.local_addr()?;

    let (stop, mut stopping) = watch::channel(false);
    let timer_state = state.clone();
    let simulation = tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(1),
            Duration::from_secs(1),
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let _ = timer_state.run(|s| s.refresh(now()).map_err(ApiError::internal)).await;
                }
                _ = stopping.changed() => break,
            }
        }
    });

    println!(
        "Tama Buddy backend listening on http://{address}\nSQLite save: {}",
        path.display()
    );

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let signal_task = tokio::spawn(async move {
        #[cfg(unix)]
        wait_for_shutdown(terminate).await;
        #[cfg(not(unix))]
        wait_for_shutdown().await;
        let _ = shutdown_tx.send(true);
    });

    let mut serve_rx = shutdown_rx.clone();
    let app = router(state);
    let result = {
        let server = std::future::IntoFuture::into_future(
            axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = serve_rx.wait_for(|&stopped| stopped).await;
            }),
        );
        tokio::pin!(server);

        tokio::select! {
            res = &mut server => res,
            _ = async {
                let _ = shutdown_rx.wait_for(|&stopped| stopped).await;
                tokio::time::sleep(SHUTDOWN_TIMEOUT).await;
            } => {
                eprintln!(
                    "Graceful shutdown timed out after {}s; forcing exit.",
                    SHUTDOWN_TIMEOUT.as_secs()
                );
                Ok(())
            }
        }
    };

    signal_task.abort();
    let _ = stop.send(true);
    simulation.await?;
    db_worker.shutdown();
    result?;
    println!("Backend stopped. All changes saved.");
    Ok(())
}

async fn wait_for_ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        eprintln!("Ctrl+C signal listener failed: {error}");
        #[cfg(unix)]
        std::future::pending::<()>().await;
    }
}

#[cfg(unix)]
async fn wait_for_shutdown(mut terminate: tokio::signal::unix::Signal) {
    tokio::select! {
        _ = wait_for_ctrl_c() => {},
        _ = async {
            if terminate.recv().await.is_none() {
                std::future::pending::<()>().await;
            }
        } => {},
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown() {
    wait_for_ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spawn_test_server() -> (SocketAddr, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let (state, _worker) =
            SharedStore::spawn(Store::open(Path::new(":memory:")).unwrap()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = watch::channel(false);
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router(state))
                .with_graceful_shutdown(async move {
                    let _ = rx.wait_for(|&v| v).await;
                })
                .await;
        });
        (addr, tx, handle)
    }

    #[tokio::test]
    async fn security_headers_caching_etag_405_csrf_and_action_applied() {
        let (addr, shutdown, handle) = spawn_test_server().await;
        let base = format!("http://{addr}");

        tokio::task::spawn_blocking(move || {
            let client = reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .unwrap();

            // 1. Static asset security headers, ETag, and 304 Not Modified
            let resp = client.get(format!("{base}/")).send().unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.headers()[X_FRAME_OPTIONS], "DENY");
            assert_eq!(resp.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(resp.headers()[REFERRER_POLICY], "no-referrer");
            assert_eq!(resp.headers()[CONTENT_SECURITY_POLICY], CSP_VALUE);
            assert_eq!(resp.headers()[CACHE_CONTROL], "no-cache");
            let etag = resp.headers()["etag"].to_str().unwrap().to_owned();

            let not_mod = client
                .get(format!("{base}/"))
                .header("If-None-Match", &etag)
                .send()
                .unwrap();
            assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);
            assert_eq!(not_mod.headers()[CACHE_CONTROL], "no-cache");
            assert_eq!(not_mod.headers()[X_FRAME_OPTIONS], "DENY");

            let favicon = client.get(format!("{base}/favicon.svg")).send().unwrap();
            assert_eq!(favicon.status(), StatusCode::OK);
            assert_eq!(
                favicon.headers()["content-type"],
                "image/svg+xml; charset=utf-8"
            );

            // 2. API & health caching + security headers
            let health = client.get(format!("{base}/health")).send().unwrap();
            assert_eq!(health.status(), StatusCode::OK);
            assert_eq!(health.headers()[CACHE_CONTROL], "no-store");
            assert_eq!(health.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");

            // 3. 405 Method Not Allowed returns JSON error with security headers
            let mna = client.delete(format!("{base}/api/pet")).send().unwrap();
            assert_eq!(mna.status(), StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(mna.headers()[CACHE_CONTROL], "no-store");
            let err: ErrorResponse = mna.json().unwrap();
            assert!(err.error.contains("Method not allowed"));

            // 4. CSRF guard rejects cross-site / mismatched Origin / Origin: null
            let bad_fetch_site = client
                .post(format!("{base}/api/pet"))
                .header("Sec-Fetch-Site", "cross-site")
                .json(&HatchRequest {
                    name: "Evil".into(),
                })
                .send()
                .unwrap();
            assert_eq!(bad_fetch_site.status(), StatusCode::FORBIDDEN);
            let err: ErrorResponse = bad_fetch_site.json().unwrap();
            assert!(err.error.contains("Cross-origin"));

            let bad_origin = client
                .post(format!("{base}/api/pet"))
                .header("Origin", "http://evil.example:3000")
                .json(&HatchRequest {
                    name: "Evil".into(),
                })
                .send()
                .unwrap();
            assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

            let null_origin = client
                .post(format!("{base}/api/pet"))
                .header("Origin", "null")
                .json(&HatchRequest {
                    name: "Evil".into(),
                })
                .send()
                .unwrap();
            assert_eq!(null_origin.status(), StatusCode::FORBIDDEN);

            // 5. Same-origin POST succeeds; duplicate hatch returns 409; GET omits action_applied
            let hatched = client
                .post(format!("{base}/api/pet"))
                .header("Origin", &base)
                .header("Sec-Fetch-Site", "same-origin")
                .json(&HatchRequest {
                    name: "Mochi".into(),
                })
                .send()
                .unwrap();
            assert_eq!(hatched.status(), StatusCode::CREATED);
            let snap: Snapshot = hatched.json().unwrap();
            assert_eq!(snap.action_applied, None);

            let dup = client
                .post(format!("{base}/api/pet"))
                .json(&HatchRequest {
                    name: "Other".into(),
                })
                .send()
                .unwrap();
            assert_eq!(dup.status(), StatusCode::CONFLICT);

            let get_resp = client.get(format!("{base}/api/pet")).send().unwrap();
            assert_eq!(get_resp.headers()[CACHE_CONTROL], "no-store");
            let get_snap: Snapshot = get_resp.json().unwrap();
            assert_eq!(get_snap.action_applied, None);

            // 6. Care sets action_applied = Some(true), then cooldown sets Some(false)
            let feed = client
                .post(format!("{base}/api/pet/actions"))
                .json(&CareRequest {
                    action: crate::pet::Action::Feed,
                })
                .send()
                .unwrap();
            assert_eq!(feed.status(), StatusCode::OK);
            let feed_snap: Snapshot = feed.json().unwrap();
            assert_eq!(feed_snap.action_applied, Some(true));
            let events_after_feed = feed_snap.events.clone();

            let blocked = client
                .post(format!("{base}/api/pet/actions"))
                .json(&CareRequest {
                    action: crate::pet::Action::Play,
                })
                .send()
                .unwrap();
            assert_eq!(blocked.status(), StatusCode::OK);
            let blocked_snap: Snapshot = blocked.json().unwrap();
            assert_eq!(blocked_snap.action_applied, Some(false));
            assert_eq!(blocked_snap.events, events_after_feed);
        })
        .await
        .unwrap();

        let _ = shutdown.send(true);
        let _ = handle.await;
    }

    #[tokio::test]
    async fn db_worker_shutdown_exits_even_with_live_shared_store_clones() {
        let (state, worker) =
            SharedStore::spawn(Store::open(Path::new(":memory:")).unwrap()).unwrap();
        let leaked_clone = state.clone();
        worker.shutdown();
        let err = leaked_clone
            .run(|s| s.refresh(now()).map_err(ApiError::internal))
            .await
            .err()
            .unwrap();
        assert_eq!(err.0, StatusCode::SERVICE_UNAVAILABLE);
    }
}
