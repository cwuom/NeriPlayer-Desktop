use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;

use super::json::null;
use super::*;
use crate::sandbox::LocalLauncher;

/// 只数一数出过几次错
#[derive(Default)]
struct Counting(AtomicUsize);

impl RuntimeHost for Counting {
    fn load_boot(&self, _mod_id: &str) -> Result<IsolateBoot, CallError> {
        Err(CallError::stopped())
    }

    fn idle_limit(&self, _mod_id: &str) -> Option<Duration> {
        None
    }

    fn on_contributions(&self, _mod_id: &str, _declared: &str) {}
    fn on_update_notice(&self, _mod_id: &str, _notice: &str) {}
    fn on_log(&self, _mod_id: &str, _level: char, _message: &str) {}

    fn on_fault(&self, _mod_id: &str, _failure: Failure, _message: &str) {
        // 等的人要是已经知道了，这段时间足够他再来一次
        std::thread::sleep(Duration::from_millis(200));
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn handle(
        &self,
        _mod_id: String,
        _operation: String,
        _input: Json,
        _caller: Option<Arc<Caller>>,
    ) -> Pending<Result<Json, CallError>> {
        Box::pin(async { Ok(null()) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_is_counted_before_anyone_who_waits_hears_of_it() {
    const ID: &str = "test.crash";
    let host = Arc::new(Counting::default());
    let weak: Weak<dyn RuntimeHost> = Arc::downgrade(&(host.clone() as Arc<dyn RuntimeHost>));
    let runtime = Runtime::new(Handle::current(), Arc::new(LocalLauncher), weak);
    let sandbox = runtime.connected().await.unwrap();
    let session = Session::new(ID, 7, sandbox);
    session.settle_start(Ok(()));
    let generation = {
        let mut state = runtime.state.lock();
        state.sessions.insert(ID.to_owned(), session);
        state.sandbox.as_ref().unwrap().0
    };
    let waiting = tokio::spawn({
        let (runtime, host) = (runtime.clone(), host.clone());
        async move {
            let input = null();
            let limit = Duration::from_secs(10);
            let answer = runtime.invoke(ID, "menu.go", &input, limit, None).await;
            (answer.unwrap_err().message, host.0.load(Ordering::SeqCst))
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let ending = runtime.clone();
    blocking(move || {
        ending.died(generation, &[7]);
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(waiting.await.unwrap(), ("mod sandbox died".to_owned(), 1));
}
