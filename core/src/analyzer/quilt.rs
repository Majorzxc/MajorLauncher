//! Отчёт Quilt о модах, с которыми он не запустился (`crash-reports/
//! crash-…-quilt_loader.txt`). Формат свой: разделы «-- Error 1 --», в каждом
//! одна фраза и список файлов. Правилами по строкам его не прочесть: мод
//! назван в одной строке, а файл — в другой.
//!
//! Фразы — из исходников Quilt Loader (`SolverErrorHelper`) и настоящих
//! отчётов 0.20.1 и 0.30.2.

use std::sync::LazyLock;

use regex::Regex;

use super::{EXAMPLES, Finding, ModIndex, Severity, human_range};
use crate::loaders::compare_versions;
use crate::mods::Action;

/// По этой строке отчёт узнаётся.
const MARK: &str = "Quilt Loader: Failed to load";

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("шаблон отчёта Quilt")
}

static LOADER: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^Quilt Loader Version: (\S+)"));
static DUPLICATE: LazyLock<Regex> = LazyLock::new(|| re(r"^Duplicate mandatory mod ids \["));
static REQUIRES: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(.+?) requires (?:any version|version (.+?)) of ([^\s,]+), (?:which is missing|but only wrong versions)",
    )
});
static BREAKS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(.+?) breaks (?:all versions|version (.+?)) of ([^\s,]+), which is present")
});
static BROKEN: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:Encountered zero byte file|Failed to unzip|Failed to read) "));
/// Версия, которая стоит вместо нужной.
static PRESENT: LazyLock<Regex> = LazyLock::new(|| re(r"^- version (\S+)"));
/// Файл мода; у вложенных после него «!/META-INF/jars/…».
static FILE: LazyLock<Regex> = LazyLock::new(|| re(r"<mods>[/\\](.+?\.jar)(?:!|\W*$)"));
static MANDATORY: LazyLock<Regex> = LazyLock::new(|| re(r"^Mandatory mod (.+?) \(([^)]+)\) v"));

/// Чего не хватило модам: одна зависимость — одна находка.
struct Need {
    dep: String,
    /// Диапазоны, как их написал Quilt.
    want: Vec<String>,
    have: Option<String>,
    missing: bool,
    mods: Vec<Who>,
    lines: Vec<String>,
}

/// Мод из отчёта: id, если он есть в сборке, и имя для показа.
#[derive(Clone, PartialEq)]
struct Who {
    id: Option<String>,
    name: String,
}

/// Находки отчёта; пусто — это не отчёт Quilt о модах.
pub(super) fn findings(text: &str, index: &ModIndex) -> Vec<Finding> {
    if !text.contains(MARK) {
        return Vec::new();
    }
    let loader = LOADER
        .captures(text)
        .map_or("", |c| c.get(1).unwrap().as_str());
    let mut out = Vec::new();
    let mut needs: Vec<Need> = Vec::new();
    let mut unclear: Vec<Vec<&str>> = Vec::new();
    for s in sections(text) {
        let head = s[0];
        if let Some(c) = REQUIRES.captures(head) {
            add_need(&mut needs, &c, &s, index);
        } else if DUPLICATE.is_match(head) {
            out.push(duplicate(&s, index));
        } else if let Some(c) = BREAKS.captures(head) {
            out.push(breaks(&c, &s, index));
        } else if BROKEN.is_match(head) {
            out.push(broken(&s));
        } else {
            unclear.push(s);
        }
    }
    out.extend(needs.into_iter().map(|n| n.finding(loader, index)));
    // Рядом с понятными ошибками Quilt повторяет их же внутренними правилами.
    if out.is_empty()
        && let Some(s) = unclear.first()
    {
        out.push(unknown(s));
    }
    out
}

/// Непустые строки каждого раздела «-- Error N --».
fn sections(text: &str) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut inside = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("-- ") && line.ends_with(" --") {
            inside = line.starts_with("-- Error ");
            if inside {
                out.push(Vec::new());
            }
        } else if inside && let Some(s) = out.last_mut() {
            s.push(line);
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Файлы модов раздела, без повторов.
fn files(section: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in section.iter().filter(|l| !PRESENT.is_match(l)) {
        if let Some(c) = FILE.captures(l)
            && !out.iter().any(|f| f == &c[1])
        {
            out.push(c[1].to_string());
        }
    }
    out
}

/// Моды раздела: по файлу, а нет файла — по имени из самой фразы.
fn mods(section: &[&str], said: &str, index: &ModIndex) -> Vec<Who> {
    let mut out: Vec<Who> = Vec::new();
    for f in files(section) {
        let who = match index.by_file(&f) {
            Some(id) => Who {
                name: index.name(&id),
                id: Some(id),
            },
            None => Who { id: None, name: f },
        };
        if !out.contains(&who) {
            out.push(who);
        }
    }
    if out.is_empty() {
        out.push(Who {
            id: None,
            name: said.to_string(),
        });
    }
    out
}

fn names(mods: &[Who]) -> String {
    const SHOWN: usize = 6;
    let list: Vec<String> = mods
        .iter()
        .take(SHOWN)
        .map(|m| format!("«{}»", m.name))
        .collect();
    let rest = mods.len().saturating_sub(SHOWN);
    if rest > 0 {
        format!("{} и ещё {rest}", list.join(", "))
    } else {
        list.join(", ")
    }
}

fn lines(section: &[&str]) -> Vec<String> {
    section
        .iter()
        .take(EXAMPLES)
        .map(|l| l.to_string())
        .collect()
}

fn finding(rule: &str, title: String, text: String, lines: Vec<String>) -> Finding {
    Finding {
        rule: rule.into(),
        severity: Severity::Critical,
        title,
        text,
        culprit: None,
        actions: Vec::new(),
        count: 1,
        lines,
    }
}

fn add_need(needs: &mut Vec<Need>, c: &regex::Captures, s: &[&str], index: &ModIndex) {
    // «group:id» — в сборке моды известны по короткому имени.
    let dep = c[3].rsplit(':').next().unwrap_or(&c[3]).to_string();
    let want = c.get(2).map(|m| m.as_str().to_string());
    let have = s
        .iter()
        .find_map(|l| PRESENT.captures(l))
        .map(|p| p[1].to_string());
    // Старый Quilt пишет «missing» и о том, что есть, но другой версии.
    let system = matches!(
        dep.as_str(),
        "fabricloader" | "quilt_loader" | "minecraft" | "java"
    );
    let missing = !system && s[0].contains("which is missing");
    let who = mods(s, &c[1], index);
    match needs
        .iter_mut()
        .find(|n| n.dep == dep && n.missing == missing)
    {
        Some(n) => {
            n.want.extend(want);
            n.have = n.have.take().or(have);
            for w in who {
                if !n.mods.contains(&w) {
                    n.mods.push(w);
                }
            }
        }
        None => needs.push(Need {
            dep,
            want: want.into_iter().collect(),
            have,
            missing,
            mods: who,
            lines: lines(s),
        }),
    }
}

/// `[0.16.0, ∞)` → `[0.16.0,)`: дальше диапазон понимает [`human_range`].
fn plain_range(range: &str) -> String {
    range.replace("-∞", "").replace('∞', "")
}

/// «Не ниже такой-то»: нижняя граница, если верхней нет.
fn at_least(range: &str) -> Option<&str> {
    let (from, to) = range.strip_prefix('[')?.split_once(',')?;
    to.trim_start().starts_with('∞').then_some(from.trim())
}

impl Need {
    /// Что нужно, человеческим языком; второе — нужна более новая версия.
    fn wanted(&self) -> (String, bool) {
        let newest = self
            .want
            .iter()
            .map(|w| at_least(w))
            .collect::<Option<Vec<_>>>()
            .and_then(|l| l.into_iter().max_by(|a, b| compare_versions(a, b)));
        match (newest, self.want.first()) {
            (Some(v), _) => (format!("{v} или новее"), true),
            (None, Some(w)) => (human_range(&plain_range(w)), false),
            (None, None) => ("любая версия".into(), false),
        }
    }

    fn finding(self, loader: &str, index: &ModIndex) -> Finding {
        let (want, newer) = self.wanted();
        let who = names(&self.mods);
        let one = self.mods.len() == 1;
        let dep = index.name(&self.dep);
        let subject = if one {
            format!("Моду {who}")
        } else {
            "Модам".to_string()
        };
        let list = if one {
            String::new()
        } else {
            format!(" Кому нужен: {who}.")
        };
        let (rule, title, text) = match self.dep.as_str() {
            "fabricloader" | "quilt_loader" => {
                let what = if self.dep == "quilt_loader" {
                    "Quilt"
                } else {
                    "Fabric Loader"
                };
                let have = match &self.have {
                    Some(h) if self.dep == "fabricloader" => {
                        format!(", а Quilt {loader} заменяет только {h}")
                    }
                    _ if self.dep == "fabricloader" && newer => {
                        format!(", а Quilt {loader} заменяет только более старый")
                    }
                    _ if self.dep == "fabricloader" => {
                        format!(", а Quilt {loader} заменяет другой")
                    }
                    _ => format!(", а стоит {loader}"),
                };
                (
                    "quilt_loader",
                    if newer {
                        format!("Quilt {loader} слишком старый для модов этой сборки")
                    } else {
                        format!("Модам не подходит версия Quilt {loader}")
                    },
                    format!(
                        "{subject} нужен {what} {want}{have}.{list} Выберите в настройках сборки другую версию Quilt, лучше рекомендуемую."
                    ),
                )
            }
            "minecraft" => (
                "quilt_minecraft",
                if one {
                    format!("Мод {who} не для этой версии игры")
                } else {
                    "Моды не для этой версии игры".into()
                },
                format!(
                    "{subject} нужен Minecraft {want}.{list} Найдите версию под эту игру или выключите."
                ),
            ),
            "java" => (
                "quilt_java",
                format!("{subject} нужна другая Java"),
                format!(
                    "Нужна {want}. Обычно это значит, что мод не для этой версии игры.{list} Найдите подходящую версию или выключите."
                ),
            ),
            _ if self.missing => (
                "quilt_missing",
                format!("{subject} нужен «{dep}», а его нет"),
                format!(
                    "Без него игра не запустится.{list} {}",
                    if index.enable_action(&self.dep).is_some() {
                        "Он есть в сборке, но выключен — включите его."
                    } else {
                        "Скачайте его из каталога."
                    }
                ),
            ),
            _ => (
                "quilt_version",
                format!("{subject} нужен другой «{dep}»"),
                format!(
                    "Нужна версия {want}{}.{list} Поставьте подходящую версию «{dep}».",
                    self.have
                        .as_ref()
                        .map(|h| format!(", а стоит {h}"))
                        .unwrap_or_default()
                ),
            ),
        };
        let mut f = finding(rule, title, text, self.lines);
        let only = self.mods.first().filter(|_| one).and_then(|m| m.id.clone());
        match rule {
            "quilt_loader" => f.actions.push(Action::Loader),
            "quilt_missing" | "quilt_version" => f.actions.push(
                index
                    .enable_action(&self.dep)
                    .or_else(|| index.update_action(&self.dep))
                    .unwrap_or(Action::Search { query: self.dep }),
            ),
            _ => {}
        }
        if let Some(id) = only.filter(|_| rule != "quilt_loader") {
            f.actions.extend(index.update_action(&id));
            f.actions.extend(index.disable_action(&id));
            f.culprit = Some(index.culprit(&id));
        }
        f
    }
}

fn duplicate(s: &[&str], index: &ModIndex) -> Finding {
    let files = files(s);
    let id = files.iter().find_map(|f| index.by_file(f));
    let name = id.as_ref().map_or_else(
        || s[0].split(['[', ']']).nth(1).unwrap_or("мод").to_string(),
        |id| index.name(id),
    );
    let list: Vec<String> = files.iter().map(|f| format!("«{f}»")).collect();
    let mut f = finding(
        "quilt_duplicate",
        format!("Мод «{name}» лежит в сборке несколько раз"),
        format!(
            "Quilt не запускается с копиями одного мода: {}. Оставьте одну — лишнюю выключит кнопка на вкладке «Моды».",
            list.join(", ")
        ),
        lines(s),
    );
    f.culprit = id.map(|id| index.culprit(&id));
    f
}

fn breaks(c: &regex::Captures, s: &[&str], index: &ModIndex) -> Finding {
    let who = mods(s, &c[1], index);
    let dep = c[3].rsplit(':').next().unwrap_or(&c[3]);
    let version = c
        .get(2)
        .map(|m| format!(" ({})", human_range(&plain_range(m.as_str()))))
        .unwrap_or_default();
    let reason = s
        .iter()
        .find_map(|l| l.strip_prefix("Breaking mod's reason: "))
        .map(|r| format!(" Причина от автора: «{r}»."))
        .unwrap_or_default();
    let mut f = finding(
        "quilt_breaks",
        format!("{} несовместим с «{}»", names(&who), index.name(dep)),
        format!(
            "Вместе с «{}»{version} он не работает — так заявил автор мода.{reason} Оставьте что-то одно.",
            index.name(dep)
        ),
        lines(s),
    );
    for id in who.iter().filter_map(|w| w.id.as_deref()).chain([dep]) {
        f.actions.extend(index.disable_action(id));
    }
    f.culprit = who
        .first()
        .and_then(|w| w.id.as_ref())
        .map(|id| index.culprit(id));
    f
}

fn broken(s: &[&str]) -> Finding {
    let file = files(s).into_iter().next();
    let mut f = finding(
        "quilt_broken_file",
        match &file {
            Some(f) => format!("Повреждён файл мода «{f}»"),
            None => "Повреждён файл одного из модов".into(),
        },
        "Quilt не смог его прочитать. Удалите файл и скачайте мод заново.".into(),
        lines(s),
    );
    f.actions.extend(file.map(|file| Action::Disable { file }));
    f
}

/// Quilt и сам не нашёл слов: показываем, что он сказал.
fn unknown(s: &[&str]) -> Finding {
    let mut who: Vec<Who> = Vec::new();
    for c in s.iter().filter_map(|l| MANDATORY.captures(l)) {
        let w = Who {
            id: Some(c[2].to_string()),
            name: c[1].to_string(),
        };
        if !who.contains(&w) {
            who.push(w);
        }
    }
    if who.is_empty() {
        return finding(
            "quilt_error",
            "Quilt не смог запустить игру".into(),
            format!("Он сообщил: «{}».", s[0].trim_end_matches([':', '!'])),
            lines(s),
        );
    }
    finding(
        "quilt_solver",
        "Моды сборки не подходят друг к другу".into(),
        format!(
            "Quilt не нашёл сочетания, с которым запустились бы {}. Обновите их или выключите по одному.",
            names(&who)
        ),
        lines(s),
    )
}
