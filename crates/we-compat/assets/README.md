`tony_mc_mapface.ktx2` is the Tony McMapface tonemapping LUT, copied unchanged from
`bevy_core_pipeline` 0.20.1 (`src/tonemapping/luts/`, MIT OR Apache-2.0; the LUT is by Tomasz Stachowiak,
https://github.com/h3r2tic/tony-mc-mapface, MIT OR Apache-2.0). `we-compat/src/lut.rs` embeds it in place of
Bevy's `tonemapping_luts` feature, which would also embed two LUTs the engine does not use.
