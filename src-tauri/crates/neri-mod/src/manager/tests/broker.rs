use serde_json::json;

use super::World;
use crate::runtime::CallError;

const HEADER: &str = "@id test.broker\n@name Test";

fn header(permissions: &[&str]) -> String {
    let lines = permissions.iter().map(|id| format!("\n@permission {id}"));
    format!("{HEADER}\n@permission ui.menu{}", lines.collect::<String>())
}

/// 菜单项 `go` 做 `code`，返回它的结果，出错时返回 `代码 说明`
fn action(code: &str) -> String {
    format!("neri.menu({{ id: 'go', title: 'Go', async onClick(context) {{ {code} }} }})")
}

/// 把结果写进日志，菜单项自己没有返回值
fn logged(code: &str) -> String {
    let code = format!(
        "try {{ console.log('=' + JSON.stringify(await (async () => {{ {code} }})())) }} \
         catch (error) {{ console.log('!' + (error.code ?? '') + ' ' + error.message) }}"
    );
    action(&code)
}

impl World {
    async fn run(&self, permissions: &[&str], code: &str) -> String {
        let id = self.install(&header(permissions), &logged(code)).await;
        self.tap(&id, "go").await.unwrap();
        self.last(&id)
    }

    fn last(&self, id: &str) -> String {
        let logs = self.mods.logs(id).into_iter().rev();
        let mut said = logs.map(|line| line.message);
        said.find(|line| line.starts_with(['=', '!']))
            .unwrap_or_default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_reach_the_app_and_answers_come_back() {
    let world = World::new();
    world
        .app
        .reply("player.current", Ok(json!({ "playing": true })));
    let said = world
        .run(
            &["player.read"],
            "return (await neri.player.current()).playing",
        )
        .await;
    assert_eq!(said, "=true");
    assert_eq!(world.app.asked("player.current").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_permissions_are_asked_for_once_someone_waits() {
    let world = World::new();
    let id = world
        .install(
            &header(&["ui.toast"]),
            &logged("return await neri.ui.toast('hi')"),
        )
        .await;
    let toast = crate::manifest::Permission::Toast;
    world.mods.set_granted(&id, toast, false);

    world.app.reply("app.consent", Ok(json!("deny")));
    world.tap(&id, "go").await.unwrap();
    assert!(
        world.last(&id).starts_with("!denied"),
        "{}",
        world.last(&id)
    );
    assert!(world.app.asked("ui.toast").is_empty());

    world.app.reply("app.consent", Ok(json!("allow")));
    world.tap(&id, "go").await.unwrap();
    assert_eq!(world.app.asked("ui.toast").len(), 1);
    assert!(world.mods.find(&id).unwrap().is_granted(toast));

    // 第三次起可以选不再提示，选了以后就不问了
    world.mods.set_granted(&id, toast, false);
    for _ in 0..2 {
        world.app.reply("app.consent", Ok(json!("deny")));
        world.tap(&id, "go").await.unwrap();
    }
    assert_eq!(world.app.asked("app.consent")[3]["canMute"], json!(false));
    world.app.reply("app.consent", Ok(json!("never")));
    world.tap(&id, "go").await.unwrap();
    let asked = world.app.asked("app.consent").len();
    assert_eq!(
        world.app.asked("app.consent")[asked - 1]["canMute"],
        json!(true)
    );
    world.tap(&id, "go").await.unwrap();
    assert_eq!(world.app.asked("app.consent").len(), asked);
    world.mods.ask_again(&id, "ui.toast");
    world.tap(&id, "go").await.unwrap();
    assert_eq!(world.app.asked("app.consent").len(), asked + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn undeclared_permissions_are_never_asked_for() {
    let world = World::new();
    let said = world.run(&[], "return await neri.ui.toast('hi')").await;
    assert!(said.starts_with("!denied"), "{said}");
    assert!(world.app.asked("app.consent").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn windows_only_open_right_after_a_tap() {
    let world = World::new();
    let body = "neri.on('player.track', async () => { try { await neri.ui.dialog({ title: 'Hi' }) } catch (error) { console.log('!' + error.message) } })";
    let id = world
        .install(&header(&["ui.dialog", "player.read"]), body)
        .await;
    let track = super::raw(&json!({}));
    world.mods.emit("player.track", track);
    for _ in 0..50 {
        if !world.last(&id).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!world.last(&id).is_empty());
    assert!(world.app.asked("ui.dialog").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dialog_the_user_closed_ends_the_series() {
    let world = World::new();
    let code =
        "await neri.ui.dialog({ title: 'One' }); return await neri.ui.dialog({ title: 'Two' })";
    let said = world.run(&["ui.dialog"], code).await;
    assert!(said.starts_with('!'), "{said}");
    assert_eq!(world.app.asked("ui.dialog").len(), 1);

    let world = World::new();
    world.app.reply("ui.dialog", Ok(json!(true)));
    world.app.reply("ui.dialog", Ok(json!("two")));
    let said = world.run(&["ui.dialog"], code).await;
    assert_eq!(said, "=\"two\"");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_ends_with_the_action() {
    let world = World::new();
    world.app.silent.lock().insert("ui.progress".to_owned());
    let code = "const progress = neri.ui.progress({ title: 'Work' }); progress.update(0.5, 'half'); await new Promise((done) => setTimeout(done, 100)); return progress.update(0.6)";
    let said = world.run(&["ui.dialog"], code).await;
    assert_eq!(said, "=true");
    assert_eq!(world.app.asked("ui.progress").len(), 1);
    let updates = world.app.asked("ui.progress.update");
    assert_eq!(updates[0]["message"], json!("half"));
    // 动作做完，窗口就不在了
    for _ in 0..100 {
        if world.mods.progress.0.lock().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the progress dialog stayed open");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_progress_tells_the_script() {
    let world = World::new();
    let code = "let told = false; const progress = neri.ui.progress({ title: 'Work', onCancel: () => { told = true } }); await new Promise((done) => setTimeout(done, 300)); return [told, progress.update(1)]";
    let said = world.run(&["ui.dialog"], code).await;
    assert_eq!(said, "=[true,false]");
}

#[tokio::test(flavor = "multi_thread")]
async fn storage_and_files_stay_inside_the_mod() {
    let world = World::new();
    let code = "await neri.storage.set('b', 1); await neri.storage.set('a', [2]); await neri.storage.remove('b'); return [await neri.storage.keys(), await neri.storage.get('a'), await neri.storage.get('b')]";
    let said = world.run(&["storage"], code).await;
    assert_eq!(said, r#"=[["a"],[2],null]"#);
    let said = world
        .run(
            &["storage"],
            "await neri.storage.set('big', 'x'.repeat(1100000))",
        )
        .await;
    assert!(said.contains("storage is full"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_network_stays_inside_the_declared_hosts() {
    let world = World::new();
    let code = "return (await neri.http.fetch('https://other.example/')).status";
    let said = world.run(&["network api.example.com"], code).await;
    assert!(said.contains("other.example"), "{said}");
    let said = world
        .run(
            &["network *"],
            "return (await neri.http.fetch('http://192.168.1.1/')).status",
        )
        .await;
    assert!(said.starts_with('!'), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_no_from_the_app_reads_as_declined() {
    let world = World::new();
    let no = CallError::declined();
    world.app.reply("library.delete", Err(no));
    let code = "return await neri.library.delete('p1')";
    let said = world.run(&["library.write"], code).await;
    assert!(said.starts_with("!declined"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn abilities_a_computer_lacks_are_reported_as_missing() {
    let world = World::new();
    let code = "return [neri.has('ui.vibrate'), neri.has('gesture'), neri.has('audio.reverb'), neri.has('ui.page'), neri.has('player.queue')]";
    let said = world.run(&[], code).await;
    assert_eq!(said, "=[false,false,false,true,true]");
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_listens_to_a_port_the_computer_never_opens() {
    let world = World::new();
    let code = "neri.server.listen({ port: 8790, routes: { 'GET /': () => ({ text: 'hi' }) } }); \
                const { open, local } = await neri.server.address(); \
                return [open, local, await neri.server.push('player', { playing: true }), neri.has('server')]";
    let said = world.run(&["server"], code).await;
    assert_eq!(said, "=[false,null,0,false]");
}

/// 上一首已经没人等的调用占满了名额。能停的只有它的联网请求，存东西、改页面停了就丢了
#[tokio::test(flavor = "multi_thread")]
async fn only_abandoned_fetches_make_room_and_only_when_full() {
    let world = World::new();
    world.app.silent.lock().insert("library.create".to_owned());
    // 连得上，但是一直不回答
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let body = format!(
        "const lost = {{ write: 0, fetch: 0 }}
        neri.hook('search.query', async ({{ query }}) => {{
          const [kind, writes, fetches] = query.split(' ')
          for (let i = 0; i < writes; i++) neri.library.create('p' + i).catch(() => lost.write++)
          for (let i = 0; i < fetches; i++) neri.http.fetch('http://127.0.0.1:{port}/' + i).catch(() => lost.fetch++)
          if (kind === 'hang') await new Promise(() => {{}})
          if (kind === 'ask') return {{ query: String(await neri.player.current().then(() => true, () => false)) }}
          return {{ query: JSON.stringify(lost) }}
        }})"
    );
    let permissions = [
        "search.modify",
        "library.write",
        "player.read",
        "network.lan",
        &format!("network 127.0.0.1:{port}"),
    ];
    let id = world.install(&header(&permissions), &body).await;
    let hang = |writes: u32, fetches: u32| {
        let input = super::raw(&json!({ "query": format!("hang {writes} {fetches}") }));
        let (mods, id) = (world.mods.clone(), id.clone());
        async move {
            let limit = std::time::Duration::from_millis(600);
            let gone = mods.call(&id, "search.query", &input, limit, false).await;
            assert!(gone.unwrap_err().is(crate::runtime::codes::TIMEOUT));
        }
    };
    let ask = async |query: &str| {
        let answer = world.call(&id, "search.query", json!({ "query": query }));
        answer.await.unwrap()["query"].clone()
    };

    hang(12, 8).await;
    assert_eq!(ask("ask 0 0").await, "true");
    assert_eq!(ask("lost 0 0").await, r#"{"write":0,"fetch":0}"#);

    hang(4, 8).await;
    assert_eq!(ask("ask 0 0").await, "true");
    // 停掉的那个随后才告诉脚本
    for _ in 0..50 {
        if ask("lost 0 0").await != r#"{"write":0,"fetch":0}"# {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(ask("lost 0 0").await, r#"{"write":0,"fetch":1}"#);
}
