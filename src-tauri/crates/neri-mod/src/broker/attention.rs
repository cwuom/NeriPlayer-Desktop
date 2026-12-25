//! 用户是不是正在用某个模组。
//!
//! 弹窗、复制和打开网页只在用户刚点过这个模组的菜单项或按钮时才允许，放着不管的模组不能自己跳出来。
//! 用户关掉一个弹窗，这一次就算结束，不能换一个接着弹

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::runtime::{CallError, Caller};

/// 做完以后还给一分钟，脚本常常隔一会儿才弹下一个窗口
const KEEP: Duration = Duration::from_secs(60);
const NEEDS_TAP: &str = "this only works right after the user tapped a menu item or a button of this mod, or made a gesture it took over";

struct Use {
    running: u32,
    until: Instant,
    /// 用户已经关掉了，不能再弹
    dismissed: bool,
}

#[derive(Default)]
pub(crate) struct Attention {
    uses: Mutex<HashMap<String, Use>>,
    /// 同时要问几件事时排队
    turn: tokio::sync::Mutex<()>,
    /// 正开着带内容块的弹窗的模组。里面的按钮还会再问，排在 `turn` 后面要等弹窗关掉，那就永远轮不到了
    holding: Mutex<Option<String>>,
    inside: tokio::sync::Mutex<()>,
}

/// 用户点的那一次还没做完
pub(crate) struct Tap {
    attention: Arc<Attention>,
    mod_id: String,
}

impl Drop for Tap {
    fn drop(&mut self) {
        if let Some(found) = self.attention.uses.lock().get_mut(&self.mod_id) {
            found.running -= 1;
            found.until = Instant::now() + KEEP;
        }
    }
}

struct Holding<'a>(&'a Attention);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        *self.0.holding.lock() = None;
    }
}

impl Attention {
    /// 用户点了一下。返回的值丢掉时算做完
    pub(crate) fn tap(self: &Arc<Self>, mod_id: &str) -> Tap {
        let mut uses = self.uses.lock();
        let running = uses.get(mod_id).map_or(0, |found| found.running);
        uses.insert(
            mod_id.to_owned(),
            Use {
                running: running + 1,
                until: Instant::now() + KEEP,
                dismissed: false,
            },
        );
        Tap {
            attention: self.clone(),
            mod_id: mod_id.to_owned(),
        }
    }

    pub(crate) fn require(&self, mod_id: &str) -> Result<(), CallError> {
        let uses = self.uses.lock();
        let allowed = uses.get(mod_id).is_some_and(|found| {
            !found.dismissed && (found.running > 0 || found.until >= Instant::now())
        });
        allowed.then_some(()).ok_or_else(|| NEEDS_TAP.into())
    }

    /// 用户点的那一次还没有运行完，也没有被他关掉
    pub(crate) fn is_running(&self, mod_id: &str) -> bool {
        let uses = self.uses.lock();
        uses.get(mod_id)
            .is_some_and(|found| found.running > 0 && !found.dismissed)
    }

    /// 用户不想继续了，这一次里弹窗和权限询问都不再出现
    pub(crate) fn stop(&self, mod_id: &str, caller: Option<&Caller>) {
        if let Some(found) = self.uses.lock().get_mut(mod_id) {
            found.dismissed = true;
        }
        if let Some(caller) = caller {
            caller.refused.store(true, Ordering::Relaxed);
        }
    }

    /// 轮到以后再看一次用户还在不在用，前一个被关掉的话后面的就不问了。
    /// `question` 得到空表示用户关掉了，这一次就到此为止。
    /// `holds` 是里面有内容块的弹窗，它开着的时候这个模组还能再问，但不能再叠一个同样的
    pub(crate) async fn ask<T>(
        &self,
        mod_id: &str,
        caller: Option<&Caller>,
        holds: bool,
        question: impl Future<Output = Result<Option<T>, CallError>>,
    ) -> Result<Option<T>, CallError> {
        self.require_willing(mod_id, caller)?;
        let nested = self.holding.lock().as_deref() == Some(mod_id);
        if nested && holds {
            return Err("a dialog with blocks is already open, close it with page.back() before opening another one".into());
        }
        let _turn = if nested { &self.inside } else { &self.turn }.lock().await;
        self.require_willing(mod_id, caller)?;
        let _holding = holds.then(|| {
            *self.holding.lock() = Some(mod_id.to_owned());
            Holding(self)
        });
        let answer = question.await;
        if matches!(answer, Ok(None)) {
            self.stop(mod_id, caller);
        }
        answer
    }

    /// 拒绝过一次权限，也不能换成弹窗接着问
    fn require_willing(&self, mod_id: &str, caller: Option<&Caller>) -> Result<(), CallError> {
        self.require(mod_id)?;
        if caller.is_some_and(Caller::has_refused) {
            return Err(
                "the user already said no during this tap, so nothing else can be asked".into(),
            );
        }
        Ok(())
    }
}
