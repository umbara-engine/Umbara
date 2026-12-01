# Animation

`self.animation` (and `entity.animation`) is the entity's
[Animation component](../concepts/animation.md#animation-component):

| Member | What it does |
|---|---|
| `play(clip?)` | Plays from the start; with a clip (its GUID, or a field made with `AnimationClip()`), that one. |
| `crossfade(clip, duration?)` | Plays `clip` from its start, fading into it over `duration` seconds (0.25 by default) from what played. |
| `stop()` | Stops and goes back to the start (the values at time 0). |
| `pause()`, `resume()` | Holds where it is, and goes on. |
| `time` | Where it is, in seconds; set it to jump (scrub), playing or not. |
| `length` | The clip's length in seconds. |
| `is_playing` | Whether it plays (a clip that doesn't loop stops at its end). |
| `clip`, `play_on_start`, `looping`, `speed`, `enabled` | The component's fields. |

```lua
--!strict
local Door = GameScript()
Door.open_clip = AnimationClip()
Door.close_clip = AnimationClip()

function Door:on_trigger_enter(other: Entity)
    if other:compare_tag("Player") then
        self.animation:play(self.open_clip)
    end
end

function Door:on_trigger_exit(other: Entity)
    if other:compare_tag("Player") then
        self.animation:play(self.close_clip)
    end
end

return Door
```

A clip driven by something else than time, here a lever's angle:

```lua
--!strict
local Gauge = GameScript()

function Gauge:start()
    self.animation:pause()
end

function Gauge:set_level(level: number) -- 0 to 1
    self.animation.time = level * self.animation.length
end

return Gauge
```

## self.animator

`self.animator` is the entity's [Animator](../concepts/animation.md#animator):

| Member | What it does |
|---|---|
| `set_float(name, v)`, `set_integer(name, v)`, `set_bool(name, v)` | Sets a parameter. |
| `set_trigger(name)`, `reset_trigger(name)` | Sets a trigger (the transition it causes clears it), or clears it. |
| `get_float(name)`, `get_integer(name)`, `get_bool(name)` | Reads a parameter. |
| `state` | The current state's name (the base layer's). |
| `current_state(layer?)` | A layer's current state. |
| `play(state, layer?)` | Jumps to a state, from its start. |
| `crossfade(state, duration?, layer?)` | Fades into a state over `duration` seconds (0.25 by default), from wherever it is, mid-fade too. |
| `set_layer_weight(layer, w)`, `get_layer_weight(layer)` | A layer's weight, 0 to 1. |
| `state_info(layer?)` | Where a layer is in its state (below), or `nil`. |
| `is_in_state(name, layer?)`, `is_in_transition(layer?)` | Whether a layer is in that state; whether it's fading into its state. |
| `controller`, `speed`, `unscaled_time`, `enabled` | The component's fields. |

```lua
--!strict
local Player = GameScript()

function Player:update(dt: number)
    local move: vector = Input.read("Move")
    self.animator:set_float("speed", vector.magnitude(move))
    if Input.pressed("Jump") then
        self.animator:set_trigger("jump")
    end
end

return Player
```

Layers are given by name or number: 0 (or nothing) is the base one, 1 the first layer over
it.

`state_info(layer?)` has the state's `name`, `time` (seconds into it), `length` (seconds; a
blend's as its weights are now), `normalized_time` (how many times through: 0.5 halfway the
first time; looping states go past 1, others stop at 1), `looping`, `speed`,
`in_transition`, `transition_progress` (0 to 1) and `previous` (the state it's fading from).
What a combo or an attack's timing needs:

```lua
function Fighter:on_attack()
    local s = self.animator:state_info()
    -- The next hit only in the second half of this one.
    if s and s.name == "Punch1" and s.normalized_time > 0.5 then
        self.animator:crossfade("Punch2", 0.1)
    end
end
```

An Animator (or Animation) with **Unscaled Time** plays in real time, whatever
`Time.time_scale` says: a pause menu's animations go on while the game is paused.

## Events and states

A script on the animated entity hears what its Animation or Animator plays:

```lua
--!strict
local Footsteps = GameScript()
Footsteps.step = AudioClip()

-- A clip's event (see Clips in the Animation concepts): its name and value.
function Footsteps:on_animation_event(name: string, value: string)
    if name == "step" then
        self.audio:play_one_shot(self.step)
    end
end

-- The Animator went into a state, or out of one (layer 0 is the base).
function Footsteps:on_state_enter(state: string, layer: number)
    if state == "Land" then
        print("landed")
    end
end

function Footsteps:on_state_exit(state: string, layer: number) end

return Footsteps
```

They come after `update` and before `post_update`, as the animations play.
