# Scenes and entities

## Entities and components

A scene is a set of **entities**. An entity on its own is just a name and a place; what it
does comes from its **components**:

| Component | Gives the entity |
|---|---|
| Transform | Its position, rotation and scale (every entity has one). |
| Mesh Renderer | A mesh drawn with a material. |
| Camera | A view of the scene. Camera Target sends it to a render texture. |
| Light | Light: directional, point or spot. |
| Volume | A post-processing profile for the cameras it reaches: everywhere, or in and near a box or sphere. See [Volumes](cameras-and-post-processing.md#volumes). |
| Reflection Probe | Reflections of its surroundings for shiny surfaces nearby. |
| LOD Group | Simpler versions of a mesh for when it's far away. |
| Rigid Body, Collider, Character Controller, Joint | Physics. See [Physics](physics.md). |
| Canvas, UI Rect, UI Image, UI Text, UI Button | The game's interface. See [Game UI](ui.md). |
| Animation | Plays an animation clip on the entity and its children. See [Animation](animation.md). |
| Audio Source, Audio Listener | Sound, and where it's heard from. See [Audio](audio.md). |
| Script | Game logic written in Luau (a `GameScript`). |

Add components from the Inspector (**Add Component**): they go at the bottom. The menu lists
them by section (Rendering, Physics, Audio, UI, Animation, Scripts); type in its search box to
list every match at once. Each
component's fields show there; the `⋯` menu on its header (or a right-click on the header)
copies, pastes, resets or removes it, and **Move Up** / **Move Down** change the order the Inspector shows them in (Transform
stays first). Scripts move among themselves the same way, which is also the order they run in.

**Copy Component** keeps a component (a script too, with its fields' values) to paste: **Paste
Component Values** on the same kind of component (the same script) gives it those values, and
**Add Component > Paste Component As New** adds it to another entity as it was (a script is
added beside the entity's others).

The Inspector shows only the fields that mean something with the rest: an orthographic
camera has no field of view, a directional light no range, a global volume no shape, a static
rigid body no mass; change the field they depend on and they appear.

A field that holds an asset (a texture, a sound, a material…) opens a chooser when clicked:
every asset that fits, as tiles with their thumbnails (or as a list), searched by name or
folder as you type; Enter picks the first match, Escape closes it. Dragging an asset from
the Project panel onto the field sets it too, and the magnifier beside it shows the asset in
the Project panel.

A field that holds an entity (a joint's other body, a script's `Entity()`) opens the same
chooser, as a list of the scene's entities with their parents, searched by either. A field
that requires something offers only the entities that have it: a joint's other body must
have a Rigid Body, a script's `Entity("Car")` a `Car` script. A Hierarchy row dragged onto
the field sets it when it fits (outlined red when it doesn't), and the magnifier shows the
entity in the Hierarchy, flashing, without selecting it.

Right-click a field (its name or its value: a colour, a gradient, a number…) for **Copy**,
**Paste** and **Reset to Default** (the value a new component has). What's copied pastes into
any field that takes it, on any entity: a light's colour into a script's colour field or a
material's (an opacity stays where none was copied), a number into a number, a gradient
into a gradient. Scripts' fields and materials' properties have the same menu. A copied
colour also goes to the system's clipboard as `#RRGGBBAA`.

Prefab instances: the entities of the prefab under an instance's top can't be deleted (the
instance would bring them back when the scene opens again; the Console says so). Turn them
off instead, or **Unpack** the instance first. What was added to an instance, and the
instance itself, delete as anything else.

With **several entities** selected (Ctrl+Click, Shift+Click in the Hierarchy), the Inspector
shows the components they all have. Where they differ it shows **—**: in the field itself
(numbers, each axis of a vector, rotations, dropdowns; a dash in a checkbox), or after the
field's name (colours, assets). A change applies to all of them, only to the field changed:
dragging the Y of positions that differ sets every Y and leaves their X and Z as they were.

The Hierarchy shows each entity with the icon of what makes it what it is. A camera, a light,
a probe, a volume, an occlusion area, a spline or a canvas has its own whatever else it has
(a camera with a listener and scripts is still a camera). Otherwise an entity with one
component (besides its Transform; each script counts as one) has that component's: the blue
cube of a mesh, a sound's note, a script's page. Entities with nothing, or with several (a
model with scripts), have a grey cube.

## The hierarchy and transforms

Entities form a tree: an entity can have **children**, which move, turn and scale with it.
A child's Transform is relative to its parent; its *world* position is where it ends up. Drag
entities in the Hierarchy to reparent them.

**Copy** (Ctrl+C) takes the selected entities and everything under them; **Paste** (Ctrl+V)
puts copies after the selection, **Paste As Child** (Ctrl+Shift+V) under it, and **Duplicate**
(Ctrl+D) does both at once. What's copied stays to paste after another scene is opened, and
it's also on the system's clipboard as text, so another editor window (another project too)
pastes it. Script fields that pointed at copied entities point at their copies.

An entity's **forward** is its -Z axis, its **up** +Y and its **right** +X. Lights, cameras
and character motion all follow that convention.

The axes are **right-handed** (as in glTF and Blender's exports), and a positive rotation
turns counter-clockwise seen from the tip of its axis:

| Rotation | Positive | Negative |
|---|---|---|
| X (pitch) | Looks up | Looks down: a camera at X -15 looks a little down |
| Y (yaw) | Turns left | Turns right |
| Z (roll) | Leans left | Leans right |

A Transform's rotation is written in degrees and applied Y, then X, then Z: an entity turned
(0, 90, 0) looks along -X, and one at (-30, 90, 0) looks the same way, 30 degrees down.

**Active**: an inactive entity (the checkbox beside its name) and all its children are
ignored: not drawn, not simulated, their scripts don't run.

## Prefabs

A **prefab** is a set of entities saved as an asset, to be placed in scenes many times. Drag
entities from the Hierarchy to the Project panel to make one. Each placed copy is an
**instance**: change the prefab and every instance follows; change an instance and that change
is an **override**, shown in blue in the Inspector, kept for that instance alone. **Apply**
sends an instance's overrides back to the prefab; **Revert** drops them. Right-clicking an
overridden field does either for that field alone (**Apply to Prefab**, **Revert**).

Prefabs can contain instances of other prefabs (nested prefabs), and a **prefab variant** is a
prefab made from another, with its own overrides.

## Tags and layers

- A **tag** is a word that marks entities for scripts: `Player`, `Enemy`, `Pickup`.
  `Scene.find_with_tag("Player")` finds one.
- A **layer** (0 to 31) groups entities for the engine: cameras draw only the layers in their
  *culling mask*, physics decides which layers collide, and rays can be limited to some layers.

Layers 0 to 7 are the engine's (`Default`, `TransparentFX`, `Ignore Raycast`, `Water`, `UI`);
name the others in **Edit > Project Settings > Tags and Layers**.

## Static

What never moves while the game plays (the ground, buildings, walls, props nobody pushes)
can say so: the **Static** checkbox beside the entity's name in the Inspector. The engine
then prepares it once instead of every frame. The checkbox sets or clears every promise; the
menu beside it, each:

- **Batching**: its mesh is merged with its neighbours' that share its material when the game
  starts ([static batching](rendering.md#static-batching)).
- **Occluder**: it hides what's behind it, for [occlusion culling](rendering.md#occlusion-culling).
- **Occludee**: occlusion culling leaves it out where it can't be seen.
- **Lightmap**: its surfaces get a [lightmap](lighting.md#lightmaps): the light that bounced
  round the scene onto them, baked.

*Apply to Children* gives everything under it the same flags. A prefab's instances keep
theirs as an override. From the command line: `--static all`, `--static none` or
`--static batching,occludee` on `spawn` and `set`.

A static entity that moves anyway, or whose Mesh Renderer changes, is still drawn right: its
batch is made again, which takes a moment.

## Gizmos

The Scene view draws **gizmos** over the world: cameras' and lights' icons, cameras'
frustums, the selected lights' reach (a point light's sphere, a spot light's cone), reflection
probes' boxes, local volumes' shapes and colliders (the selection's, or all of them). The **Gizmos** menu on the Scene
view's toolbar turns each kind on or off, or all of them at once.

The **Move** tool's handle has an arrow per axis, a square between each pair of arrows (drag it
to move in that plane: the floor's, a wall's) and a square in the middle (drag it to move in
the plane facing the view). Ctrl snaps, as for the arrows.

## Scene settings

Besides its entities, a scene keeps its **lighting**: the sky, the ambient light, reflections
and fog. They are edited in **Window > Lighting**. See [Lighting](lighting.md).
