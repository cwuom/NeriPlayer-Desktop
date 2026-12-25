use std::collections::BTreeMap;

use serde_json::json;

use super::World;
use crate::manager::QrState;
use crate::runtime::json::json as raw;

const HEADER: &str = "@id test.account\n@name Test\n@permission source\n@permission account\n@permission ui.menu\n@permission network api.example.com";
const BODY: &str = r#"
let scans = 0
neri.source({
  name: 'Test', search: async () => [], url: async () => null,
  login: {
    fields: [{ key: 'name', title: 'Name' }],
    submit: async ({ name }) => {
      if (name === 'bad') throw new Error('wrong password')
      return { name, session: { token: 'secret-' + name }, avatarUrl: 'https://api.example.com/a.png', badge: 'VIP' }
    },
    qr: {
      create: async () => ({ text: 'https://api.example.com/qr', ticket: { id: 7 } }),
      check: async (ticket) => ticket.id !== 7 ? 'expired' : ++scans < 2 ? 'scanned' : { name: 'Scan', session: 'S' },
    },
    refresh: async (session) => ({ session: { token: session.token + '+' } }),
    logout: async () => {},
  },
})
neri.menu({ id: 'renew', title: 'Renew', async onClick() {
  await neri.account.renew()
} })
"#;

fn form(name: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("name".to_owned(), name.to_owned())])
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_keeps_the_session_out_of_the_index() {
    let world = World::new();
    let id = world.install(HEADER, BODY).await;
    let hosts = vec!["nas.example".to_owned()];
    let name = world.mods.login(&id, &form("Ann"), hosts).await.unwrap();
    assert_eq!(name, "Ann");
    let known = world.mods.find(&id).unwrap();
    assert_eq!(known.server_hosts, ["nas.example"]);
    assert_eq!(known.account_card.badge.as_deref(), Some("VIP"));
    assert!(known.account_card.avatar_url.is_some());
    assert!(world.vault.0.lock()[&id].contains("secret-Ann"));
    world.mods.registry.save().unwrap();
    let index = std::fs::read_to_string(world.directory.path().join("index.json"));
    assert!(!index.unwrap().contains("secret"));

    // 没登录成时原来的账号还在
    let failed = world.mods.login(&id, &form("bad"), Vec::new()).await;
    assert!(failed.unwrap_err().message.contains("wrong password"));
    let known = world.mods.find(&id).unwrap();
    assert_eq!(known.account_name.as_deref(), Some("Ann"));
    assert!(known.signing_in_hosts.is_empty());
    assert_eq!(known.server_hosts, ["nas.example"]);

    world.mods.logout(&id).await.unwrap();
    assert!(world.vault.0.lock().is_empty());
    assert_eq!(world.mods.find(&id).unwrap().account_name, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_is_scanned_step_by_step() {
    let world = World::new();
    let id = world.install(HEADER, BODY).await;
    let code = world.mods.start_qr(&id).await.unwrap();
    assert_eq!(code.text, "https://api.example.com/qr");
    let state = world.mods.check_qr(&id, &code.ticket).await.unwrap();
    assert_eq!(state, QrState::Scanned);
    let state = world.mods.check_qr(&id, &code.ticket).await.unwrap();
    assert_eq!(state, QrState::Done);
    let old = raw(&json!({ "id": 1 }));
    let state = world.mods.check_qr(&id, &old).await.unwrap();
    assert_eq!(state, QrState::Expired);
}

#[tokio::test(flavor = "multi_thread")]
async fn renewing_only_replaces_the_signed_in_account() {
    let world = World::new();
    let id = world.install(HEADER, BODY).await;
    assert!(world.tap(&id, "renew").await.is_err());
    world
        .mods
        .login(&id, &form("Ann"), Vec::new())
        .await
        .unwrap();
    world.tap(&id, "renew").await.unwrap();
    assert_eq!(world.vault.0.lock()[&id], r#"{"token":"secret-Ann+"}"#);
    world.mods.uninstall(&id).await.unwrap();
    assert!(world.vault.0.lock().is_empty());
}
