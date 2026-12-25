//! macOS「正在播放」的封面
//!
//! 标题、状态和遥控命令仍由 souvlaki 处理；它为封面分配的 NSImage 与 MPMediaItemArtwork
//! 从不释放，每换一首歌就漏掉一整张封面，所以封面在这里自己读取和发布

use std::sync::{Mutex, MutexGuard, PoisonError};

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, AnyThread};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSMutableDictionary, NSSize, NSString, NSURL};

use super::LOG_TARGET;

#[link(name = "MediaPlayer", kind = "framework")]
extern "C" {
    static MPMediaItemPropertyArtwork: &'static NSString;
}

/// 正在展示的曲目
struct CurrentTrack {
    number: u64,
    /// 已经摆上去的封面是从哪里读的
    shown_cover: Option<String>,
}

/// 系统的 nowPlayingInfo 只能整份读出、改完再整份写回，
/// 会话线程与封面线程都要拿着这把锁改，否则会互相覆盖
static CURRENT_TRACK: Mutex<CurrentTrack> = Mutex::new(CurrentTrack {
    number: 0,
    shown_cover: None,
});

fn current_track() -> MutexGuard<'static, CurrentTrack> {
    CURRENT_TRACK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 改写播放状态或进度。会话线程没有运行循环，自动释放的对象要在这里回收
pub(super) fn update(write: impl FnOnce()) {
    let _current = current_track();
    autoreleasepool(|_| write());
}

/// 换歌：先写文字信息，封面读好后再补上；读取期间又换了歌就作废。
/// 只换了字、封面还是那一张时原样留着，不重新读取也不会闪一下
pub(super) fn change_track(cover_url: Option<String>, write: impl FnOnce()) {
    let track = {
        let mut current = current_track();
        let same_cover = cover_url.is_some() && current.shown_cover == cover_url;
        let kept = autoreleasepool(|_| {
            let kept = same_cover.then(published_artwork).flatten();
            write();
            // SAFETY: 持锁期间没有别的线程在改 nowPlayingInfo
            kept.map(|artwork| unsafe { publish_artwork(&artwork) })
        });
        if kept.is_some() {
            return;
        }
        current.number += 1;
        current.shown_cover = None;
        current.number
    };
    let Some(cover_url) = cover_url else { return };
    let spawned = std::thread::Builder::new()
        .name("now-playing-cover".into())
        .spawn(move || autoreleasepool(|_| load_artwork(&cover_url, track)));
    if let Err(error) = spawned {
        log::warn!(target: LOG_TARGET, "could not load the cover: {error}");
    }
}

fn load_artwork(cover_url: &str, track: u64) {
    // 连续切歌时排在后面才轮到的不必再去读
    if current_track().number != track {
        return;
    }
    let image = NSURL::URLWithString(&NSString::from_str(cover_url))
        .and_then(|url| NSImage::initWithContentsOfURL(NSImage::alloc(), &url));
    let Some(artwork) = image.and_then(artwork_for) else {
        log::warn!(target: LOG_TARGET, "the cover could not be read");
        return;
    };
    let mut current = current_track();
    if current.number == track {
        // SAFETY: 持锁期间没有别的线程在改 nowPlayingInfo
        unsafe { publish_artwork(&artwork) };
        current.shown_cover = Some(cover_url.to_string());
    }
}

/// 封面对象持有图片，系统放掉它时图片一起释放
fn artwork_for(image: Retained<NSImage>) -> Option<Retained<AnyObject>> {
    let size = image.size();
    let handler =
        RcBlock::new(move |_size: NSSize| -> *mut NSImage { Retained::as_ptr(&image).cast_mut() });
    // SAFETY: 选择器与参数类型和 MPMediaItemArtwork 的声明一致（CGSize 与返回 NSImage 的 block）；
    // 初始化方法会复制 block，返回的图片在 block 存活期间一直有效
    unsafe {
        let artwork: Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
        msg_send![artwork, initWithBoundsSize: size, requestHandler: &*handler]
    }
}

fn published_artwork() -> Option<Retained<AnyObject>> {
    // SAFETY: 两个方法都没有参数，nowPlayingInfo 可空，取出的封面由 Retained 持有
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
        let published: Option<Retained<AnyObject>> = msg_send![&center, nowPlayingInfo];
        msg_send![&*published?, objectForKey: MPMediaItemPropertyArtwork]
    }
}

/// # Safety
/// 调用方要持有 [`CURRENT_TRACK`] 的锁
unsafe fn publish_artwork(artwork: &AnyObject) {
    let center: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
    let published: Option<Retained<AnyObject>> = msg_send![&center, nowPlayingInfo];
    let info = NSMutableDictionary::<NSString, AnyObject>::new();
    if let Some(published) = published {
        let _: () = msg_send![&info, addEntriesFromDictionary: &*published];
    }
    let _: () = msg_send![&info, setObject: artwork, forKey: MPMediaItemPropertyArtwork];
    let _: () = msg_send![&center, setNowPlayingInfo: &*info];
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::rc::Weak;

    #[test]
    fn an_artwork_serves_its_image_and_frees_it_when_released() {
        let (image, artwork) = autoreleasepool(|_| {
            let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(8.0, 8.0));
            let weak = Weak::from_retained(&image);
            (weak, artwork_for(image).expect("artwork"))
        });
        autoreleasepool(|_| {
            // SAFETY: imageWithSize: 接受 CGSize、返回可空的 NSImage
            let served: Option<Retained<NSImage>> =
                unsafe { msg_send![&artwork, imageWithSize: NSSize::new(8.0, 8.0)] };
            assert!(served.is_some());
            assert!(image.load().is_some());
        });
        autoreleasepool(|_| drop(artwork));
        assert!(image.load().is_none(), "the cover image leaked");
    }
}
