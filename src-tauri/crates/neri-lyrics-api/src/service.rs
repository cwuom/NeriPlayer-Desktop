//! 按设置启停服务，并把结果告诉界面

use std::future::Future;
use std::io;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;

use crate::hub::Hub;
use crate::server::Server;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusError {
    /// 端口被其他程序占用
    PortInUse,
    /// 其他原因没能开始监听
    StartFailed,
    /// 读不出或存不下访问令牌
    TokenUnavailable,
}

/// 给界面看的状态，不含令牌
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// 正在监听的端口；没在运行时为空
    pub port: Option<u16>,
    pub error: Option<StatusError>,
}

struct Running {
    port: u16,
    token: String,
    server: Server,
}

#[derive(Default)]
pub struct LyricsApi {
    hub: Arc<Hub>,
    /// 设置要求监听的端口；为空表示关闭
    wanted: Mutex<Option<u16>>,
    /// 一次只有一个启停过程在进行
    running: tokio::sync::Mutex<Option<Running>>,
    status: Mutex<Status>,
}

impl LyricsApi {
    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    pub fn status(&self) -> Status {
        *self.status.lock()
    }

    /// 记下设置要求的状态，随后由 [`Self::reconcile`] 落实
    pub fn want(&self, port: Option<u16>) {
        *self.wanted.lock() = port;
    }

    /// 正在使用的令牌，没在运行时用 `stored` 去取。
    ///
    /// 取令牌会在没有时新建一个，所以与启停、更换排队进行，不会各建各的
    pub async fn token<F>(&self, stored: impl FnOnce() -> F) -> Option<String>
    where
        F: Future<Output = Option<String>>,
    {
        let running = self.running.lock().await;
        match running.as_ref() {
            Some(running) => Some(running.token.clone()),
            None => stored().await,
        }
    }

    /// 按最新要求启停；已经符合就不动，也不去读令牌。
    ///
    /// 要求在轮到这次启停时才取，连续改设置时后到的改动不会被先发出的盖掉
    pub async fn reconcile<F>(&self, token: impl FnOnce() -> F) -> Status
    where
        F: Future<Output = Option<String>>,
    {
        let mut running = self.running.lock().await;
        let wanted = *self.wanted.lock();
        if wanted.is_some() && wanted == running.as_ref().map(|running| running.port) {
            return self.status();
        }
        self.restart(&mut running, wanted, token).await
    }

    /// 换成 `create` 新建的令牌，用旧令牌连着的软件立即断开。没建成时返回 None，旧的照常使用
    pub async fn replace_token<F>(&self, create: impl FnOnce() -> F) -> Option<Status>
    where
        F: Future<Output = Option<String>>,
    {
        let mut running = self.running.lock().await;
        let token = create().await?;
        let wanted = *self.wanted.lock();
        let status = self
            .restart(&mut running, wanted, || async { Some(token) })
            .await;
        Some(status)
    }

    async fn restart<F>(
        &self,
        running: &mut Option<Running>,
        wanted: Option<u16>,
        token: impl FnOnce() -> F,
    ) -> Status
    where
        F: Future<Output = Option<String>>,
    {
        if let Some(previous) = running.take() {
            previous.server.stop().await;
        }
        let status = match wanted {
            None => Status::default(),
            Some(port) => match self.start(port, token().await).await {
                Ok(started) => {
                    *running = Some(started);
                    Status {
                        port: Some(port),
                        error: None,
                    }
                }
                Err(error) => failed(error),
            },
        };
        *self.status.lock() = status;
        status
    }

    async fn start(&self, port: u16, token: Option<String>) -> Result<Running, StatusError> {
        let token = token.ok_or(StatusError::TokenUnavailable)?;
        let server = Server::start(Arc::clone(&self.hub), port, token.clone())
            .await
            .map_err(|error| {
                log::warn!(target: "lyrics-api", "could not listen on port {port}: {error}");
                start_error(&error)
            })?;
        Ok(Running {
            port,
            token,
            server,
        })
    }
}

fn failed(error: StatusError) -> Status {
    Status {
        port: None,
        error: Some(error),
    }
}

/// Windows 把系统保留的端口范围报成没有权限，对用户来说同样是换个端口就好
fn start_error(error: &io::Error) -> StatusError {
    match error.kind() {
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied => StatusError::PortInUse,
        _ => StatusError::StartFailed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 先占一个空闲端口再放开，拿到一个大概率可用的端口号
    fn free_port() -> u16 {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    async fn apply(api: &LyricsApi, port: Option<u16>) -> Status {
        api.want(port);
        api.reconcile(|| async { Some("one".into()) }).await
    }

    async fn used_token(api: &LyricsApi) -> Option<String> {
        api.token(|| async { None }).await
    }

    fn listening(port: u16) -> bool {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    }

    #[tokio::test]
    async fn follows_the_settings() {
        let api = LyricsApi::default();
        let port = free_port();
        let running = Status {
            port: Some(port),
            error: None,
        };
        assert_eq!(apply(&api, Some(port)).await, running);
        assert!(listening(port));
        // 已经在运行时不再读凭据
        let again = api.reconcile(|| async { panic!("token is not needed") });
        assert_eq!(again.await, running);

        assert_eq!(apply(&api, None).await, Status::default());
        assert!(!listening(port));
        assert_eq!(api.status(), Status::default());
        assert_eq!(used_token(&api).await, None);
    }

    #[tokio::test]
    async fn a_new_token_takes_over_the_same_port() {
        let api = LyricsApi::default();
        let two = || async { Some("two".to_owned()) };
        assert_eq!(api.replace_token(two).await, Some(Status::default()));

        let port = free_port();
        apply(&api, Some(port)).await;
        assert_eq!(used_token(&api).await.as_deref(), Some("one"));
        assert_eq!(api.replace_token(|| async { None }).await, None);
        assert_eq!(used_token(&api).await.as_deref(), Some("one"));
        let replaced = api.replace_token(two).await.unwrap();
        assert_eq!(replaced.port, Some(port));
        assert_eq!(used_token(&api).await.as_deref(), Some("two"));
        assert!(listening(port));
    }

    #[tokio::test]
    async fn copying_while_starting_never_creates_a_second_token() {
        let api = LyricsApi::default();
        api.want(Some(free_port()));
        let saved = Mutex::new(None::<String>);
        let load_or_create = |name: &'static str| {
            let saved = &saved;
            move || async move {
                let known = saved.lock().clone();
                // 读和写之间让出，没有排队的话另一边会在这里也读到「没有」
                tokio::task::yield_now().await;
                known.or_else(|| {
                    *saved.lock() = Some(name.to_owned());
                    Some(name.to_owned())
                })
            }
        };
        let (copied, status) = tokio::join!(
            api.token(load_or_create("copied")),
            api.reconcile(load_or_create("started")),
        );
        assert_eq!(status.error, None);
        assert_eq!(copied, used_token(&api).await);
    }

    #[tokio::test]
    async fn reports_a_taken_port_and_recovers() {
        let api = LyricsApi::default();
        let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        let taken = Status {
            port: None,
            error: Some(StatusError::PortInUse),
        };
        assert_eq!(apply(&api, Some(port)).await, taken);
        assert_eq!(api.status(), taken);

        drop(occupied);
        assert_eq!(apply(&api, Some(port)).await.port, Some(port));
    }

    #[tokio::test]
    async fn does_not_start_without_a_token() {
        let api = LyricsApi::default();
        let port = free_port();
        api.want(Some(port));
        let status = api.reconcile(|| async { None }).await;
        assert_eq!(status.error, Some(StatusError::TokenUnavailable));
        assert!(!listening(port));
    }

    #[test]
    fn status_has_a_stable_shape_for_the_interface() {
        let status = failed(StatusError::PortInUse);
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({ "port": null, "error": "port_in_use" })
        );
    }
}
