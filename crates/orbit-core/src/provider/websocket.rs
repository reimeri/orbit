use super::*;
use crate::history::History;
use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderMap;
use std::{collections::HashMap, sync::Mutex};
use tokio::{sync::oneshot, time::timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Error, Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<reqwest::Upgraded>;
const TURN_STATE: &str = "x-codex-turn-state";

#[derive(Default)]
pub(crate) struct TurnRouting {
    account: Option<String>,
    user: Option<String>,
    token: Option<String>,
}

impl TurnRouting {
    fn apply(&mut self, credentials: &crate::auth::Credentials, frame: &mut Value) {
        let user = credentials
            .email
            .as_ref()
            .unwrap_or(&credentials.access_token);
        if self.account != credentials.account_id || self.user.as_ref() != Some(user) {
            self.account.clone_from(&credentials.account_id);
            self.user = Some(user.clone());
            self.token = None;
        }
        if let Some(token) = &self.token {
            frame["client_metadata"][TURN_STATE] = json!(token);
        }
    }

    fn capture(&mut self, event: &Value) {
        if self.token.is_none()
            && event["type"] == "response.metadata"
            && let Some(headers) = event["headers"].as_object()
            && let Some((_, value)) = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(TURN_STATE))
        {
            self.token = value
                .as_str()
                .or_else(|| value[0].as_str())
                .map(str::to_owned);
        }
    }
}

fn interrupted(code: Option<String>) -> anyhow::Error {
    ProviderError {
        kind: FailureKind::Interrupted,
        code,
        message: "ChatGPT connection interrupted without response.completed".into(),
    }
    .into()
}

fn login_rejected(code: Option<String>) -> anyhow::Error {
    ProviderError {
        kind: FailureKind::Other,
        code,
        message: format!(
            "ChatGPT rejected your login ({}). Stop running turns, then sign out and sign in again in Settings.",
            StatusCode::UNAUTHORIZED
        ),
    }.into()
}

struct Checkpoint {
    socket: Socket,
    properties: Value,
    input_and_output: History<Value>,
    response_id: String,
    account: Option<String>,
    access_token: String,
}

type Checkout = oneshot::Sender<Checkpoint>;

async fn wait_for_checkout<T>(
    socket: &mut Socket,
    checkout: &mut oneshot::Receiver<T>,
) -> Option<T> {
    let expiry = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(expiry);
    loop {
        tokio::select! {
            biased;
            _ = &mut expiry => return None,
            event = socket.next() => {
                if !matches!(event, Some(Ok(Message::Ping(_) | Message::Pong(_)))) { return None; }
            }
            request = &mut *checkout => return request.ok(),
        }
    }
}

struct Prewarm {
    id: String,
    hint: String,
    claim: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Option<(Socket, crate::auth::Credentials)>>,
}

#[derive(Default)]
pub(super) struct Sockets {
    parked: Arc<Mutex<HashMap<String, oneshot::Sender<Checkout>>>>,
    prewarm: Mutex<Option<Prewarm>>,
}
impl Sockets {
    async fn take_prewarm(
        &self,
        id: &str,
        hint: &str,
        credentials: &crate::auth::Credentials,
    ) -> Option<Socket> {
        let warm = self
            .prewarm
            .lock()
            .expect("prewarm")
            .take_if(|warm| warm.id == id)?;
        if warm.hint != hint {
            warm.task.abort();
            return None;
        }
        warm.claim.send(()).ok()?;
        let (socket, login) = warm.task.await.ok()??;
        (login.account_id == credentials.account_id
            && login.access_token == credentials.access_token)
            .then_some(socket)
    }

    async fn take(&self, id: &str) -> Option<Checkpoint> {
        let checkout = self.parked.lock().expect("socket pool").remove(id)?;
        let (tx, rx) = oneshot::channel();
        checkout.send(tx).ok()?;
        rx.await.ok()
    }
    fn park(&self, session_id: &str, mut checkpoint: Checkpoint) {
        let id = session_id.to_owned();
        let (tx, mut checkout) = oneshot::channel::<Checkout>();
        self.parked
            .lock()
            .expect("socket pool")
            .insert(id.clone(), tx);
        let pool = Arc::downgrade(&self.parked);
        tokio::spawn(async move {
            if let Some(tx) = wait_for_checkout(&mut checkpoint.socket, &mut checkout).await {
                let _ = tx.send(checkpoint);
                return;
            }
            checkout.close();
            if let Some(pool) = pool.upgrade() {
                let mut pool = pool.lock().expect("socket pool");
                if pool.get(&id).is_some_and(|tx| tx.is_closed()) {
                    pool.remove(&id);
                }
            }
        });
    }
}

#[derive(Default)]
struct Attempts {
    transient: u8,
    refreshed: bool,
}
impl Attempts {
    async fn rejected(
        &mut self,
        status: StatusCode,
        code: Option<&str>,
        retry_after: Option<u64>,
        provider: &Provider,
        credentials: &mut crate::auth::Credentials,
        emit: &(dyn Fn(Delta) + Send + Sync),
    ) -> Result<bool> {
        if status == StatusCode::UNAUTHORIZED && !self.refreshed {
            *credentials = provider.auth.token(Some(&credentials.access_token)).await?;
            self.refreshed = true;
            return Ok(true);
        }
        if retryable_status(status, code) && self.transient < MAX_TRANSIENT_RETRIES {
            let delay_secs = retry_after.unwrap_or(1 << self.transient).min(30);
            self.transient += 1;
            emit(Delta::Retrying(RetryStatus::ServiceBusy {
                status,
                delay_secs,
            }));
            provider.retry_delay(Duration::from_secs(delay_secs)).await;
            return Ok(true);
        }
        Ok(false)
    }
}
fn routing_hint(model: &str, tier: Option<&str>) -> String {
    match tier {
        Some(tier) => format!("model={model};tier={tier}"),
        None => format!("model={model}"),
    }
}

impl Provider {
    pub(crate) fn discard_continuation(&self, session_id: &str) {
        if let Some(warm) = self
            .sockets
            .prewarm
            .lock()
            .expect("prewarm")
            .take_if(|w| w.id == session_id)
        {
            warm.task.abort();
        }
        self.sockets
            .parked
            .lock()
            .expect("socket pool")
            .remove(session_id);
    }

    pub(crate) fn prewarm(&self, session: Option<&Session>, runtime: &tokio::runtime::Handle) {
        let mut slot = self.sockets.prewarm.lock().expect("prewarm");
        if let Some(previous) = slot.take() {
            previous.task.abort();
        }
        let Some(session) = session else { return };
        if self
            .sockets
            .parked
            .lock()
            .expect("socket pool")
            .contains_key(&session.id)
        {
            return;
        }
        let Some(credentials) = self.auth.unexpired_credentials() else {
            return;
        };
        let hint = routing_hint(&session.model, session.fast.then_some("priority"));
        let Ok((upgrade, accept)) = self.upgrade(&session.id, &hint, &credentials) else {
            return;
        };
        let (claim, mut checkout) = oneshot::channel();
        let task = runtime.spawn(async move {
            let response = upgrade.timeout(Duration::from_secs(5)).send().await.ok()?;
            let mut socket = Self::handshake(response, &accept).await.ok()?;
            wait_for_checkout(&mut socket, &mut checkout).await?;
            Some((socket, credentials))
        });
        *slot = Some(Prewarm {
            id: session.id.clone(),
            hint,
            claim,
            task,
        });
    }

    fn upgrade(
        &self,
        session_id: &str,
        hint: &str,
        credentials: &crate::auth::Credentials,
    ) -> Result<(reqwest::RequestBuilder, String)> {
        use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
        let mut url = reqwest::Url::parse(&self.endpoint)?;
        let scheme = match url.scheme() {
            "wss" => "https",
            "ws" => "http",
            _ => bail!("Invalid WebSocket endpoint"),
        };
        url.set_scheme(scheme).expect("WebSocket upgrade scheme");
        let (parts, _) = self.endpoint.as_str().into_client_request()?.into_parts();
        let accept = derive_accept_key(parts.headers["sec-websocket-key"].as_bytes());
        let mut upgrade = self
            .upgrade_client
            .get(url)
            .headers(parts.headers)
            .bearer_auth(&credentials.access_token)
            .header("originator", "orbit")
            .header("openai-beta", "responses_websockets=2026-02-06")
            .header("session-id", session_id)
            .header("x-codex-routing-hint", hint)
            .timeout(Duration::from_secs(90));
        if let Some(account) = &credentials.account_id {
            upgrade = upgrade.header("chatgpt-account-id", account);
        }
        Ok((upgrade, accept))
    }

    async fn connect(
        &self,
        session_id: &str,
        hint: &str,
        credentials: &mut crate::auth::Credentials,
        attempts: &mut Attempts,
        emit: &(dyn Fn(Delta) + Send + Sync),
    ) -> Result<Socket> {
        loop {
            let (upgrade, accept) = self.upgrade(session_id, hint, credentials)?;
            let response = match upgrade.send().await {
                Ok(r) => r,
                Err(e)
                    if (e.is_connect() || e.is_timeout())
                        && attempts.transient < MAX_TRANSIENT_RETRIES =>
                {
                    let delay = Duration::from_secs(1 << attempts.transient);
                    attempts.transient += 1;
                    emit(Delta::Retrying(RetryStatus::Reconnecting {
                        retry: attempts.transient,
                    }));
                    self.retry_delay(delay).await;
                    continue;
                }
                Err(e) => {
                    return Err(e).context(
                        "Could not open ChatGPT WebSocket. Check your connection or proxy",
                    );
                }
            };
            let status = response.status();
            if status != StatusCode::SWITCHING_PROTOCOLS {
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok());
                let bytes = response.bytes().await;
                let body = bytes
                    .as_ref()
                    .ok()
                    .and_then(|b| serde_json::from_slice(b).ok());
                if attempts
                    .rejected(
                        status,
                        body.as_ref().and_then(diagnostic_code),
                        retry_after,
                        self,
                        credentials,
                        emit,
                    )
                    .await?
                {
                    continue;
                }
                let (code, error) = match body {
                    Some(v) => error_details(&v),
                    None => (None, crate::output::preserve_bytes(&bytes?, 500)),
                };
                if status == StatusCode::UNAUTHORIZED {
                    return Err(login_rejected(code));
                }
                return Err(ProviderError {
                    kind: FailureKind::Other,
                    code,
                    message: format!("ChatGPT WebSocket upgrade failed ({status}): {error}. Check your connection or proxy."),
                }.into());
            }
            return Self::handshake(response, &accept).await;
        }
    }

    async fn handshake(response: reqwest::Response, accept: &str) -> Result<Socket> {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let h = response.headers();
        if response.status() != StatusCode::SWITCHING_PROTOCOLS
            || !header_token(h, "connection", "upgrade")
            || !header_token(h, "upgrade", "websocket")
            || !h.get("sec-websocket-accept").is_some_and(|v| v == accept)
            || h.contains_key("sec-websocket-protocol")
            || h.contains_key("sec-websocket-extensions")
        {
            bail!("Invalid ChatGPT WebSocket handshake. Check your network or proxy.");
        }
        let config = WebSocketConfig::default().max_message_size(Some(16 * 1024 * 1024));
        Ok(
            WebSocketStream::from_raw_socket(response.upgrade().await?, Role::Client, Some(config))
                .await,
        )
    }

    pub(super) async fn websocket_request(
        &self,
        session_id: &str,
        properties: Value,
        turn: Option<(&History<Value>, &mut TurnRouting)>,
        deadline: Option<chrono::DateTime<chrono::Utc>>,
        emit: &(dyn Fn(Delta) + Send + Sync),
    ) -> Result<Response> {
        let check_deadline = || -> Result<()> {
            anyhow::ensure!(
                deadline.is_none_or(|end| chrono::Utc::now() < end),
                crate::agent::persistent::EXPIRED
            );
            Ok(())
        };
        check_deadline()?;
        let (history, mut routing) = turn.unzip();
        let mut credentials = self.auth.token(None).await?;
        let mut cached = if history.is_some() {
            self.sockets.take(session_id).await
        } else {
            None
        }
        .filter(|c| {
            c.account == credentials.account_id
                && c.access_token == credentials.access_token
                && properties == c.properties
        });
        let model = properties["model"].as_str().expect("request model");
        let audio = crate::models::model(model).is_some_and(|m| m.audio_input);
        let hint = routing_hint(model, properties["service_tier"].as_str());
        let mut warm = if history.is_some() && cached.is_none() {
            self.sockets
                .take_prewarm(session_id, &hint, &credentials)
                .await
        } else {
            None
        };
        let mut attempts = Attempts::default();
        'attempt: loop {
            let mut frame = properties.clone();
            frame["type"] = json!("response.create");
            let checkpoint = cached.take();
            if let Some(history) = history {
                let mut start = 0;
                if let Some(c) = &checkpoint
                    && history.starts_with(&c.input_and_output)
                {
                    frame["previous_response_id"] = json!(c.response_id);
                    start = c.input_and_output.len();
                    frame["input"] = json!([]);
                }
                frame["input"]
                    .as_array_mut()
                    .expect("request input")
                    .extend(history.range(start).map(crate::project_guidance::wire_item));
            }
            let chained = frame.get("previous_response_id").is_some();
            let reused = checkpoint.is_some() || warm.is_some();
            let mut socket = if let Some(c) = checkpoint {
                c.socket
            } else if let Some(socket) = warm.take() {
                socket
            } else {
                self.connect(session_id, &hint, &mut credentials, &mut attempts, emit)
                    .await?
            };
            if let Some(routing) = routing.as_deref_mut() {
                routing.apply(&credentials, &mut frame);
            }
            let frame = tokio::task::spawn_blocking(move || {
                crate::media::project(&mut frame, audio)?;
                Ok::<_, anyhow::Error>(serde_json::to_string(&frame)?)
            })
            .await??;
            check_deadline()?;
            let sent_at = Instant::now();
            let sent = timeout(Duration::from_secs(90), send_create(&mut socket, frame))
                .await
                .map_err(|_| interrupted(None))
                .and_then(|r| r.map_err(transport_error));
            if reused
                && sent
                    .as_ref()
                    .is_err_and(|e| FailureKind::Interrupted.matches(e))
            {
                continue;
            }
            sent?;
            let mut stream = ResponseStream {
                previous_calls: history
                    .into_iter()
                    .flat_map(|h| h.iter())
                    .filter(|item| is_tool_call(item))
                    .filter_map(|item| item["call_id"].as_str())
                    .collect(),
                ..ResponseStream::new(sent_at)
            };
            loop {
                let before_output = stream.before_output();
                let msg = match timeout(Duration::from_secs(120), socket.next()).await {
                    Ok(Some(Ok(msg))) if !msg.is_close() => msg,
                    Ok(Some(Err(error))) => {
                        let error = transport_error(error);
                        if reused && before_output && FailureKind::Interrupted.matches(&error) {
                            continue 'attempt;
                        }
                        return Err(error);
                    }
                    _ if reused && before_output => continue 'attempt,
                    _ => return Err(interrupted(None)),
                };
                let event: Value = match msg {
                    Message::Text(text) => {
                        serde_json::from_str(&text).context("Invalid JSON in WebSocket event")?
                    }
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => bail!("Unexpected non-text ChatGPT WebSocket message"),
                };
                if let Some(routing) = routing.as_deref_mut() {
                    routing.capture(&event);
                }
                if chained
                    && before_output
                    && event["type"] == "error"
                    && event["error"]["code"] == "previous_response_not_found"
                {
                    continue 'attempt;
                }
                if event["type"] == "error" {
                    if event["error"]["code"] == "websocket_connection_limit_reached" {
                        if reused && before_output {
                            continue 'attempt;
                        }
                        return Err(interrupted(Some(
                            "websocket_connection_limit_reached".into(),
                        )));
                    }
                    if before_output
                        && context_limit_code(&event).is_none()
                        && let Some(status) = event_status(&event)
                    {
                        let retry_after = [&event["error"]["headers"], &event["headers"]]
                            .into_iter()
                            .filter_map(Value::as_object)
                            .flat_map(|h| h.iter())
                            .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                            .and_then(|(_, v)| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
                        if attempts
                            .rejected(
                                status,
                                diagnostic_code(&event),
                                retry_after,
                                self,
                                &mut credentials,
                                emit,
                            )
                            .await?
                        {
                            continue 'attempt;
                        }
                        if status == StatusCode::UNAUTHORIZED {
                            return Err(login_rejected(diagnostic_code(&event).map(str::to_owned)));
                        }
                    }
                }
                let id = event["response"]["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                match stream.event(event, emit, Instant::now()) {
                    Ok(Some(response)) => {
                        if let (Some(input), Some(response_id)) = (history, id) {
                            let mut input_and_output = input.clone();
                            input_and_output.extend(response.output.iter().cloned());
                            self.sockets.park(
                                session_id,
                                Checkpoint {
                                    socket,
                                    properties,
                                    input_and_output,
                                    response_id,
                                    account: credentials.account_id,
                                    access_token: credentials.access_token,
                                },
                            );
                        }
                        return Ok(response);
                    }
                    Ok(None) => {}
                    Err(error)
                        if FailureKind::Transient.matches(&error)
                            && attempts.transient < MAX_TRANSIENT_RETRIES =>
                    {
                        let delay_secs = 1 << attempts.transient;
                        attempts.transient += 1;
                        emit(Delta::Retrying(RetryStatus::ServiceError { delay_secs }));
                        self.retry_delay(Duration::from_secs(delay_secs)).await;
                        continue 'attempt;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

async fn send_create(socket: &mut Socket, frame: String) -> Result<(), Error> {
    use tokio_tungstenite::tungstenite::{
        Bytes,
        protocol::frame::{
            Frame,
            coding::{Data, OpCode},
        },
    };
    const CHUNK: usize = 1024 * 1024;
    if frame.len() <= CHUNK {
        return socket.send(Message::text(frame)).await;
    }
    let mut data = Bytes::from(frame);
    let mut kind = Data::Text;
    while !data.is_empty() {
        let chunk = data.split_to(data.len().min(CHUNK));
        socket
            .send(Message::Frame(Frame::message(
                chunk,
                OpCode::Data(kind),
                data.is_empty(),
            )))
            .await?;
        kind = Data::Continue;
    }
    Ok(())
}

fn header_token(headers: &HeaderMap, name: &str, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .any(|s| s.trim().eq_ignore_ascii_case(token))
}

fn transport_error(error: Error) -> anyhow::Error {
    match error {
        Error::Io(_)
        | Error::ConnectionClosed
        | Error::AlreadyClosed
        | Error::Protocol(
            tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ) => interrupted(None),
        other => other.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{authenticated_store, gated_server, header};

    #[tokio::test]
    async fn prewarm_follows_selection_and_carries_only_the_first_real_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let provider = Provider::fixture(
            authenticated_store(dir.path().join("state")),
            format!("ws://{}", listener.local_addr()?),
        );
        let runtime = tokio::runtime::Handle::current();
        let old = Session::new(dir.path().into(), &crate::store::Settings::default());
        provider.prewarm(Some(&old), &runtime);
        let (stream, _) = listener.accept().await?;
        let mut old_socket = tokio_tungstenite::accept_async(stream).await?;
        let mut session = Session::new(dir.path().into(), &crate::store::Settings::default());
        provider.prewarm(Some(&session), &runtime);
        assert!(matches!(
            old_socket.next().await,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
        let (stream, _) = listener.accept().await?;
        drop(listener);
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let prompt = json!({"role":"user","content":"new input after opening"});
        session.input.push(prompt.clone());
        let server = async {
            let frame = socket.next().await.unwrap().unwrap().into_text().unwrap();
            let body: Value = serde_json::from_str(&frame).unwrap();
            assert_eq!(body["type"], "response.create");
            assert!(body.get("generate").is_none());
            assert!(body.get("previous_response_id").is_none());
            assert_eq!(body["input"].as_array().unwrap().last(), Some(&prompt));
            socket
                .send(Message::text(crate::test_support::completed(json!([]))))
                .await
                .unwrap();
        };
        let mut routing = TurnRouting::default();
        let cancel = CancellationToken::new();
        let request = provider.respond(&session, "fixture", &mut routing, &cancel, &|_| {});
        let (result, ()) = tokio::join!(request, server);
        result?;
        Ok(())
    }

    #[tokio::test]
    async fn image_chain_projects_only_new_items_and_recovers_a_rejected_id_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = authenticated_store(dir.path().join("state"));
        let (url, mut requests, server) = gated_server().await;
        let provider = Provider::fixture(store, url);
        let media = crate::media::MediaStore::new(dir.path().join("media"))
            .image(&crate::media::tests::png())
            .unwrap();
        let mut session = Session::new(dir.path().into(), &crate::store::Settings::default());
        let model = crate::models::ASTRA.id;
        session.select_model(model, &crate::store::Settings::default());
        session.fast = false;
        session
            .input
            .push(json!({"role":"user", "content":[{"type":"orbit_media", "media":media}]}));
        let image_path = media.prepared.unwrap();
        let parked = image_path.with_extension("parked");
        let call =
            json!({"type":"custom_tool_call","call_id":"inspect","name":"exec","input":"text(1)"});
        let result = json!({"type":"custom_tool_call_output","call_id":"inspect","output":"1"});
        let question = json!({"role":"user","content":"What colour was it?"});

        let fixture = async {
            let completion = |id, output: Value| {
                (
                    200,
                    json!({"type":"response.completed","response":{
                        "id":id,"status":"completed","output":output
                    }})
                    .to_string(),
                )
            };
            let (first, reply) = requests.recv().await.unwrap();
            let body = |r: &str| {
                let body =
                    serde_json::from_str::<Value>(r.split_once("\r\n\r\n").unwrap().1).unwrap();
                assert_eq!(body["model"], model);
                assert!(body.get("service_tier").is_none());
                assert_eq!(
                    header(r, "x-codex-routing-hint").unwrap(),
                    format!("model={model}")
                );
                body
            };
            let full = body(&first);
            assert!(full.get("previous_response_id").is_none());
            assert!(
                full["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["content"][0]["type"] == "input_image")
            );
            reply.send(completion("R1", json!([call]))).unwrap();

            let (second, reply) = requests.recv().await.unwrap();
            assert_eq!(
                header(&first, "sec-websocket-key"),
                header(&second, "sec-websocket-key")
            );
            assert_eq!(body(&second)["previous_response_id"], "R1");
            assert_eq!(body(&second)["input"], json!([result]));
            reply.send(completion("R2", json!([]))).unwrap();

            let (third, reply) = requests.recv().await.unwrap();
            assert_eq!(body(&third)["previous_response_id"], "R2");
            assert_eq!(body(&third)["input"], json!([question]));
            reply.send((200,json!({"type":"error","status":400,"error":{"code":"previous_response_not_found"}}).to_string())).unwrap();
            let (reset, reply) = requests.recv().await.unwrap();
            assert!(body(&reset).get("previous_response_id").is_none());
            let mut expected = full["input"].as_array().unwrap().clone();
            expected.extend([call.clone(), result.clone(), question.clone()]);
            assert_eq!(body(&reset)["input"], Value::Array(expected));
            reply.send(completion("R3", json!([]))).unwrap();
            for (prior, next) in [("R3", "R4"), ("R4", "R5")] {
                let (parked, reply) = requests.recv().await.unwrap();
                assert_eq!(body(&parked)["previous_response_id"], prior);
                if prior == "R3" {
                    reply.send((200,json!({"type":"error","error":{"code":"websocket_connection_limit_reached"}}).to_string())).unwrap();
                } else {
                    drop(reply);
                }
                let (fresh, reply) = requests.recv().await.unwrap();
                assert_ne!(
                    header(&parked, "sec-websocket-key"),
                    header(&fresh, "sec-websocket-key")
                );
                assert_eq!(body(&fresh), body(&reset));
                reply.send(completion(next, json!([]))).unwrap();
            }
        };
        let client = async {
            let cancel = CancellationToken::new();
            let mut routing = TurnRouting::default();
            let response = provider
                .respond(&session, "fixture", &mut routing, &cancel, &|_| {})
                .await
                .unwrap();
            session.input.extend(response.output);
            session.input.push(result.clone());
            std::fs::rename(&image_path, &parked).unwrap();
            provider
                .respond(&session, "fixture", &mut routing, &cancel, &|_| {})
                .await
                .unwrap();
            std::fs::rename(&parked, &image_path).unwrap();
            session.input.push(question.clone());
            let mut routing = TurnRouting::default();
            for _ in 0..3 {
                provider
                    .respond(&session, "fixture", &mut routing, &cancel, &|_| {})
                    .await
                    .unwrap();
            }
        };
        {
            tokio::join!(client, fixture);
        };
        server.abort();
    }
}
