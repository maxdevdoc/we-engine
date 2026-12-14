# Point lab (ADR 0023)

Point-light shadows on cluster meshes vs Bevy's `Mesh3d`: a room (door, window, table, chair), a lamp, a crate
under the window and a post by the door outside. `sh tools/gen-assets.sh && we build web`, then e.g.
`we snapshot --device mac-chrome --poses inside,outside,door --query mesh=bevy` (Bevy reference) and the same with
`mesh=cluster` / `mesh=mix`. Flags: `mesh=cluster|bevy|mix`, `shadow=0|1`, `move=1` (lamp circles), `rooms=N`
(N rooms 14 m apart, one lamp each). Numbers: docs/decisions/0023-point-shadows.md.
