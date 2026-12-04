# Entity and Transform

## Entity

`self.entity` is the script's entity; functions like `Scene.find` and fields declared with
`Entity()` give others.

| Property | Type | |
|---|---|---|
| `id` | `number` | Its identifier, stable across saving and loading. |
| `name` | `string` | Can be set. |
| `transform` | [`Transform`](#transform) | Where it is. |
| `rigidbody` | [`RigidBody`](physics.md#rigidbody) | Its rigid body. |
| `character` | [`CharacterController`](physics.md#charactercontroller) | Its character controller. |
| `exists` | `boolean` | False once destroyed. |
| `active` | `boolean` | Its own active state. Can be set. |
| `active_in_hierarchy` | `boolean` | Active, and all its parents too. |
| `tag` | `string` | Can be set. |
| `layer` | `number` | 0 to 31. Can be set. |
| `parent` | `Entity?` | Can be set (`nil`: to the top of the scene). |
| `children` | `{ Entity }` | In order. |

| Method | Does |
|---|---|
| `destroy(delay?)` | Destroys it and its children, now or after `delay` seconds. |
| `get_component(name)` | A built-in [component](components.md) (`"Light"`) or a script instance (`"Health"`), or `nil`. |
| `add_component(name)` | Adds one and returns it. |
| `remove_component(name)` | Removes one: a built-in component, or a script by its name (it hears `on_disable` and `on_destroy` at the end of the frame; its slot stays, empty). |
| `compare_tag(tag)` | Whether it has that tag. |
| `find(path)` | A child by name, or one further down by a path of names (`"Soldier/Armature/Hips"`), or `nil`. |
| `find_descendant(name)` | The first entity with that name anywhere under it (depth first), or `nil`. |

```lua
local coin = Scene.find("Coin")
if coin and coin.exists then
    coin.active = false
    coin.parent = self.entity
end

-- The model under the player, and the rifle in its hand.
local model = self.entity:find("Soldier")
local rifle = self.entity:find_descendant("Rifle")

for _, child in self.entity.children do
    print(child.name, child.tag, child.layer)
end
```

Two entity values compare equal (`==`) when they are the same entity.

## Transform

`self.transform` (or `entity.transform`) is where the entity is.

| Property | Type | |
|---|---|---|
| `position` | `vector` | Relative to its parent (meters). Can be set. |
| `rotation` | `vector` | Euler angles relative to its parent, in degrees (applied Y, then X, then Z; a positive X looks up, a positive Y turns left: see [the axes](../concepts/scenes-and-entities.md#the-hierarchy-and-transforms)). Can be set. |
| `scale` | `vector` | Can be set. |
| `world_position` | `vector` | Where it is in the world. Can be set. |
| `world_rotation` | `vector` | Its rotation in the world, as Euler angles. Can be set. |
| `quaternion` | `Quat` | `rotation` as a [quaternion](#quat). Can be set. |
| `world_quaternion` | `Quat` | `world_rotation` as a quaternion. Can be set. |
| `forward` | `vector` | Its -Z axis, in the world. |
| `right` | `vector` | Its +X axis, in the world. |
| `up` | `vector` | Its +Y axis, in the world. |

| Method | Does |
|---|---|
| `translate(offset)` | Moves it by `offset` (in its parent's space). |
| `rotate(degrees)` | Turns it by Euler angles. |
| `look_at(point)` | Turns it so its forward points at a world position. |
| `transform_point(p)` | A point in its space (moved, turned and scaled with it), in the world. |
| `inverse_transform_point(p)` | A world point, in its space: `local.z < 0` is in front of it. |
| `transform_direction(d)` | A direction in its space, in the world (turned only). |
| `inverse_transform_direction(d)` | A world direction, in its space. |
| `transform_vector(v)`, `inverse_transform_vector(v)` | As directions, scaled too. |

What's set or moved by takes finite numbers: a NaN or infinite one is refused (with a
warning, once) and the transform stays as it was.

```lua
local Mover = GameScript()
Mover.speed = 3

function Mover:update(dt: number)
    -- Forward, along the ground.
    local f = self.transform.forward
    local flat = vector.normalize(vector.create(f.x, 0, f.z))
    self.transform.position += flat * self.speed * dt
end

return Mover
```

```lua
-- A camera that follows a target from behind and above.
local Follow = GameScript()
Follow.target = Entity()
Follow.offset = vector.create(0, 3, 6)

function Follow:post_update(dt: number)
    if self.target then
        self.transform.position = self.target.transform.world_position + self.offset
        self.transform:look_at(self.target.transform.world_position)
    end
end

return Follow
```

## Quat

A `Quat` is a rotation, as the engine keeps them: no gimbal lock, and blends that take the
shortest way round. `q * r` turns by `r`, then by `q`; `q * v` turns the vector `v`. Angles are
degrees.

| Function | Gives |
|---|---|
| `Quat.identity` | No rotation. |
| `Quat.new(x, y, z, w)` | From its four numbers. |
| `Quat.from_euler(degrees)` | From Euler angles, as `transform.rotation` holds them. |
| `Quat.angle_axis(degrees, axis)` | Turning about an axis. |
| `Quat.look_rotation(forward, up?)` | Facing `forward` (an entity faces its -Z), its top towards `up` (+Y by default). |
| `Quat.from_to(a, b)` | The shortest turn from direction `a` to direction `b`. |
| `Quat.slerp(a, b, t)` | `t` (0 to 1) of the way from `a` to `b`. |
| `Quat.rotate_towards(a, b, degrees)` | From `a` towards `b`, by at most `degrees`. |
| `Quat.angle(a, b)` | Degrees between them. |

| Method | Gives |
|---|---|
| `q:inverse()` | The opposite turn. |
| `q:to_euler()` | Its Euler angles. |
| `q:to_angle_axis()` | Its angle in degrees and the axis it turns about. |
| `q:dot(r)`, `q:angle_to(r)`, `q:normalized()` | |
| `q.x`, `q.y`, `q.z`, `q.w` | Its numbers. |

```lua
-- Knocked over smoothly: from upright to 80° down along the car's push, over half a second.
function Post:fall(push: vector)
    local axis = vector.cross(vector.create(0, 1, 0), push)
    self._from = self.transform.world_quaternion
    self._to = Quat.angle_axis(80, axis) * self._from
    self._t = 0
end

function Post:update(dt: number)
    if self._to then
        self._t = math.min(self._t + dt / 0.5, 1)
        self.transform.world_quaternion = Quat.slerp(self._from, self._to, self._t)
    end
end
```

An entity with a dynamic rigid body is moved by physics; setting its position teleports it.
To move it physically, use [forces](physics.md#rigidbody).
