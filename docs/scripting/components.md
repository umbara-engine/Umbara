# Components

`entity:get_component(name)` gives a built-in component, whose fields read and set by name,
as the Inspector shows them in `snake_case`. Names are matched without spaces or case:
`"MeshRenderer"`, `"Mesh Renderer"` and `"meshrenderer"` are the same. A name that's no
component and no script (a typo) is always `nil`: the log warns about it, once.

```lua
local light = self.entity:get_component("Light")
if light then
    light.intensity = 2.5
    light.color = Color(1, 0.6, 0.3)
    light.shadows = "Pcss"
end
```

Field values in Luau:

| In the Inspector | In Luau |
|---|---|
| Number | `number` |
| Checkbox | `boolean` |
| Vector, colour, rotation | `vector` (colours 0 to 1; rotations in degrees) |
| Colour with opacity (the interface's) | `vector` for the colour (setting it keeps the opacity); the opacity is `alpha` for `color`, `<name>_alpha` (or `<name>_color_alpha`) for `<name>_color` (`image.alpha = 0.5`, `fx.shadow_alpha = 0.3`, `line.fill_alpha = 1`) |
| Choice | `string`: the choice's name, as in the Inspector without spaces (`"SolidColor"`, `"Pcss"`) |
| Mesh, texture, material | `string`: `"cube"`, `"sphere"`, `"capsule"`, `"cylinder"`, `"plane"`, or an asset's reference |
| Layer mask | `number` (see [`Layers.mask`](layers-and-log.md#layers)) |
| Entity | its `id`; set it with an entity or `nil` |

A NaN or infinite number (or a vector holding one) is refused, with a warning once, and the
field keeps its value.

`entity:get_component_in_children(name)` looks on the entity and below it (in hierarchy
order), `entity:get_components_in_children(name)` gives them all, and
`entity:get_component_in_parent(name)` looks on it and above it: built-in components and
scripts alike.

`entity:add_component(name)` adds one (with its defaults) and returns it;
`entity:remove_component(name)` removes it (a script too, by its name).

## Reference

### Mesh Renderer

`mesh`, `material`, `color`, `texture`, `cast_shadows`, `receive_shadows`, `receive_decals`,
`light_layers` (a bit each), `probe_anchor` (the entity its light and reflection probes are
read at; see [probe anchors](../concepts/lighting.md#probe-anchors)), `enabled`.

```lua
local mr = self.entity:get_component("MeshRenderer")
mr.mesh = "sphere"
mr.color = Color(0.2, 0.8, 0.3)
```

`self.renderer` (and `entity.renderer`, and `get_component("MeshRenderer")`) is the same
component, with its material's properties for this renderer alone: the material asset is untouched, and other renderers
using it don't change (a hit flash, an enemy dissolving, a damaged tint). Properties go by
the names the material's shader declares: the Standard shader's `base_color`, `base_map`,
`metallic`, `smoothness`, `emission`, `emission_intensity`…, or a custom shader's own.
Standard's optional [layers](../concepts/materials-and-textures.md#layers-clearcoat-sheen-anisotropy-transmission-specular)
are set the same way: their toggles `clearcoat`, `sheen`, `anisotropy`, `transmission` and
`specular` (`set_bool`), and their settings `clearcoat_strength`, `clearcoat_smoothness`,
`sheen_color`, `sheen_roughness`, `anisotropy_strength`, `anisotropy_rotation` (degrees),
`transmission_amount`, `transmission_thickness`, `attenuation_color`, `attenuation_distance`,
`specular_strength`, `specular_color`, `ior` and `layers_map`.

```lua
-- The car's paint gets a clear varnish.
self.renderer:set_bool("clearcoat", true)
self.renderer:set_float("clearcoat_smoothness", 0.95)
```

| Method | |
|---|---|
| `set_float(name, value)`, `set_int(name, value)`, `set_bool(name, value)` | Numbers, whole numbers, toggles (and choices, by their number from 0). |
| `set_color(name, color, alpha?)` | sRGB, as `Color()` fields are; `alpha` 1 unless given. |
| `set_vector(name, v, w?)` | |
| `set_texture(name, texture)` | A `Texture()` field, a GUID, or `nil` for none. |
| `get_property(name)` | What a script set: a number; a vector and its fourth value; a texture's GUID. `nil` when it's the material's own. |
| `clear_property(name?)` | Back to the material's value (all of them without a name). |

A value of a kind the property isn't (a texture for a number) is left out, and so is a NaN or
infinite number (with a warning, once). They last while
the game runs. While it plays, the Inspector shows a selected renderer's in a **Set by
Scripts** section above its material (the material's own block shows the material as it is,
for every renderer that uses it); changed there, they change that renderer alone.

```lua
function Enemy:hit()
    self.renderer:set_color("emission", vector.create(1, 1, 1))
    self:invoke(function(self)
        self.renderer:clear_property("emission")
    end, 0.1)
end
```

#### Shader globals

`Shader.set_global_float(name, value)`, `set_global_color(name, color, alpha?)`,
`set_global_vector(name, v, w?)` and `set_global_texture(name, texture)` give every
material's property of that name a value, where the material doesn't set it itself (a
renderer's own values still win). For what a whole world shares: a wind strength, a time of
day, a global tint. `Shader.get_global(name)` reads one, `Shader.clear_global(name?)` takes
it (or all of them) away. They outlive scene changes.

```lua
Shader.set_global_float("wind_strength", 0.5 + math.sin(Time.time) * 0.3)
```

### Light

`kind` (`"Directional"`, `"Point"`, `"Spot"`, `"Area"`, `"Disc"`, `"Tube"`, `"Pyramid"`,
`"Box"`), `color`, `intensity`, `range`, `spot_angle`, `inner_spot_angle`, `area_size`, `shadows` (`"None"`, `"Hard"`, `"Soft"`, `"Pcss"`), `shadow_strength`,
`shadow_bias`, `shadow_normal_bias`, `light_size`, `contact_shadows`, `contact_shadow_length`,
`light_layers` (a bit each), `cookie` (a texture), `cookie_size`, `enabled`.

### Camera

`projection` (`"Perspective"`, `"Orthographic"`), `field_of_view`, `orthographic_size`,
`near`, `far`, `clear_flags` (`"Skybox"`, `"SolidColor"`, `"DepthOnly"`, `"Nothing"`),
`background`, `culling_mask`, `depth`, `anti_aliasing` (`"None"`, `"Fxaa"`, `"Smaa"`,
`"Taa"`), `taa_history`, `taa_clip`, `msaa` (`"Off"`, `"X2"`, `"X4"`, `"X8"`), `focus_distance`, `viewport_x`, `viewport_y`, `viewport_width`, `viewport_height`, `enabled`.

```lua
-- Zoom in while aiming.
function Aim:update(dt: number)
    local cam = self.entity:get_component("Camera")
    local target = if Input.held("Aim") then 30 else 60
    cam.field_of_view += (target - cam.field_of_view) * math.min(1, dt * 10)
end
```

### Volume

`mode` (`"Global"`, `"Local"`), `profile` (a post-processing profile asset; empty for the
graphics settings' default one), `weight` (0 to 1), `priority`, `shape` (`"Box"`,
`"Sphere"`), `size`, `radius`, `blend_distance`, `enabled`. The profile's values
(tonemapper, exposure, bloom, grading, vignette…) are in the asset. A volume's
weight fades a look in or out:

```lua
--!strict
local Hurt = GameScript()
Hurt.fade = Field(2, { tooltip = "Seconds the red vignette takes to fade" })

-- On an entity with a global volume whose profile has a red vignette, weight 0.
function Hurt:hit()
    self.entity:get_component("Volume").weight = 1
end

function Hurt:update(dt: number)
    local v = self.entity:get_component("Volume")
    v.weight = math.max(0, v.weight - dt / self.fade)
end

return Hurt
```

#### A volume's effects

`self.post_volume` (and `entity.post_volume`; not a sound's volume, which is
`audio.volume`) is the same component, with its profile's effects as this volume has them:
`post_volume.<effect>.<setting>`. Reading one gives what a script set on this volume, or its
profile's value. Setting one changes it **for this volume alone**: the profile asset, and
other volumes using it, stay as they are (as a renderer's material properties do). The
volume then blends what it has over what's under it, by its weight, as always. A NaN or
infinite number is refused (with a warning, once).

```lua
--!strict
local Options = GameScript()
Options.volume = Entity("Volume")

function Options:low_quality()
    local post = (self.volume :: Entity).post_volume
    post.ambient_occlusion.enabled = false
    post.reflections.quality = "Low"
    post.bloom.intensity = 0.2
    post.vignette.color = Color(0.4, 0, 0)
end

function Options:defaults()
    (self.volume :: Entity).post_volume:reset()   -- back to its profile's
end

return Options
```

- An effect's `enabled` turns it on in this volume (its settings as the volume has them),
  or off: the volume then fades it out of what's under it, as a profile with the effect
  unticked does.
- `post_volume:reset()` takes everything back to the profile's, `reset("bloom")` an effect's
  settings, `reset("bloom", "intensity")` one (as does setting it to `nil`).
- An unknown effect or setting, a choice that doesn't exist or a value of the wrong type is
  an error. Numbers aren't kept within the Inspector's ranges.
- What scripts set lasts while the game runs (in the editor, until Stop).

| Effect | Settings |
|---|---|
| `tonemapping` | `enabled`, `mode` (None, Neutral, Agx, Aces, Lookup), `contribution` |
| `exposure` | `enabled`, `mode` (Fixed, Automatic), `compensation`, `min_ev`, `max_ev`, `adaptation_speed` |
| `local_exposure` | `enabled`, `strength`, `limit` |
| `bloom` | `enabled`, `intensity`, `threshold`, `scatter`, `tint` (colour) |
| `color_adjustments` | `enabled`, `temperature`, `tint`, `contrast`, `saturation`, `shadows_tint` (colour), `highlights_tint` (colour) |
| `color_grading` | `enabled`, `red_out` (vector), `green_out` (vector), `blue_out` (vector), `lift` (vector), `gamma` (vector), `gain` (vector), `hue_shift`, `lookup_contribution` |
| `vignette` | `enabled`, `intensity`, `smoothness`, `color` (colour), `rounded` |
| `chromatic_aberration` | `enabled`, `intensity` |
| `ambient_occlusion` | `enabled`, `mode` (Off, Gtao, Cortao), `quality` (Low, Medium, High), `intensity`, `radius`, `denoise`, `resolution` (Full, Half) |
| `global_illumination` | `enabled`, `intensity`, `resolution` (Full, Half, Third, Quarter), `rays`, `steps`, `radius`, `thickness`, `radiance_clamp`, `max_distance`, `diffuse_reflectance`, `refine_hits`, `hit_rejection`, `spatial_radius`, `temporal_smoothing`, `temporal_weight`, `ambient_override`, `ambient_removal`, `ambient_reflectance`, `keep_shadows`, `debug` |
| `reflections` | `enabled`, `tracing` (ScreenSpace, RayTraced), `intensity`, `distance`, `quality` (Low, Medium, High), `thickness`, `max_roughness`, `blur` |
| `depth_of_field` | `enabled`, `mode` (Manual, Physical), `focus_distance`, `focus_distance_mode` (Volume, Camera), `quality` (Low, Medium, High), `focus_range`, `near_transition`, `far_transition`, `near_blur`, `far_blur`, `focal_length`, `aperture`, `max_blur` |
| `motion_blur` | `enabled`, `intensity` |
| `sharpening` | `enabled`, `sharpness` |
| `volumetric_fog` | `enabled`, `density`, `base_height`, `height_falloff`, `anisotropy`, `tint` (colour), `sky_light`, `local_lights`, `max_distance`, `quality` (Low, Medium, High) |
| `god_rays` | `enabled`, `intensity`, `threshold`, `ray_length`, `decay`, `quality` (Low, Medium, High), `tint` (colour) |

Curves (Color Grading's) and the project's own effects aren't among them: switch the
volume's `profile` for those.

### Rigid Body

`body_type` (`"Dynamic"`, `"Kinematic"`, `"Static"`), `mass`, `linear_damping`,
`angular_damping`, `gravity_scale`, `interpolate`, `continuous`, `freeze_position_x`/`_y`/`_z`,
`freeze_rotation_x`/`_y`/`_z`, `enabled`. Velocities and forces are on
[`self.rigidbody`](physics.md#rigidbody).

### Collider

`shape` (`"Box"`, `"Sphere"`, `"Capsule"`, `"Cylinder"`, `"ConvexHull"`,
`"ConvexDecomposition"`, `"Mesh"`, `"Optimized"`), `fit_to_mesh`, `center`, `size`, `radius`,
`height`, `parts`, `faces` and `mesh_layers` (a layer mask: Optimized), `is_trigger`,
`material` (a physics material's GUID; `""` for the physics settings' default one), `enabled`.

### Character Controller

`height`, `radius`, `center`, `step_offset`, `slope_limit`, `skin_width`, `snap_to_ground`,
`enabled`. Moving is on [`self.character`](physics.md#charactercontroller).

### Nav Agent, Nav Area, Nav Link, Nav Obstacle

Nav Agent: `speed`, `acceleration`, `angular_speed`, `stopping_distance`, `radius`, `height`,
`avoidance`, `update_rotation`, `base_offset`, `enabled`; where it goes is on
[`self.agent`](navigation.md#navagent). Nav Area: `size`, `walkable`, `cost`, `enabled`. Nav
Link: `end`, `bidirectional`, `cost`, `enabled`. Nav Obstacle: `center`, `size`, `carve`,
`enabled`. Areas and links are baked into the navmesh: changing them while the game runs
does nothing until it's baked again; obstacles are read every frame.

### Joint

`kind` (`"Fixed"`, `"Hinge"`, `"Ball"`, `"Slider"`, `"Spring"`), `connected`, `anchor`,
`connected_anchor`, `axis`, `use_limits`, `min_limit`, `max_limit`, `rest_length`,
`stiffness`, `damping`, `collide_connected`, `motor` (`"Off"`, `"Speed"`, `"Position"`),
`motor_speed`, `motor_target`, `motor_force`, `break_force`, `break_torque`, `enabled`. See
[Joints](physics.md#joints).

### Reflection Probe

`mode` (`"Baked"`, `"Realtime"`), `refresh` (`"OnStart"`, `"EveryFrame"`, `"ViaScripting"`),
`size`, `blend_distance`, `box_projection`, `importance`, `intensity`, `enabled`.
`render()` asks a realtime probe set to **Via Scripting** for a new capture.

### LOD Group

`lod1`, `lod2`, `lod3`, `cull`, `enabled`.

### Wind Zone

`mode` (`"Directional"`, `"Spherical"`), `radius` (spherical), `main`, `turbulence`,
`pulse_magnitude`, `pulse_frequency`, `enabled`. See
[Wind](../concepts/shaders.md#wind).

### Audio Listener

`spatialization` (`"Panning"`, `"Hrtf"`), `occlusion_mask` (a layer mask), `enabled`. See
[Audio Listener](../concepts/audio.md#audio-listener).

### Reverb Zone

`preset` (`"Custom"`, `"Room"`, `"Bathroom"`, `"Hall"`, `"Cave"`, `"Outdoors"`), `room_size`
and `damping` (Custom), `wet`, `priority`, `shape` (`"Box"`, `"Sphere"`), `size` (box),
`radius` (sphere), `blend_distance`, `enabled`. See
[Reverb Zones](../concepts/audio.md#reverb-zones).

### Camera Target

`texture`: the render texture the camera draws into.

### Two Bone IK

`bone` (a path under the entity), `target` and `hint` (entity ids), `weight`,
`match_rotation`, `enabled`. See [Inverse kinematics](../concepts/animation.md#inverse-kinematics).

### Look At

`bone`, `target` (an entity id), `forward` (`"PosZ"`, `"NegZ"`, `"PosY"`, `"NegY"`,
`"PosX"`, `"NegX"`), `max_angle`, `weight`, `enabled`.

## Scripts

`get_component` with a script's class name gives that script's instance on the entity, with
its fields and functions:

```lua
local player = Scene.find_with_tag("Player")
local inventory = player and player:get_component("Inventory")
if inventory then
    inventory:add("key")
end
```

`add_component("Inventory")` attaches a script by its class name; it starts running the next
frame.
