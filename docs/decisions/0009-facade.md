# 0009. Фасад `we`, `we new`, llms.txt для нового агента

Дата: 2026-12-13. Статус: принято (неделя 8 этапа 0). Крейт: `crates/we`, CLI `we new` (`crates/we-cli/src/new.rs`),
пример `examples/walker-template`, документы `llms.txt`, `docs/agent-guide.md`. Цели: Ц8 (бенчмарк «Бродилка», попытка B), Ц9 (фасад ≤ 150).

## Вопрос
До этой недели движок был набором крейтов и спайков: чтобы собрать игру, нужно было знать порядок плагинов
(WeCompatPlugin до DefaultPlugins), скопировать 80 строк JS-зонда в index.html, связать регулятор с порогом LOD
кластеров, написать отчёт, позы снимков, ввод, коллизии. Свежий агент в попытке B утонул бы в этом клее —
ровно в том, за что попытка A заплатила 3731 строкой TS. Нужен узкий вход: один импорт, один шаблон, один цикл.

## Решение

### 1. `crates/we`: `use we::prelude::*` — 89 имён (тест `tests/prelude.rs` держит ≤ 150 и без дублей)
- **Приложение:** `we::app(title) -> App`, `WePlugins { title, profile, assets }` (PluginGroup), `Profile`
  (Auto / IPhone15 / IPhone11 / IPhone16e / MacM1 / DesktopMid / AndroidMid / Custom; Auto = `?profile=` или UA),
  `RunConfig` (разобранные флаги страницы; `get("k")` для своих), `WeError`.
- **Мир:** `Terrain` (маркер на ClusterMesh земли) → ресурс `Heightfield` (`height`, `bounds`, `scatter`, `flat`),
  `Rng`, `Collider::{Circle, Rect}`, `WalkArea { margin, min_ground }` (берег озера), `Atmosphere`
  (небо, амбиент, дистанционный и объёмный туман, сила луча), `moonlight(dir, lux)`.
- **Игрок:** `Walker` (+ `Walker::at`, `Walker::looking`), `WalkerCamera`, `Flashlight`, `WalkInput`.
- **Позы/отчёт:** `PoseCatalog` (`pose`, `ground_pose`), `Pose`, `TourState`, `SceneReady`, `SceneReport`.
- **Кластеры:** `ClusterMesh`, `ClusterMaterial`.
- **Bevy (55 имён):** ECS (App, Commands, Res, Query, With, Single, Local, Startup, Update, IntoScheduleConfigs,
  resource_added…), математика (Vec2, Vec3, Quat, Dir3, EulerRot, Vec3Swizzles), Transform, Time, ввод, ассеты,
  примитивы мешей, StandardMaterial, свет, камера, DistanceFog, Color.
- **Скрыто:** всё остальное Bevy — `we::bevy::…`; кирпичи движка без обещаний стабильности — `we::advanced`
  (ClusterSettings/Stats, QualityPlugin/Knobs/Governor, ScaledCamera, DeviceProfile, WeCompatPlugin).

`WePlugins` = WeCompatPlugin (первым) → DefaultPlugins (canvas `#we`, ассеты `web/assets` = `dist/assets`,
`meta_check: Never`) → WeClustersPlugin → QualityPlugin(профиль, `?gov=`, `?level=`) → WeRuntimePlugin
(ходок, атмосфера, позы, тур, отчёт, снимки). Мост «ручка регулятора `cluster_lod_px` → `ClusterSettings.threshold_px`»
и «ручка `fog` → DistanceFog/VolumetricFog + FogVolume вокруг игрока» живут в фасаде.

### 2. Зонд страницы — в Rust-крейте, не в index.html
JS-зонд спайков (этапы, хуки GPU-ошибок и компиляции шейдеров, rAF «steady», адаптер, heartbeat, отчёт) перенесён
в `crates/we/src/web.rs` как `wasm_bindgen(inline_js)`. Модуль-сниппет импортируется клеем wasm-bindgen до
старта wasm, поэтому хук `GPUAdapter.requestDevice` стоит раньше, чем wgpu просит устройство. Там же: сенсорный
интерфейс (левый стик, обзор правой половиной, кнопка F), pointer lock по клику, отправка снимка и цепочка
`&then=` для `we snapshot`, регистрация service worker (не во время `?run=`). index.html шаблона — 30 строк без
логики. Отчёт сэмплирует 600 кадров после `scene-ready` **и** после того, как регулятор 3 с не принимал решений
(не раньше 4 с, не позже 20 с; `settle_ms` в отчёте, все решения — в `governor.decisions`).

### 3. `we new <name> [--template walker] [--dir] [--engine] [--force]`
Генерирует: `Cargo.toml` (путь к `crates/we`; `[package.metadata.we] poses`; вне воркспейса — свой `[workspace]`
с профилями движка), `src/main.rs` (55 строк: позы, земля, луна, ходок, озеро с берегом, домик с тёплым светом,
320 деревьев и 140 камней с коллайдерами ≈ 33 М исходных треугольников), `web/` (index.html, manifest, sw.js,
иконки svg/192/512), `tools/gen-assets.sh` (`we-cluster gen`), `README.md` для агента, `.gitignore`;
вне воркспейса ещё `Cargo.lock` (копия движка + `cargo update --workspace --offline`) и `.cargo/config.toml`
с общим `target-dir` движка (Bevy собирается один раз на все игры). Внутри игры `we build web` и
`we snapshot` берут пакет, `web/`, позы, `shots/ref` и нативный бинарь из `[package.metadata.we]` (флаги главнее).
`examples/walker-template` сгенерирован этой командой и входит в воркспейс (CI собирает натив и wasm).

### 4. Коды WE-07xx (рантайм игры)
0700 ассет не загрузился, 0701 неизвестная поза, 0702 неизвестный профиль, 0703 сцена не готова за 90 с,
0704 снимок не считался. Ошибка уходит в отчёт страницы как фатальная, `we run`/`we snapshot` завершаются с этим кодом.

## Замеры (Mac M1 Pro, Chrome, debug wasm; сборки в общем target)
| Шаг | Результат |
|---|---|
| `we new demo` (scratch вне воркспейса) | 13 файлов, lockfile ok (offline) |
| `sh tools/gen-assets.sh` | 5 `.wecl` + 4 PNG импостеров, ~19 МБ |
| `cargo build` (натив, общий target) | 5–28 с |
| `we build web` (debug) | 19–28 с; wasm 115 МБ raw / 11,4 МБ br (debug; release не мерили — fat LTO долгий) |
| `we run --device mac-chrome --port 4410` | ok, ошибок 0; первый кадр 0,6–0,8 с, scene-ready 1,7–2,1 с; после settle: кадр p50 8,4 / p95 14,0 мс, GPU p95 6,4 мс; регулятор mac-m1 до ступени 13/15 (res 0,6, туман low) |
| то же, `tour=0` | кадр p50 12,7 / p95 13,3 мс, GPU p95 13,1 мс, ступень 10 |
| `gov=0&tour=0` (полное качество) | GPU p95 87 мс; `fog=medium` 55 мс; `fog=low` 25 мс → объёмный туман — главная цена |
| сцена | 33,0 М исходных треугольников, 461 инстанс, 1,3–2,1 М нарисовано (p50), 22–26 импостеров |
| `we snapshot --device mac-chrome` 5 поз | 8,1–8,4 с; повтор против эталонов: все 5 бит-в-бит (`pixels_changed 0`) |
| `we snapshot --device native` 2 позы | 3,8 с |
| ввод в Chrome | D (стрейф) двигает ходока, F выключает фонарик — проверено синтетическими KeyboardEvent; тач и pointer lock глазами не проверены |

## Открытые вопросы (для попытки B)
1. **Объёмный туман на полном разрешении** съедает 30–60 мс GPU на Mac; на iPhone регулятор сразу сбросит его до
   `low`, и луч фонарика пропадёт. Нужен объёмный туман в половинном разрешении или дешёвый «конус-луч» (меш с
   аддитивным материалом) — без него «луч в тумане» из промпта на телефоне не получится.
2. **Вода:** сейчас — глянцевая плоскость (`reflectance`, низкая шероховатость): блики фонаря есть, отражений
   деревьев нет. SSR/планарное отражение в фасад не входит.
3. **Release-сборка** не проверялась на этой неделе (fat LTO > 10 мин на общем Mac). Числа для отчёта B — только
   из `--release`; стоит добавить профиль `web-fast` в CLI.
4. **Экспозиция/тонмаппинг**: свет в люменах Bevy; ночь без HDR + bloom выглядит плоско. Bloom требует `Hdr` на
   камере — совместимость с путём кластеров не проверена.
5. **`we_new` в MCP** не добавлен (we-mcp не трогали): агент вызывает `we new` через shell.
6. **Коллайдеры кластеров** заданы вручную (`Collider::Circle`); автоматические из границ `.wecl` (bounds) дали бы
   слишком большие круги у деревьев — нужен «ствол» в метаданных ассета.
7. Шаблон пишет абсолютный путь к движку вне общего префикса (scratch в /private/tmp); для бенчмарка проект
   лучше создавать рядом с чекаутом.
8. Тач-управление и установка PWA на iPhone не проверены в этой неделе (iPhone не использовали).
