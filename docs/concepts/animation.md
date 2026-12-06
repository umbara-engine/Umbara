# Animation

An **animation clip** (`.uanim`, **Create > Animation Clip** in the Project panel) changes
values of an entity and its children over time: a door swinging open, a platform going up and
down, a light flickering, a sprite's frames. An **Animation** component plays it.

## Clips, tracks and keys

A clip is a list of **tracks**. Each track animates one value:

- **Path**: which entity, by its names from the animated one: empty for the entity itself,
  `Arm` for its child *Arm*, `Arm/Hand` for *Arm*'s child *Hand*. The same clip works on any
  entity with children of those names. A model's clips name their paths from the model's top
  node (`Robot/Arm/Hand`); played on an entity that is that node, under another name, a path
  not found whole is found without its first name (`Arm/Hand`). Siblings that share a name
  are told apart by their place: `Box#1` is the second *Box* (when no child is named
  `Box#1` itself), so each of a model's same-named nodes keeps its own tracks.
- **Property**: which value, as `Component.field`: `Transform.position`,
  `Transform.rotation` (Euler angles in degrees, as the Inspector shows them),
  `Transform.scale`, `Mesh Renderer.color`, `Light.intensity`, `UI Image.color.a` (its
  opacity)… Any number, vector, colour, checkbox or asset field of a component works; **Add
  Track** offers the usual ones. `Entity.active` switches the entity on and off (a checkbox,
  as the Inspector's by its name): what's under it follows, as a cinematic shows and hides
  its sets. `Material.` and a property of the mesh renderer's material (`Material.opacity`,
  `Material.tint`, as its shader names them) changes it for that renderer alone, as
  [scripts' `set_float`](../scripting/components.md) does: a screen fading out, a glow
  pulsing.
- **Keys**: values at given times (seconds). Between two keys the value goes from one to the
  next as the first key's **Curve** says: **Linear** (evenly), **Smooth** (easing in and out)
  or **Step** (holding until the next key). Before the first key the value is the first's;
  after the last, the last's.

Numbers, vectors and colours are interpolated; checkboxes and assets step from key to key.
A clip lasts until its last key.

A clip can also have **events**: moments (a time, a name and an optional value) its entity's
scripts hear about as it plays past them, with `on_animation_event(name, value)`: a footstep's
sound, the frame a sword hit lands. They're listed in the clip's Inspector (**Add Event**) and
shown along the Animation window's ruler. Events play when a looping clip goes round again,
and those at 0 when it starts.

### The Animation window

The **Animation** tab of the bottom panel (*Window > Animation* opens it) shows the clip of the selected entity (or of the
nearest one above it with an Animation component) on a timeline: its tracks down the left,
their keys as diamonds along time, the playhead in red. With an entity selected that has
none, **Create Animation** makes it one: a clip in `Assets/Animations` named after it, and an
Animation component playing it.

- **Click or drag the ruler** to move the playhead; **drag a key** to move it in time (keys
  snap to thirtieths of a second); click one to edit its value and curve below; right-click
  it or press **Delete** to remove it; **Ctrl + wheel** zooms.
- **Preview** shows the clip at the playhead in the Scene view; **Play** plays it there. When
  preview ends the scene is as it was: previewing isn't an edit.
- **Record** (it previews too): move, turn or scale the animated entity or its children (with
  the gizmos or the Inspector) and the change becomes a key at the playhead, with a new track
  if there was none. Changes to properties that have a track are keyed too.
- **Add Property** makes a track for any property of the entity or its children that a key
  can hold, keyed with its current value; **Key** keys every track's current value at the
  playhead.
- An entity with an Animation component but no clip gets a **Create Animation Clip** button.

Selecting a clip in the Project panel edits it in the Inspector too, as a table of tracks and
keys.

### Sprites

Sprite animation is a texture track: `Mesh Renderer.texture` (a quad, a plane) or
`UI Image.texture` (in the interface), one key per frame with **Step**, each naming a frame's
texture: a key every 0.1 s plays it at 10 frames a second.

The frames can be one image, a **sprite sheet** (see
[Texture import settings](materials-and-textures.md#texture-import-settings)): its
Inspector's **Create Clip** makes such a clip at the frames a second it's given, with a track
for each (whichever the entity has plays).

## Animation component

| Field | Meaning |
|---|---|
| Clip | The animation clip it plays. |
| Play On Start | Plays when the game starts, or when the entity appears. |
| Looping | Starts over at the end; off, it stops on its last frame. |
| Speed | 1 as made, 2 twice as fast, negative backwards. |
| Apply Root Motion | The clip's walk moves the entity: see [Root motion](#root-motion). |
| Root Bone | The bone that carries root motion, by path; empty: the hips. |
| Retarget | The clip was made for another skeleton: see [Retargeting](#retargeting). |

Animations play in **Play** mode and in built games, after scripts' `update` and before their
`post_update` (which see the animated values). Scripts control them with `self.animation`: see
[Animation](../scripting/animation.md).

## Animator

An **Animator** plays an **animator controller** (`.uanimator`, **Create > Animator
Controller**): a state machine of clips. Characters use one to go from idle to walking to
jumping as the game asks. Select the controller in the Project panel to edit it (or see it
as a graph in [the Animator tab](#the-animator-tab)):

- **Parameters**: values scripts set (`self.animator:set_float("speed", 3)`): **Float**,
  **Int**, **Bool**, or **Trigger** (set by a script, cleared by the transition it causes).
- **States**: each plays a **Clip** at a **Speed**, **Looping** or not, all of it or only a
  **Range** of it (from and to, in seconds: a crouch that goes down and holds there, without
  the clip's getting up again; it holds at the range's end when it doesn't loop). The
  **Default State** is where it starts. Instead of a clip, a state can be a **Blend Tree**: clips placed along a
  float parameter (walk at 1, run at 4); the two around its value play together, mixed by how
  near it is to each and kept in step, so a character speeds up from a walk to a run without a
  seam.
- **Transitions**: from a state (or **Any State**) to another, when all their **conditions**
  hold (a parameter *is true*, *is false*, `>`, `<`, `=` or `≠` a value). **Exit Time** waits
  until the state has played that far (1: to the end of its clip): a transition with only an
  exit time goes on by itself, as a jump back to idle. **Fade** blends the two clips over that
  many seconds, so the change doesn't jump. While a fade goes on, another transition can cut
  it short and fade on from the pose it had got to, unless the fade's transition isn't
  **Interruptible**.
- **Layers**: state machines over the base one, on the same parameters. Each has a
  **Weight** (0 to 1; scripts can change it) and a **Mask**: the paths it animates (an entity
  and everything under it, as `Armature/Hips/Spine`); none animates everything. Its pose goes
  over the layers under it by its weight, only on what its mask names: an upper body waving
  or aiming while the legs run.

Scripts hear their Animator's states starting and ending, with `on_state_enter(state, layer)`
and `on_state_exit(state, layer)`, and the events of the clips its states play.

### The Animator tab

**Window > Animator** (or double-click a controller, or **Open in Animator** in its
Inspector) opens a tab beside Scene and Game (its **x** closes it). It follows the
selection: the selected entity's Animator's controller shows there. With an entity
selected that has no Animator (or one without a controller), **Create Animator Controller**
makes one in `Assets/Animations` named after it, and an Animator playing it. The tab shows
the controller as a graph, one layer at a time: each state a box, each
transition an arrow from one box to another. **Entry** points at the layer's default state;
transitions from **Any State** can happen from every state.

- Drag a box to move it. Click a box or an arrow to select it: its settings show at the
  tab's side, with the layer, its weight and mask, and the parameters.
- Right-click the canvas to create a state (or a blend tree's). Right-click a state to make a
  transition from it (then click the state it goes to), make it the default state or delete
  it. Delete removes what's selected.
- Drag the empty canvas to pan; scroll to zoom; F frames the whole graph.

While the game plays, the state the selected entity's Animator is in is outlined, with a bar
showing how far through it is; the state it fades from is outlined faintly. Where the boxes
are is saved in the controller.

The Animator component names its **Controller** and a **Speed**, and has **Apply Root
Motion**, **Root Bone** and **Retarget** as the Animation component has. It runs where
Animation does: in Play mode and in built games, after `update`.

## Root motion

A walk or a run made by an animator moves the character forward in the clip itself: its hips
go forward a step at a time. Played as it is, the character walks off its entity and snaps
back each time the clip loops. With **Apply Root Motion** on, that forward movement (along
the ground: forward, back and sideways, not up and down) moves the **entity** instead, and
the root bone is kept over it, so the character walks in place on its entity and the entity
goes where the clip takes it, at exactly the clip's pace: no feet sliding.

The root bone is the **Root Bone** field's path (`Armature/Hips`) or, left empty, the bone
named as hips (`Hips`, `mixamorig:Hips`, `pelvis`…), or the topmost bone the clip moves.
On an entity with a **Character Controller**, root motion moves the character as
`character:move` does: sliding along walls and up steps, not through them. Root motion goes
on while fading between clips and states, mixed as their poses are.

## Inverse kinematics

Two components bend bones to reach things, after the animations (so they adjust the pose
the clips made, every frame):

- **Two Bone IK**: an end **Bone** (a foot, a hand; a path under the entity it's on, as
  `Armature/Hips/UpperLeg.L/LowerLeg.L/Foot.L`) reaches the **Target** entity, its parent and
  grandparent (knee and hip, elbow and shoulder) turning to fit. The middle joint bends
  towards the **Hint** entity, when set (put one in front of a knee, behind an elbow).
  **Weight** goes from the animated pose (0) to reaching the target (1); **Match Rotation**
  turns the end bone as the target is turned too (a hand gripping a handle). Out of reach,
  the limb stretches straight towards it.
- **Look At**: a **Bone** (the head, the neck) turns towards the **Target**, by no more
  than **Max Angle** degrees from how it's animated. **Forward** is the bone's axis that
  points where it looks (+Z by default; many rigs use +Y or -Z). **Weight** as above.

Put them on the character's top entity, as many as it needs (one per foot, a Look At for the
head). Scripts move their targets (a foot's to the ground under it, found with a ray; a
head's to what the player looks at) or change their weight to bring them in and out.

## Retargeting

A clip names the bones it moves by their paths under the model it came from, so it plays on
that model's skeleton. With **Retarget** on, it plays on another one: each of its bones goes
to the bone of the same **body part** in this skeleton, whatever each calls it
(`mixamorig:LeftArm`, `UpperArm.L`, `upperarm_l`, `Left Arm`…: hips, spine, neck, head,
shoulders, upper and lower arms, hands, upper and lower legs, feet and toes are recognised;
other bones, fingers among them, match by name, ignoring case, spaces, dots and a rig's
prefix). The bones' turns are taken from how each skeleton rests (a model's clips carry
their skeleton's rest pose), so a skeleton resting in a T and one resting in an A both get
the motion right; only the hips move, scaled to the skeleton's size, so long legs walk with
long steps. Bones that differ too much in shape (extra twist bones, unusual proportions) can
still come out off.

## Skeletal animation

Rigged models (glTF, FBX and `.blend` files with an armature) come in with their skeleton and
their animations. Placing one in the scene makes an entity for each bone, as for any node, and:

- the skinned mesh's entity gets a **Skin** component: the skeleton (from the model) and its
  bones, named by path under the model's top entity, as animation tracks name theirs. The mesh
  follows its bones wherever they are, moved by an animation, a script or by hand;
- the model's top entity gets an **Animation** playing the model's first animation, looping.

A model's animations are clips like any other: the Clip field of an Animation, and the
Animator's states, list them as *Model › Run*. Their keys turn bones with quaternions, so
bones never flip as Euler angles can. A clip made in the Animation window can animate bones
too, by their paths.

## Morph targets

Meshes with **morph targets** (blend shapes: a face's smile, a door's bulge; glTF files keep
them, named) come in with them. Placing the model gives such a mesh's entity a **Blend
Shapes** component: a weight per target, 0 to 1, as the file has them, set in the Inspector
or by scripts (`entity:get_component("Blend Shapes").weights`). The model's animations key
the weights, and a clip made in the Animation window can too, as `Blend Shapes.weights[0]`.
A mesh is mixed (on the CPU) only when its weights change.

Meshes are skinned on the GPU, up to four bones a vertex: each frame only the bones' matrices
are sent, so many characters can share one mesh (and are drawn together). The bones'
positions last frame go along too, so motion blur and temporal anti-aliasing follow a
character's limbs, not just its body. Its bones are found by path once, and again only when
the hierarchy changes; clips find the entities they animate the same way.

## Vertex caches

Some motion is baked rather than rigged: a face's performance solved from capture, a cloth's
fall, a melt, a simulation run in a modelling tool. A **vertex cache** keeps where every vertex
is, sample by sample: Point Cache 2 files (`.pc2`), which Blender, Maya, 3ds Max and Houdini
export, import as *Vertex Cache* assets.

A **Vertex Cache** component on an entity with a Mesh Renderer plays one on its mesh:

| Setting | Meaning |
|---|---|
| Cache | The `.pc2` file. |
| Frame Rate | Its frames a second, as the tool that made it ran. |
| Time | Where it is, in seconds from its start: animations and scripts move it. |
| Play, Speed | Plays by itself with the game's time, from Time on, this fast. |
| Looping | Starts over at its end (or holds its last sample). |

The mesh's vertices find their points by where they are in the cache's first sample, so the
cache must start from the mesh as it was exported; vertices a mesh splits at its seams share
their point. Between samples it's blended; normals are made again, smooth across seams. Like
blend shapes it's mixed on the CPU, and only when the time changes; a skinned mesh with a cache
is skinned after it.

## Surface attachments

A **Surface Attachment** carries an entity (and its children) on another's surface as it
deforms, skinned, mixed by blend shapes or played by a vertex cache: eyes, brows and teeth on
a face, buttons on cloth, hair cards on a scalp. Its **Target** is the entity whose Mesh
Renderer's surface carries it. It holds to the point of that surface nearest where it was when
it first met it (and again when its Transform, the target or the target's mesh changes),
turning as the surface there turns. What carries it is how it's drawn: physics and scripts see
it where its Transform puts it.

