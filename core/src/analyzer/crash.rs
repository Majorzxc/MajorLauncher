//! Из-за чего упала игра: исключения из лога и отчёта о падении с их
//! причинами («Caused by») и мод, чей код упал.
//!
//! Главное правило: виновата только та ошибка, что относится к самому
//! падению. В логе здоровой игры сотни строк с «Exception» и
//! «ClassNotFoundException» — моды так проверяют, стоят ли их соседи.

use std::sync::LazyLock;

use regex::Regex;

use super::ModIndex;

/// Уровень записи лога. Строки без своей отметки (стек, продолжение
/// сообщения) относятся к записи выше.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Level {
    #[default]
    Unknown,
    Info,
    Warn,
    Error,
    Fatal,
}

impl Level {
    /// Сведения и предупреждения: игра сама с этим справилась.
    pub fn quiet(self) -> bool {
        matches!(self, Level::Info | Level::Warn)
    }

    pub fn error(self) -> bool {
        matches!(self, Level::Error | Level::Fatal)
    }
}

/// Начало записи лога: `[17:11:50] [Render thread/INFO]: …`,
/// `[19Dec2026 20:20:59.123] [main/INFO] [net.minecraft/]: …`,
/// `2013-01-01 12:00:00 [INFO] …`.
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:\[[^\]]{1,60}\] ?|\d{4}-\d\d-\d\d [\d:.,]+ ?)*?\[(?:[^\]]*/)?(TRACE|DEBUG|INFO|WARN|WARNING|ERROR|SEVERE|FATAL)\](?: ?\[[^\]]*\]| ?\([^)]*\))?:? ?",
    )
    .expect("шаблон записи лога")
});

static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d\d):(\d\d):(\d\d)").expect("шаблон времени"));

/// Строка-исключение: полное имя класса и, может быть, сообщение.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^(?:Exception in thread "[^"]*" )?(?:[A-Za-z_$][\w$]*\.)+[A-Za-z_$][\w$]*(?:: .*|:)?$"#,
    )
    .expect("шаблон исключения")
});

/// Метод, который мод добавил в код игры (mixin):
/// `handler$dnf000$sereneseasons$onHasPrecipitation`.
static MIXED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z]+\$[a-z]{3}[0-9a-f]{3}\$([A-Za-z0-9_]+?)\$").expect("шаблон mixin")
});

/// Так игра и загрузчики пишут о падении: исключение рядом с такой строкой —
/// его причина.
const FATAL: &[&str] = &[
    "Unreported exception thrown",
    "Reported exception thrown",
    "Preparing crash report",
    "---- Minecraft Crash Report ----",
    "Minecraft has crashed",
    "Game crashed!",
    "Encountered an unexpected exception",
    "Exception in server tick loop",
    "Failed to start the minecraft server",
    "Incompatible mods found!",
    "Missing or unsupported mandatory dependencies",
    "Unsupported installed optional dependencies",
    "Failed to start FML",
    "Crashed! The full crash report has been saved",
    "Quilt Loader: Failed to load",
    "Loading errors encountered",
    "A fatal error has been detected by the Java Runtime Environment",
    "Exception in thread \"main\"",
    "Exception in thread \"Render thread\"",
    "Exception in thread \"Client thread\"",
    "Uncaught exception in thread \"main\"",
    "Uncaught exception in thread \"Render thread\"",
];

pub(super) struct Prefix<'a> {
    pub level: Level,
    /// Текст записи без времени и уровня.
    pub message: &'a str,
    /// Секунды от начала суток.
    pub time: Option<u32>,
}

/// Разобрать начало записи; `None` — строка продолжает прежнюю запись.
pub(super) fn prefix(line: &str) -> Option<Prefix<'_>> {
    if !line.starts_with(['[', '1', '2']) {
        return None;
    }
    let c = PREFIX.captures(line)?;
    let level = match &c[1] {
        "WARN" | "WARNING" => Level::Warn,
        "ERROR" | "SEVERE" => Level::Error,
        "FATAL" => Level::Fatal,
        _ => Level::Info,
    };
    let end = c.get(0).map_or(0, |m| m.end());
    let n = |c: &regex::Captures, i: usize| c[i].parse::<u32>().unwrap_or(0);
    Some(Prefix {
        level,
        message: &line[end..],
        time: CLOCK
            .captures(&line[..end])
            .map(|c| n(&c, 1) * 3600 + n(&c, 2) * 60 + n(&c, 3)),
    })
}

/// Сообщение из чата: игрок может написать что угодно.
pub(super) fn is_chat(message: &str) -> bool {
    let head: String = message.chars().take(40).collect();
    head.contains("[CHAT]")
}

/// Одно исключение цепочки.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Throwable {
    /// `java.lang.ClassCastException: …`, без «Caused by:».
    pub header: String,
    /// Остальные строки сообщения (бывает и список ошибок).
    pub details: Vec<String>,
    pub frames: Vec<String>,
}

impl Throwable {
    /// Всё сообщение — по нему сверяются правила.
    pub fn message(&self) -> String {
        let mut out = self.header.clone();
        for d in &self.details {
            out.push('\n');
            out.push_str(d);
        }
        out
    }
}

const MAX_FRAMES: usize = 60;
const MAX_DETAILS: usize = 24;

/// Исключение со всеми причинами: сначала обёртка, последней — первопричина.
#[derive(Debug, Clone, Default)]
pub(super) struct Block {
    pub chain: Vec<Throwable>,
    pub level: Level,
    /// Записано вместе с сообщением о падении.
    pub fatal: bool,
    pub count: u32,
    pub time: Option<u32>,
}

impl Block {
    fn has_frames(&self) -> bool {
        self.chain.iter().any(|t| !t.frames.is_empty())
    }

    /// Первопричина.
    pub fn root(&self) -> &str {
        self.chain.last().map_or("", |t| t.header.as_str())
    }

    /// Та же ошибка: то же исключение в том же месте.
    pub fn same(&self, other: &Block) -> bool {
        match (self.chain.last(), other.chain.last()) {
            (Some(a), Some(b)) => a.header == b.header && a.frames.first() == b.frames.first(),
            _ => false,
        }
    }
}

/// Собирает исключения из потока строк.
#[derive(Default)]
pub(super) struct Reader {
    current: Option<Block>,
    pub level: Level,
    pub time: Option<u32>,
    /// Запись лога говорит о падении игры.
    pub fatal: bool,
    /// Стек попутной ошибки («Suppressed») — не причина.
    suppressed: bool,
}

impl Reader {
    /// Следующая строка. Возвращает исключение, которое она закончила.
    pub fn line(&mut self, line: &str, prefix: Option<&Prefix>) -> Option<Block> {
        if let Some(p) = prefix {
            let done = self.finish();
            self.level = p.level;
            self.time = p.time.or(self.time);
            self.fatal = !is_chat(p.message) && FATAL.iter().any(|m| p.message.contains(m));
            if HEADER.is_match(p.message) || p.level.error() {
                self.start(p.message);
            }
            return done;
        }
        let text = line.trim();
        let indented = line.starts_with(['\t', ' ']);
        if let Some(frame) = text.strip_prefix("at ")
            && (indented || self.current.is_some())
        {
            if let Some(t) = self.current.as_mut().and_then(|b| b.chain.last_mut())
                && !self.suppressed
                && t.frames.len() < MAX_FRAMES
            {
                t.frames.push(frame.to_string());
            }
            return None;
        }
        if let Some(cause) = text.strip_prefix("Caused by: ") {
            self.suppressed = false;
            if let Some(b) = &mut self.current {
                b.chain.push(Throwable {
                    header: cause.to_string(),
                    ..Default::default()
                });
            }
            return None;
        }
        if text.starts_with("Suppressed: ") {
            self.suppressed = true;
            return None;
        }
        if text.starts_with("... ") && text.ends_with(" more") {
            return None;
        }
        if !indented && HEADER.is_match(text) {
            let done = self.finish();
            self.fatal |= FATAL.iter().any(|m| text.contains(m));
            self.start(text);
            return done;
        }
        self.fatal |= FATAL.iter().any(|m| text.contains(m));
        match &mut self.current {
            // Сообщение исключения бывает на несколько строк, стек — после.
            Some(b) if b.chain.last().is_some_and(|t| t.frames.is_empty()) => {
                if let Some(t) = b.chain.last_mut()
                    && t.details.len() < MAX_DETAILS
                    && !text.is_empty()
                {
                    t.details.push(text.to_string());
                }
                None
            }
            Some(_) => self.finish(),
            None => None,
        }
    }

    fn start(&mut self, header: &str) {
        let header = match header.strip_prefix("Exception in thread \"") {
            Some(rest) => rest.split_once("\" ").map_or(header, |(_, h)| h),
            None => header,
        };
        self.suppressed = false;
        self.current = Some(Block {
            chain: vec![Throwable {
                header: header.to_string(),
                ..Default::default()
            }],
            level: self.level,
            fatal: self.fatal,
            count: 1,
            time: self.time,
        });
    }

    /// Закончить начатое. Запись без стека — не исключение, если только игра
    /// не назвала её причиной падения.
    pub fn finish(&mut self) -> Option<Block> {
        let b = self.current.take()?;
        (b.has_frames() || (b.fatal && HEADER.is_match(&b.chain[0].header))).then_some(b)
    }
}

/// Главное исключение отчёта о падении: сразу после «Description:».
pub(super) fn report_chain(text: &str) -> Vec<Throwable> {
    let mut reader = Reader::default();
    let body = text
        .lines()
        .skip_while(|l| !l.trim_start().starts_with("Description:"))
        .skip(1);
    for l in body {
        if l.starts_with("A detailed walkthrough") || l.starts_with("-- ") {
            break;
        }
        // Второе исключение подряд — уже не причина этого падения.
        if let Some(b) = reader.line(l, prefix(l).as_ref()) {
            return b.chain;
        }
    }
    reader.current.map(|b| b.chain).unwrap_or_default()
}

/// Пакеты, по которым мод не определить: сама игра, загрузчики и общие
/// библиотеки — они есть в стеке почти любой ошибки.
const SHARED: &[&str] = &[
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "net.minecraft.",
    "com.mojang.",
    "net.fabricmc.",
    "org.quiltmc.",
    "net.minecraftforge.",
    "net.neoforged.",
    "cpw.mods.",
    "org.spongepowered.",
    "com.llamalad7.",
    "com.google.",
    "org.apache.",
    "it.unimi.",
    "io.netty.",
    "org.lwjgl.",
    "kotlin.",
    "kotlinx.",
    "org.slf4j.",
    "org.joml.",
    "oshi.",
    "com.electronwill.",
    "org.objectweb.",
];

/// Код самой игры или загрузчика.
const GAME: &[&str] = &[
    "net.minecraft.",
    "com.mojang.",
    "net.neoforged.",
    "net.minecraftforge.",
    "net.fabricmc.loader.",
    "org.quiltmc.loader.",
];

/// Чей это класс.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Owner {
    Game,
    Mod(String),
    /// Ни в одном моде сборки такого нет.
    Nobody,
}

pub(super) fn owner_of_class(class: &str, index: &ModIndex) -> Owner {
    let class = class.replace('/', ".");
    if GAME.iter().any(|p| class.starts_with(p)) {
        return Owner::Game;
    }
    // Fabric API собран из вложенных модулей — своих пакетов у него нет.
    if class.starts_with("net.fabricmc.fabric.") {
        let api = index
            .known("fabric-api")
            .or_else(|| index.known("quilted_fabric_api"));
        return match api {
            Some(id) => Owner::Mod(id),
            None => Owner::Nobody,
        };
    }
    index.by_class(&class).map_or(Owner::Nobody, Owner::Mod)
}

/// Чей кадр стека: `None` — игра, загрузчик или общая библиотека.
fn owner_of_frame(frame: &str, index: &ModIndex) -> Option<String> {
    // «knot//com.x.y.Z.m(Z.java:1)»,
    // «TRANSFORMER/mod@1.0/com.x.Z.m(Z.java:1) ~[mod.jar:?] {}».
    let place = frame.split('(').next().unwrap_or(frame);
    let call = place.rsplit('/').next().unwrap_or(place);
    // Код мода, встроенный в класс игры.
    if let Some(c) = MIXED.captures(call)
        && let Some(m) = index.by_slug(&c[1])
    {
        return Some(m);
    }
    if SHARED.iter().any(|p| call.starts_with(p)) {
        return None;
    }
    if let Some((_, module)) = place.split_once("TRANSFORMER/")
        && let Some((id, _)) = module.split_once('@')
    {
        if let Some(m) = index.by_id(id) {
            return Some(m);
        }
        // Мода в сборке уже нет (разбирают старый лог), но загрузчик назвал
        // его сам — иначе вина упала бы на соседа по стеку.
        if index.known(id).is_none() {
            return Some(id.to_lowercase());
        }
    }
    index.by_class(call).or_else(|| {
        let (_, jar) = frame.split_once("~[")?;
        let end = jar.find(".jar")? + 4;
        index.by_file(&jar[..end])
    })
}

/// Мод, чей код упал.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Blame {
    pub id: String,
    /// Другие моды из того же стека, ближние — первыми.
    pub others: Vec<String>,
    /// Упал сам код мода, а не игра где-то глубоко под ним.
    pub sure: bool,
}

/// Сколько кадров игры может быть над кодом мода, чтобы винить его уверенно.
const NEAR: usize = 6;

/// Виновник: с первопричины к обёрткам, сверху вниз по стеку.
pub(super) fn blame(chain: &[Throwable], index: &ModIndex) -> Option<Blame> {
    for t in chain.iter().rev() {
        let mut found: Vec<String> = Vec::new();
        let mut above = 0;
        for f in &t.frames {
            match owner_of_frame(f, index) {
                Some(m) if !found.contains(&m) => found.push(m),
                Some(_) => {}
                None if found.is_empty() && !f.starts_with("java.") => above += 1,
                None => {}
            }
        }
        if found.is_empty() {
            continue;
        }
        // Упала библиотека, а позвал её мод, которому она нужна, — дело в нём.
        let first = usize::from(found.len() > 1 && index.requires(&found[1], &found[0]));
        let id = found.remove(first);
        return Some(Blame {
            id,
            others: found,
            sure: above <= NEAR,
        });
    }
    None
}
