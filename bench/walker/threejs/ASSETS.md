# Ассеты

Все внешние ассеты — CC0. Всё остальное сгенерировано кодом при загрузке.

## Внешние (CC0, Poly Haven — https://polyhaven.com, лицензия CC0 1.0)

Скачаны в 1K JPG (`assets-src/`), пережаты в 512×512 WebP (`public/tex/`, всего ~360 КБ).

| Файл в `public/tex/` | Источник | Где используется |
|---|---|---|
| `pine_bark_diff.webp`, `pine_bark_nor_gl.webp` | https://polyhaven.com/a/pine_bark | кора деревьев, бревна, пни |
| `forest_ground_04_diff.webp`, `forest_ground_04_nor_gl.webp` | https://polyhaven.com/a/forest_ground_04 | земля (с блендингом трава/тропа/грязь у воды) |
| `rock_boulder_dry_diff.webp`, `rock_boulder_dry_nor_gl.webp` | https://polyhaven.com/a/rock_boulder_dry | камни (трипланар + мох), печная труба, опоры домика |
| `weathered_planks_diff.webp`, `weathered_planks_nor_gl.webp` | https://polyhaven.com/a/weathered_planks | бревенчатые стены, пол, крыльцо, крыша, мебель |

## Процедурные (код в `src/`)

| Что | Где |
|---|---|
| Ель/пихта (3 LOD), сухое дерево (3 LOD) | `src/trees.ts` |
| Валуны (икосфера + шум, 3 LOD), бревна, пни, папоротники | `src/props.ts` |
| Домик: бревенчатые стены с вырезами окон/двери, крыша из ~1000 дранок, крыльцо, перила, ступени, каменная труба, интерьер (стол, печатная машинка, лампа, стул, кровать, полка с книгами, печь, дрова, ковёр, бутылки) | `src/cabin.ts` |
| Рельеф, озеро, тропа | `src/world.ts`, `src/terrain.ts` |
| Трава (GPU-размещение по запечённой карте высот) | `src/grass.ts` |
| Текстуры: веточка хвои, «масса хвои» для дальних LOD, папоротник, куки фонарика, шум, нормали ряби воды, годовые кольца, ковёр, плед | `src/textures.ts` (Canvas 2D / DataTexture) |
| Небо: луна, звёзды, облака | `src/sky.ts` (шейдер) |
| Звук: ветер, сверчки, сова, плеск воды, шаги (земля/дерево), щелчок фонарика | `src/audio.ts` (WebAudio, синтез) |
| Иконки PWA | `tools/icons.mjs` (SVG → PNG через Chrome) |

## Библиотеки (npm)

- three 0.187.0 — MIT
- vite, vite-plugin-pwa (workbox) — MIT
- typescript — Apache-2.0
- playwright-core — Apache-2.0 (только для проверки/замеров, в сборку не входит)
