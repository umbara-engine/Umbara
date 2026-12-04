# Input

Games read input through **actions**: named things the player does (*Move*, *Jump*, *Fire*),
each bound to keys, mouse buttons or gamepad controls. Scripts ask about the action, not the
key, so players can rebind controls and one script works with keyboard and gamepad alike.

Actions are defined in the project's input actions asset (`.uinput`, edited from **Edit >
Project Settings > Input**), grouped in **maps** (*Gameplay*, *UI*) that can be switched on and
off. A new project's default actions are *Move*, *Look*, *Jump*, *Fire* and *Sprint* in
*Gameplay*, and *Navigate*, *Submit* and *Cancel* in *UI*.

### Dead zones

A stick never rests exactly centred, and a trigger not always at 0 (some, like the ROG
Ally's, rest well above it): read as they come, a car would drift, or brake at a stop and go
into reverse. The input actions asset has the whole game's **dead zones**, in the window's
*Gamepad* section: *Stick Dead Zone* (0.15 by default; how far a stick is pushed in any
direction before it counts) and *Trigger Dead Zone* (0.1). They're applied to every gamepad
before anything reads it, actions and `Input.gamepad_axis` alike, and past them the value is
stretched to still reach 1. A binding's own *Dead Zone* processor adds to it, for one action
that wants more.

## Reading actions

| Function | Returns |
|---|---|
| `Input.read(action)` | The action's value now: a `number` (a button's 0 to 1, an axis's -1 to 1) or a `vector` (2D actions like *Move*: `x` and `y`). |
| `Input.pressed(action)` | Whether it was pressed this frame. |
| `Input.released(action)` | Whether it was released this frame. |
| `Input.held(action)` | Whether it's held down. |

Actions are found by name (`"Jump"`) or with their map (`"Gameplay/Jump"`).

```lua
local Player = GameScript()
Player.speed = 5
Player.jump_speed = 6

function Player:update(dt: number)
    local move = Input.read("Move")             -- WASD, arrows or the left stick
    local motion = vector.create(move.x, 0, -move.y) * self.speed * dt
    self.transform:translate(motion)
    if Input.pressed("Jump") then
        self.rigidbody.velocity += vector.create(0, self.jump_speed, 0)
    end
end

return Player
```

## Callbacks

Instead of asking every frame, a script can be called when an action happens:

| Function | |
|---|---|
| `Input.on(action, fn, phase?)` | Calls `fn(value, context)` when the action is performed (or `"started"`, `"canceled"`). Returns a listener: `:stop()` and it's called no more. |
| `self:on_input(action, fn, phase?)` | The same, `fn(self, value, context)`, for as long as the script is there: it stops when its entity is destroyed, when the scene changes (unless the entity lives on), or when the script is removed. Also returns a listener. |

`value` is what `Input.read` gives: a number for a button or an axis, a vector for a 2D
action (even when it lies along x). `context` has `action` (its full name), `phase` and
`player` (1, 2…). An `Input.on` listener lasts until it's stopped, across scene changes too.

```lua
function Gun:start()
    self:on_input("Fire", self.fire)
end

function Gun:fire(value, context)
    print("player", context.player, "fired")
end
```

## Maps

| Function | |
|---|---|
| `Input.enable_map(name)` | Turns a map's actions on. |
| `Input.disable_map(name)` | Turns them off. |
| `Input.switch_map(name)` | Turns that map on and every other off (gameplay to menu and back). |
| `Input.map_enabled(name)` | Whether it's on. |

```lua
function Menu:open()
    Input.switch_map("UI")
end

function Menu:close()
    Input.switch_map("Gameplay")
end
```

## Rebinding

| Function | |
|---|---|
| `Input.binding(action, index?, part?)` | The control path of an action's binding (`"<Keyboard>/space"`). `part` names a composite's part (`"up"`, `"left"`…). |
| `Input.binding_name(action, index?, part?)` | The same, readable: `"Space"`, `"A"` (south button). |
| `Input.rebind(action, index, path, part?)` | Binds it to another control path. |
| `Input.start_rebind(action, index?, done?, part?)` | Waits for the player to press something and binds that; calls `done(path)` (or `done(nil)` if canceled with Escape). |
| `Input.cancel_rebind()` | Stops waiting. |
| `Input.rebinding()` | Whether it's waiting. |
| `Input.reset_bindings(action?)` | Back to the asset's bindings (all, or one action's). |

Players' changes are saved by built games and restored the next time they play.

```lua
function Controls:rebind_jump()
    self.label = "Press a key…"
    Input.start_rebind("Jump", 1, function(path)
        self.label = Input.binding_name("Jump") or "?"
    end)
end
```

## Local multiplayer

Each connected device is a player. `Input.player(n)` gives player *n*'s view, with the same
`read`, `pressed`, `released` and `held`, plus `scheme()` (`"Keyboard&Mouse"` or `"Gamepad"`)
and `number`. `Input.players()` is how many there are; `Input.scheme()` is player 1's scheme.

```lua
local Pad = GameScript()
Pad.player = 1

function Pad:update(dt: number)
    local p = Input.player(self.player)
    local move = p.read("Move")
    self.transform:translate(vector.create(move.x, 0, -move.y) * 4 * dt)
end

return Pad
```

## Devices directly

For quick tests and debugging, devices can be read without actions:

| Function | |
|---|---|
| `Input.key(name)`, `Input.key_pressed(name)`, `Input.key_released(name)` | Keys by name: `"w"`, `"space"`, `"left"`, `"f1"`, `"shift"`, `"ctrl"`, `"alt"`, `"escape"`. A name that's no key (a typo) is never down: the log warns about it, once. |
| `Input.mouse_button(button?)` | 0 left (the default), 1 right, 2 middle. |
| `Input.mouse_position()` | `x, y` in pixels from the top left. |
| `Input.mouse_delta()` | How far the mouse moved this frame: `x, y`. |
| `Input.mouse_wheel()` | The wheel's scroll this frame. |
| `Input.gamepad_button(name, pad?)`, `Input.gamepad_button_pressed(name, pad?)` | Buttons by position: `"south"` (A), `"east"` (B), `"west"`, `"north"`, `"start"`, `"select"`, `"left_shoulder"`, `"dpad_up"`… |
| `Input.gamepad_axis(name, pad?)` | `"left_x"`, `"left_y"`, `"right_x"`, `"right_y"`, `"left_trigger"`, `"right_trigger"`; past the [dead zones](#dead-zones). |
| `Input.gamepad_connected(pad?)` | Whether that gamepad (1 by default) is there. |

Control paths in bindings name the same controls: `<Keyboard>/space`, `<Mouse>/leftButton`,
`<Mouse>/delta`, `<Gamepad>/buttonSouth`, `<Gamepad>/leftStick`, `<Gamepad>/rightTrigger`.

## Vibration

`Input.rumble(strong, weak?, seconds?, pad?)` shakes a gamepad (player 1's by default):

- `strong` is the low, heavy motor and `weak` the high, light one, each from 0 to 1 (`weak`
  is `strong` when left out).
- The shake lasts `seconds` (a tenth of a second by default). Asked again before it ends, it
  goes on with the newest strengths, so a script that asks every frame shakes as long as it
  asks. `Input.rumble(0, 0)` stops it.
- It stops when the game pauses or stops. Gamepads that can't vibrate, and systems that don't
  let games shake them (macOS, browsers), stay still.

```lua
-- A bump: half a second, heavy.
Input.rumble(1, 0.3, 0.5)

-- On a kerb, every frame: a buzz that grows with speed.
if on_kerb then
    Input.rumble(0.2 * speed01, 0.6 * speed01)
end
```

## The screen and cameras

`Screen.width` and `Screen.height` are the game's view in points, as `Input.mouse_position`
counts them (from the top left). `Camera` converts between the screen and the world,
through the main camera (the first enabled one) or the camera entity given last:

```lua
Camera.main(): Entity?
Camera.screen_to_ray(x: number, y: number, camera: Entity?): (vector, vector)
Camera.screen_to_world(x: number, y: number, depth: number, camera: Entity?): vector
Camera.world_to_screen(position: vector, camera: Entity?): vector?
```

- `screen_to_ray` gives the ray under a point of the screen: where it starts (on the camera's
  near plane) and its direction. With `Physics.raycast`, what the pointer is over.
- `screen_to_world` gives the point `depth` in front of the camera under a point of the
  screen (to drag something at the distance it is).
- `world_to_screen` gives where a point shows: `x` and `y` on the screen and `z` how far in
  front of the camera it is; `nil` when it's behind (a name tag that follows an enemy).

```lua
function Picker:update(dt: number)
    if Input.key_pressed("mouse0") then
        local origin, direction = Camera.screen_to_ray(Input.mouse_position())
        local hit = Physics.raycast(origin, direction, 100)
        if hit then
            print("clicked", hit.entity.name)
        end
    end
end
```

A camera's viewport (its part of the screen) counts: points outside it convert as if it went
on past its edges.

### The pointer

`Screen.cursor_locked = true` holds the pointer in the middle of the view and hides it: the
mouse then only moves (`<Mouse>/delta`, `Input.mouse_delta`), as a game whose camera the
mouse turns wants. `Screen.cursor_visible = false` hides it without holding it. The game's
window lets the pointer go while it's in the background and takes it again when it's back;
in the editor, Escape lets it go and a click on the Game view takes it again.

```lua
function Look:start()
    Screen.cursor_locked = true
end

function Look:update(dt: number)
    if Input.key_pressed("escape") then
        Screen.cursor_locked = false -- a pause menu
    end
end
```
