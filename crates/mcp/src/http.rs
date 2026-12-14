use std::{convert::Infallible, net::Ipv4Addr, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Empty, Limited, combinators::BoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::Bytes,
    header::{AUTHORIZATION, EXPECT, HOST, HeaderValue, ORIGIN, WWW_AUTHENTICATE},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

use super::{Browser, MAX_REQUEST_BYTES};

type Reply = Response<BoxBody<Bytes, Infallible>>;

struct Endpoint {
    host: String,
    token: String,
    service: StreamableHttpService<Browser, LocalSessionManager>,
}

impl Endpoint {
    fn check<B>(&self, request: &mut Request<B>) -> Result<(), StatusCode> {
        let headers = request.headers_mut();
        if headers.contains_key(ORIGIN)
            || headers.get_all(HOST).iter().count() != 1
            || headers[HOST] != self.host
        {
            return Err(StatusCode::FORBIDDEN);
        }
        // Consume the credential before handing any request metadata to the SDK.
        if headers.get_all(AUTHORIZATION).iter().count() != 1
            || !headers.remove(AUTHORIZATION).is_some_and(|header| {
                header
                    .to_str()
                    .ok()
                    .and_then(|v| v.split_once(' '))
                    .is_some_and(|(scheme, token)| {
                        scheme.eq_ignore_ascii_case("Bearer")
                            && bool::from(token.as_bytes().ct_eq(self.token.as_bytes()))
                    })
            })
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if request.uri() != "/mcp" {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(())
    }

    async fn handle(
        &self,
        mut request: Request<hyper::body::Incoming>,
    ) -> Result<Reply, Infallible> {
        if let Err(status) = self.check(&mut request) {
            // A client may write its JSON after the headers. Closing a
            // nonpersistent socket with unread data can erase the 401/403
            // on Windows. Discard bounded input without parsing it or
            // dispatching it. Never invite an Expect client to send data.
            if !request.headers().contains_key(EXPECT) {
                let body = Limited::new(request.into_body(), MAX_REQUEST_BYTES);
                let _ = timeout(Duration::from_secs(2), body.collect()).await;
            }
            let mut response = Response::new(Empty::new().boxed());
            *response.status_mut() = status;
            if status == StatusCode::UNAUTHORIZED {
                response
                    .headers_mut()
                    .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            }
            return Ok(response);
        }
        Ok(self.service.handle(request).await)
    }
}

pub(super) async fn serve(port: u16, browser: Browser) -> Result<(), String> {
    let token = std::env::var("RUSTRIVA_MCP_TOKEN")
        .ok()
        .filter(|value| {
            (32..=4096).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic())
        })
        .ok_or("RUSTRIVA_MCP_TOKEN must contain 32 to 4096 visible ASCII bytes.")?;
    if port == 0 {
        return Err("Supply a nonzero MCP port.".into());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| "Could not bind the loopback MCP endpoint.")?;
    let host = format!("127.0.0.1:{port}");
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts([&host])
        .enforce_origin_validation()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(MAX_REQUEST_BYTES);
    let endpoint = Arc::new(Endpoint {
        host,
        token,
        service: StreamableHttpService::new(
            move || Ok(browser.clone()),
            Default::default(),
            config,
        ),
    });

    // Bound slow or idle connections as well as work submitted to the UI.
    let slots = Arc::new(Semaphore::new(16));
    loop {
        let slot = slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "MCP server closed.")?;
        let (socket, _) = listener.accept().await.map_err(|_| "MCP accept failed.")?;
        let endpoint = endpoint.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(|request| endpoint.handle(request));
            let connection = http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(socket), service);
            let _ = timeout(Duration::from_secs(60), connection).await;
        });
    }
}
