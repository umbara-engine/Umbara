# Graphics

`Graphics` holds the game's [graphics settings](../concepts/rendering.md#graphics-settings),
as Project Settings set them, and lets scripts change them while the game runs: an options
menu, or settings picked by device. Changes apply from the next frame.

| Setting | Values |
|---|---|
| `Graphics.render_scale` | `number`, 0.25 to 1 (kept within). |
| `Graphics.upscaler` | `"Point"` (square pixels, unblurred), `"Bilinear"`, `"DittoSR"` |
| `Graphics.sharpness` | `number`, 0 to 1: DittoSR's sharpening. |
| `Graphics.shadows` | `"Off"`, `"Low"`, `"Medium"`, `"High"` |
| `Graphics.shadow_distance` | `number`, meters. |
| `Graphics.shadow_cascades` | `number`, 1 to 4 (kept within): the sun's shadow maps along the view. |
| `Graphics.cascade_split` | `number`, 0 (even) to 1 (logarithmic): where the cascades split. |
| `Graphics.shadow_filtering` | `"PerLight"`, `"Hard"`, `"Soft"`, `"PCSS"` |
| `Graphics.shadow_softness` | `number`, 0.25 to 4 (kept within): how wide soft edges are. |
| `Graphics.texture_quality` | `"VeryLow"`, `"Low"`, `"Medium"`, `"High"`: textures at an eighth, a quarter, half or all of their size. |
| `Graphics.reflection_probes` | `boolean` |
| `Graphics.occlusion_culling` | `boolean` |
| `Graphics.order_independent_transparency` | `boolean` |
| `Graphics.vsync` | `boolean` |
| `Graphics.frame_generation` | `"Off"`, `"2x"`, `"3x"`, `"4x"`, `"Auto"`: images made between each two frames drawn, two to four times the frames shown; Auto as many as reach the screen's refresh rate. |
| `Graphics.hdr_output` | `"Off"`, `"On"`, `"Auto"`: [HDR output](../concepts/rendering.md#hdr-output) in the player, where the display can show it; Auto only when it says it's in HDR. |
| `Graphics.paper_white` | `number`, nits, 10 to 10,000 (kept within): how bright white is with HDR output. |
| `Graphics.peak_brightness` | `number`, nits, 0 to 10,000 (kept within): the brightest highlights with HDR output, never past the display's; 0 the display's own. |
| `Graphics.hdr_supported` | `boolean`, read only: the window can show HDR (its display is in HDR, or could be). Always false in the editor. |
| `Graphics.ray_tracing` | `boolean`: reflections set to Ray Traced trace through the scene. |
| `Graphics.ray_traced_shadows` | `boolean`: with `ray_tracing`, on ray-tracing hardware, the sun's shadows are traced through the scene. |

Setting an unknown name, a value of the wrong type or a choice that doesn't exist is an
error. Post-processing effects (ambient occlusion, reflections, bloom…) are each
[volume](components.md#volume)'s: a script changes them on a volume
(`entity.post_volume.bloom.intensity`). Anti-aliasing is each camera's (its
[Camera](components.md#camera)'s `anti_aliasing` and `msaa`).

```lua
--!strict
local Options = GameScript()

-- Quality presets for an options menu.
function Options:set_quality(level: string)
    if level == "Low" then
        Graphics.render_scale = 0.5
        Graphics.upscaler = "DittoSR"
        Graphics.shadows = "Low"
        Graphics.shadow_cascades = 2
        Graphics.shadow_filtering = "Hard"
        Graphics.texture_quality = "Low"
        Graphics.reflection_probes = false
    elseif level == "Medium" then
        Graphics.render_scale = 0.75
        Graphics.upscaler = "DittoSR"
        Graphics.shadows = "Medium"
        Graphics.shadow_cascades = 3
        Graphics.shadow_filtering = "PerLight"
        Graphics.texture_quality = "Medium"
        Graphics.reflection_probes = true
    else
        Graphics.render_scale = 1
        Graphics.upscaler = "Bilinear"
        Graphics.shadows = "High"
        Graphics.shadow_cascades = 4
        Graphics.shadow_filtering = "PerLight"
        Graphics.texture_quality = "High"
        Graphics.reflection_probes = true
    end
end

return Options
```

In the editor, changes made by scripts last until Stop; the project's settings stay as they
were.

## The scene's lighting

`Lighting` is the scene's own sky, ambient light, reflections and fog (*Window > Lighting*),
read and changed while the game runs; the next frame shows the change:

```lua
Lighting.fog = not Lighting.fog
Lighting.fog_color = Color(0.55, 0.6, 0.7)
Lighting.sky = "Gradient"            -- "Procedural", "Physical", "Gradient", "Hdri", "Color"
Lighting.ambient_intensity = 0.6
```

Its settings are the Lighting window's, by their names: `sky`, `sky_tint`, `ground_color`,
`atmosphere`, `sun_size`, `haze`, `clouds`, `cloud_coverage`, `cloud_density`,
`cloud_height`, `cloud_thickness`, `cloud_wind_speed`, `cloud_wind_direction`,
`cloud_shadows`, `gradient_top`, `gradient_horizon`, `gradient_bottom`, `hdri`,
`hdri_rotation`, `hdri_exposure`, `sky_color`, `ambient` (`"Sky"`, `"Gradient"`, `"Color"`),
`ambient_intensity`, `ambient_color`, `reflection_intensity`, `fog`, `fog_mode` (`"Linear"`,
`"Exponential"`, `"ExponentialSquared"`), `fog_color`, `fog_density`, `fog_start`,
`fog_end` and `realtime_gi` (the scene's [realtime global illumination](../concepts/lighting.md#realtime-global-illumination),
on or off: a cinematic leaving a lit hall for space). One it doesn't have, or a value it can't take, is an error. A scene loaded again
starts with its own.

A storm coming in: the clouds thicken and darken over a minute, the wind picks up.

```lua
local Storm = {}
-- One weather for the scene: kept by the script, not by each entity it's on.
local t = 0

function Storm:start()
    Lighting.sky = "Physical"
    Lighting.clouds = true
end

function Storm:update(dt: number)
    t = math.min(t + dt / 60, 1)
    Lighting.cloud_coverage = 0.3 + 0.65 * t
    Lighting.cloud_density = 1 + t
    Lighting.cloud_wind_speed = 8 + 22 * t
    Lighting.haze = 1 + 2 * t
end

return Storm
```
