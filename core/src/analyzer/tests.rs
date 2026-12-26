use super::*;

fn index() -> ModIndex {
    let m = |id: &str, name: &str, file: &str, packages: &[&str]| {
        (
            vec![id.to_string()],
            ModRef {
                name: name.into(),
                file: file.into(),
                enabled: true,
                ..Default::default()
            },
            packages.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
        )
    };
    let mut fot = m(
        "fishofthieves",
        "Fish of Thieves",
        "fishofthieves-fabric.jar",
        &["com.stevekung.fishofthieves"],
    );
    fot.1.update = Some(("v2".into(), "5.0".into()));
    ModIndex::new(vec![
        fot,
        m("iris", "Iris", "iris.jar", &["net.irisshaders.iris"]),
        m(
            "sodium",
            "Sodium",
            "sodium.jar",
            &["net.caffeinemc.mods.sodium"],
        ),
        // Одна и та же библиотека внутри двух модов — по ней мод не узнать.
        m("a", "A", "a.jar", &["com.shared.lib", "com.a.mod"]),
        m("b", "B", "b.jar", &["com.shared.lib"]),
    ])
}

fn run(text: &str, crash: bool) -> Analysis {
    let mut a = Analyzer::new(Rules::builtin());
    a.text(text);
    a.finish(crash, None, &index())
}

#[test]
fn builtin_rules_parse() {
    let r = Rules::builtin();
    assert!(r.version >= 1);
    assert!(Rules::parse(r#"{"version":1,"rules":[{"id":"x","level":"critical","any":["a"],"regex":"(","title":"t","text":"t"}]}"#).is_err());
}

/// Настоящий отчёт о падении сборки автора (24.10.2026), начало.
const AUTHOR_CRASH: &str = "---- Minecraft Crash Report ----
// I let you down. Sorry :(

Time: 2026-10-24 22:29:15
Description: Initializing game

java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'fishofthieves' at 'com.stevekung.fishofthieves.fabric.FishOfThievesFabric'!
\tat net.fabricmc.loader.impl.FabricLoaderImpl.lambda$invokeEntrypoints$0(FabricLoaderImpl.java:413)
\tat net.fabricmc.loader.impl.util.ExceptionUtil.gatherExceptions(ExceptionUtil.java:33)
\tat knot//net.minecraft.client.main.Main.main(Main.java:232)
Caused by: java.lang.UnsupportedOperationException
\tat knot//com.google.common.collect.ImmutableMap.put(ImmutableMap.java:813)
\tat knot//com.stevekung.fishofthieves.registry.FOTDecoratedPotPatterns.putItemsToPotTexture(FOTDecoratedPotPatterns.java:34)
\tat knot//com.stevekung.fishofthieves.fabric.FishOfThievesFabric.onInitialize(FishOfThievesFabric.java:113)
\t... 6 more
";

#[test]
fn author_crash_names_the_mod() {
    let report = CrashReport::parse("crash.txt", AUTHOR_CRASH);
    assert_eq!(report.description.as_deref(), Some("Initializing game"));
    assert!(
        report
            .exception
            .as_deref()
            .unwrap()
            .contains("UnsupportedOperationException")
    );
    let a = Analyzer::new(Rules::builtin()).finish(true, Some(&report), &index());
    let f = &a.critical[0];
    assert_eq!(f.rule, "entrypoint");
    assert_eq!(f.title, "Мод «Fish of Thieves» упал при запуске игры");
    assert_eq!(
        f.culprit.as_ref().unwrap().file.as_deref(),
        Some("fishofthieves-fabric.jar")
    );
    // Есть обновление — сначала «Обновить», потом «Выключить».
    assert!(matches!(f.actions[0], Action::Update { .. }));
    assert!(matches!(f.actions[1], Action::Disable { .. }));
    assert_eq!(a.crash_report.as_deref(), Some("crash.txt"));
}

#[test]
fn fabric_dependency_messages() {
    let a = run(
        "[main/ERROR]: Incompatible mods found!
 - Mod 'Iris' (iris) 1.8.12 requires any version of sodium, which is missing!
 - Mod 'Iris' (iris) 1.8.12 requires version 0.6.0 or later of mod 'Sodium' (sodium), but only the wrong version is present: 0.5.11!
 - Mod 'A' (a) 1.0 is incompatible with any version of mod 'B' (b)!",
        true,
    );
    let titles: Vec<&str> = a.critical.iter().map(|f| f.title.as_str()).collect();
    assert!(
        titles.contains(&"Моду «Iris» нужен «sodium», а его нет"),
        "{titles:?}"
    );
    assert!(
        titles.contains(&"Моду «Iris» нужен другой «Sodium»"),
        "{titles:?}"
    );
    assert!(titles.contains(&"«A» несовместим с «B»"), "{titles:?}");
    let missing = a
        .critical
        .iter()
        .find(|f| f.rule == "fabric_missing")
        .unwrap();
    assert!(matches!(&missing.actions[0], Action::Search { query } if query == "sodium"));
    let breaks = a
        .critical
        .iter()
        .find(|f| f.rule == "fabric_breaks")
        .unwrap();
    assert_eq!(breaks.actions.len(), 2, "выключить любой из двух");
}

#[test]
fn many_mods_missing_one_dependency_is_one_finding() {
    // Настоящий вывод Fabric 0.17.3 (Simply Optimized без Fabric API, 01.11.2026).
    let idx = ModIndex::new(vec![(
        vec!["fabric-api".into()],
        ModRef {
            name: "Fabric API".into(),
            file: "fabric-api.jar".into(),
            enabled: false,
            ..Default::default()
        },
        vec![],
    )]);
    let mut a = Analyzer::new(Rules::builtin());
    a.text(
        "\t - Mod 'Enhanced Block Entities' (enhancedblockentities) 0.10.2+1.21 requires any version of fabric-api, which is missing!
\t - Mod 'EntityCulling' (entityculling) 1.9.2 requires any version of fabric-api, which is missing!
\t - Mod 'No Chat Reports' (nochatreports) 1.21.1-v2.9.1 requires any version of fabric-api, which is missing!
\t - Mod 'Concurrent Chunk Management Engine (Optimizations/Natives Math)' (c2me-opts-natives-math) 0.3.0+alpha.0.358+1.21.1 requires version 22 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 21!",
    );
    let r = a.finish(true, None, &idx);
    let missing: Vec<&Finding> = r
        .critical
        .iter()
        .filter(|f| f.rule == "fabric_missing")
        .collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].title, "Модам нужен «fabric-api», а его нет");
    assert!(
        missing[0]
            .text
            .contains("Enhanced Block Entities, EntityCulling, No Chat Reports")
    );
    assert!(missing[0].text.contains("выключен"));
    assert_eq!(
        missing[0].actions,
        vec![Action::Enable {
            file: "fabric-api.jar".into()
        }]
    );
    // Требование Java у вложенного модуля — предупреждение: игра с ним
    // запускалась (проверено, когда включили Fabric API).
    assert_eq!(r.critical.len(), 1, "главное — нет Fabric API");
    let java = r.warnings.iter().find(|f| f.rule == "fabric_java").unwrap();
    assert!(
        java.title.contains("нужна Java 22, а игра идёт на Java 21"),
        "{}",
        java.title
    );
    assert!(
        !r.critical
            .iter()
            .chain(r.warnings.iter())
            .any(|f| f.rule == "fabric_wrong_version"),
        "частный случай раньше общего"
    );
}

#[test]
fn forge_missing_dependency() {
    let a = run(
        "Missing or unsupported mandatory dependencies:
\tMod ID: 'geckolib', Requested by: 'iris', Expected range: '[4.4,)', Actual version: '[MISSING]'",
        true,
    );
    assert_eq!(
        a.critical[0].title,
        "Моду «Iris» нужен «geckolib», а его нет"
    );
}

#[test]
fn memory_driver_and_noise() {
    let a = run(
        "Exception in thread \"main\" java.lang.OutOfMemoryError: Java heap space",
        true,
    );
    assert_eq!(a.critical[0].rule, "oom");
    assert_eq!(
        a.critical[0].actions,
        vec![Action::Memory, Action::Optimize]
    );

    let a = run(
        "[Render thread/ERROR]: GLFW error 65542: WGL: The driver does not appear to support OpenGL",
        true,
    );
    assert_eq!(a.critical[0].rule, "opengl");

    // Обычный шум модов — ничего.
    let a = run(
        "[Render thread/WARN]: Missing textures in model minecraft:item/compass_01:
[Render thread/WARN]: Unable to find banner pattern with id: 'minecraft:border'",
        false,
    );
    assert!(a.critical.is_empty() && a.warnings.is_empty(), "{a:?}");
}

#[test]
fn warnings_are_counted_and_not_critical_without_crash() {
    let a = run(
        "[20:43:50] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2046ms or 40 ticks behind
[20:44:09] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 9571ms or 191 ticks behind
[20:44:50] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2613ms or 52 ticks behind",
        false,
    );
    assert!(a.critical.is_empty());
    assert_eq!(a.warnings.len(), 1);
    assert_eq!(a.warnings[0].count, 3);
    assert!(a.warnings[0].text.contains("до 9571 мс"), "самое большое");
    // Один рывок при входе в мир есть у всех.
    let a = run(
        "[20:43:50] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 3462ms or 69 ticks behind",
        false,
    );
    assert!(a.warnings.is_empty(), "{a:?}");
}

/// Строки из логов автора, которые есть в каждой нормальной игре.
const NOISE: &str = "[20:20:45] [main/INFO]: Found graphics adapter: AdapterInfo{vendor=NVIDIA, openglIcdFilePath='C:\\Windows\\System32\\DriverStore\\FileRepository\\nv.inf\\nvoglv64.dll'}
[20:20:46] [main/WARN]: Error loading class: mekanism/client/render/entity/RenderFlame (java.lang.ClassNotFoundException: mekanism.client.render.entity.RenderFlame)
[20:20:46] [main/WARN]: @Mixin target snownee.jade.impl.BlockAccessorImpl was not found underlay.client.jade.mixins.json:BlockAccessorImplMixin from mod underlay
[20:20:50] [Render thread/ERROR]: Couldn't load mru pack metadata: com.google.gson.stream.MalformedJsonException: Use JsonReader.setStrictness(Strictness.LENIENT)
[20:20:51] [Render thread/WARN]: Missing textures in model minecraft:item/compass_01
[20:20:52] [IO-Worker-2/ERROR]: Couldn't connect to realms
com.mojang.realmsclient.exception.RealmsServiceException: Realms authentication error with message 'java.lang.NullPointerException'
\tat knot//com.mojang.realmsclient.client.RealmsClient.execute(RealmsClient.java:500)
[20:20:53] [Render thread/ERROR]: Missing program minecraft:entity_outline/4 in override list. This is likely an Iris bug!!!
java.lang.Throwable: null
\tat knot//net.irisshaders.iris.pipeline.IrisPipelines.getPipeline(IrisPipelines.java:300)
[20:20:54] [REI-ReloadPlugins/ERROR]: [REI] Failed to run end-reload task
java.lang.NullPointerException: Cannot invoke \"net.minecraft.server.MinecraftServer.method_3772()\"
\tat knot//net.irisshaders.iris.Fake.reload(Fake.java:66)
";

#[test]
fn healthy_log_has_no_problems() {
    let a = run(NOISE, false);
    assert!(a.critical.is_empty() && a.warnings.is_empty(), "{a:?}");
}

#[test]
fn noise_is_not_blamed_for_a_crash() {
    // Игру закрыли извне или она упала молча: в логе — только обычный шум.
    // Раньше здесь были «драйвер видеокарты» и «не хватает кода».
    let quiet_end = format!("{NOISE}[20:41:00] [Render thread/INFO]: Loaded 1108 advancements\n");
    let a = run(&quiet_end, true);
    assert_eq!(a.critical.len(), 1, "{a:?}");
    assert_eq!(a.critical[0].rule, UNKNOWN);
    assert_eq!(a.critical[0].title, "Игра упала, причина не ясна");
    assert!(a.critical[0].culprit.is_none(), "никого не обвиняем");
    assert!(a.critical[0].actions.is_empty());
}

#[test]
fn player_packs_only() {
    // Пак, встроенный в мод, — не пак игрока.
    let a = run(
        "[Render thread/ERROR]: Couldn't load creativecore pack metadata: Pack missing field
[Render thread/ERROR]: Couldn't load file/Faithful 32x.zip pack metadata: Pack version
[Render thread/ERROR]: Couldn't load file/Faithful 32x.zip pack metadata: Pack version",
        false,
    );
    assert_eq!(a.warnings.len(), 1);
    assert_eq!(
        a.warnings[0].title,
        "Ресурспак «Faithful 32x» не загрузился"
    );
    assert_eq!(a.warnings[0].count, 2);
    assert_eq!(a.warnings[0].lines.len(), 1, "одинаковые строки — одной");
}

#[test]
fn chat_is_not_a_log() {
    let a = run(
        "[20:00:00] [Render thread/INFO]: [System] [CHAT] <Steve> java.lang.OutOfMemoryError: No space left on device
[20:00:01] [Render thread/INFO]: [CHAT] Can't keep up! Running 9999ms or 200 ticks behind",
        true,
    );
    assert_eq!(a.critical[0].rule, UNKNOWN);
}

#[test]
fn native_crash_names_the_file() {
    let run = |dll: &str| {
        run(
            &format!(
                "[20:00:00] [Render thread/INFO]: ok
#
# A fatal error has been detected by the Java Runtime Environment:
#
#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffa, pid=1, tid=2
#
# Problematic frame:
# C  [{dll}+0x2a3b4c]"
            ),
            true,
        )
    };
    let a = run("nvoglv64.dll");
    assert_eq!(a.critical.len(), 1, "{a:?}");
    assert_eq!(a.critical[0].rule, "driver_crash");
    assert_eq!(a.critical[0].actions, vec![Action::Driver]);
    let a = run("RTSSHooks64.dll");
    assert_eq!(a.critical[0].rule, "overlay_crash");
    let a = run("ntdll.dll");
    assert_eq!(
        a.critical[0].title,
        "Игра упала вне Java, в файле ntdll.dll"
    );
}

/// Моды сборки автора на NeoForge 26.1.2.
fn neo() -> ModIndex {
    let m = |id: &str, name: &str, file: &str, packages: &[&str], requires: &[&str]| {
        (
            vec![id.to_string()],
            ModRef {
                name: name.into(),
                file: file.into(),
                enabled: true,
                requires: requires.iter().map(|r| r.to_string()).collect(),
                ..Default::default()
            },
            packages.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
        )
    };
    ModIndex::new(vec![
        m(
            "sereneseasons",
            "Serene Seasons",
            "SereneSeasons-neoforge.jar",
            &["sereneseasons.season"],
            &["glitchcore"],
        ),
        m(
            "snowrealmagic",
            "Snow! Real Magic!",
            "SnowRealMagic.jar",
            &["snownee.snow.client"],
            &[],
        ),
        m(
            "sodium",
            "Sodium",
            "sodium-neoforge.jar",
            &["net.caffeinemc.mods"],
            &[],
        ),
        m(
            "sodium-extra",
            "Sodium Extra",
            "sodium-extra.jar",
            &["net.caffeinemc.mods"],
            &["sodium"],
        ),
        m(
            "xaerominimap",
            "Xaero's Minimap",
            "xaerominimap.jar",
            &["xaero.minimap", "xaero.common"],
            &[],
        ),
        m(
            "xaerozoomout",
            "XaeroZoomout",
            "xaerozoomout.jar",
            &["dev.xaerozoomout"],
            &["xaerominimap"],
        ),
        m("zakoopt", "ZakoOpt", "zakoopt.jar", &["dev.zako.opt"], &[]),
        m(
            "biomesoplenty",
            "Biomes O' Plenty",
            "BiomesOPlenty.jar",
            &["biomesoplenty.core"],
            &["terrablender"],
        ),
        m(
            "collective",
            "Collective",
            "collective.jar",
            &["com.natamus.collective"],
            &[],
        ),
        m(
            "treeharvester",
            "Tree Harvester",
            "treeharvester.jar",
            &["com.natamus.treeharvester"],
            &["collective"],
        ),
    ])
}

fn crash(log: &str, report: Option<&str>) -> Analysis {
    let mut a = Analyzer::new(Rules::builtin());
    for l in log.lines() {
        a.line(l);
    }
    let r = report.map(|t| CrashReport::parse("crash.txt", t));
    a.finish(true, r.as_ref(), &neo())
}

#[test]
fn endless_loop_names_the_mod() {
    // Сборка автора, 19.12.2026 20:24: игрок видел «упала внутри драйвера».
    let a = crash(
        &format!("{NOISE}[20:24:29] [Render thread/ERROR]: Unreported exception thrown!
java.lang.StackOverflowError
\tat TRANSFORMER/minecraft@26.1.2/net.minecraft.world.level.biome.Biome.handler$dnf000$sereneseasons$onHasPrecipitation(Biome.java:3551)
\tat TRANSFORMER/minecraft@26.1.2/net.minecraft.world.level.biome.Biome.hasPrecipitation(Biome.java)
\tat TRANSFORMER/sereneseasons@26.1.2.0.8/sereneseasons.season.SeasonHooks.hasPrecipitationSeasonal(SeasonHooks.java:165)
[20:24:30] [Render thread/FATAL]: Preparing crash report with UUID eb20d268-48dc-43a7-87c8-e2f20ddc465f"),
        None,
    );
    assert_eq!(a.critical.len(), 1, "{a:?}");
    let f = &a.critical[0];
    assert_eq!(f.rule, "stack_overflow");
    assert_eq!(f.title, "Мод «Serene Seasons» зациклился");
    assert!(
        matches!(&f.actions[0], Action::Disable { file } if file == "SereneSeasons-neoforge.jar")
    );
}

#[test]
fn two_mods_that_do_not_match() {
    // 19.12.2026 20:25: виновник был назван, но с чужой причиной.
    let a = crash(
        NOISE,
        Some(
            "Description: Encountered exception while building chunk meshes

java.lang.ClassCastException: class net.caffeinemc.mods.sodium.client.world.LevelSlice cannot be cast to class net.fabricmc.fabric.api.blockgetter.v2.FabricBlockGetter (net.caffeinemc.mods.sodium.client.world.LevelSlice is in module sodium@0.9.2)
\tat TRANSFORMER/snowrealmagic@0.0NONE/snownee.snow.client.model.SnowVariantModel.emitQuads(SnowVariantModel.java:39) ~[SnowRealMagic.jar:?] {}
\tat TRANSFORMER/sodium@0.9.2+mc26.1.2/net.caffeinemc.mods.sodium.client.render.frapi.FRAPIEmitter.emitModel(FRAPIEmitter.java:19) ~[sodium.jar:?] {}

A detailed walkthrough of the error, its code path and all known details is as follows:",
        ),
    );
    assert_eq!(a.critical.len(), 1, "{a:?}");
    assert_eq!(
        a.critical[0].title,
        "«Snow! Real Magic!» и «Sodium» не поладили"
    );
    assert_eq!(a.critical[0].culprit.as_ref().unwrap().id, "snowrealmagic");
}

#[test]
fn loader_blames_the_victim_but_we_find_the_cause() {
    // 19.12.2026 20:23: отчёт винит Xaero's Minimap, а сломал его чужой mixin —
    // это видно только в логе.
    let a = crash(
        "[20:23:09] [modloading-worker-0/ERROR]: Failed to create mod instance. ModID: xaerominimap, class xaero.minimap.XaeroMinimapNeoForge
org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered
\tat org.spongepowered.asm.mixin.transformer.MixinProcessor.applyMixins(MixinProcessor.java:380)
\tat TRANSFORMER/xaerominimap@26.6.2/xaero.common.mods.SupportMods.<init>(SupportMods.java:77)
Caused by: org.spongepowered.asm.mixin.injection.throwables.InjectionError: Critical injection failure: Callback method setMin(D)D in xaerozoomout.mixins.json:MixinGuiMap from mod xaerozoomout failed injection check, (0/1) succeeded.
\tat org.spongepowered.asm.mixin.injection.struct.InjectionInfo.postInject(InjectionInfo.java:526)
\t... 26 more
[20:23:10] [main/FATAL]: Preparing crash report with UUID da01f8a0-74cf-4eb0-b10e-7b321cf41829",
        Some(
            "Description: Bootstrap

net.neoforged.fml.ModLoadingException: Loading errors encountered:
\t- Xaero's Minimap (xaerominimap) has failed to load correctly
\t  org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered

\tat net.neoforged.fml.ModLoader.waitForFuture(ModLoader.java:253) ~[loader-11.0.15.jar:11.0] {}

A detailed walkthrough of the error, its code path and all known details is as follows:",
        ),
    );
    assert_eq!(a.critical.len(), 1, "{a:?}");
    assert_eq!(
        a.critical[0].title,
        "Мод «XaeroZoomout» не смог встроиться в игру"
    );
    // Лога нет — остаётся то, что сказал загрузчик.
    let only = crash(
        "",
        Some(
            "Description: Bootstrap

net.neoforged.fml.ModLoadingException: Loading errors encountered:
\t- Xaero's Minimap (xaerominimap) has failed to load correctly

\tat net.neoforged.fml.ModLoader.waitForFuture(ModLoader.java:253)",
        ),
    );
    assert_eq!(
        only.critical[0].title,
        "Мод «Xaero's Minimap» упал при запуске игры"
    );
}

#[test]
fn wrong_game_version_is_said_plainly() {
    // 19.12.2026 20:20: лаунчер советовал «обновите minecraft» и искал его в
    // каталоге.
    let a = crash(
        "[20:20:59] [ForkJoinPool.commonPool-worker-5/ERROR]: Missing or unsupported mandatory dependencies:
\tMod ID: 'terrablender', Requested by: 'biomesoplenty', Expected range: '[26.1.2.0.1,)', Actual version: '[MISSING]'
\tMod ID: 'minecraft', Requested by: 'zakoopt', Expected range: '[1.21.1,1.21.1]', Actual version: '26.1.2'
\tMod ID: 'glitchcore', Requested by: 'sereneseasons', Expected range: '[26.1.2.0.0,)', Actual version: '[MISSING]'
\tMod ID: 'glitchcore', Requested by: 'biomesoplenty', Expected range: '[26.1.2.0.0,)', Actual version: '[MISSING]'
[20:20:59] [main/ERROR]: An error occurred scanning file jar(mods/SnowRealMagic.jar)
java.util.concurrent.CancellationException
\tat net.neoforged.fml.loading.moddiscovery.ModFile.close(ModFile.java:246)",
        None,
    );
    let get = |rule: &str| a.critical.iter().find(|f| f.rule == rule).unwrap();
    let zako = get("forge_minecraft");
    assert_eq!(zako.title, "Мод «ZakoOpt» не для этой версии игры");
    assert!(
        zako.text.contains("Minecraft 1.21.1, а в сборке 26.1.2"),
        "{}",
        zako.text
    );
    assert!(
        !zako
            .actions
            .iter()
            .any(|a| matches!(a, Action::Search { .. }))
    );
    let missing: Vec<&Finding> = a
        .critical
        .iter()
        .filter(|f| f.rule == "forge_missing")
        .collect();
    assert!(missing[0].text.contains("версия 26.1.2.0.1 или новее"));
    assert_eq!(missing[1].title, "Модам нужен «glitchcore», а его нет");
    assert!(
        missing[1].text.contains("Serene Seasons, Biomes O' Plenty"),
        "названия, а не id: {}",
        missing[1].text
    );
    assert_eq!(a.critical.len(), 3, "{a:?}");
}

#[test]
fn library_is_not_blamed_for_its_caller() {
    let stack = |caller: &str| {
        crash(
            &format!(
                "[20:00:00] [Render thread/ERROR]: Unreported exception thrown!
java.lang.IllegalStateException: bad
\tat TRANSFORMER/collective@8.0/com.natamus.collective.functions.BlockFunctions.drop(BlockFunctions.java:1)
\tat TRANSFORMER/{caller}.run(X.java:1)"
            ),
            None,
        )
    };
    let a = stack("treeharvester@9.0/com.natamus.treeharvester.events.TreeEvents");
    assert_eq!(a.critical[0].culprit.as_ref().unwrap().id, "treeharvester");
    // Соседу по стеку библиотека не нужна — значит, упала она сама.
    let a = stack("zakoopt@2.0/dev.zako.opt.Main");
    assert_eq!(a.critical[0].culprit.as_ref().unwrap().id, "collective");
    assert!(a.critical[0].text.contains("«ZakoOpt»"), "участник назван");
}

#[test]
fn removed_mod_is_still_named() {
    // Старый лог разбирают, когда виновника уже убрали из сборки.
    let a = crash(
        "[20:00:00] [Render thread/ERROR]: Unreported exception thrown!
java.lang.IllegalStateException: bad
\tat TRANSFORMER/gonemod@1.0/com.gone.Main.run(Main.java:1)
\tat TRANSFORMER/sodium@0.9.2/net.caffeinemc.mods.sodium.Render.go(Render.java:1)",
        None,
    );
    let c = a.critical[0].culprit.as_ref().unwrap();
    assert_eq!((c.id.as_str(), c.file.as_deref()), ("gonemod", None));
    assert!(a.critical[0].actions.is_empty(), "выключать уже нечего");

    // Виновника выключили, но файл ещё в сборке.
    let entry = |id: &str, enabled: bool, package: &str| {
        let r = ModRef {
            name: id.into(),
            file: format!("{id}.jar"),
            enabled,
            ..Default::default()
        };
        (vec![id.to_string()], r, vec![package.to_string()])
    };
    let index = ModIndex::new(vec![
        entry("sodium", true, "net.caffeinemc.mods"),
        entry("snow", false, "snownee.snow.client"),
    ]);
    let mut a = Analyzer::new(Rules::builtin());
    a.text(
        "[20:00:00] [Render thread/ERROR]: Unreported exception thrown!
java.lang.IllegalStateException: bad
\tat knot//snownee.snow.client.Model.emit(Model.java:1)
\tat knot//net.caffeinemc.mods.sodium.Render.go(Render.java:1)",
    );
    let a = a.finish(true, None, &index);
    assert_eq!(a.critical[0].culprit.as_ref().unwrap().id, "snow");
    assert!(a.critical[0].text.contains("уже выключен"));
}

#[test]
fn mod_far_down_the_stack_is_only_a_guess() {
    let game =
        "\tat TRANSFORMER/minecraft@26.1.2/net.minecraft.client.Minecraft.tick(Minecraft.java:1)\n";
    let a = crash(
        &format!(
            "[20:00:00] [Render thread/ERROR]: Unreported exception thrown!
java.lang.NullPointerException: x
{}\tat TRANSFORMER/zakoopt@2.0/dev.zako.opt.Main.run(Main.java:1)",
            game.repeat(12)
        ),
        None,
    );
    let f = &a.critical[0];
    assert_eq!(f.title, "Игра упала — возможно, из-за мода «ZakoOpt»");
    assert!(f.text.contains("Точной причины в логе нет"));
}

#[test]
fn mods_that_touched_the_class_are_not_guilty() {
    let r = CrashReport::parse(
        "c.txt",
        "Description: Rendering overlay

java.lang.NullPointerException: x
\tat knot//net.minecraft.client.Minecraft.tick(Minecraft.java:1)

Mixins in Stacktrace:
\tnet.minecraft.client.Minecraft:
\t\tsodium.mixins.json:MinecraftMixin (from mod sodium)",
    );
    assert!(r.suspects.is_empty());
    let a = Analyzer::new(Rules::builtin()).finish(true, Some(&r), &neo());
    assert!(a.critical[0].culprit.is_none(), "{a:?}");
    assert!(a.critical[0].text.contains("меняли моды: «Sodium»"));
    assert!(a.critical[0].text.contains("«Rendering overlay»"));
}

#[test]
fn old_errors_do_not_explain_a_later_crash() {
    let boom = |time: &str| {
        format!(
            "[{time}] [Render thread/ERROR]: Exception reading saves\\A\\level.dat
java.io.IOException: broken
[23:59:50] [Render thread/INFO]: играем
[00:09:00] [Render thread/INFO]: всё ещё играем"
        )
    };
    let a = crash(&boom("23:58:00"), None);
    assert_eq!(a.critical[0].rule, UNKNOWN, "игра шла ещё 11 минут");
    assert!(a.warnings.iter().any(|f| f.rule == "world_corrupt"));
    let a = crash(&boom("00:08:50"), None);
    assert_eq!(a.critical[0].rule, "world_corrupt");
}

#[test]
fn versions_that_do_not_match() {
    let one = |error: &str| {
        let a = crash(
            &format!(
                "[20:00:00] [Render thread/ERROR]: Unreported exception thrown!
{error}
\tat TRANSFORMER/zakoopt@2.0/dev.zako.opt.Main.run(Main.java:1)"
            ),
            None,
        );
        assert_eq!(a.critical.len(), 1, "{a:?}");
        a.critical[0].title.clone()
    };
    for (error, title) in [
        (
            "java.lang.NoSuchMethodError: 'void net.minecraft.world.level.Level.tick(int)'",
            "Мод «ZakoOpt» не для этой версии игры",
        ),
        (
            "java.lang.NoSuchMethodError: 'boolean xaero.common.api.Config.on(net.minecraft.world.level.Level)'",
            "«ZakoOpt» не подходит к версии «Xaero's Minimap»",
        ),
        (
            "java.lang.NoSuchFieldError: Class net.minecraft.world.item.Items does not have member field 'int APPLE'",
            "Мод «ZakoOpt» не для этой версии игры",
        ),
        // Виноват тот, кто не сделал метод, а не тот, кто его позвал.
        (
            "java.lang.AbstractMethodError: Receiver class biomesoplenty.core.Thing does not define or inherit an implementation of the resolved method 'abstract void run()' of interface net.minecraft.world.Tickable.",
            "Мод «Biomes O' Plenty» не для этой версии игры",
        ),
        (
            "java.lang.NoClassDefFoundError: net/minecraft/world/item/OldItem",
            "Мод «ZakoOpt» не для этой версии игры",
        ),
        (
            "java.lang.NoClassDefFoundError: snownee/snow/client/Gone",
            "«ZakoOpt» не подходит к версии «Snow! Real Magic!»",
        ),
        (
            "java.lang.NoClassDefFoundError: software/bernie/geckolib/GeckoLib",
            "Моду «ZakoOpt» не хватает другого мода",
        ),
        (
            "java.lang.NoClassDefFoundError: kotlin/jvm/internal/Intrinsics",
            "Моду «ZakoOpt» нужен Kotlin",
        ),
        // Класс есть, но не смог запуститься, — недостающего мода здесь нет.
        (
            "java.lang.NoClassDefFoundError: Could not initialize class dev.zako.opt.Config",
            "Игра упала — похоже, из-за мода «ZakoOpt»",
        ),
        (
            "java.lang.UnsupportedClassVersionError: dev/zako/opt/Main has been compiled by a more recent version of the Java Runtime (class file version 69.0), this version of the Java Runtime only recognizes class file versions up to 65.0",
            "Моду «ZakoOpt» нужна Java 25",
        ),
    ] {
        assert_eq!(one(error), title, "{error}");
    }
}

#[test]
fn version_ranges_in_plain_words() {
    for (range, want) in [
        ("[1.21.1,1.21.1]", "1.21.1"),
        ("[1.21.1]", "1.21.1"),
        ("[26.1.2.0.1,)", "26.1.2.0.1 или новее"),
        ("[1.21,1.22)", "от 1.21, но старее 1.22"),
        ("[1.21,1.22]", "от 1.21 до 1.22"),
        ("(,2.0)", "старее 2.0"),
        ("version 0.6.0 or later", "версия 0.6.0 или новее"),
        ("any version", "любая версия"),
        ("1.x", "1.x"),
    ] {
        assert_eq!(human_range(range), want);
    }
}

#[test]
fn log_line_formats() {
    use crash::{Level, prefix};
    for (line, level, message, time) in [
        (
            "[17:11:50] [Render thread/INFO]: Stopping!",
            Level::Info,
            "Stopping!",
            Some(61910),
        ),
        (
            "[19Dec2026 20:20:59.123] [main/ERROR] [net.neoforged.fml/LOADING]: Boom",
            Level::Error,
            "Boom",
            Some(73259),
        ),
        (
            "2013-01-01 12:00:00 [WARNING] Old",
            Level::Warn,
            "Old",
            Some(43200),
        ),
        (
            "[00:00:01] [main/INFO] (FabricLoader) [x] y",
            Level::Info,
            "[x] y",
            Some(1),
        ),
        ("[main/FATAL]: Hm", Level::Fatal, "Hm", None),
    ] {
        let p = prefix(line).unwrap_or_else(|| panic!("{line}"));
        assert_eq!(
            (p.level, p.message, p.time),
            (level, message, time),
            "{line}"
        );
    }
    for line in ["\tat a.b.C.d(C.java:1)", "[1.21.1,)", "java.lang.X: y", ""] {
        assert!(prefix(line).is_none(), "{line}");
    }
}

#[test]
fn index_prefers_enabled_and_skips_shared() {
    let m = |ids: &[&str], file: &str, enabled: bool, package: &str| {
        (
            ids.iter().map(|i| i.to_string()).collect::<Vec<_>>(),
            ModRef {
                name: file.into(),
                file: file.into(),
                enabled,
                ..Default::default()
            },
            vec![package.to_string()],
        )
    };
    let i = ModIndex::new(vec![
        m(&["a"], "a-old.jar", false, "com.a.mod"),
        m(&["a", "shared"], "a-new.jar", true, "com.a.mod"),
        m(&["b", "shared", "c"], "b.jar", true, "com.b.mod"),
        m(&["c"], "c.jar", true, "com.c.mod"),
        m(&["off"], "off.jar", false, "com.off.mod"),
    ]);
    assert_eq!(i.culprit("a").file.as_deref(), Some("a-new.jar"));
    assert_eq!(i.by_class("com.a.mod.X").as_deref(), Some("a"));
    assert_eq!(i.by_id("shared"), None, "чья копия упала — не узнать");
    assert_eq!(
        i.by_id("c").as_deref(),
        Some("c"),
        "мод важнее вложенной копии"
    );
    assert_eq!(
        i.by_class("com.off.mod.X").as_deref(),
        Some("off"),
        "старый лог"
    );
    assert!(i.enable_action("off").is_some());
}

/// Лог упавшей игры и отчёт о том же падении находят друг друга.
#[test]
fn log_finds_its_report() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path();
    std::fs::create_dir_all(game.join("crash-reports")).unwrap();
    std::fs::create_dir_all(game.join("logs")).unwrap();
    let put = |time: &str, uuid: &str| {
        std::fs::write(
            game.join(format!("crash-reports/crash-2026-12-19_{time}-client.txt")),
            format!("Description: {time}\n\njava.lang.X: y\n\tat a.b.C.d(C.java:1)\n\nCrash Report UUID: {uuid}\n"),
        )
        .unwrap();
    };
    let (a, b) = (
        "49b2ada0-5a41-4617-9207-c496956a8276",
        "eb20d268-48dc-43a7-87c8-e2f20ddc465f",
    );
    put("20.23.09", a);
    put("20.23.40", b);
    let find = |log: &str, text: &str, end: u32| {
        let path = game.join("logs").join(log);
        std::fs::write(&path, text).unwrap();
        report_of_log(game, &path, text, Some(end)).and_then(|r| r.description)
    };
    let at = |m: u32, s: u32| 20 * 3600 + m * 60 + s;
    let line = |id: &str| format!("[main/FATAL]: Preparing crash report with UUID {id}");
    assert_eq!(
        find("2026-12-19-2.log", &line(a), at(23, 12)).as_deref(),
        Some("20.23.09")
    );
    assert_eq!(
        find("2026-12-19-3.log", &line(b), at(23, 41)).as_deref(),
        Some("20.23.40")
    );
    assert_eq!(
        find("latest.log", "", at(23, 42)).as_deref(),
        Some("20.23.40")
    );
    assert_eq!(
        find("2026-12-20-1.log", "", at(23, 42)),
        None,
        "другой день"
    );
    assert_eq!(
        find("2026-12-19-9.log", "", at(50, 0)),
        None,
        "другое время"
    );
}

/// Разбор, записанный лаунчером 1.0.0, не показывает ложных находок.
#[test]
fn wrong_findings_of_old_rules_are_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let data = crate::paths::DataDir::new(dir.path());
    let f = |rule: &str| Finding {
        rule: rule.into(),
        severity: Severity::Critical,
        title: rule.into(),
        text: String::new(),
        culprit: None,
        actions: vec![],
        count: 1,
        lines: vec![],
    };
    let mut a = Analysis {
        critical: vec![f("driver_crash"), f("forge_missing")],
        warnings: vec![f("mixin_target_missing")],
        crash_report: None,
        rules_version: 1,
    };
    save_session(&data, "b", &a, true);
    let s = last_session(&data, "b").unwrap();
    assert_eq!(s.analysis.critical.len(), 1);
    assert!(s.analysis.warnings.is_empty());
    assert_eq!(problem_counts(&data)["b"], 1);
    a.rules_version = 2;
    save_session(&data, "b", &a, true);
    assert_eq!(problem_counts(&data)["b"], 3, "новым правилам верим");
}
#[test]
fn unknown_crash_falls_back_to_stack() {
    // Правил под это нет — виновник по стеку: первый кадр не из игры.
    let a = run(
        "[Render thread/ERROR]: Unreported exception thrown!
java.lang.NullPointerException: Cannot invoke \"Object.toString()\" because \"x\" is null
\tat knot//net.minecraft.client.Minecraft.tick(Minecraft.java:1)
\tat knot//net.irisshaders.iris.pipeline.Thing.render(Thing.java:10)",
        true,
    );
    let f = &a.critical[0];
    assert_eq!(f.rule, "unknown");
    assert_eq!(f.title, "Игра упала — похоже, из-за мода «Iris»");
    assert!(matches!(&f.actions[0], Action::Disable { file } if file == "iris.jar"));
    // Общая библиотека двух модов на виновника не указывает.
    assert_eq!(index().by_class("com.shared.lib.X"), None);
    assert_eq!(index().by_class("com.a.mod.X"), Some("a".into()));
}

#[test]
fn errors_during_play_become_warnings_per_mod() {
    let error = "[Server thread/ERROR]: Error executing task
java.lang.NullPointerException: boom
\tat knot//net.minecraft.server.MinecraftServer.tick(MinecraftServer.java:1)
\tat knot//net.irisshaders.iris.Iris.onTick(Iris.java:5)
[Render thread/INFO]: ok
";
    let a = run(&error.repeat(7), false);
    assert!(a.critical.is_empty());
    let w = a.warnings.iter().find(|f| f.rule == "mod_error").unwrap();
    assert_eq!(w.culprit.as_ref().unwrap().id, "iris");
    assert_eq!(w.count, 7);
    // Одна-две ошибки за игру бывают почти в каждой сборке.
    assert!(run(&error.repeat(2), false).warnings.is_empty());
}

#[test]
fn forge_suspected_mods_in_report() {
    let r = CrashReport::parse(
        "c.txt",
        "Description: Ticking entity

java.lang.IllegalStateException: bad
\tat net.minecraft.world.Level.tick(Level.java:1)

Suspected Mods:
\tIris (iris), Version: 1.7
\t\tat TRANSFORMER/iris@1.7/net.irisshaders.iris.X.y(X.java:1)",
    );
    assert_eq!(r.suspects, vec!["iris".to_string()]);
    let a = Analyzer::new(Rules::builtin()).finish(true, Some(&r), &index());
    assert_eq!(a.critical[0].culprit.as_ref().unwrap().id, "iris");
    assert_eq!(
        a.critical[0].title,
        "Игра упала — возможно, из-за мода «Iris»"
    );
}

/// Настоящий отчёт Quilt 0.20.1 (проверка автора 25.12.2026), сокращён.
const QUILT_OLD: &str = "---- Quilt Loader: Failed to load ----
Date/Time: 2026/12/25 22:34:59.8689
Quilt Loader Version: 0.20.1

-- Error 1 --

Sodium requires version [0.16.0, ∞) of fabricloader, which is missing!

- <mods>/sodium.jar


-- Error 2 --

9 mods requires version [0.15.11, ∞) of fabricloader, which is missing!

- <mods>/iris.jar
- <mods>/sodium.jar!/META-INF/jars/fabric-resource-loader-v0-1.3.1.jar
- <mods>/iris.jar!/META-INF/jars/fabric-resource-loader-v0-0.116.19.jar


-- Error 4 --

Unhandled solver error involving the following rules:
Rule 3:
Mandatory mod Sodium (sodium) v0.8.15+mc1.21.1


-- Plugin State --

Loaded Plugins (2):
-- Mod Details --
<mods>/a.jar:
";

fn quilt(errors: &str) -> Analysis {
    let text = format!(
        "---- Quilt Loader: Failed to load ----\nQuilt Loader Version: 0.30.2\n\n-- Error 1 --\n\n{errors}\n\n-- Plugin State --\n"
    );
    let r = CrashReport::parse("crash.txt", &text);
    let mut a = Analyzer::new(Rules::builtin());
    a.text("[22:37:06] [main/ERROR]: Crashed! The full crash report has been saved to x.txt");
    assert!(a.crashed());
    a.finish(true, Some(&r), &index())
}

#[test]
fn old_quilt_is_one_clear_finding() {
    let r = CrashReport::parse("crash.txt", QUILT_OLD);
    let a = Analyzer::new(Rules::builtin()).finish(true, Some(&r), &index());
    assert_eq!(a.critical.len(), 1, "{:?}", a.critical);
    let f = &a.critical[0];
    assert_eq!(f.rule, "quilt_loader");
    assert_eq!(f.title, "Quilt 0.20.1 слишком старый для модов этой сборки");
    assert!(
        f.text.contains(
            "нужен Fabric Loader 0.16.0 или новее, а Quilt 0.20.1 заменяет только более старый"
        ),
        "самое строгое условие: {}",
        f.text
    );
    assert!(f.text.contains("«Sodium», «Iris»"), "{}", f.text);
    assert_eq!(f.actions, [Action::Loader]);
}

#[test]
fn quilt_messages_in_plain_words() {
    let one = |errors: &str| {
        let a = quilt(errors);
        assert_eq!(a.critical.len(), 1, "{:?}", a.critical);
        a.critical.into_iter().next().unwrap()
    };
    // Настоящий отчёт 0.30.2: копия файла рядом.
    let f = one(
        "Duplicate mandatory mod ids [sodium]\n- <mods>/sodium.jar\n- <mods>/sodium — копия.jar",
    );
    assert_eq!(f.title, "Мод «Sodium» лежит в сборке несколько раз");
    assert!(f.text.contains("«sodium.jar», «sodium — копия.jar»"));

    // Остальное — по исходникам Quilt Loader.
    let f = one(
        "Iris requires any version of cloth-config, which is missing!\n\nIris is loaded from <mods>/iris.jar",
    );
    assert_eq!(f.title, "Моду «Iris» нужен «cloth-config», а его нет");
    assert_eq!(
        f.actions,
        [
            Action::Search {
                query: "cloth-config".into()
            },
            Action::Disable {
                file: "iris.jar".into()
            }
        ]
    );

    let f = one(
        "Iris requires version [0.8.0, ∞) of sodium, but only wrong versions are present:\n\n- version 0.6.0 from <mods>/sodium.jar\n\nIris is loaded from <mods>/iris.jar",
    );
    assert_eq!(f.title, "Моду «Iris» нужен другой «Sodium»");
    assert!(
        f.text.contains("0.8.0 или новее, а стоит 0.6.0"),
        "{}",
        f.text
    );

    let f = one(
        "Fish of Thieves requires version [1.20.1, 1.20.2) of minecraft, but only wrong versions are present:\n\n- version 1.21.1 from <game>/x.jar\n\nFish of Thieves is loaded from <mods>/fishofthieves-fabric.jar",
    );
    assert_eq!(f.title, "Мод «Fish of Thieves» не для этой версии игры");
    assert!(matches!(f.actions[0], Action::Update { .. }));

    let f = one(
        "Iris breaks all versions of sodium, which is present!\n\nBreaking mod's reason: renderer\n\n- <mods>/iris.jar",
    );
    assert_eq!(f.title, "«Iris» несовместим с «Sodium»");
    assert!(f.text.contains("«renderer»") && f.actions.len() == 2);

    let f = one("Encountered zero byte file <mods>/broken.jar!");
    assert_eq!(f.title, "Повреждён файл мода «broken.jar»");

    let f = one(
        "Unhandled solver error involving the following rules:\nRule 1:\nMandatory mod Iris (iris) v1.8",
    );
    assert!(f.rule == "quilt_solver" && f.text.contains("«Iris»"));

    let f = one("Load timeout!");
    assert!(f.rule == "quilt_error" && f.text.contains("«Load timeout»"));
}
