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

    let router = Router::new()
        .route("/", get(dependency))
        .with_state(service.clone());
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
        ["http-429", "http-500", "http-503", "delay"]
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
    let (status, _) = dependency(State(service.clone()), HeaderMap::new()).await;
    assert_eq!(status, StatusCode::OK);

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
