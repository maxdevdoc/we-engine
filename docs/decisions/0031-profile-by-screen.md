# 0031. The iPhone profile is picked by the screen, not by the user agent alone

Date: 2026-12-17. Status: accepted.

**Problem.** `Profile::Auto` took `iphone-15` for every iPhone: Safari's user agent names no model and the WebGPU
adapter says only "apple". An iPhone 11 therefore started on the iphone-15 settings (4x MSAA, 2048 px shadows,
3 cascades) unless the page had `?profile=iphone-11`, which only our own runs pass. Measured on the iPhone 11, B2,
warm cache (docs/device-runs/2026-12-17-iphone16e-and-cold-load.md): scene-ready 12.2 s and frame 20 / 31 / 70 ms
on `iphone-15` against 4.7 s and 20 / 29 / 42 ms on `iphone-11`. The `iphone-16e` profile was never chosen at all.

**Decision.** On an iPhone user agent the page's screen (`screen.width/height`, `devicePixelRatio`) picks the
profile (`Profile::iphone_for_screen`):

| screen (physical px, portrait) | phones | profile |
|---|---|---|
| pixel ratio 2; or 1125x2436, 1242x2688, 1080x1920, 1242x2208 | XR, 11, SE; X, XS, 11 Pro (Max), 8 Plus: A13 and older | `iphone-11` |
| 1170x2532 | 16e, 12, 13, 14 | `iphone-16e` |
| anything else | 15, 16, 17 and their Pro / Plus / Max, future screens | `iphone-15` |

`?profile=` still wins; iPad, Android and desktop are unchanged. The table is a guess for every phone except the two
measured ones (11 and 16e): a 12 (A14) gets the 16e (A18) profile, an SE 3 (A15) the iphone-11 one. A wrong guess
costs quality or a few seconds of governor descent, not correctness.

**Check.** iPhone 11, B2, no `?profile=`: `governor.profile = iphone-11`, scene-ready 4.8 s, frame 18 / 24 / 33 ms,
`errors: []`. The 16e was not re-run with this build (its screen, 390x844 @3, is a unit-test case).
