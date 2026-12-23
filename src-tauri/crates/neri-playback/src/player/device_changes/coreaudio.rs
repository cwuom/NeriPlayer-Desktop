//! CoreAudio 的设备变化通知：默认输出设备换了，或者有设备接上、拔下

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_core_audio::{
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectRemovePropertyListener,
};

const WATCHED: [AudioObjectPropertyAddress; 2] = [
    global(kAudioHardwarePropertyDefaultOutputDevice),
    global(kAudioHardwarePropertyDevices),
];

const fn global(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

type Notify = Box<dyn Fn() + Send + Sync>;

pub struct Subscription {
    /// 系统回调里拿到的就是这个地址。取消登记时可能还有一次回调正在执行，系统不保证等它结束，
    /// 所以不释放：每个播放引擎只登记一次，占几十个字节
    notify: &'static Notify,
    registered: usize,
}

impl Subscription {
    fn client(&self) -> *mut c_void {
        std::ptr::from_ref(self.notify).cast_mut().cast()
    }
}

pub fn subscribe(notify: impl Fn() + Send + Sync + 'static) -> Result<Subscription, String> {
    let notify: Notify = Box::new(notify);
    let mut subscription = Subscription {
        notify: Box::leak(Box::new(notify)),
        registered: 0,
    };
    for address in &WATCHED {
        // SAFETY: 地址在调用期间有效；`notify` 一直有效
        let status = unsafe {
            AudioObjectAddPropertyListener(
                SYSTEM_OBJECT,
                NonNull::from(address),
                Some(on_change),
                subscription.client(),
            )
        };
        if status != 0 {
            // 前面登记上的随 subscription 一起取消
            return Err(format!("CoreAudio returned {status}"));
        }
        subscription.registered += 1;
    }
    Ok(subscription)
}

const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

impl Drop for Subscription {
    fn drop(&mut self) {
        for address in &WATCHED[..self.registered] {
            // SAFETY: 参数与登记时一致
            unsafe {
                AudioObjectRemovePropertyListener(
                    SYSTEM_OBJECT,
                    NonNull::from(address),
                    Some(on_change),
                    self.client(),
                );
            }
        }
    }
}

/// 在 CoreAudio 自己的线程上调用
unsafe extern "C-unwind" fn on_change(
    _object: AudioObjectID,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: 登记时传入的就是这个类型，而且从不释放
    if let Some(notify) = unsafe { client.cast::<Notify>().as_ref() } {
        notify();
    }
    0
}
