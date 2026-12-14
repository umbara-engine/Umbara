# Scene

`Scene` finds, makes and removes entities, and switches scenes.

## Scene.find

```lua
Scene.find(name: string): Entity?
```

The first entity with that name, in hierarchy order, or `nil`.

```lua
local door = Scene.find("Front Door")
```

It walks the scene until it finds one, so in a large scene it isn't free: find what a script
needs once, in `start`, and keep it in a field rather than finding it every frame.

## Scene.find_all

```lua
Scene.find_all(name: string): { Entity }
```

Every entity with that name.

## Scene.find_with_tag / Scene.find_all_with_tag

```lua
Scene.find_with_tag(tag: string): Entity?
Scene.find_all_with_tag(tag: string): { Entity }
```

The first entity, or all of them, with a tag.

```lua
for _, enemy in Scene.find_all_with_tag("Enemy") do
    enemy:get_component("Enemy"):alert()
end
```

## Scene.spawn

```lua
Scene.spawn(name: string?, mesh: string?): Entity
```

A new entity at the origin, optionally with a Mesh Renderer showing `mesh`: one of the
built-in ones (`"cube"`, `"sphere"`, `"capsule"`, `"cylinder"`, `"plane"`) or a model's
(`"<guid>#m0"`).

```lua
local marker = Scene.spawn("Marker", "sphere")
marker.transform.position = hit.point
marker.transform.scale = vector.create(0.2, 0.2, 0.2)
```

## Scene.instantiate

```lua
Scene.instantiate(prefab: Asset, position: vector?, rotation: vector?, parent: Entity?): Entity?
```

A copy of a prefab (a field declared with `Prefab()`), at a position and rotation (degrees).
Returns its top entity. With a `parent`, the copy goes under it and `position` and
`rotation` are in the parent's own space.

Its scripts are there at once: `get_component` finds them, so the caller can set them up the
same frame. They wake up (`init`, `on_enable`) at the end of the frame and `start` before
their first `update`, on the next one.

```lua
local enemy = Scene.instantiate(self.enemy, spawn_point, nil, self.entity)
local ai = enemy:get_component("EnemyAI")
ai.target = self.player          -- before its start runs
```

```lua
local Gun = GameScript()
Gun.bullet = Prefab()
Gun.speed = 40

function Gun:fire()
    local t = self.transform
    local b = Scene.instantiate(self.bullet, t.world_position + t.forward, t.rotation)
    if b then
        b.rigidbody.velocity = t.forward * self.speed
        b:destroy(3)            -- gone after 3 seconds
    end
end

return Gun
```

## Scene.clone

```lua
Scene.clone(entity: Entity, position: vector?, rotation: vector?, parent: Entity?): Entity?
entity:clone(position?, rotation?, parent?)
```

A copy of an entity and everything under it, components and scripts and all, placed right
after it (or at `position`, under `parent`). Its scripts start with their plain fields
(numbers, text, booleans, vectors) as the original's are now; entity fields pointing inside
the copied entities point at the copies.

## Scene.find_object / Scene.find_objects / Scene.find_with_component

```lua
Scene.find_object(script: string): any
Scene.find_objects(script: string): { any }
Scene.find_with_component(name: string): { Entity }
```

A script's first instance (by the script's name, as `get_component` takes it) on an active
entity, in hierarchy order; all of them; the active entities with a built-in component
(`"Light"`, `"Rigid Body"`).

The scripts are found among the entities that have one, so the first two stay quick however
large the scene; `find_with_component` walks it.

```lua
local manager = Scene.find_object("GameManager")
for _, enemy in Scene.find_objects("Enemy") do
    enemy:alert(self.transform.world_position)
end
```

## Scene.destroy

```lua
Scene.destroy(entity: Entity?, delay: number?)
```

Destroys an entity and its children, now (at the end of the frame) or after `delay`
seconds. Their scripts get `on_disable` and `on_destroy`. Same as `entity:destroy(delay)`.

## Scene.load

```lua
Scene.load(name: string)
```

Switches to another scene of the game, by its file's name (without `.uscene`), at the end of
the frame. The current scene's entities and scripts go; the new scene's start. In a built
game, the scene must be in the build: in Build Settings' **Scenes In Build**, or, when that
lists none, anywhere in `Assets/` (every scene goes in then).

```lua
function Goal:on_trigger_enter(other)
    if other:compare_tag("Player") then
        Scene.load("Level 2")
    end
end
```

Asked for more than once in a frame, the last scene asked for is the one loaded (a
`Scene.load_async` it replaces is done, with an `error` saying so). The scene playing can be
loaded again, to start it over: nothing of the last run (destroys still to come, input
callbacks, animations) reaches the new entities, though they have the same ids. With nothing
living on, the scripts start over as on a first load: their code and the modules they
`require` run again, so nothing a module kept carries over. What lives on through the change
(`Scene.dont_destroy`) keeps its ids, and the modules are kept (it still holds them); an entity
of the new scene with one of those ids gets a new one, and its scripts run as the others'.
