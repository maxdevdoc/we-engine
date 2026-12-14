# 0010. Релизная сборка: `we build web --release` = то, что отгружаем; один набор фич Bevy

Дата: 2026-12-13. Статус: принято (неделя 8 этапа 0). Код: `crates/we-cli/src/build.rs`, `serve.rs`, корневой
`Cargo.toml` (`[workspace.dependencies] bevy`), `crates/we-mcp` (`we_new`). Цели: Ц7 (wasm + JS движка ≤ 4 МБ brotli).

## Вопрос
1. `we build web --release` давал fat-LTO wasm, но wasm-opt запускался только по `--opt`, `.gz` не было, а бюджет
   (`WE-0109`) был предупреждением про 4 МиБ одного wasm. Что именно отгружаем и сколько оно весит — не было видно.
2. Фасад `we` и спайки после 0002 снова тянули `default_app` + `3d_bevy_render` (текст, glTF, анимация, гизмо,
   SMAA/TAA, состояния, reflect_auto_register). Шаблон игры был **4,31 МБ brotli — сверх бюджета**.
3. У каждого крейта был свой список фич Bevy, поэтому любая новая комбинация `-p` (we, cluster-forest,
   governor-demo, тесты, `--workspace`) давала новое объединение фич и **полную пересборку Bevy**.

## Решение

### 1. Конвейер релиза (`we build web --release`)
cargo `--release` (fat LTO, `opt-level="z"`, `strip=false`) → wasm-bindgen → **wasm-opt по умолчанию** с настройками
0002 (`-Oz --strip-debug --strip-producers` + bulk-memory, nontrapping-fptoint, sign-ext, mutable-globals,
reference-types, multivalue; без `--converge`) → копия `web/` → **`.br` (q11) и `.gz` (-9)** рядом с каждым файлом.
- wasm-opt ищется в `WE_WASM_OPT` (можно `npx --prefix <dir> wasm-opt`), затем в PATH. Нет — **предупреждение
  WE-0801**, сборка идёт дальше, а wasm-bindgen сам снимает секции name/producers. `--opt` = wasm-opt обязателен
  (WE-0103, как раньше, и для debug), `--no-opt` = пропустить (быстрая прикидка, не отгрузочный размер).
- Сжимается всё, кроме уже сжатых форматов (png/jpg/webp/avif/mp3/mp4/ogg/webm/woff2/zip/gz/br/zst/basis):
  wasm, JS, HTML, `.wecl`, **`.welm` (лайтмапы night-light)**, любые бинарные ассеты. Если `.br`/`.gz` экономит
  < 5 %, он удаляется, и сервер отдаёт сырой файл. `we serve` отдаёт `.br`, иначе `.gz`, иначе сырой.
- Итог в JSON: `size { wasm_raw, wasm_pre_opt_raw, wasm_br, wasm_gz, js_raw, js_br, core_br, budget_br,
  budget_source, used_pct, within_budget, wasm_opt }` и строка в stderr. **Ядро = wasm + JS-клей, brotli** —
  то, что качается до первого кадра помимо страницы и ассетов.
- Бюджет: 4 000 000 байт (Ц7, десятичные МБ, как в профилях) или `--profile <id|file.ron>` →
  `download.wasm_br_mb` профиля. Сверх — **ошибка WE-0800** (код выхода 1, `isError` в MCP), `dist/` всё равно
  записан, в `detail` вся сводка. Подсказка WE-0800: проверить, что wasm-opt был; не добавлять фичи Bevy в игре;
  `cargo tree -e features -i bevy_internal`; `twiggy top` по wasm из `target/` (имена там есть).
- Новый диапазон кодов **WE-08xx — релизная сборка** (docs/errors.md). WE-0109 остаётся кодом `we budget`.

### 2. Один набор фич Bevy на весь воркспейс
Корневой `Cargo.toml`: `[workspace.dependencies] bevy = { version = "=0.20.1", default-features = false, features =
[...] }`, во всех крейтах `bevy = { workspace = true }` (we-quality — `optional = true`) **без своих фич**.
Набор = то, что движок реально использует в рантайме:

`std, async_executor, bevy_asset, bevy_log, bevy_render, bevy_core_pipeline, bevy_pbr, bevy_light, bevy_camera,
bevy_color, bevy_image, bevy_mesh, bevy_shader, bevy_material, bevy_window, bevy_winit, bevy_sprite,
bevy_sprite_render, tonemapping_luts, ktx2, zstd_rust, png, pbr_light_textures, bevy_post_process, web, webgpu,
touch, mouse, keyboard`.

| Убрано (было через `default_app`/`3d_bevy_render`) | Кто пользовался | Цена |
|---|---|---|
| `bevy_text` (+ parley, harfrust, skrifa, read-fonts, zeno, fontique, bevy_input_focus) | никто: HUD — HTML | ~1,1 МБ кода до wasm-opt |
| `bevy_gltf` (+ world_serialization), `bevy_mikktspace`, `gltf_animation` | никто в рантайме: glTF → `.wecl` офлайн (`we-cluster build`) | ~0,3 МБ; **opt-in `we = { features = ["gltf"] }`** |
| `bevy_animation`, `morph`, `morph_animation` | никто | ~0,15 МБ |
| `bevy_gizmos`, `bevy_gizmos_render` | никто | ~0,15 МБ |
| `bevy_anti_alias`, `smaa_luts` | никто (MSAA — в bevy_render, остаётся) | LUT SMAA в data |
| `bevy_state`, `hdr`, `reflect_auto_register` | никто (we-light регистрирует типы сам) | меньше живых reflect-impl: bevy_reflect −0,45 МБ, bevy_ecs −0,95 МБ |

Оставлено сверх 0002: `bevy_post_process` (Bloom в night-light; ночная сцена без bloom плоская, 0009 вопрос 4),
`bevy_sprite(_render)` (апскейл регулятора в we-quality), `pbr_light_textures` (кука фонарика, we-light).
Опции по-прежнему через фичи крейтов: `we/gltf`, `we-light/pcss` (только натив), `bevy-web-spike/full`.
`we new` вне воркспейса тоже получает этот набор: `workspace = true` у `crates/we` разрешается по воркспейсу
движка (проверено: `cargo tree -i bevy_internal` в свежем `we new demo` в /private/tmp даёт тот же хэш набора).

## Замеры размера (Mac M1 Pro, release, wasm-opt binaryen 132, brotli q11; байты десятичные)
До = main 842cf74 (после слияния wk6-light), после = эта ветка. «До wasm-opt» — wasm после wasm-bindgen.

| Приложение | до wasm-opt | wasm | **brotli wasm** | gzip wasm | JS br | **ядро br** | бюджет 4 МБ |
|---|---|---|---|---|---|---|---|
| examples/walker-template — до | 51,74 МБ | 19,55 МБ | 4 294 652 | 6 209 509 | 15 550 | **4 310 202** | сверх (108 %) |
| examples/walker-template — после | 42,71 МБ | 15,29 МБ | 3 363 074 | 4 832 676 | 15 491 | **3 378 565** | 84 % |
| spikes/cluster-forest — до | 46,57 МБ | 17,29 МБ | 3 857 902 | 5 514 121 | 15 264 | **3 873 166** | 97 % |
| spikes/cluster-forest — после | 41,29 МБ | 14,57 МБ | 3 198 630 | 4 575 153 | 15 171 | **3 213 801** | 80 % |
| spikes/governor-demo — до | 50,14 МБ | 18,78 МБ | 4 131 797 | 5 934 959 | 15 263 | **4 147 060** | сверх (104 %) |
| spikes/governor-demo — после | 41,11 МБ | 14,52 МБ | 3 194 140 | 4 560 753 | 15 162 | **3 209 302** | 80 % |
| spikes/night-light — до | 48,18 МБ | 18,09 МБ | 4 016 840 | 5 802 186 | 15 186 | **4 032 026** | сверх (101 %) |
| spikes/night-light — после | 42,91 МБ | 15,38 МБ | 3 363 561 | 4 862 586 | 15 092 | **3 378 653** | 84 % |

Итого −0,65…−0,94 МБ brotli (−17…−23 %); все четыре в бюджете с запасом 0,6–0,8 МБ. Цифра «night-light 4,9 МБ»
из wk6-light — сборка без wasm-opt; с wasm-opt и старыми фичами было 4,03 МБ.
Время `we build web --release` с нуля (cargo + wasm-opt + сжатие с ассетами): 7–12 мин; из них wasm-opt 2,5–3,5 мин,
brotli q11 ~35 с (19 МБ `.wecl` шаблона). Повторная сборка без изменений Rust — только wasm-opt и сжатие.

Код по крейтам (walker-template, тела функций до wasm-opt, по секции name): было 20,2 МБ кода + 4,1 МБ data,
стало 15,8 + 3,4. Самые большие оставшиеся: bevy_ecs 33 % (мономорфизированные системы), bevy_reflect 10,5 %,
core 7 %, erased_serde 4 %, wgsl_parse 3,6 % (сборка шейдеров в рантайме), bevy_asset, bevy_render, bevy_pbr ~3 %.
Следующие кандидаты, если понадобится место: `bevy_log` с `EnvFilter` (regex ~0,15 МБ), `ron`/`erased_serde`
(мета ассетов; `meta_check: Never` уже стоит), wesl/wgsl_parse.

## Проверка, что ничего не потеряно (Mac Chrome 157, release)
- `we snapshot --device mac-chrome`, 5 поз шаблона, «после» против эталона «до»: FLIP mean 0,0002–0,0007
  (порог 0,001 пройден); шум «до» против «до» 0,00014–0,00035. С `gov=0&fog=low` (полное качество):
  0,0002–0,0004 при шуме 0,00015–0,0002. Глазами: старт, домик — те же.
  Замечание: первый снимок `start` после холодной загрузки отличается от повторных на 0,037 и в «до», и в «после»
  (сцена дозагружается) — эталоны снимать вторым прогоном.
- `we run --device mac-chrome`, ошибок 0 у всех четырёх (night-light — bloom on, кука on; cluster-forest — с ассетами
  из runtime2; governor-demo — апскейл регулятора).
- GPU шаблона с `tour=0&gov=0&fog=low`, по 2 прогона: до 38,7 мс p50, после 26,4 мс. Картинка та же (снимки выше),
  причину разницы не изолировал (кандидаты: проходы гизмо/AA, morph-ветки в мешевых шейдерах). С регулятором
  (`tour` по умолчанию) кадр шумный: до 10,1/14,1, после 12,8/18,3 мс p50/p95 — регулятор выбирает разные ступени,
  GPU p95 10,8 против 10,1 мс.

## Пересборки при разных `-p` (натив, dev, `[profile.dev.package."*"] opt-level=2`)
Последовательность команд в отдельном `CARGO_TARGET_DIR` (холодный первый шаг, дальше — переключения `-p`).
Mac M1 Pro был **сильно загружен параллельными сессиями** (load average 70–300), абсолютные секунды шумные;
надёжный признак — пересобирался ли Bevy (`Compiling bevy_render/bevy_pbr/...` в выводе).

| Шаг | до (main 842cf74) | после |
|---|---|---|
| `build -p we` (холодный) | 1126 с | 772 с* |
| `build -p walker-template` | 11 с | 60 с |
| `build -p cluster-forest` | **189 с, Bevy пересобран** | 64 с, без Bevy |
| `build -p governor-demo` | 31 с, Bevy пересобран частично | 48 с, без Bevy |
| `build -p bevy-web-spike` | **1103 с, Bevy пересобран целиком** | 59 с, без Bevy |
| `build -p we-quality` | **710 с, Bevy пересобран** | 7 с |
| `build -p we-clusters-bevy` | **430 с, Bevy пересобран** | 7 с |
| `test --no-run -p we -p we-cli -p we-mcp` | 42 с | 143 с (сборка тестов, без Bevy) |
| `build --workspace` | 71 с | 173 с (we-cluster, we-cli и пр., без Bevy) |
| снова `-p we`, снова `-p cluster-forest` | 1 с, 2 с | 7 с, 2 с |
| **сумма после холодного шага** | **2590 с** | **570 с** |
| размер target после всей последовательности | 19 ГБ | 11 ГБ |

\* «после» шёл в target, где `-p we` уже был собран до правки ron/png (ниже), поэтому первый шаг пересобрал
только часть; сравнивать холодные шаги не надо.

Почему было так: у каждого крейта свой список фич Bevy, а cargo собирает Bevy заново для каждого объединения фич
выбранных пакетов (артефакты разных объединений лежат рядом, поэтому повторное переключение уже бесплатно, но каждая
новая комбинация — 3–18 мин). Кроме самого Bevy было ещё два источника: `ron` (we-quality просил `std` по умолчанию,
bevy_asset — без) и `png` (we-snapshot/we-cluster с фичей `default`, Bevy — без): любая комбинация с we-quality/
we-snapshot меняла фичи ron/png → пересборка bevy_asset/bevy_image и всего выше. Теперь у обоих
`default-features = false`. Проверка: `cargo tree -e normal,build[,dev] --prefix none -f '{p}|{f}'` для 10 комбинаций
(`-p we`, каждого спайка, we-quality, we-clusters-bevy, we-light, набора тестов, `--workspace`, we-compat и
we-cluster с dev-зависимостями) — у всех общих внешних пакетов одинаковые фичи.

Правило: фичи Bevy меняются только в корневом `Cargo.toml`; новая зависимость, которая есть и в графе Bevy
(serde, ron, png, image, wgpu, naga…), подключается с теми же фичами, что у Bevy (`default-features = false` и
нужное явно). Рекомендованная команда остаётся любой: `cargo build -p <что угодно>` не трогает Bevy.

## Не проверено
- iPhone (кадр/старт с новым набором фич) — телефон на этой неделе занят проверками лида.
- Safari на Mac для релизной сборки.
- `we/gltf` проверен только `cargo check -p we --features gltf --target wasm32-unknown-unknown` (ок); загрузка `.glb` в рантайме не запускалась.
- Размеры в таблице сняты до правки ron/png (`default-features = false`); на wasm она не влияет (ron `std` =
  только `serde/std`, png без фич), повторно не мерили.
