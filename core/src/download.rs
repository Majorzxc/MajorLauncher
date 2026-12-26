//! Загрузка файлов: параллельно, с докачкой после обрыва, повторами
//! и проверкой хеша. Файл сначала качается в `*.part` и переименовывается
//! только после проверки — недокачанный или подменённый файл не попадёт в игру.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::StatusCode;
use reqwest::header::RANGE;
use tokio::io::AsyncWriteExt;

use crate::error::{Error, IoContext, Result};
use crate::verify::sha1_file;

/// Запасные зеркала (раздел 5.14 ТЗ). Только для ассетов и библиотек, и только
/// для файлов с хешем из официальных данных Mojang: подменённый файл не пройдёт
/// проверку. Зеркало BMCLAPI проверено 02.10.2026 — отдаёт те же файлы.
const MIRRORS: &[(&str, &str)] = &[
    (
        "https://resources.download.minecraft.net/",
        "https://bmclapi2.bangbang93.com/assets/",
    ),
    (
        "https://libraries.minecraft.net/",
        "https://bmclapi2.bangbang93.com/maven/",
    ),
    // Загрузчики модов (этап 4): Maven Forge отвечает по нескольку секунд на файл.
    (
        "https://maven.minecraftforge.net/",
        "https://bmclapi2.bangbang93.com/maven/",
    ),
    (
        "https://maven.neoforged.net/releases/",
        "https://bmclapi2.bangbang93.com/maven/",
    ),
    (
        "https://maven.fabricmc.net/",
        "https://bmclapi2.bangbang93.com/maven/",
    ),
];

/// Что скачать и куда. `sha1` и `size` известны почти всегда: их даёт Mojang.
#[derive(Debug, Clone)]
pub struct Task {
    pub url: String,
    pub path: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOptions {
    /// Сколько файлов качать одновременно.
    pub parallel: usize,
    /// Пробовать запасные зеркала, если официальный сервер недоступен.
    pub mirrors: bool,
    /// Попыток на каждый адрес.
    pub retries: u32,
    /// Ограничение скорости, КБ/с, общее на все загрузки; 0 — без ограничения.
    pub limit_kbps: u32,
    /// Прокси `http://адрес:порт` (или https); `None` — напрямую.
    pub proxy: Option<String>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            parallel: 16,
            mirrors: true,
            retries: 3,
            limit_kbps: 0,
            proxy: None,
        }
    }
}

/// Клиент и настройки меняются на лету («Настройки → Загрузки»): копии
/// загрузчика делят одно и то же.
#[derive(Clone)]
pub struct Downloader {
    inner: Arc<RwLock<Inner>>,
    limiter: Arc<Limiter>,
}

struct Inner {
    client: reqwest::Client,
    opts: DownloadOptions,
}

/// Общее ограничение скорости: после каждого куска загрузка ждёт, если за
/// последние секунды скачано больше разрешённого.
#[derive(Default)]
struct Limiter {
    window: Mutex<Option<(Instant, u64)>>,
}

impl Limiter {
    fn delay(&self, bytes: u64, kbps: u32) -> Option<Duration> {
        if kbps == 0 {
            return None;
        }
        let mut w = self.window.lock().unwrap();
        let now = Instant::now();
        let (start, sent) = match *w {
            // Окно в пару секунд: ошибка округления не копится.
            Some((start, sent)) if now.duration_since(start) < Duration::from_secs(2) => {
                (start, sent + bytes)
            }
            _ => (now, bytes),
        };
        *w = Some((start, sent));
        let needed = Duration::from_secs_f64(sent as f64 / (f64::from(kbps) * 1024.0));
        needed
            .checked_sub(now.duration_since(start))
            .filter(|d| !d.is_zero())
    }
}

fn client_for(opts: &DownloadOptions) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(format!(
            "MajorLauncher/{} (+https://github.com/Majorzxc/MajorLauncher)",
            crate::VERSION
        ))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30));
    builder = proxied(builder, opts.proxy.as_deref())?;
    builder
        .build()
        .map_err(|e| Error::Other(format!("не удалось создать HTTP-клиент: {e}")))
}

/// Прокси из настроек; к этому же ПК — всегда напрямую.
fn proxied(
    mut builder: reqwest::ClientBuilder,
    proxy: Option<&str>,
) -> Result<reqwest::ClientBuilder> {
    if let Some(proxy) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
        if !(proxy.starts_with("http://") || proxy.starts_with("https://")) {
            return Err(Error::Other(format!(
                "прокси «{proxy}» не подходит: нужен адрес вида http://адрес:порт"
            )));
        }
        let p = reqwest::Proxy::all(proxy)
            .map_err(|e| Error::Other(format!("прокси «{proxy}» не подходит: {e}")))?
            .no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1"));
        builder = builder.proxy(p);
    }
    Ok(builder)
}

/// Ответ, который повтор не исправит. «Долго ждал», «не тот кусок» и «слишком
/// часто» (408, 416, 429) проходят со следующей попытки.
fn hopeless(e: &Error) -> bool {
    matches!(e, Error::TooBig(_))
        || matches!(e, Error::HttpStatus { status, .. }
            if (400..=499).contains(status) && !matches!(status, 408 | 416 | 429))
}

fn network(url: &str) -> impl FnOnce(reqwest::Error) -> Error + '_ {
    move |source| Error::Network {
        url: url.to_string(),
        source,
    }
}

fn mirror_for(url: &str) -> Option<String> {
    MIRRORS
        .iter()
        .find_map(|(from, to)| url.strip_prefix(from).map(|rest| format!("{to}{rest}")))
}

fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

impl Downloader {
    pub fn new(opts: DownloadOptions) -> Result<Self> {
        let client = client_for(&opts)?;
        Ok(Self {
            inner: Arc::new(RwLock::new(Inner { client, opts })),
            limiter: Arc::default(),
        })
    }

    /// Новые настройки: следующие запросы пойдут уже с ними. Неверный прокси —
    /// ошибка, прежние настройки остаются.
    pub fn reconfigure(&self, opts: DownloadOptions) -> Result<()> {
        let client = client_for(&opts)?;
        *self.inner.write().unwrap() = Inner { client, opts };
        Ok(())
    }

    /// HTTP-клиент с настройками лаунчера (таймауты, User-Agent, прокси) — для API-запросов.
    pub(crate) fn client(&self) -> reqwest::Client {
        self.inner.read().unwrap().client.clone()
    }

    /// Тот же прокси — своему клиенту (ИИ-разбору нужны другие таймауты).
    pub(crate) fn with_proxy(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder> {
        proxied(builder, self.opts().proxy.as_deref())
    }

    /// Есть ли интернет — тем же путём, которым лаунчер качает: через прокси,
    /// если он задан. Любой ответ сервера значит «есть».
    pub async fn online(&self) -> bool {
        let ask = self.client().head("https://api.modrinth.com/").send();
        matches!(
            tokio::time::timeout(Duration::from_secs(6), ask).await,
            Ok(Ok(_))
        )
    }

    fn opts(&self) -> DownloadOptions {
        self.inner.read().unwrap().opts.clone()
    }

    /// Скачать небольшой файл в память (описания версий, списки). Без зеркал:
    /// именно из этих данных берутся хеши, поэтому только официальный источник.
    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.get_limited(url, usize::MAX).await
    }

    /// То же, но не больше `max` байт: адрес дал игрок, и там может оказаться
    /// что угодно, хоть бесконечный поток.
    pub async fn get_limited(&self, url: &str, max: usize) -> Result<Vec<u8>> {
        let mut last = None;
        for attempt in 0..self.opts().retries {
            match self.get_once(url, max).await {
                Ok(bytes) => return Ok(bytes),
                Err(e) if hopeless(&e) => return Err(e),
                Err(e) => last = Some(e),
            }
            tokio::time::sleep(backoff(attempt)).await;
        }
        Err(last.expect("хотя бы одна попытка"))
    }

    async fn get_once(&self, url: &str, max: usize) -> Result<Vec<u8>> {
        let mut resp = self.client().get(url).send().await.map_err(network(url))?;
        if !resp.status().is_success() {
            return Err(Error::HttpStatus {
                url: url.to_string(),
                status: resp.status().as_u16(),
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(network(url))? {
            if bytes.len().saturating_add(chunk.len()) > max {
                return Err(Error::TooBig(url.to_string()));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// POST с JSON (запросы к API Modrinth по хешам), с повторами.
    pub async fn post_json(&self, url: &str, body: &serde_json::Value) -> Result<Vec<u8>> {
        let mut last = None;
        for attempt in 0..self.opts().retries {
            let sent = self.client().post(url).json(body).send().await;
            match sent {
                Ok(resp) if resp.status().is_success() => {
                    return Ok(resp.bytes().await.map_err(network(url))?.to_vec());
                }
                Ok(resp) => {
                    let e = Error::HttpStatus {
                        url: url.to_string(),
                        status: resp.status().as_u16(),
                    };
                    if hopeless(&e) {
                        return Err(e);
                    }
                    last = Some(e);
                }
                Err(e) => last = Some(network(url)(e)),
            }
            tokio::time::sleep(backoff(attempt)).await;
        }
        Err(last.expect("хотя бы одна попытка"))
    }

    /// Есть ли файл по адресу (запрос HEAD). Нет связи — «нет».
    pub async fn exists(&self, url: &str) -> bool {
        for attempt in 0..self.opts().retries {
            match self.client().head(url).send().await {
                Ok(resp) => return resp.status().is_success(),
                Err(_) => tokio::time::sleep(backoff(attempt)).await,
            }
        }
        false
    }

    /// Скачать в память и сверить хеш.
    pub async fn get_verified(&self, url: &str, sha1: &str) -> Result<Vec<u8>> {
        let bytes = self.get_bytes(url).await?;
        let actual = crate::verify::sha1_bytes(&bytes);
        if !actual.eq_ignore_ascii_case(sha1) {
            return Err(Error::HashMismatch {
                path: PathBuf::from(url),
                expected: sha1.to_string(),
                actual,
            });
        }
        Ok(bytes)
    }

    /// Скачать все файлы. `on_done` вызывается после каждого проверенного файла.
    /// Первая неисправимая ошибка останавливает загрузку остальных.
    pub async fn download_all(
        &self,
        tasks: Vec<Task>,
        on_done: &(dyn Fn(&Task) + Sync),
    ) -> Result<()> {
        stream::iter(tasks.into_iter().map(Ok))
            .try_for_each_concurrent(self.opts().parallel.max(1), |task| async move {
                self.download(&task).await?;
                on_done(&task);
                Ok(())
            })
            .await
    }

    /// Скачать один файл: официальный адрес, затем зеркало; на каждый — несколько попыток.
    pub async fn download(&self, task: &Task) -> Result<()> {
        let mut urls = vec![task.url.clone()];
        if self.opts().mirrors
            && task.sha1.is_some()
            && let Some(mirror) = mirror_for(&task.url)
        {
            urls.push(mirror);
        }

        let mut last = None;
        for url in &urls {
            for attempt in 0..self.opts().retries {
                match self.try_download(url, task).await {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        // 404 и прочие 4xx не исправятся повтором — сразу к зеркалу.
                        let give_up = hopeless(&e);
                        tracing::warn!("попытка {} для {url}: {e}", attempt + 1);
                        last = Some(e);
                        if give_up {
                            break;
                        }
                        tokio::time::sleep(backoff(attempt)).await;
                    }
                }
            }
        }
        Err(last.expect("хотя бы одна попытка"))
    }

    async fn try_download(&self, url: &str, task: &Task) -> Result<()> {
        let path = &task.path;
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await.at(dir)?;
        }
        let part = part_path(path);

        // Докачка: сколько уже лежит в .part от прошлой попытки или запуска.
        let mut have = tokio::fs::metadata(&part)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if task.size.is_some_and(|size| have > size) {
            tokio::fs::remove_file(&part).await.at(&part)?;
            have = 0;
        }

        // Если .part уже полный (оборвалось на проверке или переименовании) — в сеть не ходим.
        let complete = have > 0 && task.size == Some(have);
        if !complete {
            let mut req = self.client().get(url);
            if have > 0 {
                req = req.header(RANGE, format!("bytes={have}-"));
            }
            let resp = req.send().await.map_err(network(url))?;
            let status = resp.status();
            let append = match status {
                StatusCode::PARTIAL_CONTENT => true,
                s if s.is_success() => false,
                StatusCode::RANGE_NOT_SATISFIABLE => {
                    // Сервер не принял докачку — начнём заново со следующей попытки.
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(Error::HttpStatus {
                        url: url.to_string(),
                        status: status.as_u16(),
                    });
                }
                s => {
                    return Err(Error::HttpStatus {
                        url: url.to_string(),
                        status: s.as_u16(),
                    });
                }
            };

            let mut file = if append {
                tokio::fs::OpenOptions::new().append(true).open(&part).await
            } else {
                tokio::fs::File::create(&part).await
            }
            .at(&part)?;

            let limit = self.opts().limit_kbps;
            let mut body = resp.bytes_stream();
            while let Some(chunk) = body.next().await {
                let chunk = chunk.map_err(network(url))?;
                file.write_all(&chunk).await.at(&part)?;
                if let Some(wait) = self.limiter.delay(chunk.len() as u64, limit) {
                    tokio::time::sleep(wait).await;
                }
            }
            file.flush().await.at(&part)?;
        }

        if let Some(expected) = &task.sha1 {
            let check = part.clone();
            let actual = tokio::task::spawn_blocking(move || sha1_file(&check))
                .await
                .map_err(|e| Error::Other(format!("проверка хеша прервана: {e}")))??;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(Error::HashMismatch {
                    path: path.clone(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }

        tokio::fs::rename(&part, path).await.at(path)?;
        Ok(())
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 << attempt.min(4))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Сервер, который отвечает по порядку: код и тело. На `Range` — всегда 416.
    async fn serve_codes(answers: Vec<(u16, &'static [u8])>) -> String {
        use tokio::io::AsyncReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let mut answers = answers.into_iter();
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.ends_with(b"\r\n\r\n") {
                    match s.read(&mut buf).await {
                        Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let text = String::from_utf8_lossy(&req).to_lowercase();
                let (code, body): (u16, &[u8]) = if text.contains("range:") {
                    (416, b"")
                } else {
                    answers.next().unwrap_or((500, b""))
                };
                let head = format!(
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(body).await;
            }
        });
        format!("http://{addr}/f.bin")
    }

    /// Недокачанный кусок не подошёл серверу — файл качается с начала, а не
    /// объявляется недоступным.
    #[tokio::test]
    async fn rejected_resume_starts_over() {
        let url = serve_codes(vec![(200, b"hello")]).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.bin");
        std::fs::write(part_path(&path), b"hello").unwrap();
        let dl = Downloader::new(DownloadOptions::default()).unwrap();
        let task = Task {
            url,
            path: path.clone(),
            sha1: None,
            size: None,
        };
        dl.download(&task).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn busy_server_is_asked_again() {
        let dl = Downloader::new(DownloadOptions::default()).unwrap();
        let url = serve_codes(vec![(429, b""), (200, b"ok")]).await;
        assert_eq!(dl.get_bytes(&url).await.unwrap(), b"ok");
        // А «нет такого файла» повтор не исправит.
        let url = serve_codes(vec![(404, b""), (200, b"ok")]).await;
        assert!(dl.get_bytes(&url).await.is_err());
    }

    #[test]
    fn mirrors_only_for_known_hosts() {
        assert_eq!(
            mirror_for("https://resources.download.minecraft.net/0d/0d00").as_deref(),
            Some("https://bmclapi2.bangbang93.com/assets/0d/0d00")
        );
        assert_eq!(
            mirror_for("https://libraries.minecraft.net/org/a.jar").as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/org/a.jar")
        );
        assert_eq!(
            mirror_for("https://piston-data.mojang.com/v1/objects/x"),
            None
        );
    }

    #[test]
    fn part_file_is_next_to_target() {
        assert_eq!(
            part_path(Path::new("a/b/c.jar")),
            PathBuf::from("a/b/c.jar.part")
        );
    }

    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncReadExt;

    /// Мини-сервер HTTP: отдаёт `body`, понимает `Range: bytes=N-` и запоминает,
    /// с какого байта у него просили файл.
    async fn serve(body: Vec<u8>) -> (String, Arc<Mutex<Vec<u64>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&ranges);
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.ends_with(b"\r\n\r\n") {
                    let n = sock.read(&mut buf).await.unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                let req = String::from_utf8_lossy(&req).to_lowercase();
                let start = req
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                seen.lock().unwrap().push(start.unwrap_or(0) as u64);
                let head = match start {
                    Some(s) => format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {s}-{}/{}\r\nConnection: close\r\n\r\n",
                        body.len() - s,
                        body.len() - 1,
                        body.len()
                    ),
                    None => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    ),
                };
                sock.write_all(head.as_bytes()).await.unwrap();
                sock.write_all(&body[start.unwrap_or(0)..]).await.unwrap();
            }
        });
        (format!("http://{addr}/file.bin"), ranges)
    }

    fn downloader() -> Downloader {
        Downloader::new(DownloadOptions {
            parallel: 1,
            mirrors: false,
            retries: 1,
            ..DownloadOptions::default()
        })
        .unwrap()
    }

    #[test]
    fn limiter_and_proxy() {
        let l = Limiter::default();
        assert_eq!(l.delay(10_000_000, 0), None, "без ограничения не ждём");
        // 1 МБ при 512 КБ/с — около двух секунд ожидания.
        let wait = l.delay(1024 * 1024, 512).unwrap();
        assert!(
            wait > Duration::from_millis(1900) && wait <= Duration::from_secs(2),
            "{wait:?}"
        );

        let dl = downloader();
        let bad = DownloadOptions {
            proxy: Some("socks5://127.0.0.1:1080".into()),
            ..DownloadOptions::default()
        };
        assert!(dl.reconfigure(bad).is_err());
        assert_eq!(dl.opts().parallel, 1, "прежние настройки остались");
        let good = DownloadOptions {
            proxy: Some("http://127.0.0.1:3128".into()),
            parallel: 4,
            ..DownloadOptions::default()
        };
        dl.reconfigure(good).unwrap();
        assert_eq!(dl.clone().opts().parallel, 4, "копии видят новые настройки");
    }

    #[tokio::test]
    async fn resumes_from_partial_file() {
        let body: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let (url, ranges) = serve(body.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        // Как будто прошлая загрузка оборвалась на 40 000 байт.
        std::fs::write(part_path(&path), &body[..40_000]).unwrap();

        let task = Task {
            url,
            path: path.clone(),
            sha1: Some(crate::verify::sha1_bytes(&body)),
            size: Some(body.len() as u64),
        };
        downloader().download(&task).await.unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!part_path(&path).exists());
        assert_eq!(
            *ranges.lock().unwrap(),
            vec![40_000],
            "докачан только остаток"
        );
    }

    #[tokio::test]
    async fn rejects_file_with_wrong_hash() {
        let (url, _) = serve(b"not what we expected".to_vec()).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        let task = Task {
            url,
            path: path.clone(),
            sha1: Some("0000000000000000000000000000000000000000".into()),
            size: None,
        };

        let err = downloader().download(&task).await.unwrap_err();
        assert!(matches!(err, Error::HashMismatch { .. }));
        assert!(!path.exists(), "подменённый файл не попал на место");
        assert!(!part_path(&path).exists());
    }
}
