use std::{future::Future, pin::Pin, time::Duration};

use anyhow::{Result, ensure};
use gpui::{
    BackgroundExecutor,
    http_client::{AsyncBody, HttpClient, Method, Request, Response, Url, http::HeaderValue},
};

pub(super) struct Client {
    executor: BackgroundExecutor,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(executor: BackgroundExecutor) -> Self {
        Self {
            executor,
            agent: ureq::Agent::config_builder()
                .https_only(true)
                .timeout_global(Some(Duration::from_secs(8)))
                .build()
                .into(),
        }
    }
}

impl HttpClient for Client {
    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> Pin<Box<dyn Future<Output = Result<Response<AsyncBody>>> + Send>> {
        let agent = self.agent.clone();
        Box::pin(self.executor.spawn(async move {
            ensure!(
                request.method() == Method::GET,
                "Artwork requests must use GET"
            );
            let mut response = agent
                .get(request.uri().to_string())
                .header("User-Agent", "DevInstaller")
                .call()?;
            let status = response.status();
            let body = response
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()?;
            Ok(Response::builder().status(status).body(body.into())?)
        }))
    }

    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}
