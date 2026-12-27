//! Кнопка «Оптимизировать» (раздел 5.7 ТЗ, переделана по замечанию автора
//! 26.12.2026). Сначала [`preview`] ничего не меняет и честно говорит, что
//! изменится, зачем и чего ждать; игрок снимает лишнее, и [`run`] делает
//! только выбранное. Перед этим всегда сохраняется снапшот — всё откатывается
//! одним действием. FPS не вырос — [`advice`] проверяет частые причины.
//!
//! Правило текстов: не обещать. Прирост зависит от ПК и сборки, поэтому у
//! каждого пункта сказано, на что он влияет, а на что — нет.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::builds::{Builds, Instance, Loader, Patch};
use crate::catalog::{self, Target};
use crate::config::GameSettings;
use crate::download::Downloader;
use crate::error::Result;
use crate::health::{self, Hardware, gb};
use crate::install::Event;
use crate::modrinth::ProjectType;
use crate::mods;
use crate::options::{self, Group, Profile};
use crate::paths::DataDir;
use crate::snapshots;

/// Что отмечено в окне «Оптимизировать» сразу. По умолчанию — как в ТЗ: всё
/// полезное включено, настройки графики (меняют привычное игроку) и замер
/// FPS — выключены.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptimizeSettings {
    #[serde(default = "yes")]
    pub hardware: bool,
    #[serde(default = "yes")]
    pub mods: bool,
    #[serde(default = "yes")]
    pub memory: bool,
    #[serde(default = "yes")]
    pub gpu: bool,
    #[serde(default = "yes")]
    pub system: bool,
    #[serde(default)]
    pub graphics: bool,
    #[serde(default)]
    pub fps: bool,
    /// Игрок уже видел объяснение, что делает кнопка (до 1.1).
    #[serde(default)]
    pub intro_seen: bool,
}

fn yes() -> bool {
    true
}

impl Default for OptimizeSettings {
    fn default() -> Self {
        Self {
            hardware: true,
            mods: true,
            memory: true,
            gpu: true,
            system: true,
            graphics: false,
            fps: false,
            intro_seen: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Можно сделать — ждёт решения игрока.
    Planned,
    /// Сделано.
    Done,
    /// Сделать нечего или нельзя — почему, в тексте.
    Skipped,
    /// Сведения и советы, которые лаунчер сам не исправит.
    Info,
    /// Не получилось.
    Failed,
}

/// На что влияет пункт. Обещать FPS там, где его не будет, нельзя.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// Может поднять FPS.
    Fps,
    /// Меньше рывков, средний FPS тот же.
    Smooth,
    /// Меньше памяти.
    Memory,
    /// Быстрее запуск.
    Load,
    /// Картинка красивее, FPS может стать меньше.
    Look,
    /// Ни на что из этого.
    None,
}

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    /// Имя пункта: по нему окно включает и выключает его.
    pub id: String,
    pub title: String,
    pub state: State,
    pub text: String,
    pub effect: Effect,
    /// Чего ждать: что это даст и чего не даст.
    pub expect: String,
    /// Отмечен ли в окне сразу.
    pub on: bool,
}

fn step(id: &str, title: impl Into<String>, state: State, text: impl Into<String>) -> Step {
    Step {
        id: id.into(),
        title: title.into(),
        state,
        text: text.into(),
        effect: Effect::None,
        expect: String::new(),
        on: true,
    }
}

impl Step {
    fn expect(mut self, effect: Effect, text: impl Into<String>) -> Self {
        self.effect = effect;
        self.expect = text.into();
        self
    }

    fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub steps: Vec<Step>,
    /// Снапшот «перед оптимизацией» — для кнопки «Откатить».
    pub snapshot: String,
}

/// Оптимизаторы: slug на Modrinth, название, что он делает, на что влияет и
/// чего от него ждать. Только проверенные и безопасные — без модов, меняющих
/// игру.
struct Candidate {
    slug: &'static str,
    title: &'static str,
    why: &'static str,
    effect: Effect,
    expect: &'static str,
}

const SODIUM: Candidate = Candidate {
    slug: "sodium",
    title: "Sodium",
    why: "рисует мир другим, более быстрым способом",
    effect: Effect::Fps,
    expect: "Главный шанс поднять FPS. Насколько — зависит от ПК: бывает много, бывает почти незаметно, если игра упирается в процессор.",
};
const EMBEDDIUM: Candidate = Candidate {
    slug: "embeddium",
    title: "Embeddium",
    why: "то же, что Sodium, но для Forge",
    effect: Effect::Fps,
    expect: SODIUM.expect,
};
const COMMON: &[Candidate] = &[
    Candidate {
        slug: "ferrite-core",
        title: "FerriteCore",
        why: "хранит одинаковые данные игры один раз",
        effect: Effect::Memory,
        expect: "Игре нужно меньше памяти. FPS не вырастет, если памяти и так хватало.",
    },
    Candidate {
        slug: "modernfix",
        title: "ModernFix",
        why: "убирает лишнюю работу при запуске",
        effect: Effect::Load,
        expect: "Сборка быстрее запускается, особенно большая. На FPS почти не влияет.",
    },
    Candidate {
        slug: "immediatelyfast",
        title: "ImmediatelyFast",
        why: "быстрее рисует интерфейс, надписи и частицы",
        effect: Effect::Fps,
        expect: "Заметно там, где на экране много надписей, карт и частиц. На пустом месте разницы не будет.",
    },
    Candidate {
        slug: "entityculling",
        title: "Entity Culling",
        why: "не рисует мобов и сундуки, скрытых за стенами",
        effect: Effect::Fps,
        expect: "Помогает на фермах, складах и в деревнях. В чистом поле разницы не будет.",
    },
];
const FABRIC_ONLY: &[Candidate] = &[
    Candidate {
        slug: "lithium",
        title: "Lithium",
        why: "ускоряет расчёты мира, мобов и механизмов",
        effect: Effect::Smooth,
        expect: "Меньше рывков в одиночной игре. На чужом сервере эти расчёты делает сервер, поэтому там не поможет.",
    },
    Candidate {
        slug: "dynamic-fps",
        title: "Dynamic FPS",
        why: "замедляет игру, пока она свёрнута",
        effect: Effect::None,
        expect: "ПК свободнее, когда вы в другом окне. В самой игре FPS не изменится.",
    },
];

/// Что делать: ничего (только рассказать) или выбранные пункты.
#[derive(Clone, Copy)]
enum Mode<'a> {
    Preview,
    Run(Option<&'a [String]>),
}

impl Mode<'_> {
    fn dry(self) -> bool {
        matches!(self, Mode::Preview)
    }

    /// Пункт нужен: в рассказе — все, при работе — выбранные игроком, а
    /// без выбора — включённые в настройках.
    fn wants(self, id: &str, by_default: bool) -> bool {
        match self {
            Mode::Preview => true,
            Mode::Run(Some(chosen)) => chosen.iter().any(|c| c == id),
            Mode::Run(None) => by_default,
        }
    }
}

/// Рассказать, что изменится, ничего не меняя.
pub async fn preview(
    dl: &Downloader,
    data: &DataDir,
    build: &str,
    opts: &OptimizeSettings,
    game: &GameSettings,
) -> Result<Vec<Step>> {
    let quiet = |_: Event| {};
    steps(
        dl,
        data,
        build,
        opts,
        game,
        Mode::Preview,
        &quiet,
        &|_: &str| {},
    )
    .await
}

/// Сделать выбранные пункты (`None` — включённые в настройках). `stage` —
/// подписи шагов для окна.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    dl: &Downloader,
    data: &DataDir,
    build: &str,
    opts: &OptimizeSettings,
    game: &GameSettings,
    chosen: Option<&[String]>,
    progress: &(dyn Fn(Event) + Sync),
    stage: &(dyn Fn(&str) + Sync),
) -> Result<Report> {
    check(data, build)?;
    stage("Сохраняем снапшот");
    let snapshot = {
        let (data, build) = (data.clone(), build.to_string());
        tokio::task::spawn_blocking(move || {
            snapshots::take(&data, &build, "перед оптимизацией", false)
        })
        .await
        .map_err(|e| crate::Error::Other(e.to_string()))??
    };
    let steps = steps(
        dl,
        data,
        build,
        opts,
        game,
        Mode::Run(chosen),
        progress,
        stage,
    )
    .await?;
    Ok(Report {
        steps,
        snapshot: snapshot.id,
    })
}

/// Сборка, которую можно оптимизировать.
fn check(data: &DataDir, build: &str) -> Result<Instance> {
    let instance = Builds::new(data.clone()).get(build)?;
    if instance.quick {
        return Err(crate::Error::Other(
            "«Быструю игру» не оптимизируют: в ней нет модов и своих настроек — сделайте сборку"
                .into(),
        ));
    }
    Ok(instance)
}

#[allow(clippy::too_many_arguments)]
async fn steps(
    dl: &Downloader,
    data: &DataDir,
    build: &str,
    opts: &OptimizeSettings,
    game: &GameSettings,
    mode: Mode<'_>,
    progress: &(dyn Fn(Event) + Sync),
    stage: &(dyn Fn(&str) + Sync),
) -> Result<Vec<Step>> {
    let instance = check(data, build)?;
    let mut steps = Vec::new();

    stage("Определяем железо");
    let hw = tokio::task::spawn_blocking(health::hardware)
        .await
        .map_err(|e| crate::Error::Other(e.to_string()))?;
    if opts.hardware {
        steps.push(step("hardware", "Железо", State::Info, describe(&hw)));
    }

    stage("Подбираем оптимизаторы");
    steps.extend(optimizers(dl, data, build, &instance, opts.mods, mode, progress).await);

    if mode.wants("memory", opts.memory) {
        stage("Подбираем память");
        steps.push(memory(data, build, game, &hw, opts, mode)?);
    }
    if mode.wants("gpu", opts.gpu) {
        steps.push(gpu(data, &hw, mode).on(opts.gpu));
    }
    if opts.system {
        steps.extend(system(&hw));
    }
    if mode.wants("graphics", opts.graphics) {
        stage("Настраиваем графику");
        steps.push(graphics(data, build, &hw, opts.hardware, mode).on(opts.graphics));
    }
    Ok(steps)
}

fn describe(hw: &Hardware) -> String {
    let mut parts = Vec::new();
    if let Some(cpu) = &hw.cpu {
        parts.push(format!("{cpu} ({} потоков)", hw.cores));
    }
    if let Some(t) = hw.ram_total_mb {
        let free = hw
            .ram_free_mb
            .map(|f| format!(", свободно {}", gb(f)))
            .unwrap_or_default();
        parts.push(format!("память {}{free}", gb(t)));
    }
    let gpus: Vec<String> = hw
        .gpus
        .iter()
        .map(|g| {
            let kind = if g.discrete {
                ""
            } else {
                " (встроенная)"
            };
            format!("{}{kind}", g.name)
        })
        .collect();
    if !gpus.is_empty() {
        parts.push(format!("видеокарта {}", gpus.join(" и ")));
    }
    if hw.laptop {
        parts.push("ноутбук".into());
    }
    parts.join("; ")
}

/// Оптимизаторы, совместимые со сборкой и её модами.
async fn optimizers(
    dl: &Downloader,
    data: &DataDir,
    build: &str,
    instance: &Instance,
    by_default: bool,
    mode: Mode<'_>,
    progress: &(dyn Fn(Event) + Sync),
) -> Vec<Step> {
    let (loader, version) = (instance.loader, &instance.version);

    let mut list: Vec<&Candidate> = vec![if loader == Loader::Forge {
        &EMBEDDIUM
    } else {
        &SODIUM
    }];
    list.extend(COMMON);
    if matches!(loader, Loader::Fabric | Loader::Quilt) {
        list.extend(FABRIC_ONLY);
    }
    list.retain(|c| mode.wants(c.slug, by_default));
    if list.is_empty() {
        return Vec::new();
    }
    if loader == Loader::Vanilla {
        return vec![step(
            "mods",
            "Оптимизаторы",
            State::Skipped,
            "сборка без загрузчика модов — оптимизаторы ставятся на Fabric, Quilt, Forge или NeoForge (сменить загрузчик — в настройках сборки)",
        )];
    }
    // Что уже стоит: проекты Modrinth и имена файлов (OptiFine не с Modrinth).
    // Не узнали — не ставим ничего: рядом с OptiFine Sodium сломал бы игру.
    let report = match mods::report(dl, data, build, true).await {
        Ok(r) => r,
        Err(e) => {
            return vec![step(
                "mods",
                "Оптимизаторы",
                State::Failed,
                format!("не поставлены: не удалось проверить моды сборки ({e})"),
            )];
        }
    };
    let installed: HashSet<String> = report
        .mods
        .iter()
        .filter_map(|m| m.modrinth.as_ref().map(|k| k.project_id.clone()))
        .collect();
    let files: Vec<String> = report
        .mods
        .iter()
        .map(|m| format!("{} {}", m.file, m.name).to_lowercase())
        .collect();
    let has_file = |needle: &str| files.iter().any(|f| f.contains(needle));

    let mut steps = Vec::new();
    // Движок отрисовки — один: Sodium или Embeddium (Rubidium — его старое имя).
    let renderer = |c: &&Candidate| c.slug == SODIUM.slug || c.slug == EMBEDDIUM.slug;
    if list.iter().any(renderer) {
        if has_file("optifine") || has_file("optifabric") {
            steps.push(step(
                "sodium",
                "Sodium",
                State::Skipped,
                "в сборке OptiFine — Sodium и Embeddium с ним несовместимы",
            ));
            list.retain(|c| !renderer(c));
        } else if has_file("sodium") || has_file("embeddium") || has_file("rubidium") {
            steps.push(step(
                "sodium",
                "Движок отрисовки",
                State::Skipped,
                "уже стоит (Sodium, Embeddium или Rubidium)",
            ));
            list.retain(|c| !renderer(c));
        }
    }

    let target = Target::Build { id: build.into() };
    let mut versions: Vec<String> = Vec::new();
    let mut planned: Vec<&Candidate> = Vec::new();
    for c in list {
        let mut found = catalog::plan(dl, data, &target, ProjectType::Mod, c.slug, None)
            .await
            .map(|p| (c, p));
        // У NeoForge до 1.20.6 Sodium нет — его место занимает Embeddium.
        if found.is_err() && c.slug == SODIUM.slug && loader == Loader::NeoForge {
            found = catalog::plan(dl, data, &target, ProjectType::Mod, EMBEDDIUM.slug, None)
                .await
                .map(|p| (&EMBEDDIUM, p));
        }
        let (shown, plan) = match found {
            Ok(found) => found,
            // «Нет версии» было бы неправдой: мы её не узнали. И спрашивать про
            // остальные незачем — каждый ждал бы ответа впустую.
            Err(e) if e.is_down() => {
                steps.push(step(
                    "mods",
                    "Оптимизаторы",
                    State::Failed,
                    "Modrinth не отвечает, поэтому неизвестно, что можно поставить. Проверьте интернет и откройте это окно снова",
                ));
                break;
            }
            Err(_) => {
                steps.push(step(
                    c.slug,
                    c.title,
                    State::Skipped,
                    format!("нет версии под {version} {}", loader.title()),
                ));
                continue;
            }
        };
        let main = plan.items.iter().find(|i| !i.dependency);
        let already = plan
            .present
            .iter()
            .any(|p| p.eq_ignore_ascii_case(shown.title))
            || main.is_some_and(|m| m.replaces.is_some() || installed.contains(&m.project_id))
            || (main.is_none() && plan.missing.is_empty());
        if already {
            steps.push(step(c.slug, shown.title, State::Skipped, "уже стоит"));
            continue;
        }
        if !plan.conflicts.is_empty() {
            steps.push(step(
                c.slug,
                shown.title,
                State::Skipped,
                format!("несовместим с {}", plan.conflicts.join(", ")),
            ));
            continue;
        }
        if mode.dry() {
            let with: Vec<&str> = plan
                .items
                .iter()
                .filter(|i| i.dependency)
                .map(|i| i.title.as_str())
                .collect();
            let text = if with.is_empty() {
                shown.why.to_string()
            } else {
                format!("{}. Поставится вместе с {}", shown.why, with.join(", "))
            };
            steps.push(
                step(c.slug, shown.title, State::Planned, text)
                    .expect(shown.effect, shown.expect)
                    .on(by_default),
            );
            continue;
        }
        for i in &plan.items {
            if !versions.contains(&i.version_id) {
                versions.push(i.version_id.clone());
            }
        }
        planned.push(shown);
    }
    if versions.is_empty() {
        return steps;
    }
    match catalog::install(dl, data, &target, ProjectType::Mod, &versions, progress).await {
        Ok(_) => {
            steps.extend(planned.into_iter().map(|c| {
                step(c.slug, c.title, State::Done, "поставлен").expect(c.effect, c.expect)
            }));
            // Поставить — ещё не всё: игра должна запускаться. Появился запрет,
            // которого не было, — говорим сразу, а не при запуске.
            if let Ok(after) = mods::report(dl, data, build, false).await {
                for text in new_blocks(&report, &after) {
                    steps.push(step(
                        "check",
                        "Проверка после установки",
                        State::Failed,
                        format!("{text} Если так не запустится, нажмите «Откатить»."),
                    ));
                }
            }
        }
        Err(e) => steps.push(step(
            "mods",
            "Оптимизаторы",
            State::Failed,
            format!("не скачались: {e}"),
        )),
    }
    steps
}

/// Запреты запуска, которых до установки не было.
fn new_blocks(before: &mods::Report, after: &mods::Report) -> Vec<String> {
    let old: HashSet<&str> = before.blocking().iter().map(|i| i.text.as_str()).collect();
    after
        .blocking()
        .iter()
        .filter(|i| !old.contains(i.text.as_str()))
        .map(|i| i.text.clone())
        .collect()
}

/// Память под число модов и ОЗУ — в настройки сборки.
fn memory(
    data: &DataDir,
    build: &str,
    game: &GameSettings,
    hw: &Hardware,
    opts: &OptimizeSettings,
    mode: Mode,
) -> Result<Step> {
    let builds = Builds::new(data.clone());
    let instance = builds.get(build)?;
    let mods = count_mods(data, build);
    let know_hw = opts.hardware;
    let total = know_hw.then_some(hw.ram_total_mb).flatten();
    let wanted = health::recommended_memory_mb(&instance, mods, total);
    let now = health::allocated_mb(&instance, game);
    let gb = |mb: u32| health::gb(mb as u64);
    let why = match total {
        Some(t) => format!("{}, в ПК {}", health::mods_word(mods), gb(t as u32)),
        None => format!(
            "{}; железо не определялось — с запасом на ПК с 8 ГБ",
            health::mods_word(mods)
        ),
    };
    // Только прибавляем: урезать работающую память — не оптимизация. Убавляем,
    // лишь если выделено опасно много (Windows остаётся меньше 1,5 ГБ).
    let too_much = total.is_some_and(|t| now as u64 + 1536 > t);
    if now >= wanted && !too_much {
        return Ok(step(
            "memory",
            "Память",
            State::Skipped,
            format!("{} — хватает ({why}; нужно около {})", gb(now), gb(wanted)),
        ));
    }
    let state = if mode.dry() {
        State::Planned
    } else {
        let mut settings = instance.settings.clone();
        settings.memory_mb = Some(wanted);
        builds.update(
            build,
            Patch {
                settings: Some(settings),
                ..Patch::default()
            },
        )?;
        State::Done
    };
    let low_free = hw
        .ram_free_mb
        .filter(|f| know_hw && (*f as u32) < wanted)
        .map(|f| {
            format!(
                ". Сейчас свободно только {} — закройте браузер и другие тяжёлые программы перед игрой",
                gb(f as u32)
            )
        })
        .unwrap_or_default();
    Ok(step(
        "memory",
        "Память",
        state,
        format!("{} вместо {} ({why}){low_free}", gb(wanted), gb(now)),
    )
    .expect(
        Effect::Smooth,
        if too_much {
            "Windows хватит памяти, и ПК перестанет подтормаживать. Средний FPS не вырастет."
        } else {
            "Меньше рывков и вылетов из-за нехватки памяти. Средний FPS не вырастет."
        },
    )
    .on(opts.memory))
}

/// Включённые моды в сборке.
fn count_mods(data: &DataDir, build: &str) -> usize {
    std::fs::read_dir(data.instance(build).join("mods"))
        .map(|d| {
            d.flatten()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .to_lowercase()
                        .ends_with(".jar")
                })
                .count()
        })
        .unwrap_or(0)
}

/// Ноутбук с двумя видеокартами — Java на отдельную.
fn gpu(data: &DataDir, hw: &Hardware, mode: Mode) -> Step {
    let make = |state, text: String| step("gpu", "Видеокарта", state, text);
    if !hw.hybrid() {
        return make(
            State::Skipped,
            "видеокарта одна — выбирать не из чего".into(),
        );
    }
    // На обычном ПК игра идёт на той видеокарте, к которой подключён монитор;
    // переключать нужно только ноутбуки.
    if !hw.laptop {
        return make(
            State::Skipped,
            "это не ноутбук — игра идёт на видеокарте, к которой подключён монитор".into(),
        );
    }
    let discrete = hw
        .gpus
        .iter()
        .find(|g| g.discrete)
        .map_or("отдельной", |g| g.name.as_str());
    if health::java_on_discrete(data) {
        return make(State::Skipped, format!("игра уже идёт на {discrete}"));
    }
    let no_java =
        "Java ещё не скачана — запустите сборку один раз и нажмите «Оптимизировать» снова";
    let done = format!(
        "Java лаунчера будет работать на {discrete}, а не на встроенной (как «Параметры Windows → Графика»)"
    );
    let expect = "Большая разница, если игра шла на встроенной видеокарте. Ноутбук будет сильнее греться и быстрее разряжаться.";
    if mode.dry() {
        return if health::java_executables(data).is_empty() {
            make(State::Skipped, no_java.into())
        } else {
            make(State::Planned, done).expect(Effect::Fps, expect)
        };
    }
    match health::prefer_discrete(data) {
        Ok(0) => make(State::Skipped, no_java.into()),
        Ok(_) => make(State::Done, done).expect(Effect::Fps, expect),
        Err(e) => make(State::Failed, e.to_string()),
    }
}

/// Видеокарты, чьим драйверам больше трёх лет.
fn old_drivers(hw: &Hardware) -> impl Iterator<Item = (&str, &str)> {
    let year = health::current_year();
    hw.gpus
        .iter()
        .filter(|g| g.discrete || hw.gpus.len() == 1)
        .filter_map(move |g| {
            let date = g.driver_date.as_deref()?;
            let old = date.get(..4)?.parse::<u64>().is_ok_and(|y| y + 3 < year);
            old.then_some((g.name.as_str(), date))
        })
}

/// Проверка системы: питание, драйвер, Java.
fn system(hw: &Hardware) -> Vec<Step> {
    let mut out = Vec::new();
    if hw.power_saver {
        out.push(step(
            "power",
            "Режим питания",
            State::Info,
            "включена «Экономия энергии» — переключите на «Сбалансированный» или «Высокая производительность» в настройках питания Windows",
        ));
    }
    for (name, date) in old_drivers(hw) {
        out.push(step(
            "driver",
            "Драйвер видеокарты",
            State::Info,
            format!("{name} — драйвер от {date}, ему больше трёх лет; новый иногда прибавляет FPS и чинит вылеты"),
        ));
    }
    if out.is_empty() {
        out.push(step(
            "system",
            "Система",
            State::Info,
            "в порядке: питание без экономии, драйвер видеокарты не старый",
        ));
    }
    out
}

/// Настройки графики под железо: название ПК и значения.
fn preset(hw: &Hardware) -> (&'static str, &'static [(&'static str, &'static str)]) {
    if hw.weak() {
        (
            "слабого ПК",
            &[
                ("renderDistance", "8"),
                ("simulationDistance", "6"),
                ("graphicsMode", "0"),
                ("renderClouds", "\"false\""),
                ("particles", "1"),
                ("entityShadows", "false"),
                ("biomeBlendRadius", "0"),
            ],
        )
    } else if hw.strong() {
        (
            "мощного ПК",
            &[
                ("renderDistance", "16"),
                ("simulationDistance", "10"),
                ("graphicsMode", "1"),
                ("particles", "0"),
                ("entityShadows", "true"),
                ("biomeBlendRadius", "2"),
            ],
        )
    } else {
        (
            "среднего ПК",
            &[
                ("renderDistance", "12"),
                ("simulationDistance", "8"),
                ("graphicsMode", "1"),
                ("renderClouds", "\"fast\""),
                ("particles", "1"),
                ("entityShadows", "true"),
                ("biomeBlendRadius", "1"),
            ],
        )
    }
}

/// Настройки игры в сборке, как они записаны в `options.txt`.
fn current_options(data: &DataDir, instance: &Instance) -> HashMap<String, String> {
    std::fs::read_to_string(crate::launch::home_dir(data, instance).join("options.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .collect()
}

/// Настройки графики под железо — в сборку (или в общий профиль, если
/// графика у игрока общая для всех сборок).
fn graphics(data: &DataDir, build: &str, hw: &Hardware, know_hw: bool, mode: Mode) -> Step {
    let make = |state, text: String| step("graphics", "Настройки графики", state, text);
    if !know_hw {
        return make(
            State::Skipped,
            "без определения железа подбирать графику вслепую не будем — включите «Определить железо»".into(),
        );
    }
    let (tier, preset) = preset(hw);
    let result = (|| -> Result<(String, Effect)> {
        let instance = Builds::new(data.clone()).get(build)?;
        let now = current_options(data, &instance);
        let far = |v: Option<&String>| v.and_then(|v| v.parse::<u32>().ok());
        let was = far(now.get("renderDistance"));
        let will: u32 = preset[0].1.parse().expect("число из набора");
        let summary = format!(
            "дальность {} чанков{}, {} — под {tier}",
            will,
            was.filter(|w| *w != will)
                .map(|w| format!(" вместо {w}"))
                .unwrap_or_default(),
            if preset[2].1 == "0" {
                "быстрая графика"
            } else {
                "детальная графика"
            }
        );
        // Дальность растёт — кадров станет меньше, так и говорим.
        let effect = if was.is_some_and(|w| will > w) {
            Effect::Look
        } else {
            Effect::Fps
        };
        let mut tmp = Profile {
            shared: Some(vec![Group::Graphics]),
            ..Profile::default()
        };
        for (k, v) in preset {
            tmp.set(k, v.trim_matches('"'))?;
        }
        let mut shared = Profile::load(data)?;
        // Графика общая для всех сборок — правим общий профиль, иначе он
        // перезапишет файл сборки при запуске.
        if !instance.settings.own_options && shared.is_shared(Group::Graphics) {
            if !mode.dry() {
                for (k, v) in &tmp.values {
                    shared.set(k, v)?;
                }
                shared.save(data)?;
            }
            return Ok((
                format!("{summary} (графика у вас общая — для всех сборок)"),
                effect,
            ));
        }
        let Some(v) = options::installed_version(data, &instance.version) else {
            return Err(crate::Error::Other(
                "сборка ещё не запускалась — нажмите «Оптимизировать» после первого запуска".into(),
            ));
        };
        if !mode.dry() {
            options::apply(&tmp, &crate::launch::home_dir(data, &instance), &v)?;
        }
        Ok((summary, effect))
    })();
    match result {
        Ok((text, effect)) => {
            let state = if mode.dry() {
                State::Planned
            } else {
                State::Done
            };
            make(state, text).expect(
                effect,
                match effect {
                    Effect::Look => "Видно будет дальше, но кадров станет меньше.",
                    _ => "Самый надёжный способ поднять FPS, но картинка станет проще.",
                },
            )
        }
        Err(e) => make(State::Skipped, e.to_string()),
    }
}

/// Почему FPS мог не вырасти и что с этим делать.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Advice {
    pub title: String,
    pub text: String,
    /// Лаунчер сам нашёл это в сборке или на ПК; иначе — общий совет.
    pub found: bool,
}

/// «FPS не вырос?»: частые причины. Что можно проверить — проверено, такие
/// причины идут первыми.
pub fn advice(data: &DataDir, build: &str, game: &GameSettings) -> Result<Vec<Advice>> {
    let instance = check(data, build)?;
    Ok(reasons(data, &instance, game, &health::hardware()))
}

fn reasons(data: &DataDir, instance: &Instance, game: &GameSettings, hw: &Hardware) -> Vec<Advice> {
    let mut out: Vec<Advice> = Vec::new();
    let mut add = |found: bool, title: &str, text: String| {
        out.push(Advice {
            title: title.into(),
            text,
            found,
        });
    };
    let now = current_options(data, instance);
    let number = |k: &str| now.get(k).and_then(|v| v.parse::<u32>().ok());
    let (tier, preset) = preset(hw);
    let limit = |k: &str| {
        preset
            .iter()
            .find(|(n, _)| *n == k)
            .and_then(|(_, v)| v.parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    };

    if now.get("enableVsync").is_some_and(|v| v == "true") {
        add(
            true,
            "Включена вертикальная синхронизация",
            "Игра не показывает больше кадров, чем частота монитора, обычно 60. Если FPS стоит ровно на этом числе, всё в порядке: быстрее он и не покажет. Выключается в настройках графики игры.".into(),
        );
    }
    // 260 в файле игры — «без ограничений».
    if let Some(n) = number("maxFps").filter(|n| *n < 260) {
        add(
            true,
            "Стоит ограничение кадров",
            format!(
                "В игре задано не больше {n} кадров в секунду. Выше этого числа FPS не поднимется, пока ограничение стоит."
            ),
        );
    }
    if let Some(pack) = shader_pack(&crate::launch::home_dir(data, instance)) {
        add(
            true,
            "Включены шейдеры",
            format!(
                "«{pack}» нагружает видеокарту сильнее всего остального вместе. Выключите шейдеры и сравните: если FPS вырос, дело в них. Возьмите набор полегче или с пометкой Lite."
            ),
        );
    }
    if let Some(n) = number("renderDistance").filter(|n| *n > limit("renderDistance")) {
        add(
            true,
            "Большая дальность прорисовки",
            format!(
                "Сейчас {n} чанков, а для {tier} разумно {}. Это самая тяжёлая настройка игры: каждый шаг вниз прибавляет кадры.",
                limit("renderDistance")
            ),
        );
    }
    if let Some(n) = number("simulationDistance").filter(|n| *n > limit("simulationDistance")) {
        add(
            true,
            "Большая дальность симуляции",
            format!(
                "Сейчас {n} чанков, разумно {}. Она нагружает процессор: в одиночной игре от неё рывки.",
                limit("simulationDistance")
            ),
        );
    }
    if hw.laptop && hw.hybrid() && !health::java_on_discrete(data) {
        add(
            true,
            "Игра может идти на встроенной видеокарте",
            "В ноутбуке две видеокарты, и отдельная для игры не выбрана. Отметьте пункт «Видеокарта» в «Оптимизировать».".into(),
        );
    }
    if hw.power_saver {
        add(
            true,
            "Включена экономия энергии",
            "Windows замедляет процессор и видеокарту. Подключите ноутбук к розетке и выберите в настройках питания «Сбалансированный» или «Высокая производительность».".into(),
        );
    }
    let need = u64::from(health::allocated_mb(instance, game));
    if let Some(free) = hw.ram_free_mb.filter(|f| *f < need) {
        add(
            true,
            "Мало свободной памяти",
            format!(
                "Свободно {}, а игре отдано {}. Windows начнёт сбрасывать память на диск, и появятся рывки. Закройте браузер и тяжёлые программы.",
                gb(free),
                gb(need)
            ),
        );
    }
    for (name, date) in old_drivers(hw) {
        add(
            true,
            "Старый драйвер видеокарты",
            format!("{name}: драйвер от {date}. Поставьте новый с сайта производителя."),
        );
    }
    if instance.loader == Loader::Vanilla {
        add(
            true,
            "Сборка без модов",
            "Главный прирост дают моды вроде Sodium, а в чистую игру их не поставить. Смените загрузчик в настройках сборки, например на Fabric.".into(),
        );
    }
    if hw.weak() {
        add(
            true,
            "ПК слабоват для этой сборки",
            "Моды могут не помочь, если не хватает самого железа. Уменьшите дальность прорисовки, поставьте быструю графику и уберите тяжёлые моды.".into(),
        );
    }

    add(
        false,
        "Сравнивайте честно",
        "FPS показывает F3 слева вверху. Смотрите его в одном и том же месте, в одно время суток и через минуту после входа: сразу после загрузки мира он всегда ниже.".into(),
    );
    add(
        false,
        "Перегрев",
        "Если FPS сначала хороший, а через 10–20 минут падает, процессор или видеокарта перегреваются и сбавляют скорость. Помогает чистка от пыли.".into(),
    );
    add(
        false,
        "Программы в фоне",
        "Запись видео, оверлеи Discord и Steam, браузер с видео и антивирус тоже забирают кадры."
            .into(),
    );
    add(
        false,
        "Ничего не помогло",
        "Нажмите «Откатить»: сборка вернётся к тому, что было до оптимизации. Лаунчер не волшебник: если игра упирается в железо, моды его не заменят.".into(),
    );
    out
}

/// Включённый набор шейдеров: Iris, Oculus или OptiFine.
fn shader_pack(home: &std::path::Path) -> Option<String> {
    let read = |rel: &str| -> HashMap<String, String> {
        std::fs::read_to_string(home.join(rel))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect()
    };
    for f in ["config/iris.properties", "config/oculus.properties"] {
        let p = read(f);
        if p.get("enableShaders").is_some_and(|v| v == "true")
            && let Some(name) = p.get("shaderPack").filter(|n| !n.is_empty())
        {
            return Some(name.clone());
        }
    }
    read("optionsshaders.txt")
        .remove("shaderPack")
        .filter(|n| !n.is_empty() && !matches!(n.as_str(), "OFF" | "(internal)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hw() -> Hardware {
        Hardware {
            ram_total_mb: Some(8192),
            ram_free_mb: Some(6000),
            cores: 4,
            cpu: None,
            gpus: vec![],
            laptop: false,
            power_saver: false,
        }
    }

    fn build(data: &DataDir) -> String {
        Builds::new(data.clone())
            .create(
                "Т",
                "1.21.1",
                crate::builds::LoaderChoice {
                    loader: Loader::Fabric,
                    version: Some("0.16.10".into()),
                },
                None,
            )
            .unwrap()
            .id
    }

    #[test]
    fn defaults_follow_tz() {
        let d = OptimizeSettings::default();
        assert!(d.hardware && d.mods && d.memory && d.gpu && d.system);
        assert!(!d.graphics && !d.fps && !d.intro_seen);
        let old: OptimizeSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old, d);
    }

    #[test]
    fn only_the_chosen_is_done() {
        let chosen = ["memory".to_string()];
        let run = Mode::Run(Some(&chosen));
        assert!(run.wants("memory", false) && !run.wants("graphics", true));
        assert!(Mode::Run(None).wants("gpu", true) && !Mode::Run(None).wants("graphics", false));
        assert!(Mode::Preview.wants("graphics", false) && Mode::Preview.dry());
    }

    /// Рассказ ничего не меняет, а работа делает ровно обещанное.
    #[test]
    fn preview_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let id = build(&data);
        let mods = data.instance(&id).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        for i in 0..120 {
            std::fs::write(mods.join(format!("{i}.jar")), "x").unwrap();
        }
        let opts = OptimizeSettings::default();
        let game = GameSettings::default();
        let big = Hardware {
            ram_total_mb: Some(16 * 1024),
            ..hw()
        };
        let memory_of = || {
            Builds::new(data.clone())
                .get(&id)
                .unwrap()
                .settings
                .memory_mb
        };
        let told = memory(&data, &id, &game, &big, &opts, Mode::Preview).unwrap();
        assert_eq!(told.state, State::Planned, "{}", told.text);
        assert_eq!(memory_of(), None);
        assert!(
            told.expect.contains("FPS не вырастет"),
            "память кадров не прибавит — так и сказано"
        );
        let done = memory(&data, &id, &game, &big, &opts, Mode::Run(None)).unwrap();
        assert_eq!(
            (done.state, &done.text),
            (State::Done, &told.text),
            "сделано то, что обещано"
        );
        assert!(memory_of().is_some());
    }

    #[test]
    fn graphics_go_into_build_options() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let id = build(&data);
        let run = |mode| graphics(&data, &id, &hw(), true, mode);
        // Сборка не запускалась — версии на диске нет.
        assert_eq!(run(Mode::Run(None)).state, State::Skipped);
        // Версия на диске есть — настройки ложатся в options.txt сборки.
        let vdir = data.version_dir("1.21.1");
        std::fs::create_dir_all(&vdir).unwrap();
        std::fs::write(
            data.version_json("1.21.1"),
            r#"{"id":"1.21.1","type":"release","mainClass":"x","releaseTime":"2024-08-08T11:51:42+00:00","assetIndex":{"id":"17","url":"u","sha1":"s","size":1},"downloads":{"client":{"url":"u","sha1":"s","size":1}},"libraries":[]}"#,
        )
        .unwrap();
        let file = data.instance(&id).join("options.txt");
        std::fs::write(&file, "version:3955\nrenderDistance:4\n").unwrap();
        let told = run(Mode::Preview);
        assert_eq!(told.state, State::Planned);
        assert_eq!(
            told.effect,
            Effect::Look,
            "дальность растёт — не «больше FPS»"
        );
        assert!(told.text.contains("8 чанков вместо 4"), "{}", told.text);
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("renderDistance:4")
        );

        let s = run(Mode::Run(None));
        assert_eq!(s.state, State::Done, "{}", s.text);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("renderDistance:8"), "{text}");
        assert!(text.contains("entityShadows:false"), "{text}");
    }

    #[test]
    fn reasons_are_checked_not_guessed() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let id = build(&data);
        let instance = Builds::new(data.clone()).get(&id).unwrap();
        let home = data.instance(&id);
        std::fs::create_dir_all(home.join("config")).unwrap();
        let strong = Hardware {
            ram_total_mb: Some(32 * 1024),
            ram_free_mb: Some(20_000),
            cores: 16,
            cpu: Some("AMD Ryzen 7".into()),
            gpus: vec![health::Gpu {
                name: "NVIDIA GeForce RTX 4070".into(),
                discrete: true,
                driver: None,
                driver_date: Some("2026-10-01".into()),
            }],
            ..hw()
        };
        let found = |hw: &Hardware| -> Vec<String> {
            reasons(&data, &instance, &GameSettings::default(), hw)
                .into_iter()
                .filter(|a| a.found)
                .map(|a| a.title)
                .collect()
        };
        std::fs::write(
            home.join("options.txt"),
            "maxFps:260\nenableVsync:false\nrenderDistance:12\n",
        )
        .unwrap();
        assert_eq!(found(&strong), [""; 0], "придраться не к чему — молчим");

        std::fs::write(
            home.join("options.txt"),
            "maxFps:60\nenableVsync:true\nrenderDistance:32\n",
        )
        .unwrap();
        std::fs::write(
            home.join("config/iris.properties"),
            "#Iris\nenableShaders=true\nshaderPack=BSL.zip\n",
        )
        .unwrap();
        assert_eq!(
            found(&strong),
            [
                "Включена вертикальная синхронизация",
                "Стоит ограничение кадров",
                "Включены шейдеры",
                "Большая дальность прорисовки",
            ]
        );
        assert!(found(&hw()).contains(&"ПК слабоват для этой сборки".to_string()));

        std::fs::write(
            home.join("config/iris.properties"),
            "enableShaders=false\nshaderPack=BSL.zip\n",
        )
        .unwrap();
        assert_eq!(shader_pack(&home), None);
    }

    /// Тексты не обещают того, чего кнопка не знает.
    #[test]
    fn no_empty_promises() {
        for c in [&SODIUM, &EMBEDDIUM]
            .into_iter()
            .chain(COMMON)
            .chain(FABRIC_ONLY)
        {
            let text = format!("{} {}", c.why, c.expect).to_lowercase();
            for word in ["в разы", "гарант", "вдвое", "намного"] {
                assert!(!text.contains(word), "{}: «{word}»", c.title);
            }
            if c.effect != Effect::Fps {
                assert!(
                    text.contains("fps") || text.contains("рывков"),
                    "{}: сказать, что FPS не изменится",
                    c.title
                );
            }
        }
    }
}
