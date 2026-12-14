# Game scripts

```lua
local Player = GameScript()
-- fields and functions
return Player
```

`GameScript()` makes a script's class. Each entity the script is attached to gets an
**instance**: a table with the class's fields (as that entity sets them) and, through it, the
class's functions.

What every instance has:

| Name | What it is |
|---|---|
| `self.entity` | The [entity](entity-and-transform.md) the script is on. |
| `self.transform` | Its [Transform](entity-and-transform.md#transform). |
| `self.rigidbody` | Its [rigid body](physics.md#rigidbody), if it has one. |
| `self.character` | Its [character controller](physics.md#charactercontroller), if it has one. |
| `self.enabled` | Whether this script runs (its checkbox in the Inspector). |

Its other components have a name too: `self.renderer`, `self.audio`, `self.animation`,
`self.animator`, `self.particles`, `self.line`, `self.trail`, `self.wheel`, `self.spline` and
`self.agent` (its [Nav Agent](navigation.md#navagent)).
A name the script sets itself wins: with `Timer.spline = DataFile()`, `self.spline` is that
file, not the entity's Spline (name the field otherwise to keep both).

## Fields

Plain values become fields, shown in the Inspector in the order the file sets them:

```lua
Player.speed = 6.0            -- a number
Player.name = "Hero"          -- text
Player.invincible = false     -- a checkbox
Player.spawn = vector.create(0, 1, 0)
```

Declared fields give the Inspector more to work with:

| Declaration | Field |
|---|---|
| `Range(default, min, max)` | A number with a slider. |
| `Enum(default, { "A", "B" })` | A choice. |
| `Color(r, g, b)` | A colour picker (a `vector`, 0 to 1). |
| `Entity(...)` | An entity of the scene (drag one from the Hierarchy). Names of components or scripts, `Entity("Rigidbody")`, `Entity("Car")`, make the Inspector offer only the entities with all of them. |
| `Prefab()` | A prefab asset, for `Scene.instantiate`. |
| `Texture()` | A texture asset. |
| `AudioClip()`, `AnimationClip()` | A sound or an animation clip. |
| `DataFile()` | A `.json`, `.csv` or `.txt` file, for [`Data`](data.md). |
| `Material()`, `Mesh()`, `Font()`, `AnimatorController()` | A material, a mesh (a model's or a built-in one), a font, an animator controller: to give a renderer (`self.renderer.material = self.skin`), a UI text, an Animator. |
| `Curve(keys?, smooth?)` | A number along a span, edited on a graph: keys `{ {time, value}, … }` (0 to 1 if none). The instance's `curve:evaluate(t)` gives its value at `t`. |
| `Gradient(keys?)` | A colour and an opacity along a span: keys `{ {time, color, opacity?}, … }`. `gradient:evaluate(t)` gives both. |
| `Graph(draw, height?)` | Not a value: a [graph](#graphs) the Inspector draws from the entity's fields, `height` pixels tall (150 if not said). An instance reads `nil`. |
| `LayerMask(default?)` | Layers to pick (a number, as [`Layers.mask`](layers-and-log.md#layers) makes; all of them if no default): for `Physics` queries. |
| `List(item)` | A list of the item's kind: `List(Entity())`, `List(0)`. |
| `Field(value, { header, tooltip, min, max, integer, hide })` | Any of the above, with a header above it, a tooltip, bounds, whole numbers only (`integer = true`: the Inspector steps by one, the game reads them rounded), or hidden from the Inspector. |
| `Field(value, { group, space, separator, image, note })` | Laid out in the Inspector: `group` puts it in a fold with the fields after it that name the same group (open until closed); `space` leaves that many pixels above it, `separator` a line; `image` shows a picture above it (its path under `Assets/`, `image_height` pixels tall, 64 if not said); `note` a line of help. |

```lua
local Turret = GameScript()
Turret.range = Range(15, 1, 50)
Turret.mode = Enum("Aim", { "Aim", "Sweep", "Off" })
Turret.target = Entity("Health")   -- only entities with a Health script
Turret.bullet = Prefab()
Turret.waypoints = List(Entity())
Turret.fire_rate = Field(2.0, { header = "Shooting", tooltip = "Shots per second", min = 0.1 })
Turret.burst = Field(Range(3, 1, 6), { integer = true })
Turret.damage = Field(10, { group = "Advanced", note = "Per bullet, before armour." })
Turret.spread = Field(Range(2, 0, 15), { group = "Advanced", separator = true })
Turret._cooldown = 0            -- names starting with _ aren't fields
```

Curves and gradients shape what changes over a span: a jump's height over its time, a
light's colour over a day.

```lua
local Jump = GameScript()
Jump.height = Curve({ { 0, 0 }, { 0.4, 2.5 }, { 1, 0 } }, true)
Jump.duration = 0.8
Jump.ground = LayerMask()

function Jump:update(dt: number)
    self._t = math.min((self._t or 0) + dt / self.duration, 1)
    local p = self.transform.position
    self.transform.position = vector.create(p.x, self.height:evaluate(self._t), p.z)
end
```

`Maths.curve(keys, smooth?)` and `Maths.gradient(keys)` make them in a script.

### Graphs

A graph shows what a few fields make: `draw(self)` gets the entity's values in the Inspector
(the class's functions too, so the game's own maths draws it) and returns its lines, each a
`name`, a `unit`, a `color` (the Inspector picks one if not) and its `points`, `{x, y}` in
any order. `x_unit` names x, `caption` is a line of text under the graph. Each unit has its
own scale, so a torque and a power share one graph, and lines in one unit (a car's gears)
compare; their peaks are named above it, and the
values under the pointer show while it's over it. It's drawn again when a value changes. There's
no game while it draws: entity and asset fields are `nil`.

```lua
local Engine = GameScript()
Engine.max_torque = Range(400, 50, 1000)
Engine.redline = Range(7000, 3000, 12000)
Engine.dyno = Field(Graph(function(self)
    local torque, power = {}, {}
    for rpm = 1000, self.redline, 250 do
        local t = self:torque_at(rpm)
        table.insert(torque, { rpm, t })
        table.insert(power, { rpm, t * rpm / 9549 })
    end
    return {
        { name = "Torque", unit = "N·m", points = torque },
        { name = "Power", unit = "kW", points = power },
        x_unit = "rpm",
    }
end), { header = "Engine" })

function Engine:torque_at(rpm: number): number
    local x = rpm / self.redline
    return self.max_torque * (1 - (x - 0.6) ^ 2)
end

return Engine
```

## The lifecycle

The engine calls these functions when they exist. All take `self`; `dt` is in seconds.

| Function | Called |
|---|---|
| `init()` | Once, when the entity is first active. Before any `start`. |
| `on_enable()` | When the script starts running (and each time it's enabled again). |
| `start()` | Once, before its first `update`. Other entities' `init` has run: safe to look them up. |
| `physics_update(dt)` | Every physics step (`Time.fixed_dt` apart). Apply forces here. |
| `update(dt)` | Every frame. |
| `post_update(dt)` | Every frame, after every `update` (cameras following things). |
| `on_disable()` | When the script stops running (disabled, entity deactivated or destroyed). |
| `on_destroy()` | When the entity is destroyed, or the script removed (`remove_component`). |
| `on_collision_enter(c)`, `on_collision_stay(c)`, `on_collision_exit(c)` | Its colliders start, keep and stop touching another's. See [Physics](physics.md#collisions-and-triggers). |
| `on_trigger_enter(other)`, `on_trigger_stay(other)`, `on_trigger_exit(other)` | A trigger and another collider start, keep and stop overlapping. |
| `on_application_focus(focused)`, `on_application_pause(paused)`, `on_application_quit()` | The game's window got or lost focus, was minimized or brought back; the game is stopping ([Application](application.md#events)). |
| `on_pointer_enter(p)`, `on_pointer_exit(p)`, `on_pointer_down(p)`, `on_pointer_up(p)`, `on_pointer_click(p)`, `on_begin_drag(p)`, `on_drag(p)`, `on_end_drag(p)` | What the pointer did to the entity's UI element, or to one under it whose scripts don't hear it ([Game UI](../concepts/ui.md#pointer-events)). |
| `on_particle_system_stopped()` | The entity's Particle System stopped and its last particle died ([Particles](../concepts/particles.md#from-scripts)). |
| `on_controller_hit(hit)` | The entity's Character Controller ran into something while moving ([Physics](physics.md#charactercontroller)). |
| `on_joint_break(force, torque)` | The entity's Joint broke: it held harder than its Break Force or Break Torque ([Physics](physics.md#joints)). |
| `on_nav_link_start(link)`, `on_nav_link_end(link)` | The entity's Nav Agent stepped onto, or off, a Nav Link (`link`, its entity): [Navigation](navigation.md#crossing-links). |
| `on_click()` | The entity's [UI Button](../concepts/ui.md#ui-button) was clicked (before this frame's `update`). |
| `on_value_changed(value)` | Its [UI Toggle, Slider or Input Field](../concepts/ui.md#ui-toggle-ui-slider-ui-input-field) changed: a boolean, a number or the text. |
| `on_submit(text)` | Enter in its UI Input Field. |
| `on_link(id)` | A `<link=id>` in its [UI Text](../concepts/ui.md#rich-text) was clicked. |

A script switched on or off (`self.enabled`, its entity's `active`) during a frame hears
`on_enable` or `on_disable` at the start of the next one, and runs, or stops running, from
there: this frame's calls go on as they were.

```lua
local Door = GameScript()
Door.open_height = 3

function Door:start()
    self._closed = self.transform.position
end

function Door:on_trigger_enter(other)
    if other:compare_tag("Player") then
        self.transform.position = self._closed + vector.create(0, self.open_height, 0)
    end
end

function Door:on_trigger_exit(other)
    if other:compare_tag("Player") then
        self.transform.position = self._closed
    end
end

return Door
```

## Coroutines

A coroutine is a function that can pause and pick up later, for sequences that span frames:

```lua
function Spawner:start()
    self:start_coroutine(function()
        for i = 1, 5 do
            Scene.instantiate(self.enemy, self.transform.position)
            wait(2)                 -- seconds of game time
        end
        wait_frames(1)              -- the next frame
        Log.info("wave done")
    end)
end
```

| Function | Does |
|---|---|
| `self:start_coroutine(fn, ...)` | Starts `fn(...)` now; it runs until its first `wait`. Returns the coroutine. |
| `self:stop_coroutine(co)` | Stops one. |
| `self:stop_all_coroutines()` | Stops all of this instance's. |
| `self:invoke(what, delay, every)` | Calls `what` (a function, or a method's name) after `delay` seconds, and then every `every` seconds if given. Returns the coroutine. |
| `wait(seconds)` | Inside a coroutine: pauses it for that long (scaled by `Time.time_scale`). |
| `wait_realtime(seconds)` | Inside a coroutine: pauses it for that many real seconds, whatever `Time.time_scale` (a pause menu, the end of a slow-motion effect). |
| `wait_frames(n)` | Inside a coroutine: pauses it for `n` frames (1 by default). |

A wait for a negative time (or NaN) is no wait: the coroutine goes on the next frame.
`stop_all_coroutines` called from inside one stops it and the rest at once, those the frame
hasn't stepped yet too.

```lua
function Light:start()
    self:invoke("blink", 0, 0.5)    -- blink every half second
end

function Light:blink()
    local light = self.entity:get_component("Light")
    light.enabled = not light.enabled
end
```

## Talking to other scripts

`entity:get_component("ScriptName")` gives another script's instance on an entity (by its
class name, the file's), so you can read its fields and call its functions:

```lua
local hit = Physics.raycast(self.transform.world_position, self.transform.forward, 50)
if hit then
    local health = hit.entity:get_component("Health")
    if health then
        health:damage(10)
    end
end
```

## Sharing code: modules

A **module** is a script that returns what it shares, usually a table of functions, rather
than a game script. `require` runs it once and gives every script that asks the same value,
until another scene takes over with nothing living on through the change (no
`Scene.dont_destroy`): then everything starts over as on a first load, and the next `require`
runs it again (what it kept in its own variables is gone). With something living on, modules
are kept, as what lived on still holds them. The
path goes from the requiring script's folder (`./` beside it, `../` up one), with or without
`.luau`; luau-lsp follows the same paths, so types and completion reach into the module.

```lua
-- Scripts/Shared/Maths.luau
local Maths = {}

function Maths.move_towards(from: number, to: number, step: number): number
    if math.abs(to - from) <= step then
        return to
    end
    return from + math.sign(to - from) * step
end

return Maths
```

```lua
-- Scripts/Car.luau
local Maths = require("./Shared/Maths")
local Car = GameScript()

function Car:update(dt: number)
    self.speed = Maths.move_towards(self.speed, self.target, 20 * dt)
end

return Car
```

A module isn't put on entities. A build takes the modules its scripts require. A module
changed while the game plays is read again the next time it starts.

## Input callbacks

`self:on_input(action, fn, phase)` calls `fn(self, value, context)` when an action is
performed (or `"started"`, `"canceled"`), for as long as the script is there (not after its
entity is destroyed or left behind by a scene change, or the script is removed). See
[Input](input.md#callbacks).
