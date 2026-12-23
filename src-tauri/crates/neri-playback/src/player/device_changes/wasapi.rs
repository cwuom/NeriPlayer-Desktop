//! Windows 的设备变化通知（IMMNotificationClient）：默认输出设备换了、接上、拔下、启用或停用

use windows_core::{implement, PCWSTR};
use windows_notifications::Win32::Foundation::PROPERTYKEY;
use windows_notifications::Win32::Media::Audio::{
    eCapture, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
};
use windows_notifications::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

/// 字段按顺序释放：先放开 COM 对象，最后才轮到 COM 本身
pub struct Subscription {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    _com: Com,
}

pub fn subscribe(notify: impl Fn() + Send + Sync + 'static) -> Result<Subscription, String> {
    let com = Com::initialize();
    let client: IMMNotificationClient = Client {
        notify: Box::new(notify),
    }
    .into();
    // SAFETY: 本线程已初始化 COM；client 由 Subscription 持有到取消登记之后
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| error.to_string())?;
        enumerator
            .RegisterEndpointNotificationCallback(&client)
            .map_err(|error| error.to_string())?;
        Ok(Subscription {
            enumerator,
            client,
            _com: com,
        })
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // 取消失败、或者还有一次回调正在执行时，系统仍会用到它，所以留一份引用不释放：
        // 每个播放引擎只登记一次，占几十个字节
        std::mem::forget(self.client.clone());
        // SAFETY: 与登记时是同一个对象
        let removed = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
        if let Err(error) = removed {
            log::warn!(target: "cpal-output", "could not stop the output device notifications: {error}");
        }
    }
}

/// 模式与 cpal 在音频线程上用的一致；已经以别的模式初始化过也能用，只是不由这里收尾
struct Com(bool);

impl Com {
    fn initialize() -> Self {
        // SAFETY: 没有前置条件，成功与否都记下来，析构时成对调用
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 与成功的 CoInitializeEx 成对，订阅只在创建它的控制线程上释放
            unsafe { CoUninitialize() };
        }
    }
}

/// 回调在系统的线程上，只负责叫醒监视线程，不在这里碰设备
#[implement(IMMNotificationClient)]
struct Client {
    notify: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(
        &self,
        _device: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows_core::Result<()> {
        (self.notify)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _device: &PCWSTR) -> windows_core::Result<()> {
        (self.notify)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device: &PCWSTR) -> windows_core::Result<()> {
        (self.notify)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _device: &PCWSTR,
    ) -> windows_core::Result<()> {
        if flow != eCapture {
            (self.notify)();
        }
        Ok(())
    }

    /// 音量、图标等属性变化很频繁，与用哪个设备无关
    fn OnPropertyValueChanged(
        &self,
        _device: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows_core::Result<()> {
        Ok(())
    }
}
