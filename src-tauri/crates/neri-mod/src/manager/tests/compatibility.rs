//! 手机上的模组不改一个字就要能在这里装上、跑起来

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use super::World;
use crate::manifest::ModSettingType;
use crate::pack::ModPackage;
use crate::store::{bundled, LX_HOST};

fn files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut waiting = vec![root.to_owned()];
    while let Some(directory) = waiting.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                waiting.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// 和分享时一样打成 ZIP
fn zipped(root: &Path) -> ModPackage {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for file in files(root) {
        let path = file.strip_prefix(root).unwrap().to_string_lossy();
        let options = zip::write::SimpleFileOptions::default();
        archive
            .start_file(path.replace('\\', "/"), options)
            .unwrap();
        archive.write_all(&std::fs::read(&file).unwrap()).unwrap();
    }
    ModPackage::parse(&archive.finish().unwrap().into_inner()).unwrap()
}

fn samples(root: &Path) -> BTreeMap<String, ModPackage> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.join("mod.js").is_file() {
            found.insert(name, zipped(&path));
        } else if name.ends_with(".js") {
            found.insert(
                name,
                ModPackage::parse(&std::fs::read(&path).unwrap()).unwrap(),
            );
        }
    }
    found
}

async fn run_all(root: &Path) -> usize {
    let world = World::new();
    let mut problems = Vec::new();
    let samples = samples(root);
    let count = samples.len();
    for (name, package) in samples {
        let id = world.install_package(package).await;
        let known = world.mods.find(&id).unwrap();
        if let Some(halt) = &known.halt {
            problems.push(format!("{name}: {halt:?}"));
        }
        for message in world.errors(&id) {
            problems.push(format!("{name}: {message}"));
        }
        let mut settings = known.manifest.settings.iter();
        let has_button = settings.any(|item| item.kind == ModSettingType::Button);
        let empty = known.contributions == Default::default();
        if empty && !has_button && !known.is_script_host() {
            problems.push(format!("{name}: declares nothing"));
        }
        world.mods.uninstall(&id).await.unwrap();
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    count
}

#[tokio::test(flavor = "multi_thread")]
async fn documented_examples_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/examples");
    assert!(run_all(&root).await >= 40);
}

#[tokio::test(flavor = "multi_thread")]
async fn bundled_mods_run() {
    let world = World::new();
    world.mods.load("zh").await;
    let mut problems = Vec::new();
    for id in bundled::ids() {
        world.mods.set_enabled(id, true).await;
        let known = world.mods.find(id).unwrap();
        assert!(known.bundled && known.enabled, "{id}: {:?}", known.halt);
        problems.extend(world.errors(id));
        if id != LX_HOST {
            assert_ne!(known.contributions, Default::default(), "{id}");
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// 本机的其他模组，用 `NERI_MOD_SAMPLES` 指一个目录，里面每个子目录或脚本是一个模组
#[tokio::test(flavor = "multi_thread")]
async fn local_samples_run() {
    if let Some(root) = std::env::var_os("NERI_MOD_SAMPLES") {
        assert!(run_all(Path::new(&root)).await > 0);
    }
}
