//! Quilt: как и Fabric, готовое описание версии с сервера Quilt Meta. Два
//! отличия: список версий не по порядку и вперемешку с бетами, а у библиотек
//! нет хешей — их берём из файлов `.sha1` рядом с самими библиотеками.

use std::cmp::Ordering;
use std::path::PathBuf;

use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde::Deserialize;
use serde_json::Value;

use super::{LoaderVersion, cached_get, save_version};
use crate::download::Downloader;
use crate::error::{Error, Result, json};
use crate::meta::maven_path;
use crate::paths::DataDir;

const META: &str = "https://meta.quiltmc.org/v3";

#[derive(Deserialize)]
struct Game {
    version: String,
}

#[derive(Deserialize)]
struct Entry {
    loader: Version,
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

pub(super) async fn games(data: &DataDir, dl: &Downloader) -> Result<Vec<String>> {
    let url = format!("{META}/versions/game");
    let bytes = cached_get(data, dl, &url, "quilt-games.json").await?;
    let list: Vec<Game> = json(&bytes, "список версий Quilt")?;
    Ok(list.into_iter().map(|g| g.version).collect())
}

pub(super) async fn versions(
    data: &DataDir,
    dl: &Downloader,
    game: &str,
) -> Result<Vec<LoaderVersion>> {
    let url = format!("{META}/versions/loader/{game}");
    let bytes = cached_get(data, dl, &url, &format!("quilt-{game}.json")).await?;
    let list: Vec<Entry> = json(&bytes, "список версий Quilt")?;
    Ok(sorted(list.into_iter().map(|e| e.loader.version).collect()))
}

/// Новые первыми; бета считается старее своего выпуска (`0.31.0-beta.6` →
/// `0.31.0`).
fn sorted(mut list: Vec<String>) -> Vec<LoaderVersion> {
    list.sort_by(|a, b| compare(b, a));
    list.into_iter()
        .map(|version| LoaderVersion {
            stable: !version.contains('-'),
            version,
            recommended: false,
        })
        .collect()
}

fn compare(a: &str, b: &str) -> Ordering {
    let split = |v: &str| {
        let (core, beta) = v.split_once('-').map_or((v, None), |(c, b)| (c, Some(b)));
        (core.to_string(), beta.map(str::to_string))
    };
    let ((ac, ab), (bc, bb)) = (split(a), split(b));
    super::compare_versions(&ac, &bc).then_with(|| match (&ab, &bb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => super::compare_versions(x, y),
    })
}

/// Описание версии с Quilt Meta. Библиотеки качает обычная установка версии.
pub(super) async fn install(
    data: &DataDir,
    dl: &Downloader,
    game: &str,
    version: &str,
    id: &str,
) -> Result<Vec<PathBuf>> {
    let url = format!("{META}/versions/loader/{game}/{version}/profile/json");
    let bytes = dl.get_bytes(&url).await?;
    let mut profile: Value = json(&bytes, "описание версии Quilt")?;
    add_hashes(dl, &mut profile).await?;
    save_version(data, id, profile)?;
    Ok(Vec::new())
}

/// Дописать библиотекам хеши. Без них подменённый или недокачанный файл
/// выглядел бы целым.
async fn add_hashes(dl: &Downloader, profile: &mut Value) -> Result<()> {
    let Some(list) = profile.get_mut("libraries").and_then(Value::as_array_mut) else {
        return Err(Error::Other("в описании версии Quilt нет библиотек".into()));
    };
    let urls: Vec<(usize, String)> = list
        .iter()
        .enumerate()
        .filter(|(_, lib)| lib["sha1"].is_null())
        .filter_map(|(i, lib)| {
            let path = maven_path(lib["name"].as_str()?)?;
            let base = lib["url"].as_str()?.trim_end_matches('/');
            Some((i, format!("{base}/{path}.sha1")))
        })
        .collect();
    let found: Vec<(usize, Option<String>)> = stream::iter(urls)
        .map(|(i, url)| async move {
            match dl.get_bytes(&url).await {
                Ok(bytes) => Ok((i, sha1_of(&bytes))),
                // Хеша на сервере нет — у файла проверится только наличие.
                Err(Error::HttpStatus { status: 404, .. }) => Ok((i, None)),
                Err(e) => Err(e),
            }
        })
        .buffer_unordered(6)
        .try_collect()
        .await?;
    for (i, sha1) in found {
        match sha1 {
            Some(sha1) => list[i]["sha1"] = Value::String(sha1),
            None => tracing::warn!("у библиотеки Quilt {} нет хеша", list[i]["name"]),
        }
    }
    Ok(())
}

/// В файле `.sha1` бывает и имя файла после хеша.
fn sha1_of(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let hash = text.split_whitespace().next()?.to_lowercase();
    (hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit())).then_some(hash)
}

/// Какой Fabric Loader заменяет эта версия Quilt: написано в её же jar.
/// `None` — ещё не скачана.
pub(crate) fn replaces_fabric(data: &DataDir, version: &str) -> Option<String> {
    let rel = maven_path(&format!("org.quiltmc:quilt-loader:{version}"))?;
    let file = std::fs::File::open(data.libraries().join(rel)).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let entry = zip.by_name("quilt.mod.json").ok()?;
    let v: Value = serde_json::from_reader(entry).ok()?;
    v["quilt_loader"]["provides"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == "fabricloader")
        .and_then(|p| p["version"].as_str())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Порядок, в котором версии отдаёт сервер (25.12.2026).
    #[test]
    fn newest_stable_is_first_not_a_beta() {
        let list = sorted(
            [
                "0.20.0-beta.9",
                "0.20.0-beta.7",
                "0.24.0",
                "0.30.2",
                "0.31.0-beta.1",
                "0.31.0-beta.6",
                "0.30.10",
                "0.20.0",
            ]
            .map(String::from)
            .to_vec(),
        );
        let order: Vec<&str> = list.iter().map(|v| v.version.as_str()).collect();
        assert_eq!(
            order,
            [
                "0.31.0-beta.6",
                "0.31.0-beta.1",
                "0.30.10",
                "0.30.2",
                "0.24.0",
                "0.20.0",
                "0.20.0-beta.9",
                "0.20.0-beta.7",
            ]
        );
        let first = list.iter().find(|v| v.stable).unwrap();
        assert_eq!(first.version, "0.30.10");
    }

    #[test]
    fn checksum_files() {
        let h = "6d9a96b5d366ea2d7c008a182c5148080dadfacb";
        assert_eq!(sha1_of(h.as_bytes()).as_deref(), Some(h));
        let named = format!("{}  quilt-loader.jar\n", h.to_uppercase());
        assert_eq!(sha1_of(named.as_bytes()).as_deref(), Some(h));
        assert_eq!(sha1_of(b"<html>404</html>"), None);
        assert_eq!(sha1_of(b""), None);
    }

    #[test]
    fn jar_names_the_fabric_it_replaces() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        assert_eq!(replaces_fabric(&data, "0.20.1"), None, "ещё не скачан");
        let rel = maven_path("org.quiltmc:quilt-loader:0.20.1").unwrap();
        let path = data.libraries().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("quilt.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            br#"{"quilt_loader":{"id":"quilt_loader","provides":[{"id":"fabricloader","version":"0.14.22"}]}}"#,
        )
        .unwrap();
        zip.finish().unwrap();
        assert_eq!(replaces_fabric(&data, "0.20.1").as_deref(), Some("0.14.22"));
    }

    /// Настоящий сервер Quilt: `cargo test -- --ignored quilt_live`.
    #[tokio::test]
    #[ignore = "ходит в сеть"]
    async fn quilt_live() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let dl = Downloader::new(crate::download::DownloadOptions::default()).unwrap();
        let list = versions(&data, &dl, "26.1.2").await.unwrap();
        let pick = list.iter().find(|v| v.stable).unwrap().version.clone();
        assert!(games(&data, &dl).await.unwrap().contains(&"26.1.2".into()));
        let id = super::super::version_id(super::super::Loader::Quilt, "26.1.2", &pick);
        install(&data, &dl, "26.1.2", &pick, &id).await.unwrap();
        let saved: Value =
            serde_json::from_slice(&std::fs::read(data.version_json(&id)).unwrap()).unwrap();
        assert_eq!(saved["inheritsFrom"], "26.1.2");
        let libs = saved["libraries"].as_array().unwrap();
        assert!(libs.len() > 5);
        for lib in libs {
            assert_eq!(lib["sha1"].as_str().map(str::len), Some(40), "{lib}");
        }
        println!("Quilt {pick}: библиотек {}, хеш есть у каждой", libs.len());
    }
}
