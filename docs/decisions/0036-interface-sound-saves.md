# 0036. Interface, sound files and saves belong to the page

Date: 2026-12-25. Status: accepted.

## Question
A game could show no text, menu or inventory, play no file of its own and keep no progress.

## Decision
The browser already does all three well, so the engine sends it state and keeps the wasm small: no font, text shaper,
layout engine or audio codec inside (`bevy_ui` + `bevy_text` would bring the first three, and a font with Cyrillic).

- **`Ui`** (`ui.rs`, `page.js`): the game says what is on the screen, as often as it likes; the state goes to the page as
  JSON only when it changed. Labels, bars, messages, one panel at a time (text, buttons, slots, sliders). Text goes
  through `textContent` only. An open panel stops `Time<Virtual>` (unless `.live()`), frees the mouse and takes the
  keys. `menu_requested()` joins Escape, the mouse let go (a captured mouse hides Escape from the page), the hidden tab
  and the touch menu button. `action(id, key, label)` = a key and a round touch button in a place the built-in ones
  leave free.
- **`SoundFile`** (`soundfile.rs`): decoded by `decodeAudioData`; mp3, m4a and wav play everywhere. Two audio contexts:
  pausing suspends the effects (with the synthesized `Sounds`), music and interface sounds go on; a hidden tab
  suspends all. Music is one at a time with a 2 s crossfade. It is decoded whole (23 MB per stereo minute at 48 kHz):
  an `<audio>` element would stream it, but Safari then asks for byte ranges, which the service worker of the PWA shell
  cannot cache.
- **`Saves`** (`saves.rs`): serde types as JSON in `localStorage`, one namespace per folder of the site, about 5 MB. Writes are
  synchronous: a save is on the device when `write` returns. IndexedDB would hold more, but answers later, and a tab
  that is being closed does not wait. `navigator.storage.persist()` is asked on the first save.

Measured runs and snapshots: panels do not open (`?ui=1` lets them), sound is silent but files load (`?sound=1`), saves stay
in memory (`?saves=1` = the real ones). Otherwise a title screen would stop the measurement.

## Limits
- The interface is not in `we snapshot` pictures and natively not drawn; natively sound files do not play.
- Safari deletes the data of sites not opened for 7 days unless the game is on the Home Screen: saves are not a backup.
- On an iPhone the ring/silent switch mutes web audio.

## Checked
`spikes/mechanics?selftest=1` (a stand, not a game) walks through a two-storey house by pressing keys and clicks the
page's own buttons: 13 checks (door, stairs, upper floor and zone, taking by a ray, the fall, the lift, pause, standing time,
slider, save, bag by its key, impact) pass in Chrome and Safari on an Apple M1 Pro. By hand over DevTools in Chrome: captured
mouse and Escape, audio contexts suspended by a pause, touch buttons at 844x390. Not checked on a phone.
