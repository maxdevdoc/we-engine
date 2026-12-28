# 0043. The stall a minute in: Safari recompiles the game; nothing shipped against it

Date: 2026-12-28. Status: accepted. Related: 0040 (`FramePace`).

## Question
Long runs of the coffee game on an iPhone 11 stall about a minute after the start: 0.5–2 s of 80–190 ms frames, with the CPU
part about three times slower too. What is it, and what can the engine do?

## What it is
11 stalls in 11 recorded runs began 3328–3484 frames after scene-ready, while in seconds they were spread from 64 to 77.
So something counts frames. Ruled out on the phone, one run or more each: GPU timing, the engine's own texture reaper
(`reaper=0`), sound (silent files), half the resolution, 6000 more short-lived JS objects a frame, turning the camera; and a bare
WebGPU page with a similar CPU and GPU load, also with the game's rate of new WebGPU objects, ran 150 s evenly.

The explanation that fits (inferred, not seen on the phone itself): JavaScriptCore moves a wasm function to its optimising
compiler (OMG) once a counter passes a threshold, and one call adds 15. With the threshold of 50000 in the JavaScriptCore we know
that is 3333 calls. Everything an engine runs once a frame gets there in the same few frames, and the compiler threads
take the cores from the game. In Safari on the Mac, `sample` showed `JSC::Wasm::OMGPlan` busiest 47–57 s after the start,
around the same frame count. A page cannot change the thresholds. WebKit's main branch already has other ones (25000,
scaled by function size): a later iOS will spread or move the moment.

## Tried: 30 fps around that moment
Drawing at half rate from frame 3270 to 3520 after scene-ready (about 8 s). Coffee game, iPhone 11, release without wasm-opt,
frames of 45 ms or more after the load:

| run | clean | stalls (slow frames, longest) |
|---|---|---|
| 30 fps from the start (`pace=half`) | 4 of 4 | (one more run gave no data for that moment; an earlier build stalled once at 113 s) |
| 30 fps for 8 s | 2 of 7 | 1 (46 ms), 7 (106), 22 (104), 9 (170), 11 (149) |
| full rate | 0 of 2 | 4 (101), 11 (156) |

The window opened in time in all four runs whose report shows it, and the stall came anyway once the phone was warm. A steady 30 fps leaves the
phone enough headroom, eight seconds of it do not.

## Decision
- Ship nothing: 8 s at 30 fps in every session for a stall it mostly does not prevent is a bad trade.
- A game that must never stall on an iPhone 11 can choose `FramePace::Half`.
- When comparing builds on an iPhone, leave out frames 3300-3600 after scene-ready, or compare them on purpose.

Not chosen: running the game's systems 3333 times behind the loading screen (many seconds).
