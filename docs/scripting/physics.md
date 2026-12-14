# Physics

How physics works, and the components behind it, is explained in
[Concepts › Physics](../concepts/physics.md). This page is what scripts can do with it.

## Physics

Queries about the world. `mask` is a [layer mask](layers-and-log.md#layers) (all layers when
`nil`); `hit_triggers` makes triggers count (they don't by default).

### Physics.raycast

```lua
Physics.raycast(origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?): RaycastHit?
```

The nearest collider a ray meets, or `nil`. A `RaycastHit` has `entity`, `point`, `normal`
(the surface's, pointing out) and `distance`.

```lua
-- Is there ground under us?
local hit = Physics.raycast(self.transform.world_position, vector.create(0, -1, 0), 1.1)
local grounded = hit ~= nil
```

```lua
-- Shoot what's in front, ignoring the player's own layer.
local mask = Layers.mask("Default", "Enemies", "Props")
local t = self.transform
local hit = Physics.raycast(t.world_position, t.forward, 100, mask)
if hit then
    Scene.spawn("Spark", "sphere").transform.position = hit.point
end
```

### Physics.raycast_all

```lua
Physics.raycast_all(origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?): { RaycastHit }
```

Everything a ray meets, nearest first.

### Physics.raycast_batch

```lua
Physics.raycast_batch(origins: { vector }, directions: { vector }, max_distance: number?, mask: number?, hit_triggers: boolean?): { RaycastHit | false }
```

Many rays at once, the `i`th from `origins[i]` along `directions[i]`: for each, what
`Physics.raycast` would answer, in the same order, with `false` for a ray that meets nothing.
Lots of rays (a fan of sensors, a crowd's feet) are cast on the CPU's worker threads at once,
and cost one call instead of one each.

```lua
-- A fan of 32 feelers ahead: how far is the nearest wall each way?
local t = self.transform
local origins, directions = {}, {}
for i = 1, 32 do
    origins[i] = t.world_position
    directions[i] = Quat.angle_axis((i - 16.5) * 4, vector.create(0, 1, 0)) * t.forward
end
for i, hit in Physics.raycast_batch(origins, directions, 30) do
    if hit then
        Debug.draw_line(origins[i], hit.point, vector.create(1, 0, 0))
    end
end
```

### Physics.spherecast

```lua
Physics.spherecast(origin: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?): RaycastHit?
```

The first collider a sphere meets moving along a direction: a thick ray, for things that have
a size (a ball, a character's head). `distance` is how far the sphere's centre went; `point`
and `normal` are where it touched, on what it met. Something it starts inside of is met at
once, at distance 0.

### Physics.boxcast / Physics.capsulecast

```lua
Physics.boxcast(center: vector, half_size: vector, direction: vector, rotation: (vector | Quat)?, max_distance: number?, mask: number?, hit_triggers: boolean?): RaycastHit?
Physics.capsulecast(point1: vector, point2: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?): RaycastHit?
```

The same with a box (turned by `rotation`: Euler angles or a [`Quat`](entity-and-transform.md#quat))
or a capsule (the centres of its two rounded ends, and its radius). A capsule cast is how to
ask whether a character would fit somewhere before moving it there.

### Physics.linecast

```lua
Physics.linecast(from: vector, to: vector, mask: number?, hit_triggers: boolean?): RaycastHit?
```

The first collider between two points: whether something is in the way (line of sight).

```lua
local blocked = Physics.linecast(eyes, target.transform.world_position, Layers.mask("Default")) ~= nil
```

### Physics.overlap_sphere / Physics.overlap_box / Physics.overlap_capsule

```lua
Physics.overlap_sphere(center: vector, radius: number, mask: number?, hit_triggers: boolean?): { Entity }
Physics.overlap_box(center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?): { Entity }
Physics.overlap_capsule(point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?): { Entity }
```

The entities whose colliders overlap a sphere, a box (`half_size` is half its size; `rotation`
Euler angles or a `Quat`) or a capsule.

```lua
-- An explosion pushes everything around it.
function Bomb:explode()
    local here = self.transform.world_position
    for _, e in Physics.overlap_sphere(here, 5) do
        if e.rigidbody.exists then
            local away = e.transform.world_position - here
            local push = vector.normalize(away) * (10 / math.max(vector.magnitude(away), 0.5))
            e.rigidbody:add_force(push, "impulse")
        end
    end
    self.entity:destroy()
end
```

### Physics.check_sphere / Physics.check_box / Physics.check_capsule

```lua
Physics.check_sphere(center: vector, radius: number, mask: number?, hit_triggers: boolean?): boolean
Physics.check_box(center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?): boolean
Physics.check_capsule(point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?): boolean
```

Whether anything is there, without listing it: cheaper than an overlap when only that matters
(is there room to stand up?).

### Physics.ignore_collision / Physics.is_ignoring

```lua
Physics.ignore_collision(a: Entity, b: Entity, ignore: boolean?)
Physics.is_ignoring(a: Entity, b: Entity): boolean
```

Two entities' colliders pass through each other (their bodies' too: a body made of several
colliders lets the other through with all of them), and don't report contacts or trigger
each other. `false` makes them touch again. Character Controllers' moves follow it too. A
bullet and whoever shot it, a door a key opened:

```lua
local bullet = Scene.instantiate(self.bullet, muzzle)
if bullet then
    Physics.ignore_collision(bullet, self.entity)
end
```

### Physics.ignore_layer_collision / Physics.layers_collide

```lua
Physics.ignore_layer_collision(a: string | number, b: string | number, ignore: boolean?)
Physics.layers_collide(a: string | number, b: string | number): boolean
```

The layer matrix of Project Settings > Physics, changed while playing: whatever is on those
layers follows at once. Layers by name or number. The project's settings aren't changed: the
next scene starts from them again.

```lua
-- A ghost power-up: walk through the "Walls" layer for five seconds.
Physics.ignore_layer_collision("Player", "Walls")
wait(5)
Physics.ignore_layer_collision("Player", "Walls", false)
```

### Physics.joint_position / Physics.joint_force

```lua
Physics.joint_position(entity: Entity): number?
Physics.joint_force(entity: Entity): (number, number)
```

The entity's [Joint](#joints): how far its hinge has turned (degrees) or its slider slid
(meters) from where the joint was made, `nil` without a working hinge or slider; and the
force (newtons) and torque (newton-meters) it held its bodies with in the last physics step,
`0, 0` without one. A lever that's been pulled, a crane whose rope strains:

```lua
local angle = Physics.joint_position(self.lever)
if angle and angle > 40 then
    self.gate.enabled = false
end
local force = Physics.joint_force(self.hook)
self.strain.value = force / self.hook:get_component("Joint").break_force
```

### Physics.gravity

```lua
Physics.gravity: vector
```

Meters per second², `(0, -9.81, 0)` by default (Project Settings > Physics). Can be set.

```lua
Physics.gravity = vector.create(0, -1.6, 0)     -- the Moon
```

## RigidBody

`self.rigidbody` (or `entity.rigidbody`, or `get_component("RigidBody")`) is the entity's
rigid body in the physics world. Its Rigid Body's fields are there too, read and set by name:
`body_type`, `gravity_scale`, `linear_damping`, `angular_damping`, `continuous`,
`interpolate`, `freeze_position_x`… (`self.rigidbody.gravity_scale = 0`: it floats).

| Property | Type | |
|---|---|---|
| `velocity` | `vector` | Meters per second. Can be set. |
| `angular_velocity` | `vector` | Radians per second around each axis. Can be set. |
| `mass` | `number` | Kilograms. |
| `center_of_mass` | `vector` | Where it balances, in its own space. Setting it gives the Rigid Body a centre of mass of its own (Auto Center Of Mass off). |
| `world_center_of_mass` | `vector` | The same point in the world, where the entity is: as it's drawn in `update` and `post_update` (between steps, with Interpolate), as the physics has it in `physics_update`. A camera following it follows what's on screen. |
| `inertia` | `vector` | How hard it is to turn about its own axes (kg·m²). Setting it gives the Rigid Body its own (Auto Inertia off). |
| `is_sleeping` | `boolean` | Resting bodies sleep (cost nothing) until something wakes them. |
| `exists` | `boolean` | Whether the entity has a rigid body in the world. |

| Method | Does |
|---|---|
| `add_force(force, mode?)` | Pushes it (see the modes below). |
| `add_force_at(force, point, mode?)` | Pushes it at a world point: it turns as well as moves. |
| `add_torque(torque, mode?)` | Turns it. |
| `move_position(p)` | Kinematic bodies: where to be at the next step (pushing what's in the way). Others are put there at once. |
| `move_rotation(degrees)` | The same, for the rotation. |
| `sleep()`, `wake_up()` | |

Force modes:

| Mode | Meaning |
|---|---|
| `"force"` (the default) | Newtons, over the next physics step. Call it every `physics_update` for a steady push (an engine, wind). |
| `"impulse"` | All at once (newton-seconds): a hit, a jump, an explosion. |
| `"acceleration"` | Like `"force"`, whatever the mass. For `add_torque`, radians per second², whatever the mass and shape. |
| `"velocity_change"` | Like `"impulse"`, whatever the mass. For `add_torque`, radians per second at once, whatever the mass and shape. |

```lua
local Rocket = GameScript()
Rocket.thrust = 30

function Rocket:physics_update(dt: number)
    if Input.held("Fire") then
        self.rigidbody:add_force(self.transform.up * self.thrust)
    end
end

return Rocket
```

A body made this frame (instantiated, or its Rigid Body just added) can be given a velocity at
once:

```lua
local b = Scene.instantiate(self.bullet, muzzle, self.transform.rotation)
if b then
    b.rigidbody.velocity = self.transform.forward * 40
end
```

## CharacterController

`self.character` (or `get_component("CharacterController")`) moves an entity with a Character
Controller. Its fields are there too: `height`, `radius`, `center`, `step_offset`,
`slope_limit`, `skin_width`, `snap_to_ground`.

| Property | Type | |
|---|---|---|
| `is_grounded` | `boolean` | Whether its last move ended on the ground. |
| `velocity` | `vector` | How fast its last move took it. |
| `collision_flags` | `{ below, above, sides }` | What its last move touched: the ground, a ceiling, walls. |

| Method | Returns |
|---|---|
| `move(motion)` | Moves it by `motion` (meters, this frame), sliding along walls, up steps and slopes, and down onto the ground. Returns `{ grounded, moved, below, above, sides, hits }`: whether it ended on the ground, how far it went, what it touched, and what it ran into (a list of hits like `on_controller_hit`'s). |

While it moves, the entity's scripts' `on_controller_hit(hit)` is called for each collider it
runs into (once per move): `hit.entity`, `hit.point`, `hit.normal` (the surface's),
`hit.move_direction` and `hit.move_length`. Characters push nothing by themselves; this is
where to do it:

```lua
function Walker:on_controller_hit(hit: ControllerHit)
    local body = hit.entity.rigidbody
    if body.exists and hit.normal.y < 0.5 then
        body:add_force(hit.move_direction * 2, "velocity_change")
    end
end
```

A jump ends when it bumps its head: `if self.character.collision_flags.above then self._vy = 0 end`.

The controller doesn't fall by itself: keep a vertical speed and add gravity to it.

```lua
--!strict
local Walker = GameScript()
Walker.speed = 5
Walker.jump_speed = 7

function Walker:update(dt: number)
    local input = Input.read("Move")
    local forward = self.transform.forward
    local right = self.transform.right
    local move = (right * input.x + forward * input.y) * self.speed

    self._vy = (self._vy or 0) - 20 * dt
    if self.character.is_grounded then
        self._vy = math.max(self._vy, -1)
        if Input.pressed("Jump") then
            self._vy = self.jump_speed
        end
    end

    self.character:move(vector.create(move.x, self._vy, move.z) * dt)
end

return Walker
```

## WheelCollider

`self.wheel` is the entity's [Wheel Collider](../concepts/physics.md#wheel-collider): its
fields by name (`motor_torque`, `brake_torque`, `steer_angle`, `radius`, `width`, `mass`,
`spring`, `damper`, `forward_grip`, `side_grip`, `forward_slip_peak`, `side_slip_peak`,
`slide_grip`, `rolling_resistance`), and what it's doing:

| | |
|---|---|
| `is_grounded` | Whether its tyre meets the ground. |
| `hit` | Where it does, or `nil`: `{ point, normal, entity, force, forward_slip, sideways_slip, forward_dir, sideways_dir }`. `force` is the load on it (newtons). `forward_slip` is how it spins against the ground: 0 rolling, above 0 spinning, -1 locked. `sideways_slip` is the angle it slides at (degrees). The `_dir`s are which ways it rolls and slides. |
| `compression` | How far its spring is pressed: 0 hanging free, 1 all the way. |
| `rpm` | Turns a minute (positive rolling forward). |
| `get_world_pose()` | Its centre and rotation (the body's, steered, spun): where its mesh goes. |

```lua
--!strict
local Car = GameScript()
Car.wheels = List(Entity())   -- the Wheel Colliders' entities
Car.meshes = List(Entity())   -- their meshes, in the same order

function Car:physics_update(dt: number)
    local move: vector = Input.read("Move")
    for i, w in self.wheels do
        local front = i <= 2
        w.wheel.motor_torque = move.y * 400
        w.wheel.steer_angle = if front then move.x * 30 else 0
        w.wheel.brake_torque = if Input.held("Jump") then 3000 else 0
    end
end

function Car:update(dt: number)
    for i, w in self.wheels do
        local p, q = w.wheel:get_world_pose()
        self.meshes[i].transform.world_position = p
        self.meshes[i].transform.world_quaternion = q
    end
end

return Car
```

## Joints

A Joint's fields are its script's, by name (`get_component("Joint")`): switching it off
lets its bodies go, switching it back on ties them again as they are then. Changing its
motor or what it breaks at changes the joint as it is; changing anything else makes it
again, from where its bodies are then.

A hinge's or slider's **motor** turns or slides it at `motor_speed` (degrees or meters a
second) or, with `motor = "Position"`, to `motor_target` (degrees or meters from where the
joint was made) and holds it there, no faster than `motor_speed`; either pushes with
`motor_force` at most (newton-meters for a hinge, newtons for a slider). A drawbridge
lowered and raised:

```lua
local Drawbridge = GameScript()
Drawbridge.open_angle = -80

function Drawbridge:start()
    local hinge = self.entity:get_component("Joint")
    if hinge then
        hinge.motor = "Position"
        hinge.motor_speed = 20
    end
end

function Drawbridge:set_open(open: boolean)
    local hinge = self.entity:get_component("Joint")
    if hinge then
        hinge.motor_target = if open then self.open_angle else 0
    end
end

return Drawbridge
```

A joint with a **Break Force** or **Break Torque** breaks when it holds its bodies harder than
that: it switches itself off, and the scripts on its entity hear
`on_joint_break(force, torque)`, what it held with as it broke. A plank of a rope bridge:

```lua
local Plank = GameScript()
Plank.snap = AudioClip()

function Plank:on_joint_break(force: number, torque: number)
    print(self.entity.name, "broke under", math.floor(force), "N")
    if self.snap then
        Audio.play_clip_at(self.snap, self.transform.position)
    end
end

return Plank
```

## Collisions and triggers

Scripts on an entity with a collider hear about its contacts, in each physics step:

| Function | Called |
|---|---|
| `on_collision_enter(collision)` | Its collider starts touching another. |
| `on_collision_stay(collision)` | Every step while they touch. |
| `on_collision_exit(collision)` | They stop touching. |
| `on_trigger_enter(other)` | It and a trigger (either of them) start overlapping. `other` is the other entity. |
| `on_trigger_stay(other)` | Every step while they overlap. |
| `on_trigger_exit(other)` | They stop overlapping. |

A `collision` has `entity` (the other one), `point` and `normal` (pointing towards this
entity), and how hard they hit: `impulse` (newton seconds: mass × change of speed) and
`relative_velocity` (how fast the other came at this entity there, just before). On `stay` and
`exit` these are zero.

A body made of several colliders (on its children, a **compound** body) hears its colliders'
contacts on its own entity too: each other entity once, entering when the first of its
colliders touches it and leaving when the last one stops. The children's own scripts still
hear their collider's.

```lua
local Crate = GameScript()

function Crate:on_collision_enter(c)
    if c.normal.y > 0.7 then
        print("landed on", c.entity.name)
    end
    if vector.magnitude(c.relative_velocity) > 8 then
        self.entity:destroy()          -- smashed
    end
end

return Crate
```

```lua
local Pickup = GameScript()
Pickup.points = 10

function Pickup:on_trigger_enter(other)
    if other:compare_tag("Player") then
        other:get_component("Score"):add(self.points)
        self.entity:destroy()
    end
end

return Pickup
```
