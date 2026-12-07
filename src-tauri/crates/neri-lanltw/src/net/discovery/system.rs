//! macOS：注册和浏览都交给系统 mDNSResponder

use neri_dnssd::{BrowseEvent, Browser, Registration};
use parking_lot::Mutex;

use super::{Found, SERVICE_TYPE};

pub(super) struct Backend {
    registered: Mutex<Option<Registration>>,
    browsing: Mutex<Option<Browser>>,
}

impl Backend {
    pub(super) fn new() -> Result<Self, String> {
        Ok(Self {
            registered: Mutex::new(None),
            browsing: Mutex::new(None),
        })
    }

    pub(super) fn advertise(
        &self,
        instance: &str,
        port: u16,
        properties: &[(&str, String)],
    ) -> Result<(), String> {
        // 先注销旧的，同名实例不会因为冲突被系统改名
        self.unregister();
        let entries: Vec<(&str, &str)> = properties
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let registration = Registration::new(instance, SERVICE_TYPE, port, &entries)?;
        *self.registered.lock() = Some(registration);
        Ok(())
    }

    pub(super) fn unregister(&self) {
        let registration = self.registered.lock().take();
        drop(registration);
    }

    pub(super) fn browse(
        &self,
        mut on_found: impl FnMut(Found) + Send + 'static,
    ) -> Result<(), String> {
        let mut browsing = self.browsing.lock();
        if browsing.is_some() {
            return Ok(());
        }
        let browser = Browser::start(SERVICE_TYPE, move |event| {
            on_found(match event {
                BrowseEvent::Resolved(service) => Found::Resolved {
                    key: service.instance,
                    port: service.port,
                    txt: service.txt,
                    addresses: service.addresses,
                },
                BrowseEvent::Removed(instance) => Found::Removed(instance),
            });
        })?;
        *browsing = Some(browser);
        Ok(())
    }

    pub(super) fn stop_browse(&self) {
        // 在锁外等浏览线程结束
        let browser = self.browsing.lock().take();
        drop(browser);
    }
}
