//! Authenticated, time-bounded gRPC calls to the loopback agent.
use super::rpc::{
    control_client::ControlClient, ActivateRequest, ClearRequest, Empty, StatusResponse,
};
use super::{load_token, parse_token, to_string, TOKEN_HEADER};
use std::{collections::HashSet, time::Duration};
use tonic::{metadata::AsciiMetadataValue, transport::Channel, Request, Response};

pub struct AgentClient {
    pub(super) client: ControlClient<Channel>,
    pub(super) token: AsciiMetadataValue,
}

impl AgentClient {
    pub async fn connect() -> Result<Self, String> {
        Self::connect_with_metadata(load_token()?).await
    }

    pub async fn with_token(token: String) -> Result<Self, String> {
        Self::connect_with_metadata(parse_token(&token)?).await
    }

    async fn connect_with_metadata(token: AsciiMetadataValue) -> Result<Self, String> {
        let endpoint = Channel::from_static("http://127.0.0.1:47111")
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(3));
        let client = ControlClient::new(endpoint.connect().await.map_err(to_string)?);
        Ok(Self { client, token })
    }

    fn request<T>(&self, body: T) -> Request<T> {
        let mut request = Request::new(body);
        request
            .metadata_mut()
            .insert(TOKEN_HEADER, self.token.clone());
        request
    }

    pub async fn capabilities(&mut self) -> Result<Vec<String>, String> {
        self.client
            .capabilities(self.request(Empty {}))
            .await
            .map(|response| response.into_inner().faults)
            .map_err(to_string)
    }

    pub async fn activate(&mut self, fault: &str, duration_ms: u64) -> Result<String, String> {
        self.activate_with_traces(fault, duration_ms, &[]).await
    }

    pub async fn supports_correlation(&mut self) -> Result<bool, String> {
        self.client
            .capabilities(self.request(Empty {}))
            .await
            .map(|response| response.into_inner().supports_correlation)
            .map_err(to_string)
    }

    pub async fn activate_with_traces(
        &mut self,
        fault: &str,
        duration_ms: u64,
        traces: &[String],
    ) -> Result<String, String> {
        self.client
            .activate(self.request(ActivateRequest {
                fault: fault.into(),
                duration_ms,
                expected_traces: traces.to_vec(),
            }))
            .await
            .map(|response| response.into_inner().lease)
            .map_err(to_string)
    }

    pub async fn status(&mut self) -> Result<(String, u64), String> {
        let status = self.read_status().await?;
        Ok((status.lease, status.hit_count))
    }

    pub async fn correlated_status(&mut self) -> Result<(String, u64), String> {
        let status = self.read_status().await?;
        Ok((status.lease, status.correlated_count))
    }

    pub async fn forwarded_count(&mut self) -> Result<u64, String> {
        Ok(self.read_status().await?.forwarded_count)
    }

    pub async fn confirmed_forwards(&mut self, traces: &[String]) -> Result<bool, String> {
        if traces.is_empty() || traces.len() > super::MAX_FORWARDED_TRACES {
            return Ok(false);
        }
        let mut requested = HashSet::with_capacity(traces.len());
        for trace in traces {
            let Ok(trace) = uuid::Uuid::try_parse(trace) else {
                return Ok(false);
            };
            if !requested.insert(trace.to_string()) {
                return Ok(false);
            }
        }
        let status = self.read_status().await?;
        Ok(requested
            .iter()
            .all(|trace| status.forwarded_traces.contains(trace)))
    }

    async fn read_status(&mut self) -> Result<StatusResponse, String> {
        self.client
            .status(self.request(Empty {}))
            .await
            .map(Response::into_inner)
            .map_err(to_string)
    }

    pub async fn clear(&mut self, lease: &str) -> Result<(), String> {
        self.client
            .clear(self.request(ClearRequest {
                lease: lease.into(),
            }))
            .await
            .map(|_| ())
            .map_err(to_string)
    }
}
