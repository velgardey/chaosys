//! Local HTTP simulator and lease controller. Only the catalog can select an effect.
mod client;
#[cfg(test)]
mod tests;

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, Method, StatusCode, Uri},
    response::IntoResponse,
    routing::get,
    Router,
};
use chaosys_core::faults::{self, Effect};
pub use client::AgentClient;
use rpc::{
    control_server::{Control, ControlServer},
    ActivateRequest, ActivateResponse, CapabilitiesResponse, ClearRequest, Empty, StatusResponse,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Mutex, time::Instant};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{metadata::AsciiMetadataValue, Request, Response, Status};

mod rpc {
    tonic::include_proto!("chaosys.agent.v1");
}

const CONTROL_ADDR: &str = "127.0.0.1:47111";
const DEPENDENCY_ADDR: &str = "127.0.0.1:47112";
pub const TRACE_HEADER: &str = "x-chaosys-trace";
const TOKEN_HEADER: &str = "x-chaosys-token";
const MAX_DURATION_MS: u64 = 10_000;
const MAX_FORWARDED_TRACES: usize = 64;

fn load_token() -> Result<AsciiMetadataValue, String> {
    let token = std::env::var("CHAOSYS_TOKEN")
        .map_err(|_| "CHAOSYS_TOKEN must contain at least 16 visible ASCII characters")?;
    parse_token(&token)
}

fn parse_token(token: &str) -> Result<AsciiMetadataValue, String> {
    if token.len() < 16 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("CHAOSYS_TOKEN must contain at least 16 visible ASCII characters".into());
    }
    let mut value: AsciiMetadataValue = token.parse().map_err(|_| "invalid CHAOSYS_TOKEN")?;
    value.set_sensitive(true);
    Ok(value)
}

fn to_string(error: impl fmt::Display) -> String {
    error.to_string()
}

struct Lease {
    id: String,
    expiry: Instant,
    fault: Effect,
    pending_traces: Vec<String>,
    correlated_count: u64,
}

struct Dependency {
    active: Option<Lease>,
    hit_count: u64,
    forwarded_count: u64,
    forwarded_traces: VecDeque<String>,
    journal: PathBuf,
}

impl Dependency {
    fn record_forward(&mut self, headers: &HeaderMap) {
        self.forwarded_count = self.forwarded_count.saturating_add(1);
        let mut traces = headers.get_all(TRACE_HEADER).iter();
        if let (Some(trace), None) = (traces.next(), traces.next()) {
            if let Some(trace) = trace
                .to_str()
                .ok()
                .and_then(|value| uuid::Uuid::try_parse(value).ok())
            {
                let trace = trace.to_string();
                if let Some(index) = self
                    .forwarded_traces
                    .iter()
                    .position(|value| value == &trace)
                {
                    self.forwarded_traces.remove(index);
                }
                if self.forwarded_traces.len() == MAX_FORWARDED_TRACES {
                    self.forwarded_traces.pop_front();
                }
                self.forwarded_traces.push_back(trace);
            }
        }
    }

    fn expire(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|lease| lease.expiry <= Instant::now())
        {
            if let Err(error) = self.recover() {
                eprintln!("chaosys-agent: failed to update recovery journal: {error}");
            }
        }
    }

    fn recover(&mut self) -> std::io::Result<()> {
        self.active = None;
        remove_if_exists(&self.journal)
    }
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[derive(Serialize)]
struct JournalEntry<'a> {
    lease: &'a str,
    fault: &'a str,
    duration_ms: u64,
}

fn write_journal(path: &Path, entry: JournalEntry<'_>) -> std::io::Result<()> {
    let pending = path.with_extension("json.pending");
    // The fixed loopback listeners ensure only one agent owns the journal.
    remove_if_exists(&pending)?;
    let result = (|| {
        let file = std::fs::File::create_new(&pending)?;
        serde_json::to_writer(&file, &entry)?;
        file.sync_all()?;
        std::fs::rename(&pending, path)
    })();
    if result.is_err() {
        let _ = remove_if_exists(&pending);
    }
    result
}

#[derive(Clone)]
struct Service(Arc<Mutex<Dependency>>);

#[tonic::async_trait]
impl Control for Service {
    async fn capabilities(
        &self,
        _: Request<Empty>,
    ) -> Result<Response<CapabilitiesResponse>, Status> {
        Ok(Response::new(CapabilitiesResponse {
            supports_correlation: true,
            faults: faults::CATALOG.iter().map(|f| f.id.to_owned()).collect(),
        }))
    }

    async fn activate(
        &self,
        request: Request<ActivateRequest>,
    ) -> Result<Response<ActivateResponse>, Status> {
        let request = request.into_inner();
        let fault = faults::find(&request.fault)
            .map(|f| f.effect)
            .ok_or_else(|| Status::invalid_argument("unknown fault"))?;
        if !(1..=MAX_DURATION_MS).contains(&request.duration_ms) {
            return Err(Status::invalid_argument("duration must be 1–10000 ms"));
        }

        let traces = &request.expected_traces;
        if traces.len() > 3
            || traces.iter().enumerate().any(|(i, trace)| {
                uuid::Uuid::try_parse(trace).is_err() || traces[..i].contains(trace)
            })
        {
            return Err(Status::invalid_argument(
                "expected at most three distinct UUID traces",
            ));
        }
        let mut state = self.0.lock().await;
        state.expire();
        if state.active.is_some() {
            return Err(Status::failed_precondition("a fault is already active"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        write_journal(
            &state.journal,
            JournalEntry {
                lease: &id,
                fault: &request.fault,
                duration_ms: request.duration_ms,
            },
        )
        .map_err(|error| Status::internal(format!("cannot persist lease: {error}")))?;
        let expiry = Instant::now() + Duration::from_millis(request.duration_ms);
        state.hit_count = 0;
        state.active = Some(Lease {
            id: id.clone(),
            fault,
            expiry,
            pending_traces: request.expected_traces,
            correlated_count: 0,
        });
        let service = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(expiry).await;
            service.0.lock().await.expire();
        });
        Ok(Response::new(ActivateResponse { lease: id }))
    }

    async fn status(&self, _: Request<Empty>) -> Result<Response<StatusResponse>, Status> {
        let mut state = self.0.lock().await;
        state.expire();
        Ok(Response::new(StatusResponse {
            lease: state
                .active
                .as_ref()
                .map(|lease| lease.id.clone())
                .unwrap_or_default(),
            hit_count: state.hit_count,
            forwarded_count: state.forwarded_count,
            forwarded_traces: state.forwarded_traces.iter().cloned().collect(),
            correlated_count: state
                .active
                .as_ref()
                .map_or(0, |lease| lease.correlated_count),
        }))
    }

    async fn clear(&self, request: Request<ClearRequest>) -> Result<Response<Empty>, Status> {
        let mut state = self.0.lock().await;
        state.expire();
        match &state.active {
            None => (),
            Some(lease) if lease.id == request.get_ref().lease => (),
            Some(_) => return Err(Status::failed_precondition("lease does not match")),
        }
        state.recover().map_err(|error| {
            Status::internal(format!("cannot remove recovery journal: {error}"))
        })?;
        Ok(Response::new(Empty {}))
    }
}

async fn dependency(
    State(service): State<Service>,
    headers: HeaderMap,
) -> axum::response::Response {
    fault_response(request_fault(&service, &headers).await)
        .await
        .unwrap_or_else(|| "healthy".into_response())
}

async fn fault_response(fault: Option<Effect>) -> Option<axum::response::Response> {
    match fault? {
        Effect::Respond(status) => Some(
            (
                StatusCode::from_u16(status).expect("catalog HTTP status"),
                "simulated dependency fault",
            )
                .into_response(),
        ),
        Effect::MalformedJson => {
            Some(([(header::CONTENT_TYPE, "application/json")], r#"{"value":"#).into_response())
        }
        Effect::EmptyBody => Some(StatusCode::OK.into_response()),
        Effect::MissingFields => {
            Some(([(header::CONTENT_TYPE, "application/json")], "{}").into_response())
        }
        Effect::DelayMs(ms) => {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            None
        }
    }
}

async fn request_fault(service: &Service, headers: &HeaderMap) -> Option<Effect> {
    let mut state = service.0.lock().await;
    state.expire();
    if let Some(lease) = &mut state.active {
        // Consume a matching trace once, even when an application retries.
        let mut values = headers.get_all(TRACE_HEADER).iter();
        if let (Some(value), None) = (values.next(), values.next()) {
            if let Some(index) = lease
                .pending_traces
                .iter()
                .position(|trace| trace.as_bytes() == value.as_bytes())
            {
                lease.pending_traces.swap_remove(index);
                lease.correlated_count += 1;
            }
        }
        let fault = lease.fault;
        state.hit_count = state.hit_count.saturating_add(1);
        Some(fault)
    } else {
        None
    }
}

const MAX_UPSTREAM_BODY: usize = 1024 * 1024;
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct Upstream {
    origin: String,
    client: reqwest::Client,
}

impl Upstream {
    fn new(origin: &str) -> Result<Self, String> {
        let invalid = || {
            "upstream must be http://SERVICE:PORT with a single DNS label and nonzero port"
                .to_owned()
        };
        let (host, port) = origin
            .strip_prefix("http://")
            .and_then(|authority| authority.split_once(':'))
            .ok_or_else(invalid)?;
        if host.is_empty()
            || host.len() > 63
            || host.starts_with('-')
            || host.ends_with('-')
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || !port.parse::<u16>().is_ok_and(|value| value != 0)
        {
            return Err(invalid());
        }
        let url = reqwest::Url::parse(origin).map_err(|_| invalid())?;
        if !url
            .domain()
            .is_some_and(|domain| domain.eq_ignore_ascii_case(host))
        {
            return Err(invalid());
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .map_err(to_string)?;
        Ok(Self {
            origin: origin.to_owned(),
            client,
        })
    }

    async fn forward(&self, uri: Uri) -> Result<axum::response::Response, ()> {
        let path = uri.path_and_query().ok_or(())?.as_str();
        if !path.starts_with('/') {
            return Err(());
        }
        let mut upstream = self
            .client
            .get(format!("{}{path}", self.origin))
            .send()
            .await
            .map_err(|_| ())?;
        if upstream
            .content_length()
            .is_some_and(|length| length > MAX_UPSTREAM_BODY as u64)
        {
            return Err(());
        }
        let mut body = Vec::new();
        while let Some(chunk) = upstream.chunk().await.map_err(|_| ())? {
            if chunk.len() > MAX_UPSTREAM_BODY - body.len() {
                return Err(());
            }
            body.extend_from_slice(&chunk);
        }
        let mut response = axum::response::Response::new(Body::from(body));
        *response.status_mut() = upstream.status();
        if let Some(value) = upstream.headers().get(header::CONTENT_TYPE) {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, value.clone());
        }
        Ok(response)
    }
}

async fn passthrough(
    State((service, upstream)): State<(Service, Upstream)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> axum::response::Response {
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let fault = request_fault(&service, &headers).await;
    if let Some(response) = fault_response(fault).await {
        return response;
    }
    let response = upstream
        .forward(uri)
        .await
        .unwrap_or_else(|()| (StatusCode::BAD_GATEWAY, "upstream request failed").into_response());
    if fault.is_none() && response.status().is_success() {
        service.0.lock().await.record_forward(&headers);
    }
    response
}

#[derive(Clone)]
struct Auth(AsciiMetadataValue);

impl tonic::service::Interceptor for Auth {
    fn call(&mut self, request: Request<()>) -> Result<Request<()>, Status> {
        if request.metadata().get(TOKEN_HEADER).is_some_and(|value| {
            bool::from(value.as_encoded_bytes().ct_eq(self.0.as_encoded_bytes()))
        }) {
            Ok(request)
        } else {
            Err(Status::unauthenticated("invalid agent token"))
        }
    }
}

fn reconcile(journal: PathBuf) -> std::io::Result<Service> {
    remove_if_exists(&journal.with_extension("json.pending"))?;
    remove_if_exists(&journal)?;
    Ok(Service(Arc::new(Mutex::new(Dependency {
        active: None,
        hit_count: 0,
        forwarded_count: 0,
        forwarded_traces: VecDeque::new(),
        journal,
    }))))
}

pub async fn serve() -> Result<(), String> {
    serve_inner(None).await
}

/// Serve the agent with GET requests forwarded to a trusted local service origin.
pub async fn serve_with_upstream(upstream: &str) -> Result<(), String> {
    serve_inner(Some(Upstream::new(upstream)?)).await
}

fn dependency_router(service: Service, upstream: Option<Upstream>) -> Router {
    match upstream {
        Some(upstream) => Router::new()
            .fallback(get(passthrough))
            .with_state((service, upstream)),
        None => Router::new()
            .route("/", get(dependency))
            .with_state(service),
    }
}

async fn serve_inner(upstream: Option<Upstream>) -> Result<(), String> {
    let token = load_token()?;
    let control = TcpListener::bind(CONTROL_ADDR).await.map_err(to_string)?;
    let http = TcpListener::bind(DEPENDENCY_ADDR)
        .await
        .map_err(to_string)?;
    let service = reconcile(
        std::env::current_dir()
            .map_err(to_string)?
            .join(".chaosys-agent.json"),
    )
    .map_err(to_string)?;
    let router = dependency_router(service.clone(), upstream);
    let grpc = ControlServer::with_interceptor(service, Auth(token));
    let server = tonic::transport::Server::builder().add_service(grpc);
    tokio::try_join!(
        async {
            server
                .serve_with_incoming(TcpListenerStream::new(control))
                .await
                .map_err(to_string)
        },
        async { axum::serve(http, router).await.map_err(to_string) }
    )?;
    Ok(())
}
