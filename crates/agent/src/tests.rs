use super::rpc::control_client::ControlClient;
use super::*;
use axum::{body::Body, http::Request as HttpRequest};
use tower::ServiceExt;

#[tokio::test]
async fn authenticated_lease_lifecycle_and_startup_recovery() {
    let directory = tempfile::tempdir().unwrap();
    let journal = directory.path().join(".chaosys-agent.json");
    std::fs::write(&journal, "abandoned lease").unwrap();
    std::fs::write(journal.with_extension("json.pending"), "incomplete write").unwrap();
    let service = reconcile(journal.clone()).unwrap();
    assert!(!journal.exists());
    assert!(!journal.with_extension("json.pending").exists());

    let router = dependency_router(service.clone(), None);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let token = parse_token("test-token-123456").unwrap();
    let grpc = ControlServer::with_interceptor(service, Auth(token.clone()));
    let server = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(grpc)
            .serve_with_incoming(TcpListenerStream::new(listener))
            .await
            .unwrap();
    });
    let mut client = AgentClient {
        client: ControlClient::connect(format!("http://{addr}"))
            .await
            .unwrap(),
        token,
    };

    let denied = client.client.status(Empty {}).await.unwrap_err();
    assert_eq!(denied.code(), tonic::Code::Unauthenticated);
    assert_eq!(
        client.capabilities().await.unwrap(),
        faults::CATALOG
            .iter()
            .map(|fault| fault.id)
            .collect::<Vec<_>>()
    );
    assert!(client.activate("other", 100).await.is_err());
    assert!(client.activate("http-429", 0).await.is_err());
    assert!(client.activate("http-429", 10_001).await.is_err());
    assert_eq!(http_status(&router).await, StatusCode::OK);

    let first = client.activate("http-429", 10_000).await.unwrap();
    assert!(journal.exists());
    assert!(client.activate("http-500", 100).await.is_err());
    assert!(client.clear("wrong").await.is_err());
    assert_eq!(http_status(&router).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(client.status().await.unwrap(), (first.clone(), 1));
    client.clear(&first).await.unwrap();
    client.clear(&first).await.unwrap();
    assert_eq!(http_status(&router).await, StatusCode::OK);
    assert!(!journal.exists());

    let second = client.activate("http-503", 300).await.unwrap();
    assert!(client.clear(&first).await.is_err());
    assert_eq!(http_status(&router).await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(client.status().await.unwrap(), (second, 1));
    // Check the journal before sending any more HTTP or gRPC requests.
    tokio::time::timeout(Duration::from_secs(3), async {
        while journal.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(client.status().await.unwrap(), (String::new(), 1));
    assert_eq!(http_status(&router).await, StatusCode::OK);

    let lease = client.activate("http-500", 10_000).await.unwrap();
    assert_eq!(
        http_status(&router).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    client.clear(&lease).await.unwrap();
    assert_eq!(client.forwarded_count().await.unwrap(), 0);
    assert!(!client.confirmed_forwards(&[]).await.unwrap());
    assert!(!client
        .confirmed_forwards(&[uuid::Uuid::new_v4().to_string()])
        .await
        .unwrap());
    assert!(client.supports_correlation().await.unwrap());
    let a = uuid::Uuid::new_v4().to_string();
    let b = uuid::Uuid::new_v4().to_string();
    assert!(client
        .activate_with_traces("http-503", 10_000, &[a.clone(), a.clone()])
        .await
        .is_err());
    let strict = client
        .activate_with_traces("http-503", 10_000, &[a.clone(), b.clone()])
        .await
        .unwrap();
    assert_eq!(http_status(&router).await, StatusCode::SERVICE_UNAVAILABLE);
    for (trace, expected) in [
        (uuid::Uuid::new_v4().to_string(), 0),
        (a.clone(), 1),
        (a, 1),
        (b, 2),
    ] {
        let req = HttpRequest::builder()
            .uri("/")
            .header(TRACE_HEADER, trace)
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let (active, count) = client.correlated_status().await.unwrap();
        assert_eq!(active, strict);
        assert_eq!(count, expected);
    }
    assert_eq!(client.status().await.unwrap().1, 5);
    client.clear(&strict).await.unwrap();
    assert_eq!(
        client.correlated_status().await.unwrap(),
        (String::new(), 0)
    );
    client.activate("delay", 10_000).await.unwrap();
    let start = Instant::now();
    assert_eq!(http_status(&router).await, StatusCode::OK);
    assert!(start.elapsed() >= Duration::from_millis(750));
    assert_eq!(client.status().await.unwrap().1, 1);
    server.abort();
}

#[tokio::test]
async fn expanded_faults_replace_both_simulator_and_proxy_responses() {
    let directory = tempfile::tempdir().unwrap();
    let service = reconcile(directory.path().join("journal")).unwrap();
    let simulator = dependency_router(service.clone(), None);
    // A forwarded request would stall on this listener.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let proxy = dependency_router(service.clone(), Some(Upstream::new(&origin).unwrap()));
    for (fault, expected) in [
        ("http-502", 502),
        ("http-504", 504),
        ("malformed-json", 200),
        ("empty-body", 200),
        ("http-404", 404),
        ("http-408", 408),
        ("http-409", 409),
        ("missing-fields", 200),
    ] {
        let lease = service
            .activate(Request::new(ActivateRequest {
                fault: fault.into(),
                duration_ms: 10_000,
                expected_traces: vec![],
            }))
            .await
            .unwrap()
            .into_inner()
            .lease;
        for router in [&simulator, &proxy] {
            let response = router
                .clone()
                .oneshot(HttpRequest::new(Body::empty()))
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            let (parts, body) = response.into_parts();
            let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
            match fault {
                "malformed-json" => {
                    assert_eq!(parts.headers[header::CONTENT_TYPE], "application/json");
                    assert!(!bytes.is_empty());
                    assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_err());
                }
                "missing-fields" => {
                    assert_eq!(parts.headers[header::CONTENT_TYPE], "application/json");
                    assert_eq!(bytes, "{}");
                }
                "empty-body" => assert!(bytes.is_empty()),
                _ => assert_eq!(bytes, "simulated dependency fault"),
            }
        }
        let status = service
            .status(Request::new(Empty {}))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(status.hit_count, 2);
        assert_eq!(status.forwarded_count, 0);
        service
            .clear(Request::new(ClearRequest { lease }))
            .await
            .unwrap();
        assert_eq!(http_status(&simulator).await, StatusCode::OK);
    }
}

#[tokio::test]
async fn clear_retries_failed_journal_cleanup_without_reapplying_fault() {
    let directory = tempfile::tempdir().unwrap();
    let journal = directory.path().join(".chaosys-agent.json");
    let service = reconcile(journal.clone()).unwrap();
    let response = service
        .activate(Request::new(ActivateRequest {
            fault: "http-503".into(),
            duration_ms: 10_000,
            expected_traces: Vec::new(),
        }))
        .await
        .unwrap();
    let lease = response.into_inner().lease;
    let clear = || {
        Request::new(ClearRequest {
            lease: lease.clone(),
        })
    };

    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    assert!(service.clear(clear()).await.is_err());
    assert_eq!(
        http_status(&dependency_router(service.clone(), None)).await,
        StatusCode::OK
    );

    std::fs::remove_dir(&journal).unwrap();
    std::fs::write(&journal, "restored journal").unwrap();
    service.clear(clear()).await.unwrap();
    assert!(!journal.exists());
}

async fn http_status(router: &Router) -> StatusCode {
    router
        .clone()
        .oneshot(HttpRequest::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn forwards_get_and_counts_only_successful_upstream_responses() {
    async fn fixture(uri: Uri, headers: HeaderMap) -> impl IntoResponse {
        assert!(!headers.contains_key(header::AUTHORIZATION));
        assert!(!headers.contains_key(TRACE_HEADER));
        ([(header::SET_COOKIE, "secret=value")], uri.to_string())
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let fixture = Router::new()
        .route(
            "/redirect",
            get(|| async { axum::response::Redirect::temporary("/") }),
        )
        .route(
            "/oversize",
            get(|| async { vec![0; MAX_UPSTREAM_BODY + 1] }),
        )
        .fallback(get(fixture));
    let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
    let directory = tempfile::tempdir().unwrap();
    let service = reconcile(directory.path().join(".chaosys-agent.json")).unwrap();
    let router = dependency_router(service.clone(), Some(Upstream::new(&origin).unwrap()));
    let trace = uuid::Uuid::new_v4().to_string();
    let request = |path, trace: &str| {
        router.clone().oneshot(
            HttpRequest::builder()
                .uri(path)
                .header(header::AUTHORIZATION, "secret")
                .header(TRACE_HEADER, trace)
                .body(Body::empty())
                .unwrap(),
        )
    };
    let response = request("/subpath?x=1", &trace).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    assert_eq!(
        axum::body::to_bytes(response.into_body(), MAX_UPSTREAM_BODY)
            .await
            .unwrap(),
        "/subpath?x=1",
    );
    let response = request("/redirect", &trace).await.unwrap();
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert!(!response.headers().contains_key(header::LOCATION));
    assert_eq!(
        request("/oversize", &trace).await.unwrap().status(),
        StatusCode::BAD_GATEWAY
    );

    let fault = service
        .activate(Request::new(ActivateRequest {
            fault: "http-503".into(),
            duration_ms: 10_000,
            expected_traces: vec![trace.clone()],
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        request("/", &trace).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let status = service
        .status(Request::new(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(status.forwarded_count, 1);
    assert_eq!(status.correlated_count, 1);
    service
        .clear(Request::new(ClearRequest { lease: fault.lease }))
        .await
        .unwrap();

    service
        .activate(Request::new(ActivateRequest {
            fault: "delay".into(),
            duration_ms: 10_000,
            expected_traces: vec![trace.clone()],
        }))
        .await
        .unwrap();
    let start = Instant::now();
    assert_eq!(request("/", &trace).await.unwrap().status(), StatusCode::OK);
    assert!(start.elapsed() >= Duration::from_millis(750));
    let status = service
        .status(Request::new(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(status.forwarded_count, 1);
    assert_eq!(status.correlated_count, 1);
    service
        .clear(Request::new(ClearRequest {
            lease: status.lease,
        }))
        .await
        .unwrap();
    assert_eq!(request("/", &trace).await.unwrap().status(), StatusCode::OK);
    let status = service
        .status(Request::new(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(status.forwarded_count, 2);
    assert_eq!(status.forwarded_traces, std::slice::from_ref(&trace));
    let failed_trace = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        request("/oversize", &failed_trace).await.unwrap().status(),
        StatusCode::BAD_GATEWAY
    );
    let status = service
        .status(Request::new(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert!(!status.forwarded_traces.contains(&failed_trace));
    let mut newest = String::new();
    for _ in 0..MAX_FORWARDED_TRACES {
        newest = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            request("/", &newest).await.unwrap().status(),
            StatusCode::OK
        );
    }
    let status = service
        .status(Request::new(Empty {}))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(status.forwarded_traces.len(), MAX_FORWARDED_TRACES);
    assert!(!status.forwarded_traces.contains(&trace));
    assert_eq!(status.forwarded_traces.last(), Some(&newest));
    server.abort();
}

#[test]
fn accepts_only_a_local_service_origin_shape() {
    for invalid in [
        "https://service:80",
        "http://service",
        "http://service:0",
        "http://service:+80",
        "http://service:65536",
        "http://service:80/",
        "http://service:80?a=1",
        "http://user@service:80",
        "http://service.example:80",
        "http://127.0.0.1:80",
        "http://0x7f000001:80",
        "http://-service:80",
        "http://service-:80",
        "http://sérvice:80",
    ] {
        assert!(Upstream::new(invalid).is_err(), "{invalid}");
    }
    assert!(Upstream::new("http://lab-fixture-1:8080").is_ok());
}
