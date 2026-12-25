//! 模组联网用的客户端：没有 Cookie、不跟随跳转，也不带应用自己的任何请求头。
//! 代理和 DNS 跟着应用的设置走

use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;

use neri_mod::{refuse_local, HttpClients, Mods};
use neri_platform::api::mod_media::{self, MediaGate};
use neri_platform::api::network::{self, BoxError, RouteScoped};
use reqwest::Client;
use tauri::{AppHandle, Manager};
use url::Url;

use crate::state::AppState;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct Clients {
    app: AppHandle,
    /// 只能访问公网的
    outside: RouteScoped<Client>,
    /// 用户允许访问局域网的
    anywhere: RouteScoped<Client>,
}

fn screen(address: IpAddr) -> Result<(), BoxError> {
    refuse_local(address).map_err(Into::into)
}

impl Clients {
    pub(super) fn new(app: AppHandle) -> Self {
        Self {
            app,
            outside: RouteScoped::new(),
            anywhere: RouteScoped::new(),
        }
    }

    fn build(&self, local_allowed: bool) -> reqwest::Result<Client> {
        let direct = self
            .app
            .state::<AppState>()
            .network_route()
            .prefers_direct();
        let builder = Client::builder()
            .user_agent(concat!("NeriPlayer-Desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .pool_idle_timeout(IDLE_TIMEOUT)
            .http1_title_case_headers()
            .referer(false)
            .redirect(reqwest::redirect::Policy::none());
        if local_allowed {
            network::configure(builder, direct).build()
        } else {
            network::configure_screened(builder, direct, screen).build()
        }
    }

    /// 播放和下载也按每个模组的联网范围来
    pub(super) fn guard_media(self: &Arc<Self>, mods: &Arc<Mods>) {
        mod_media::install(Arc::new(Media {
            clients: self.clone(),
            mods: Arc::downgrade(mods),
        }));
    }
}

impl HttpClients for Clients {
    fn client(&self, local_allowed: bool) -> Result<Client, String> {
        let kept = if local_allowed {
            &self.anywhere
        } else {
            &self.outside
        };
        kept.get_or_try_init(|| self.build(local_allowed))
            .map_err(|error| error.without_url().to_string())
    }
}

struct Media {
    clients: Arc<Clients>,
    mods: Weak<Mods>,
}

impl MediaGate for Media {
    fn client(&self, mod_id: &str, url: &Url, moved: bool) -> Result<Client, String> {
        let mods = self.mods.upgrade().ok_or("mods are not ready")?;
        let local_allowed = mods.admits(mod_id, url, moved);
        self.clients
            .client(local_allowed.map_err(|error| error.message)?)
    }
}
