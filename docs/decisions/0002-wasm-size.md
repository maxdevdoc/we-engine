# 0002. Размер wasm спайка: 4,28 → 3,16 МБ brotli

Дата: 2026-12-13. Статус: принято. Неделя 2 этапа 0. Цель Ц7: wasm + JS движка ≤ 4 МБ brotli.

## Как мерили
Конвейер `tools/build-web.sh`: `cargo build --release` (wasm32) → `wasm-bindgen 0.2.130 --target web` →
`wasm-opt -Oz` (binaryen 132; bulk-memory, nontrapping-fptoint, sign-ext, mutable-globals,
reference-types, multivalue) → `brotli -q 11`. Байты десятичные (1 МБ = 10⁶ байт), как в 0001.
JS-обвязка `bevy_web_spike.js` во всех шагах ≈ 15 КБ brotli и в таблицу не входит.
Сцена и проверка — спайк `spikes/bevy-web` (PBR, тени луны и фонарика, точечный свет, туман).

| Шаг | Что изменено | wasm после wasm-opt | **brotli** | Δ к пред. |
|---|---|---|---|---|
| S0 | исходный спайк (0001): `opt-level="s"`, `strip=true`, фичи `default_app` + `3d_bevy_render` | 20 627 410 | **4 280 128** | — |
| S1 | + `we-compat` (WE-0002); `strip=false`, имена и DWARF снимает `wasm-opt --strip-debug --strip-producers` | 20 604 177 | **4 282 699** | +2,6 КБ |
| S2 | + `tracing`/`log` `release_max_level_info` (debug/trace вырезаны) | 20 516 305 | 4 272 233 | −10 КБ |
| S3 | + явный список фич Bevy (ниже) | 16 870 165 | 3 567 016 | −705 КБ (−16,5 %) |
| S3c | то же + `wasm-opt --converge` | 16 838 722 | 3 559 998 | −7 КБ (−0,2 %) |
| S4 | + `opt-level="z"` | 13 962 768 | 3 156 520 | −410 КБ (−11,5 %) |
| **S5** | **итог: S1 + фичи + `opt-level="z"`, без S2 и без `--converge`** | 14 012 512 | **3 163 074** | **−1 117 КБ (−26 %) к S0** |

Итого wasm + JS = 3 178 092 байт brotli (≈ 3,18 МБ, запас 0,82 МБ до Ц7).

## Что и почему
**`strip=false`.** С `strip=true` rustc выбрасывает секцию `target_features`, и wasm-bindgen
предупреждает, что не видит фичи wasm. Теперь cargo оставляет символы, а `wasm-opt --strip-debug
--strip-producers` убирает имена/DWARF уже после bindgen. На размер не влияет (+0,06 % вместе с we-compat),
зато сырой wasm из `target/` годится для анализа размера по именам функций.

**Уровень логов (S2) не взяли.** Выигрыш 10 КБ (0,2 %): Bevy почти не пишет debug/trace в горячем коде,
а вырезать их статически — значит лишить агента `RUST_LOG=debug` в вебе. Регекс-движок `EnvFilter`
(~170 КБ до оптимизации) остаётся вместе с `bevy_log`: консоль Bevy в браузере нужна для ошибок с подсказкой.

**Фичи Bevy (S3).** Вместо `default_app` + `3d_bevy_render` спайк перечисляет фичи явно:
`std, async_executor, bevy_asset, bevy_log, bevy_render, bevy_core_pipeline, bevy_pbr, bevy_light,
bevy_camera, bevy_color, bevy_image, bevy_mesh, bevy_shader, bevy_material, bevy_window, bevy_winit,
bevy_gltf, bevy_mikktspace, ktx2, zstd_rust, tonemapping_luts, png, web, webgpu, touch, mouse, keyboard`.

| Убрано | Функциональная цена | Нужно ли этапу 0 |
|---|---|---|
| `bevy_text` (parley, harfrust, fontique, read-fonts) | нет текста в 3D/UI Bevy | нет: HUD и отчёты — HTML |
| `bevy_animation`, `gltf_animation`, `morph`, `morph_animation` | glTF грузится без клипов и морф-целей | нет («анимация сверх Bevy» вне этапа 0); вернуть фичей, когда понадобится |
| `bevy_gizmos`, `bevy_gizmos_render` | нет отладочных линий | нет; для отладки агент получает снимок и замеры |
| `bevy_anti_alias`, `smaa_luts` | нет SMAA/TAA/FXAA/CAS; MSAA остаётся (он в `bevy_render`) | MSAA хватает; TAA вернуть вместе с апскейлом, если выберем его |
| `bevy_post_process` | нет bloom, DoF, motion blur, хроматической аберрации | туман и тонмаппинг — в `bevy_pbr`/`bevy_core_pipeline`, остались; bloom вернуть для ночной сцены, если FLIP потребует |
| `hdr` (загрузчик .hdr/.exr) | нельзя грузить HDR-окружения в рантайме | нет: свет и пробы запекаются офлайн в KTX2 |
| `bevy_state` | нет `States` | нет |
| `reflect_auto_register` | пользовательские `#[derive(Reflect)]` не регистрируются сами | регистрировать вручную (`app.register_type`) в фасаде L6 |

Оставлено то, что нужно дорожной карте: PBR, тени, туман, тонмаппинг с LUT, glTF (+ mikktspace),
KTX2 + zstd (компрессия текстур под профиль), PNG, winit с вводом (мышь, клавиатура, тач), бэкенд WebGPU.
Что осталось тяжёлым (код до wasm-opt, S3): `bevy_ecs` 29 % (мономорфизированные системы),
`bevy_reflect` 10 %, `erased_serde` 4 %, `wgsl_parse`+`wesl` 3,4 % (сборка шейдеров в рантайме),
`ron` 2 % (мета ассетов). Это следующие кандидаты, если понадобится место.

**`opt-level="z"` (S4).** −11,5 %. Цена — скорость: на Mac Chrome кадр не изменился (8,3/10,7 мс, упор в vsync 120),
на Mac Safari 24 мс p50 у S1 и S5 одинаково (машина была загружена параллельными сборками, поэтому
абсолютные цифры Safari здесь не сравнимы с 0001). Холодный старт в Chrome: init 0,27 с (S0) против
0,29–0,33 с (S4/S5) — в пределах шума. **Проверить на iPhone 11** кадр p50/p95 и холодный старт S5;
если CPU-часть кадра вырастет заметно, вернуть `"s"` (+410 КБ, всё равно 3,57 МБ < 4 МБ).

**`--converge`.** −7 КБ за многократно большее время сборки — выключено по умолчанию (`CONVERGE=1`).

## Как воспроизвести
`tools/build-web.sh` (переменные `CARGO`, `WASM_BINDGEN`, `WASM_OPT`, `BROTLI` — пути к инструментам).
Размер по крейтам: секция `name` в `target/wasm32-unknown-unknown/release/bevy-web-spike.wasm`
(после `strip=false` она есть), суммы тел функций по первому крейту в v0-имени.
