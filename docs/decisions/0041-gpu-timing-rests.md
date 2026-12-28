# 0041. A player's phone times the GPU rarely once quality has settled

Date: 2026-12-28. Status: accepted. Amends 0021 (every 8th frame on iPhones).

## Question
On a hot iPhone 11 every slowest frame of a trace was a timed one: the frame with timestamp queries and their readback
does not overlap the next (ADR 0021). Cool, that costs ~5 ms; hot, the timed frame took three times its neighbours
(105 ms against 35). One late frame in 8 is a steady jerk, clearest while the camera turns.

## Decision
- When no quality knob has changed for 15 s, 8 times fewer frames are timed (iPhone profiles: every 64th, about one a
  second at 60 fps). A knob change brings the profile's rate back for 15 s.
- Only for players. A measuring run (`?run=`) keeps its samples; `?gpurest=1` measures what a player gets.
- The governor needs no change: 8 samples over 2 s are enough for a decision. It reacts to a new load in about 8 s
  instead of 2; late frames are still seen every frame (`observe_frame`).

## Measured
Coffee game, iPhone 11, iOS Safari, `web-fast`, 555x1005, `pace=full`, warm phone, alternating runs, from 60 s after
scene-ready. "Uneven" = neighbouring frames that differ by 8 ms or more.

| run | governor | uneven | frames over 25 ms |
|---|---|---|---|
| no timing 1, 2 (`gpuevery=1000000`) | off | 11 %, 18 % | 38 %, 25 % |
| every 8th 1, 2 | off | 33 %, 33 % | 35 %, 27 % |
| resting 1, 2 (`gpurest=1`) | on | 13 %, 18 % | 18 %, 18 % |
| every 8th 1, 2 | on | 32 %, 32 % | 26 %, 29 % |
| resting + `FramePace::Auto` 1, 2 | on | 4 %, 6 % | (30 fps most of the time) |

Three more runs on the same hot phone, counted from 20 s after scene-ready: `pace=half` 1.7 % and 2.1 % uneven, auto 12 %
(it went to 30 fps after 56 s and tried 60 for 35 s in between). In two of the three the governor still lowered the
resolution to 414x750: the half rate and rare timing do not keep a hot phone at full resolution every time.

## Not explained
A burst of 100-280 ms frames lasts about 2 s, 58-75 s after scene-ready, in most long runs at the full rate, with timing or
without. Scripts, uploads and new resources are ordinary in those frames, the CPU is slower too. Of four runs held at
30 fps from the start one had it, later (113 s); a light scene (`spikes/ocean`) did not. A clock step of the phone
after a time of full load would fit; not proven.
