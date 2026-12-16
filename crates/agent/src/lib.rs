//! Local HTTP simulator and lease controller. Only the catalog can select an effect.
mod client;
#[cfg(test)]
mod tests;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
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
    journal: PathBuf,
}

impl Dependency {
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
) -> (StatusCode, &'static str) {
    let fault = {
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
    };
    match fault {
        Some(Effect::Respond(status)) => (
            StatusCode::from_u16(status).expect("catalog HTTP status"),
            "simulated dependency fault",
        ),
        Some(Effect::DelayMs(ms)) => {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            (StatusCode::OK, "healthy")
        }
        None => (StatusCode::OK, "healthy"),
    }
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
        journal,
    }))))
}

pub async fn serve() -> Result<(), String> {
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
    let router = Router::new()
        .route("/", get(dependency))
        .with_state(service.clone());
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
