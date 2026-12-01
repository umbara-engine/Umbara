# Time

`Time` tells how much time passed.

| Property | Type | |
|---|---|---|
| `Time.dt` | `number` | Seconds since the last frame, scaled by `time_scale` (in `physics_update`, the fixed step). Also passed to `update(dt)`. |
| `Time.time` | `number` | Game time since the scene started, scaled. |
| `Time.frame` | `number` | Frames since the scene started. |
| `Time.unscaled_dt` | `number` | The last frame's real seconds, whatever `time_scale`. |
| `Time.unscaled_time` | `number` | Real seconds since the scene started. |
| `Time.time_scale` | `number` | How fast game time runs: 1 normal, 0.5 slow motion, 0 paused. Can be set. |
| `Time.fixed_dt` | `number` | Seconds between fixed steps (physics). Can be set. |

```lua
-- Slow motion while a button is held.
function Bullet_Time:update(dt: number)
    Time.time_scale = if Input.held("Focus") then 0.25 else 1
end
```

```lua
-- A pause menu: game time stops, the menu still animates with unscaled time.
function Pause:update(dt: number)
    if Input.pressed("Pause") then
        self._paused = not self._paused
        Time.time_scale = if self._paused then 0 else 1
    end
    if self._paused then
        local pulse = 0.5 + 0.5 * math.sin(Time.unscaled_time * 4)
        self.entity:get_component("MeshRenderer").color = Color(pulse, pulse, 1)
    end
end
```

Physics and `physics_update` follow scaled time: at `time_scale` 0 they stop.
