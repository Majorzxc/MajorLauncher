//! Анализатор ошибок (раздел 5.8 ТЗ). Читает вывод игры во время игры и
//! после неё, отчёт о падении (`crash-reports/`) и отчёт Java о падении
//! (`hs_err_pid*.log`), сверяет строки с правилами и говорит человеческим
//! языком, что случилось, кто виноват и что сделать.
//!
//! Правила — данные (`rules.json`, встроены в лаунчер; этап 7.2 — обновление
//! с GitHub). Их два вида:
//!
//! - `rules` сверяются с каждой строкой: «не хватает мода», «кончилась память».
//!   Критическое правило не срабатывает на строках INFO и WARN — с ними игра
//!   справилась сама;
//! - `causes` сверяются только с исключением, из-за которого игра упала (отчёт
//!   о падении и записи лога о падении, см. [`crash`]).
//!
//! Виновник — по прямым указаниям в логе («provided by 'мод'», «from mod …»)
//! или по стеку вызовов: какому моду принадлежит упавший код. Не уверены —
//! так и говорим: ложное обвинение хуже честного «не знаю».
//!
//! Уровни: критическое — сразу на экран; предупреждение — в список проблем
//! сборки и сводку после игры; остальное — шум, его видно только в логе.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::mods::Action;

mod crash;
mod quilt;

use crash::{Blame, Block, Owner, Reader, Throwable, blame, owner_of_class};

/// Встроенные правила.
const BUILTIN: &str = include_str!("rules.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    Warning,
}

/// Чей класс назван в исключении (`{class}`, `{class2}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum About {
    /// Игры или загрузчика: мод собран под другую версию.
    Game,
    /// Другого мода сборки (`{other}`): версии не подходят друг к другу.
    Mod,
    /// Такого кода в сборке нет совсем.
    Missing,
}

/// Правило. Лаунчер 1.0.0 новых полей не знает и пропускает их.
#[derive(Debug, Clone, Deserialize)]
struct RuleDef {
    id: String,
    level: Severity,
    /// Быстрая проверка: строка должна содержать хоть одну из подстрок.
    any: Vec<String>,
    /// Уточнение и захват имён (`mod`, `dep`, `depid`, `name` …).
    #[serde(default)]
    regex: Option<String>,
    title: String,
    text: String,
    /// То же, когда виновника назвать нельзя.
    #[serde(default)]
    plain_title: Option<String>,
    #[serde(default)]
    plain_text: Option<String>,
    #[serde(default)]
    actions: Vec<String>,
    /// Учитывать только при падении игры (иначе это обычный шум модов).
    #[serde(default)]
    crash_only: bool,
    /// Пропустить, если захваченное имя — id мода сборки (например, пак
    /// ресурсов, встроенный в мод, — это шум мода, а не пак игрока).
    #[serde(default)]
    skip_if_mod: Option<String>,
    /// Узнав строку, не проверять её следующими правилами (частный случай
    /// стоит раньше общего).
    #[serde(default)]
    exclusive: bool,
    /// Склеивать находки с одной и той же зависимостью у разных модов.
    #[serde(default)]
    group_by: Option<String>,
    /// Верить и строкам уровня INFO и WARN (вывод самой Java своего уровня
    /// не имеет).
    #[serde(default)]
    any_level: bool,
    /// Предупреждать, только если встретилось не меньше раз.
    #[serde(default)]
    min_count: u32,
    /// Из всех совпадений показать одно — с наибольшим таким числом.
    #[serde(default)]
    max_by: Option<String>,
    /// Общие слова («мод упал при запуске»): молчит, если есть точная причина.
    #[serde(default)]
    weak: bool,
    /// Показывать после причины падения, а не перед ней.
    #[serde(default)]
    late: bool,
    /// Только для лаунчера 1.0.0: дальше то же самое точнее делают `causes`.
    #[serde(default)]
    legacy: bool,
    /// Условие для `causes`: чей класс назван в исключении.
    #[serde(default)]
    about: Option<About>,
}

#[derive(Debug, Deserialize)]
struct RuleFile {
    version: u32,
    rules: Vec<RuleDef>,
    /// Причины падения: сверяются с исключением, уронившим игру.
    #[serde(default)]
    causes: Vec<RuleDef>,
}

struct Rule {
    def: RuleDef,
    re: Option<Regex>,
}

impl Rule {
    fn new(def: RuleDef) -> Result<Rule> {
        let re = match &def.regex {
            Some(r) => Some(Regex::new(r).map_err(|e| {
                Error::Other(format!("правило «{}»: неверный шаблон: {e}", def.id))
            })?),
            None => None,
        };
        if def.any.is_empty() {
            return Err(Error::Other(format!(
                "правило «{}» без подстрок для быстрой проверки",
                def.id
            )));
        }
        Ok(Rule { def, re })
    }

    /// Подходит ли текст; захваченные имена.
    fn check(&self, text: &str) -> Option<BTreeMap<String, String>> {
        if !self.def.any.iter().any(|s| text.contains(s.as_str())) {
            return None;
        }
        let Some(re) = &self.re else {
            return Some(BTreeMap::new());
        };
        let c = re.captures(text)?;
        Some(
            re.capture_names()
                .flatten()
                .filter_map(|n| {
                    c.name(n)
                        .map(|m| (n.to_string(), m.as_str().trim().to_string()))
                })
                .collect(),
        )
    }
}

/// Набор правил.
pub struct Rules {
    pub version: u32,
    list: Vec<Rule>,
    causes: Vec<Rule>,
}

impl Rules {
    /// Встроенные правила (всегда разбираются — проверено тестом).
    pub fn builtin() -> Arc<Rules> {
        Arc::new(Self::parse(BUILTIN).expect("встроенные правила разбираются"))
    }

    /// Правила из JSON. Неверное регулярное выражение — ошибка всего файла:
    /// лучше остаться на прежних правилах, чем молча потерять одно.
    pub fn parse(json: &str) -> Result<Rules> {
        let file: RuleFile = serde_json::from_str(json)
            .map_err(|e| Error::Other(format!("правила анализатора не разбираются: {e}")))?;
        let build = |list: Vec<RuleDef>| list.into_iter().map(Rule::new).collect::<Result<_>>();
        Ok(Rules {
            version: file.version,
            list: build(file.rules)?,
            causes: build(file.causes)?,
        })
    }
}

/// Сколько примеров строк хранить на находку и сколько разных исключений.
const EXAMPLES: usize = 3;
const MAX_BLOCKS: usize = 64;
/// Через сколько секунд ошибка уже не считается причиной падения: игра жила
/// дальше.
const STALE_SECS: u32 = 300;
/// Без отчёта и записи о падении последняя ошибка — лишь подозрение, и
/// только если она была прямо перед концом лога.
const LAST_SECS: u32 = 30;
/// Сколько ошибок мода за игру — уже повод сказать игроку.
const MOD_ERRORS: u32 = 5;

/// Совпадение правила.
#[derive(Debug, Clone)]
struct Hit {
    rule: usize,
    caps: BTreeMap<String, String>,
    count: u32,
    lines: Vec<String>,
    /// Время последнего совпадения.
    time: Option<u32>,
}

/// Примеры строк без повторов.
fn example(lines: &mut Vec<String>, line: &str) {
    if lines.len() < EXAMPLES && !lines.iter().any(|l| l == line) {
        lines.push(line.to_string());
    }
}

/// Сколько секунд прошло между записями лога; полночь учтена.
fn elapsed(from: Option<u32>, to: Option<u32>) -> Option<u32> {
    const DAY: u32 = 24 * 3600;
    let d = (to? + DAY - from? % DAY) % DAY;
    // Записи разных потоков бывают чуть не по порядку.
    Some(if d > DAY / 2 { 0 } else { d })
}

/// Разбор потока строк: во время игры строки идут по одной.
pub struct Analyzer {
    rules: Arc<Rules>,
    /// Ключ — правило и захваченные имена: одинаковые ошибки складываются.
    hits: Vec<Hit>,
    reader: Reader,
    blocks: Vec<Block>,
    /// Лог говорит о падении игры.
    crashed: bool,
}

impl Analyzer {
    pub fn new(rules: Arc<Rules>) -> Self {
        Self {
            rules,
            hits: Vec::new(),
            reader: Reader::default(),
            blocks: Vec::new(),
            crashed: false,
        }
    }

    /// Ещё одна строка вывода игры или файла.
    pub fn line(&mut self, line: &str) {
        let trimmed = line.trim_end();
        let prefix = crash::prefix(trimmed);
        if let Some(b) = self.reader.line(trimmed, prefix.as_ref()) {
            self.keep(b);
        }
        if let Some(p) = &prefix {
            // Игра закрылась сама — значит, пережила прежние ошибки.
            if p.message == "Stopping!" {
                self.crashed = false;
            }
            if crash::is_chat(p.message) {
                return;
            }
        }
        self.crashed |= self.reader.fatal;
        let quiet = self.reader.level.quiet();
        for (i, rule) in self.rules.list.iter().enumerate() {
            let def = &rule.def;
            if def.legacy || (quiet && def.level == Severity::Critical && !def.any_level) {
                continue;
            }
            let Some(caps) = rule.check(trimmed) else {
                continue;
            };
            match self.hits.iter_mut().find(|h| h.rule == i && h.caps == caps) {
                Some(h) => {
                    h.count += 1;
                    h.time = self.reader.time;
                    example(&mut h.lines, trimmed);
                }
                None => self.hits.push(Hit {
                    rule: i,
                    caps,
                    count: 1,
                    lines: vec![trimmed.to_string()],
                    time: self.reader.time,
                }),
            }
            if def.exclusive {
                break;
            }
        }
    }

    /// Целый текст (лог, отчёт о падении).
    pub fn text(&mut self, text: &str) {
        for l in text.lines() {
            self.line(l);
        }
        self.flush();
    }

    /// Лог говорит, что игра упала (а не закрылась сама).
    pub fn crashed(&self) -> bool {
        self.crashed
    }

    fn flush(&mut self) {
        if let Some(b) = self.reader.finish() {
            self.keep(b);
        }
    }

    /// Запомнить исключение; одинаковые складываются, чтобы ошибка каждого
    /// кадра не вытеснила остальные.
    fn keep(&mut self, b: Block) {
        if let Some(i) = self.blocks.iter().position(|x| x.same(&b)) {
            let mut old = self.blocks.remove(i);
            old.count += 1;
            old.time = b.time;
            old.fatal |= b.fatal;
            if b.level.error() {
                old.level = b.level;
            }
            self.blocks.push(old);
            return;
        }
        if self.blocks.len() == MAX_BLOCKS {
            let i = self.blocks.iter().position(|b| !b.fatal).unwrap_or(0);
            self.blocks.remove(i);
        }
        self.blocks.push(b);
    }

    /// Итог разбора. `crash` — игра упала; `report` — отчёт о падении
    /// (`crash-reports/…txt`), если он появился за эту игру; `index` — моды
    /// сборки, чтобы назвать виновника и предложить действие.
    pub fn finish(
        mut self,
        crash: bool,
        report: Option<&CrashReport>,
        index: &ModIndex,
    ) -> Analysis {
        self.flush();
        if let Some(r) = report {
            let mut more = Analyzer::new(self.rules.clone());
            more.text(&r.text);
            for mut h in more.hits {
                if !self
                    .hits
                    .iter()
                    .any(|x| x.rule == h.rule && x.caps == h.caps)
                {
                    h.time = None;
                    self.hits.push(h);
                }
            }
        }
        // Критические находки: место в списке, общие ли это слова, находка.
        let mut found: Vec<((u8, usize), bool, Finding)> = Vec::new();
        let mut warnings = Vec::new();
        let end = self.reader.time;
        for h in &group(&self.hits, &self.rules, index) {
            let rule = &self.rules.list[h.rule].def;
            if rule.crash_only && !crash {
                continue;
            }
            if let Some(cap) = &rule.skip_if_mod
                && h.caps.get(cap).is_some_and(|v| index.known(v).is_some())
            {
                continue;
            }
            let f = render(rule, h, index);
            // Без падения «критическое» правило — предупреждение: игра
            // справилась, но игроку стоит знать. То же, если после этой
            // ошибки игра ещё долго шла.
            let stale = elapsed(h.time, end).is_some_and(|s| s > STALE_SECS);
            if rule.level == Severity::Critical && crash && !stale {
                found.push((((rule.late as u8) * 2, h.rule), rule.weak, f));
            } else if h.count >= rule.min_count {
                warnings.push(f);
            }
        }

        let evidence = self.evidence(report);
        if crash {
            // Мод, на котором остановился загрузчик, — на случай, если стек
            // никого не назовёт.
            let hint = found
                .iter()
                .find(|(_, weak, _)| *weak)
                .and_then(|(_, _, f)| f.culprit.as_ref())
                .map(|c| c.id.clone());
            if let Some((weak, f)) = self.cause(&evidence, hint.as_deref(), index) {
                found.push(((1, 0), weak, f));
            }
        }
        // Quilt остановился из-за модов: до самой игры дело не дошло, и его
        // собственный отчёт точнее всего остального.
        let quilt = report.map_or_else(Vec::new, |r| quilt::findings(&r.text, index));
        if crash && !quilt.is_empty() {
            found = quilt
                .into_iter()
                .enumerate()
                .map(|(i, f)| ((0, i), false, f))
                .collect();
        }
        found.sort_by_key(|(rank, _, _)| *rank);
        if found.iter().any(|(_, weak, _)| !weak) {
            found.retain(|(_, weak, _)| !weak);
        } else {
            found.truncate(1);
        }
        let mut critical = merge(found.into_iter().map(|(_, _, f)| f).collect());
        // Упала, а правила не узнали причину — главное из отчёта о падении.
        if crash && critical.is_empty() {
            critical.push(fallback(&evidence, self.last_error(), report, index));
        }
        for f in &mut critical {
            if f.culprit.as_ref().is_some_and(|c| index.off(&c.id)) {
                f.text.push_str(" Сейчас этот мод уже выключен.");
            }
        }

        // Ошибки модов во время игры (исключения на уровне ERROR) — по
        // одному предупреждению на мод. Единичные ошибки есть почти в каждой
        // игре с модами — о них молчим.
        let mut by_mod: BTreeMap<String, (u32, &str)> = BTreeMap::new();
        for b in self.blocks.iter().filter(|b| b.level.error() && !b.fatal) {
            // Голый Throwable — не ошибка: так моды печатают, откуда их позвали.
            if b.root().starts_with("java.lang.Throwable") {
                continue;
            }
            if let Some(m) = blame(&b.chain, index).filter(|m| m.sure) {
                by_mod.entry(m.id).or_insert((0, b.root())).0 += b.count;
            }
        }
        let known: HashSet<String> = critical
            .iter()
            .chain(&warnings)
            .filter_map(|f| f.culprit.as_ref().map(|c| c.id.clone()))
            .collect();
        for (id, (count, header)) in by_mod {
            if count < MOD_ERRORS || known.contains(&id) {
                continue;
            }
            let name = index.name(&id);
            warnings.push(Finding {
                rule: "mod_error".into(),
                severity: Severity::Warning,
                title: format!("Мод «{name}» выдавал ошибки во время игры"),
                text: format!(
                    "{} в логе. Игра не упала, но часть функций мода могла не сработать. Если что-то ведёт себя странно — обновите мод.",
                    times(count)
                ),
                culprit: Some(index.culprit(&id)),
                actions: index.update_action(&id).into_iter().collect(),
                count,
                lines: vec![header.to_string()],
            });
        }
        let mut warnings = merge(warnings);
        warnings.sort_by_key(|f| std::cmp::Reverse(f.count));
        Analysis {
            critical,
            warnings,
            crash_report: report.map(|r| r.file.clone()),
            rules_version: self.rules.version,
        }
    }

    /// Исключения, из-за которых игра упала: каждое — причина, а его
    /// последнее звено — первопричина.
    fn evidence<'a>(&'a self, report: Option<&'a CrashReport>) -> Vec<&'a [Throwable]> {
        let main: &[Throwable] = report.map_or(&[], |r| &r.chain);
        let mut out = Vec::new();
        if !main.is_empty() {
            out.push(main);
        }
        // Загрузчик пишет в отчёт только «мод не загрузился: такая-то
        // ошибка», а её причина остаётся в логе.
        let quoted: Vec<&str> = main
            .iter()
            .flat_map(|t| &t.details)
            .map(|d| d.trim())
            .filter(|d| d.len() > 20 && d.contains(": "))
            .collect();
        let latest = || self.blocks.iter().rev();
        out.extend(
            latest()
                .filter(|b| b.chain.iter().any(|t| quoted.contains(&t.header.as_str())))
                .map(|b| b.chain.as_slice()),
        );
        out.extend(latest().filter(|b| b.fatal).map(|b| b.chain.as_slice()));
        out
    }

    /// Последняя ошибка перед самым концом лога. Причиной она не доказана:
    /// ошибки есть и в здоровых играх.
    fn last_error(&self) -> Option<&[Throwable]> {
        let b = self.blocks.iter().rev().find(|b| b.level.error())?;
        elapsed(b.time, self.reader.time)
            .is_none_or(|s| s <= LAST_SECS)
            .then_some(b.chain.as_slice())
    }
    /// Причина падения по правилам `causes`: первопричина важнее обёрток.
    /// Первым — общие ли это слова.
    fn cause(
        &self,
        evidence: &[&[Throwable]],
        hint: Option<&str>,
        index: &ModIndex,
    ) -> Option<(bool, Finding)> {
        let mut weak = None;
        for chain in evidence {
            for t in chain.iter().rev() {
                let text = t.message();
                for rule in &self.rules.causes {
                    if rule.def.weak && weak.is_some() {
                        continue;
                    }
                    let Some(caps) = rule.check(&text) else {
                        continue;
                    };
                    let Some(f) = explain(&rule.def, caps, chain, t, hint, index) else {
                        continue;
                    };
                    if !rule.def.weak {
                        return Some((false, f));
                    }
                    weak = Some(f);
                }
            }
        }
        weak.map(|f| (true, f))
    }
}

/// Полное имя класса внутри сообщения.
static CLASS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:[A-Za-z_$][\w$]*[./]){2,}[\w$]+").expect("шаблон класса"));

/// Находка по причине падения: чей код упал и с чем он не сошёлся.
/// `None` — условие правила (`about`) не выполнено.
fn explain(
    rule: &RuleDef,
    mut caps: BTreeMap<String, String>,
    chain: &[Throwable],
    at: &Throwable,
    hint: Option<&str>,
    index: &ModIndex,
) -> Option<Finding> {
    let stack = blame(chain, index);
    // Мод назван прямо — в самой ошибке или по классу из неё.
    let named = caps
        .get("mod")
        .map(|m| index.known(m).unwrap_or_else(|| m.to_lowercase()))
        .or_else(|| match owner_of_class(caps.get("culprit")?, index) {
            Owner::Mod(m) => Some(m),
            _ => None,
        })
        // Файл правок мода обычно назван его id: `examplemod.mixins.json`.
        .or_else(|| {
            caps.get("config")?
                .split('.')
                .find_map(|p| index.by_slug(p))
        });
    let sure = match (&named, &stack, hint) {
        (Some(_), _, _) => true,
        (None, Some(b), _) => b.sure,
        (None, None, hint) => hint.is_some(),
    };
    let id = named
        .or_else(|| stack.as_ref().map(|b| b.id.clone()))
        .or_else(|| hint.map(str::to_string));

    // Классы названы прямо или есть где-то в сообщении.
    let detail = caps.get("detail").map_or("", String::as_str);
    let owners: Vec<Owner> = ["class", "class2"]
        .iter()
        .filter_map(|c| caps.get(*c).map(String::as_str))
        .chain(CLASS.find_iter(detail).map(|m| m.as_str()))
        .map(|c| match owner_of_class(c, index) {
            Owner::Nobody => owner_in_message(c, &at.header, index),
            known => known,
        })
        .collect();
    let other = owners.iter().find_map(|o| match o {
        Owner::Mod(m) if Some(m) != id.as_ref() => Some(m.clone()),
        _ => None,
    });
    match rule.about {
        None => {}
        Some(About::Game) if owners.contains(&Owner::Game) => {}
        Some(About::Mod) if other.is_some() && id.is_some() => {}
        Some(About::Missing) if owners.first() == Some(&Owner::Nobody) => {}
        Some(_) => return None,
    }
    for c in ["class", "class2"] {
        if let Some(v) = caps.get_mut(c) {
            *v = v.replace('/', ".");
        }
    }
    // Версия классов Java → версия Java: 65 → 21.
    if let Some(v) = caps.get("classver").and_then(|v| v.parse::<u32>().ok()) {
        caps.insert("java".into(), v.saturating_sub(44).to_string());
    }
    if let Some(o) = &other {
        caps.insert("other".into(), o.clone());
    }
    let named_title = sure && id.is_some();
    if let Some(m) = &id {
        caps.insert("mod".into(), m.clone());
    }
    let pick = |own: &str, plain: &Option<String>| match plain {
        Some(p) if !named_title => fill(p, &caps, index),
        _ => fill(own, &caps, index),
    };
    let title = pick(&rule.title, &rule.plain_title);
    let mut text = pick(&rule.text, &rule.plain_text);
    if let Some(m) = id.as_ref().filter(|_| !named_title) {
        text.push_str(&maybe(m, index));
    } else if other.is_none() {
        text.push_str(&company(stack.as_ref(), id.as_deref(), index));
    }
    let mut actions = Vec::new();
    for a in &rule.actions {
        match (a.as_str(), &id, &other) {
            ("update_mod", Some(m), _) => actions.extend(index.update_action(m)),
            ("disable_mod", Some(m), _) => actions.extend(index.disable_action(m)),
            ("update_other", _, Some(m)) => actions.extend(index.update_action(m)),
            ("disable_other", _, Some(m)) => actions.extend(index.disable_action(m)),
            _ => actions.extend(plain_action(a)),
        }
    }
    Some(Finding {
        rule: rule.id.clone(),
        severity: rule.level,
        title,
        text,
        culprit: id.map(|m| index.culprit(&m)),
        actions,
        count: 1,
        lines: proof(at),
    })
}

/// Java сама пишет, чей класс: «… is in module sodium@0.9.2 of loader …».
/// Нужно, когда пакет есть сразу у нескольких модов.
fn owner_in_message(class: &str, message: &str, index: &ModIndex) -> Owner {
    message
        .split_once(&format!("{class} is in module "))
        .and_then(|(_, rest)| rest.split(['@', ' ']).next())
        .and_then(|id| index.by_id(id))
        .map_or(Owner::Nobody, Owner::Mod)
}

/// Строки, по которым узнали причину: само исключение и верх стека.
fn proof(t: &Throwable) -> Vec<String> {
    let mut out = vec![t.header.clone()];
    out.extend(t.details.iter().take(2).cloned());
    // Без хвоста « ~[mod.jar:?] {}»: он длинный и ничего не говорит.
    out.extend(
        t.frames
            .iter()
            .take(2)
            .map(|f| format!("at {}", f.split(" ~[").next().unwrap_or(f))),
    );
    out.truncate(EXAMPLES);
    out
}

/// Виновник под вопросом.
fn maybe(id: &str, index: &ModIndex) -> String {
    format!(
        " Возможно, дело в моде «{}»: он есть в цепочке вызовов, но упал не его код. Попробуйте обновить или выключить его.",
        index.name(id)
    )
}

/// Кто ещё участвовал в упавшем коде: моды часто ломают друг друга.
fn company(stack: Option<&Blame>, id: Option<&str>, index: &ModIndex) -> String {
    let names: Vec<String> = stack
        .into_iter()
        .flat_map(|b| &b.others)
        .filter(|m| Some(m.as_str()) != id && !id.is_some_and(|i| index.requires(i, m)))
        .take(2)
        .map(|m| format!("«{}»", index.name(m)))
        .collect();
    match names.len() {
        0 => String::new(),
        _ => format!(
            " В той же ошибке {} {}: возможно, моды не поладили друг с другом.",
            if names.len() == 1 {
                "участвует"
            } else {
                "участвуют"
            },
            names.join(" и ")
        ),
    }
}

/// Причину правила не узнали: говорим, что знаем, и не обвиняем зря.
fn fallback(
    evidence: &[&[Throwable]],
    last: Option<&[Throwable]>,
    report: Option<&CrashReport>,
    index: &ModIndex,
) -> Finding {
    let stack = evidence.iter().find_map(|c| blame(c, index));
    let named = report.and_then(|r| r.suspects.iter().find_map(|s| index.known(s)));
    let (id, sure) = match (&stack, named) {
        (Some(b), _) if b.sure => (Some(b.id.clone()), true),
        // Forge сам назвал подозреваемого.
        (_, Some(m)) => (Some(m), false),
        (Some(b), None) => (Some(b.id.clone()), false),
        (None, None) => (None, false),
    };
    let (title, text) = match &id {
        Some(m) if sure => (
            format!("Игра упала — похоже, из-за мода «{}»", index.name(m)),
            format!(
                "Ошибка случилась в коде этого мода. Обновите его; если обновления нет — выключите.{}",
                company(stack.as_ref(), id.as_deref(), index)
            ),
        ),
        Some(m) => (
            format!("Игра упала — возможно, из-за мода «{}»", index.name(m)),
            "Точной причины в логе нет: упал код самой игры, а этот мод был рядом. Попробуйте обновить или выключить его. Не поможет — дело не в нём.".to_string(),
        ),
        None => {
            let mut t = String::from("Точную причину по логу определить не удалось.");
            if let Some(d) = report.and_then(|r| r.description.as_deref()) {
                t.push_str(&format!(" Игра сообщила: «{d}»."));
            }
            let mixed: Vec<String> = report
                .into_iter()
                .flat_map(|r| &r.mixed)
                .filter(|m| index.known(m).is_some())
                .take(4)
                .map(|m| format!("«{}»", index.name(m)))
                .collect();
            if !mixed.is_empty() {
                t.push_str(&format!(
                    " Упавший код игры меняли моды: {}.",
                    mixed.join(", ")
                ));
            }
            // Ни отчёта, ни записи о падении: последнюю ошибку показываем,
            // но не обвиняем.
            if evidence.is_empty()
                && let Some(b) = last.and_then(|c| blame(c, index)).filter(|b| b.sure)
            {
                t.push_str(&format!(
                    " Последней перед закрытием была ошибка мода «{}», но она могла и не уронить игру.",
                    index.name(&b.id)
                ));
            }
            ("Игра упала, причина не ясна".to_string(), t)
        }
    };
    let mut actions = Vec::new();
    if let Some(m) = &id {
        actions.extend(index.update_action(m));
        actions.extend(index.disable_action(m));
    }
    Finding {
        rule: UNKNOWN.into(),
        severity: Severity::Critical,
        title,
        text,
        culprit: id.map(|m| index.culprit(&m)),
        actions,
        count: 1,
        lines: evidence
            .first()
            .copied()
            .or(last)
            .and_then(|c| c.last())
            .map(proof)
            .unwrap_or_default(),
    }
}

/// Находка «правила причину не узнали».
pub const UNKNOWN: &str = "unknown";

/// Одинаковые находки (тот же мод, разные строки лога) — одной.
fn merge(list: Vec<Finding>) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::new();
    for f in list {
        match out.iter_mut().find(|x| x.title == f.title) {
            Some(x) => {
                x.count += f.count;
                for l in &f.lines {
                    example(&mut x.lines, l);
                }
            }
            None => out.push(f),
        }
    }
    out
}

fn times(n: u32) -> String {
    let (d, h) = (n % 10, n % 100);
    let w = if (2..=4).contains(&d) && !(12..=14).contains(&h) {
        "раза"
    } else {
        "раз"
    };
    format!("{n} {w}")
}

/// Название мода из строки или по его id.
fn mod_name(caps: &BTreeMap<String, String>, index: &ModIndex) -> String {
    match caps.get("name") {
        Some(n) => n.clone(),
        None => caps.get("mod").map(|m| index.name(m)).unwrap_or_default(),
    }
}

/// Склеить находки одного правила с одной зависимостью у разных модов:
/// «нужен fabric-api» у шести модов — одна находка со списком модов
/// (`{mods}`), без выключения каждого по отдельности.
fn group(hits: &[Hit], rules: &Rules, index: &ModIndex) -> Vec<Hit> {
    let mut out: Vec<Hit> = Vec::new();
    let mut seen: HashMap<(usize, String), usize> = HashMap::new();
    for h in hits {
        let def = &rules.list[h.rule].def;
        if let Some(cap) = &def.max_by {
            let size = |h: &Hit| h.caps.get(cap).and_then(|v| v.parse::<u64>().ok());
            match out.iter_mut().find(|x| x.rule == h.rule) {
                Some(x) => {
                    if size(h) > size(x) {
                        x.caps = h.caps.clone();
                    }
                    x.count += h.count;
                    x.time = h.time;
                    for l in &h.lines {
                        example(&mut x.lines, l);
                    }
                }
                None => out.push(h.clone()),
            }
            continue;
        }
        let Some(key_cap) = &def.group_by else {
            out.push(h.clone());
            continue;
        };
        let key = h.caps.get(key_cap).cloned().unwrap_or_default();
        let name = mod_name(&h.caps, index);
        match seen.get(&(h.rule, key.clone())) {
            Some(&i) => {
                let g = &mut out[i];
                g.count += h.count;
                let list = g.caps.entry("mods".into()).or_default();
                if !list.split(", ").any(|n| n == name) {
                    list.push_str(", ");
                    list.push_str(&name);
                    g.caps.insert("grouped".into(), "1".into());
                }
                for l in &h.lines {
                    example(&mut g.lines, l);
                }
            }
            None => {
                let mut h = h.clone();
                h.caps.insert("mods".into(), name);
                seen.insert((h.rule, key), out.len());
                out.push(h);
            }
        }
    }
    out
}

static MAVEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([\[(])\s*([^,\[\]()]*?)\s*(?:(,)\s*([^,\[\]()]*?)\s*)?([\])])$")
        .expect("шаблон диапазона")
});

/// Диапазон версий человеческим языком: `[1.21.1,)` → «1.21.1 или новее».
fn human_range(range: &str) -> String {
    let Some(c) = MAVEN.captures(range.trim()) else {
        // Fabric пишет словами: «version 0.6.0 or later», «any version».
        return range
            .replace(" or later", " или новее")
            .replace(" or earlier", " или старее")
            .replace("any version between ", "версия от ")
            .replace("any version", "любая версия")
            .replace("version ", "версия ")
            .replace(" (inclusive)", "")
            .replace(" (exclusive)", " (не включая)")
            .replace(" and ", " до ");
    };
    let get = |i: usize| c.get(i).map_or("", |m| m.as_str());
    let (from, to, exact) = (get(2), get(4), get(3).is_empty());
    match (from.is_empty(), to.is_empty()) {
        _ if exact || (from == to && !from.is_empty()) => from.to_string(),
        (false, true) if get(1) == "[" => format!("{from} или новее"),
        (false, true) => format!("новее {from}"),
        (true, false) if get(5) == "]" => format!("{to} или старее"),
        (true, false) => format!("старее {to}"),
        (false, false) if get(5) == "]" => format!("от {from} до {to}"),
        (false, false) => format!("от {from}, но старее {to}"),
        (true, true) => "любая".into(),
    }
}

/// Подставить захваченные имена в текст правила: `{mod}` → название мода.
fn fill(template: &str, caps: &BTreeMap<String, String>, index: &ModIndex) -> String {
    let mut out = template.to_string();
    for (k, v) in caps {
        let shown = match k.as_str() {
            "mod" | "depid" | "other" => index.name(v),
            "want" => human_range(v),
            _ => v.clone(),
        };
        out = out.replace(&format!("{{{k}}}"), &shown);
    }
    // Не захватилось — не оставлять «{mod}» в тексте.
    out.replace(" «{mod}»", "")
        .replace("{mod}", "мод")
        .replace("  ", " ")
}

/// Кнопка, которой не нужен мод.
fn plain_action(name: &str) -> Option<Action> {
    match name {
        "memory" => Some(Action::Memory),
        "optimize" => Some(Action::Optimize),
        "driver" => Some(Action::Driver),
        "open_backups" => Some(Action::Backups),
        _ => None,
    }
}

fn render(rule: &RuleDef, h: &Hit, index: &ModIndex) -> Finding {
    let grouped = h.caps.contains_key("grouped");
    let culprit_id = if grouped {
        None
    } else {
        h.caps
            .get("mod")
            .and_then(|m| index.known(m).or(Some(m.clone())))
    };
    let dep = h
        .caps
        .get("dep")
        .or(h.caps.get("depid"))
        .cloned()
        .unwrap_or_default();
    let (title, text) = if grouped {
        (
            format!("Модам нужен «{dep}», а его нет"),
            format!(
                "Без «{dep}» не запустятся: {}. {}",
                h.caps.get("mods").cloned().unwrap_or_default(),
                if index.enable_action(&dep).is_some()
                    || h.caps
                        .get("depid")
                        .is_some_and(|d| index.enable_action(d).is_some())
                {
                    "Он есть в сборке, но выключен — включите его."
                } else {
                    "Скачайте его из каталога."
                }
            ),
        )
    } else {
        (
            fill(&rule.title, &h.caps, index),
            fill(&rule.text, &h.caps, index),
        )
    };
    let mut f = Finding {
        rule: rule.id.clone(),
        severity: rule.level,
        title,
        text,
        culprit: culprit_id.as_ref().map(|m| index.culprit(m)),
        actions: Vec::new(),
        count: h.count,
        lines: h.lines.clone(),
    };
    for a in &rule.actions {
        match a.as_str() {
            "disable_mod" => f
                .actions
                .extend(culprit_id.as_ref().and_then(|m| index.disable_action(m))),
            "update_mod" => f
                .actions
                .extend(culprit_id.as_ref().and_then(|m| index.update_action(m))),
            "disable_dep" => f
                .actions
                .extend(h.caps.get("depid").and_then(|m| index.disable_action(m))),
            "find_dep" => {
                // Зависимость в сборке есть, но выключена — включить её;
                // есть обновление — обновить.
                let ids = [h.caps.get("depid"), h.caps.get("dep")];
                let ready = ids
                    .iter()
                    .flatten()
                    .find_map(|d| index.enable_action(d).or_else(|| index.update_action(d)));
                match ready {
                    Some(a) => f.actions.push(a),
                    None => {
                        if let Some(dep) = h.caps.get("dep").or(h.caps.get("depid")) {
                            f.actions.push(Action::Search { query: dep.clone() });
                        }
                    }
                }
            }
            other => f.actions.extend(plain_action(other)),
        }
    }
    f
}

/// Что анализатор нашёл.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    /// Одна фраза: что случилось.
    pub title: String,
    /// Почему и что делать.
    pub text: String,
    pub culprit: Option<Culprit>,
    /// Кнопки решений.
    pub actions: Vec<Action>,
    /// Сколько раз встретилось.
    pub count: u32,
    /// Строки лога, по которым узнали, — их подсвечивает «Подробнее».
    pub lines: Vec<String>,
}

/// Виновник.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Culprit {
    /// id мода из его описания.
    pub id: String,
    pub name: String,
    /// Файл в сборке; `None` — такого мода в сборке нет (например, это
    /// недостающая зависимость).
    pub file: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Analysis {
    pub critical: Vec<Finding>,
    pub warnings: Vec<Finding>,
    /// Имя файла отчёта о падении (в `crash-reports/`).
    pub crash_report: Option<String>,
    pub rules_version: u32,
}

/// Отчёт о падении игры (`crash-reports/crash-….txt`).
#[derive(Debug, Clone, Default)]
pub struct CrashReport {
    pub file: String,
    pub text: String,
    pub description: Option<String>,
    /// Первопричина: последнее «Caused by» главного исключения.
    pub exception: Option<String>,
    /// Моды, которых сам отчёт называет подозреваемыми («Suspected Mods»).
    pub suspects: Vec<String>,
    /// Моды, менявшие упавший код игры («(from mod x)» в «Mixins in
    /// Stacktrace»). Это не вина: Fabric API и Lithium есть там почти всегда.
    pub mixed: Vec<String>,
    /// Главное исключение и его причины.
    chain: Vec<Throwable>,
}

impl CrashReport {
    pub fn parse(file: &str, text: &str) -> Self {
        let chain = crash::report_chain(text);
        let mut r = CrashReport {
            file: file.to_string(),
            text: text.to_string(),
            exception: chain.last().map(|t| t.header.clone()),
            chain,
            ..Default::default()
        };
        let add = |list: &mut Vec<String>, id: &str| {
            let id = id.trim();
            if !id.is_empty() && !id.contains(' ') && !list.iter().any(|x| x == id) {
                list.push(id.to_string());
            }
        };
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let l = l.trim();
            if r.description.is_none()
                && let Some(d) = l.strip_prefix("Description:")
            {
                r.description = Some(d.trim().to_string());
            }
            if l.starts_with("Suspected Mod") {
                // Forge: «Suspected Mod(s): Iris (iris), Version: 1.7»;
                // NeoForge — списком ниже. Под модом бывает его стек.
                let list = lines[i + 1..].iter().take_while(|t| t.starts_with('\t'));
                for t in std::iter::once(&lines[i]).chain(list) {
                    if t.trim_start().starts_with("at ") {
                        continue;
                    }
                    for part in t.split(',') {
                        if let Some(open) = part.rfind('(')
                            && let Some(len) = part[open..].find(')')
                        {
                            let id = &part[open + 1..open + len];
                            // «Suspected Mod(s)» — это «s», а не мод.
                            if !part[..open].trim_end().ends_with("Mod") {
                                add(&mut r.suspects, id);
                            }
                        }
                    }
                }
            }
            if let Some(pos) = l.find("(from mod ") {
                add(&mut r.mixed, l[pos + 10..].trim_end_matches(')'));
            }
        }
        r
    }
}

/// Самый свежий отчёт о падении в папке игры, появившийся после `since`
/// (секунды с 1970 года).
pub fn find_crash_report(game_dir: &Path, since: u64) -> Option<CrashReport> {
    let newest = newest_file(&game_dir.join("crash-reports"), since, |n| {
        n.ends_with(".txt")
    })
    .or_else(|| {
        newest_file(game_dir, since, |n| {
            n.starts_with("hs_err_pid") && n.ends_with(".log")
        })
    })?;
    read_report(&newest)
}

fn read_report(path: &Path) -> Option<CrashReport> {
    let text = std::fs::read(path).ok()?;
    // Отчёт может быть огромным (список модов, модулей) — нам хватит начала.
    let text = String::from_utf8_lossy(&text[..text.len().min(2 * 1024 * 1024)]).to_string();
    let name = path.file_name()?.to_string_lossy().to_string();
    Some(CrashReport::parse(&name, &text))
}

fn newest_file(dir: &Path, since: u64, want: impl Fn(&str) -> bool) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| want(&e.file_name().to_string_lossy()))
        .filter_map(|e| {
            let t = e
                .metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs();
            (t + 2 >= since).then(|| (t, e.path()))
        })
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

/// Моды сборки для анализатора: id → файл и название, пакеты → id,
/// обновления — чтобы предложить «Обновить мод».
#[derive(Debug, Clone, Default)]
pub struct ModIndex {
    mods: HashMap<String, ModRef>,
    /// id (и вложенных модов) → главный id мода. Библиотек, которые лежат
    /// сразу в нескольких модах, здесь нет: чья из них упала, не узнать.
    owners: HashMap<String, String>,
    /// То же по id без знаков препинания: так мод подписывает свои методы.
    slugs: HashMap<String, String>,
    /// Имя файла строчными → главный id.
    files: HashMap<String, String>,
    /// Пакет (`com.example.mod`) → id мода. Пакеты, которые есть сразу у
    /// нескольких модов (общие библиотеки внутри jar), выкинуты.
    packages: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct ModRef {
    pub name: String,
    pub file: String,
    pub enabled: bool,
    pub update: Option<(String, String)>,
    /// id модов, без которых этот не работает.
    pub requires: Vec<String>,
}

fn slug(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Имя (id, пакет, файл) → моды, которым оно принадлежит.
#[derive(Default)]
struct Names {
    enabled: HashMap<String, HashSet<String>>,
    disabled: HashMap<String, HashSet<String>>,
}

impl Names {
    fn add(&mut self, name: String, id: &str, enabled: bool) {
        let map = if enabled {
            &mut self.enabled
        } else {
            &mut self.disabled
        };
        map.entry(name).or_default().insert(id.to_string());
    }

    /// Оставить имена, у которых один хозяин. Выключенные моды — только если
    /// среди включённых такого имени нет: их называет лишь старый лог.
    fn single(mut self) -> HashMap<String, String> {
        self.disabled
            .retain(|name, _| !self.enabled.contains_key(name));
        self.enabled
            .into_iter()
            .chain(self.disabled)
            .filter(|(_, ids)| ids.len() == 1)
            .filter_map(|(name, ids)| Some((name, ids.into_iter().next()?)))
            .collect()
    }
}
impl ModIndex {
    /// Собрать по сведениям о модах сборки (без сети).
    pub fn new(mut entries: Vec<(Vec<String>, ModRef, Vec<String>)>) -> Self {
        // Включённые — первыми: выключенная старая версия мода не должна
        // заслонить ту, с которой игра шла.
        entries.sort_by_key(|(_, r, _)| !r.enabled);
        let mut mods = HashMap::new();
        let (mut owners, mut packages, mut files) =
            (Names::default(), Names::default(), Names::default());
        // Мод и сам бывает вложен в другой: главный — отдельный файл.
        let tops: HashSet<String> = entries
            .iter()
            .filter_map(|(ids, _, _)| ids.first().map(|m| m.to_lowercase()))
            .collect();
        for (ids, r, list) in entries {
            let Some(main) = ids.first().map(|m| m.to_lowercase()) else {
                continue;
            };
            for id in ids.iter().map(|i| i.to_lowercase()) {
                mods.entry(id.clone()).or_insert_with(|| r.clone());
                if id == main || !tops.contains(&id) {
                    owners.add(id, &main, r.enabled);
                }
            }
            for p in list {
                packages.add(p, &main, r.enabled);
            }
            let file = r.file.to_lowercase();
            files.add(
                file.trim_end_matches(".disabled").to_string(),
                &main,
                r.enabled,
            );
        }
        let owners = owners.single();
        let mut packages: Vec<(String, String)> = packages.single().into_iter().collect();
        // Длинные пакеты — первыми: точнее.
        packages.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        Self {
            slugs: owners
                .iter()
                .map(|(id, main)| (slug(id), main.clone()))
                .collect(),
            mods,
            owners,
            files: files.single(),
            packages,
        }
    }
    /// Такой мод есть в сборке — вернуть его id в общем виде.
    pub fn known(&self, id: &str) -> Option<String> {
        let id = id.to_lowercase();
        self.mods.contains_key(&id).then_some(id)
    }

    /// Мод, которому принадлежит id (свой или вложенный).
    fn by_id(&self, id: &str) -> Option<String> {
        self.owners.get(&id.to_lowercase()).cloned()
    }

    /// Мод по подписи его метода в коде игры (`onlylettersanddigits`).
    fn by_slug(&self, id: &str) -> Option<String> {
        self.slugs.get(&slug(id)).cloned()
    }

    /// Мод по имени jar: NeoForge пишет его в каждом кадре стека.
    fn by_file(&self, file: &str) -> Option<String> {
        self.files.get(&file.to_lowercase()).cloned()
    }

    /// Нужен ли моду другой мод (по его описанию).
    fn requires(&self, id: &str, dep: &str) -> bool {
        self.mods.get(id).is_some_and(|m| {
            m.requires
                .iter()
                .any(|r| r.eq_ignore_ascii_case(dep) || self.by_id(r).as_deref() == Some(dep))
        })
    }

    /// Мод по полному имени класса (`com.example.mod.Thing`).
    pub fn by_class(&self, class: &str) -> Option<String> {
        self.packages
            .iter()
            .find(|(p, _)| class.starts_with(p.as_str()) && class[p.len()..].starts_with('.'))
            .map(|(_, id)| id.clone())
    }

    /// Мод ещё в сборке, но уже выключен: так бывает при разборе старого лога.
    fn off(&self, id: &str) -> bool {
        self.mods.get(id).is_some_and(|m| !m.enabled)
    }

    pub fn name(&self, id: &str) -> String {
        self.mods
            .get(&id.to_lowercase())
            .map_or_else(|| id.to_string(), |m| m.name.clone())
    }

    pub fn culprit(&self, id: &str) -> Culprit {
        let m = self.mods.get(&id.to_lowercase());
        Culprit {
            id: id.to_lowercase(),
            name: m.map_or_else(|| id.to_string(), |m| m.name.clone()),
            file: m.map(|m| m.file.clone()),
        }
    }

    pub fn disable_action(&self, id: &str) -> Option<Action> {
        let m = self.mods.get(&id.to_lowercase())?;
        m.enabled.then(|| Action::Disable {
            file: m.file.clone(),
        })
    }

    /// Мод есть в сборке, но выключен — «Включить».
    pub fn enable_action(&self, id: &str) -> Option<Action> {
        let m = self.mods.get(&id.to_lowercase())?;
        (!m.enabled).then(|| Action::Enable {
            file: m.file.clone(),
        })
    }

    pub fn update_action(&self, id: &str) -> Option<Action> {
        let m = self.mods.get(&id.to_lowercase())?;
        let (version_id, _) = m.update.clone()?;
        Some(Action::Update {
            version_id,
            file: m.file.clone(),
        })
    }
}

/// Индекс модов сборки: сведения из jar и обновления из кэша (без сети).
pub async fn index(
    dl: &crate::download::Downloader,
    data: &crate::paths::DataDir,
    build: &str,
) -> ModIndex {
    let local = {
        let (data, build) = (data.clone(), build.to_string());
        tokio::task::spawn_blocking(move || crate::mods::local(&data, &build))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default()
    };
    let updates: HashMap<String, (String, String)> = crate::mods::report(dl, data, build, false)
        .await
        .map(|r| {
            r.mods
                .into_iter()
                .filter_map(|m| m.update.map(|u| (m.file, (u.version_id, u.version_number))))
                .collect()
        })
        .unwrap_or_default();
    ModIndex::new(
        local
            .into_iter()
            .map(|l| {
                let ids: Vec<String> = l
                    .meta
                    .mods
                    .iter()
                    .map(|m| m.id.clone())
                    .chain(l.meta.provides.iter().cloned())
                    .collect();
                let name = l
                    .meta
                    .mods
                    .first()
                    .map_or_else(|| l.file.clone(), |m| m.name.clone());
                let requires = l
                    .meta
                    .mods
                    .iter()
                    .flat_map(|m| &m.depends)
                    .filter(|d| d.kind == crate::modmeta::DepKind::Required)
                    .map(|d| d.id.clone())
                    .collect();
                let r = ModRef {
                    name,
                    file: l.file.clone(),
                    enabled: l.enabled,
                    update: updates.get(&l.file).cloned(),
                    requires,
                };
                (ids, r, l.meta.packages.clone())
            })
            .collect(),
    )
}
/// Разбор последней игры сборки: его показывает вкладка «Логи» и значок на
/// плитке (`cache/problems/<сборка>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    /// Секунды с 1970 года — когда закончилась игра.
    pub at: u64,
    pub analysis: Analysis,
    /// Игра упала (а не закрылась сама).
    #[serde(default)]
    pub crashed: bool,
    /// Ответ ИИ-разбора по этой игре.
    #[serde(default)]
    pub ai: Option<crate::ai::Answer>,
}

fn session_path(data: &crate::paths::DataDir, build: &str) -> Option<PathBuf> {
    // Только имя папки — из окна не должно прийти «../».
    (!build.is_empty() && !build.contains(['/', '\\']) && !build.contains(".."))
        .then(|| data.cache().join("problems").join(format!("{build}.json")))
}

pub fn save_session(data: &crate::paths::DataDir, build: &str, analysis: &Analysis, crashed: bool) {
    write_session(
        data,
        build,
        &Session {
            at: crate::builds::now(),
            analysis: analysis.clone(),
            crashed,
            ai: None,
        },
    );
}

/// Запомнить ответ ИИ у последней игры.
pub fn save_answer(data: &crate::paths::DataDir, build: &str, answer: &crate::ai::Answer) {
    if let Some(mut s) = last_session(data, build) {
        s.ai = Some(answer.clone());
        write_session(data, build, &s);
    }
}

fn write_session(data: &crate::paths::DataDir, build: &str, session: &Session) {
    let Some(path) = session_path(data, build) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, serde_json::to_vec(session).expect("сериализуется"));
}

pub fn last_session(data: &crate::paths::DataDir, build: &str) -> Option<Session> {
    read_session(&session_path(data, build)?)
}

/// Правила до версии 2 ошибались: винили драйвер и «недостающий код» при
/// любом падении и ругали моды за выключенную совместимость. Записанное ими
/// не показываем.
const WRONG_BEFORE_2: &[&str] = &["driver_crash", "class_missing", "mixin_target_missing"];

fn read_session(path: &Path) -> Option<Session> {
    let mut s: Session = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if s.analysis.rules_version < 2 {
        let good = |f: &Finding| !WRONG_BEFORE_2.contains(&f.rule.as_str());
        s.analysis.critical.retain(good);
        s.analysis.warnings.retain(good);
    }
    Some(s)
}

/// Сколько проблем было в последней игре у каждой сборки.
pub fn problem_counts(data: &crate::paths::DataDir) -> HashMap<String, usize> {
    let Ok(dir) = std::fs::read_dir(data.cache().join("problems")) else {
        return HashMap::new();
    };
    dir.flatten()
        .filter_map(|e| {
            let name = e
                .file_name()
                .to_string_lossy()
                .strip_suffix(".json")?
                .to_string();
            let s = read_session(&e.path())?;
            let n = s.analysis.critical.len() + s.analysis.warnings.len();
            (n > 0).then_some((name, n))
        })
        .collect()
}

/// Разобрать файл лога сборки по кнопке «Разобрать» (`logs/…`,
/// `crash-reports/…`). Путь проверяет `content::log_path`.
pub async fn analyze_file(
    dl: &crate::download::Downloader,
    data: &crate::paths::DataDir,
    build: &str,
    file: &str,
) -> Result<Analysis> {
    let game = data.instance(build);
    let path = crate::content::log_path(&game, file)?;
    let name = path
        .file_name()
        .map_or(file.to_string(), |n| n.to_string_lossy().to_string());
    let index = index(dl, data, build).await;
    let mut a = Analyzer::new(remote::current(data));
    if file.starts_with("crash-reports") {
        let report = read_report(&path).ok_or_else(|| {
            Error::Other(format!("отчёт «{name}» не читается: файл пропал или занят"))
        })?;
        return Ok(a.finish(true, Some(&report), &index));
    }
    let text = crate::content::read_log(&game, file)?.text;
    a.text(&text);
    // Лог упавшей игры: причина — в отчёте, который игра записала тогда же.
    let crashed = a.crashed();
    let report = crashed
        .then(|| report_of_log(&game, &path, &text, a.reader.time))
        .flatten();
    Ok(a.finish(crashed, report.as_ref(), &index))
}

static REPORT_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"crash report with UUID ([0-9a-f-]{36})").expect("шаблон номера отчёта")
});
static REPORT_NAME: LazyLock<Regex> = LazyLock::new(|| {
    // У Quilt после секунд ещё доли: `crash-…_22.34.59.8610-quilt_loader.txt`.
    Regex::new(r"^crash-(\d{4}-\d\d-\d\d)_(\d\d)\.(\d\d)\.(\d\d)(?:\.\d+)?-")
        .expect("шаблон имени отчёта")
});

/// Отчёт о падении к этому логу: по номеру из лога, по имени файла в нём или
/// по времени — отчёт пишется в последние секунды игры.
fn report_of_log(game: &Path, log: &Path, text: &str, end: Option<u32>) -> Option<CrashReport> {
    let ids: Vec<&str> = REPORT_ID
        .captures_iter(text)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    let log_name = log.file_name()?.to_string_lossy().to_string();
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(game.join("crash-reports"))
        .ok()?
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .filter(|(n, _)| n.ends_with(".txt"))
        .collect();
    // В имени — дата и время: свежие первыми.
    files.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((_, p)) = files.iter().find(|(n, _)| text.contains(n.as_str())) {
        return read_report(p);
    }
    files.into_iter().take(50).find_map(|(name, path)| {
        let c = REPORT_NAME.captures(&name)?;
        let n = |i: usize| c[i].parse::<u32>().unwrap_or(0);
        let at = n(2) * 3600 + n(3) * 60 + n(4);
        let apart = elapsed(Some(at), end)?.max(elapsed(end, Some(at))?);
        let same_day = if log_name.starts_with("latest") {
            // У лога без даты в имени — по времени файлов.
            let (a, b) = (modified(&path)?, modified(log)?);
            a.duration_since(b)
                .unwrap_or_else(|e| e.duration())
                .as_secs()
                <= 120
        } else {
            log_name.starts_with(&c[1])
        };
        if !same_day || apart > 60 {
            return None;
        }
        let r = read_report(&path)?;
        // Номер есть — он решает: рядом могло упасть и второе окно игры.
        let known = ids.is_empty()
            || !r.text.contains("Crash Report UUID")
            || ids.iter().any(|id| r.text.contains(id));
        known.then_some(r)
    })
}
pub mod remote;

#[cfg(test)]
mod tests;
