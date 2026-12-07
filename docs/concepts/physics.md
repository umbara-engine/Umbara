# Physics

Physics makes things fall, collide, bounce, slide and hang from each other. Umbara simulates
it with Rapier, a physics engine written in Rust.

## Rigid bodies

A **Rigid Body** puts an entity under physics. Its **Body Type**:

| Type | Moves by | Use |
|---|---|---|
| **Dynamic** | Physics: gravity, forces, collisions. | Crates, balls, debris, ragdolls. |
| **Kinematic** | Its Transform (scripts, animation). It pushes dynamic bodies; nothing pushes it. | Moving platforms, doors, elevators. |
| **Static** | Never. | Floors, walls, terrain. |

| Field | Meaning |
|---|---|
| Mass | Kilograms. Heavier bodies push lighter ones further. |
| Auto Center Of Mass, Center Of Mass | Where it balances: worked out from its colliders, or a point of your own in its space (a car's low down, so it doesn't roll over). |
| Auto Inertia, Inertia | How hard it is to turn about each of its axes: from its colliders, or your own (kg·m²). |
| Linear Damping, Angular Damping | How quickly it slows down moving and turning, as through air. |
| Gravity Scale | 1: falls as everything else; 0: floats; 2: falls twice as fast. |
| Interpolate | Smooths its motion between physics steps (see below). |
| Continuous | Continuous collision detection: fast bodies (bullets) don't pass through thin ones. Costs more. |
| Freeze Position / Rotation X, Y, Z | Locks movement or rotation along an axis: a 2.5D game, a character that doesn't topple. |

An entity moved by a script or the editor while it has a dynamic body is **teleported** there;
its velocity is kept. To move it physically, push it with forces (see
[`self.rigidbody`](../scripting/physics.md#rigidbody)).

## Colliders

A **Collider** gives physics a shape. Colliders on the rigid body's entity or on its children
(without a body of their own) make up its shape together; a collider with no rigid body above
it is static.

| Shape | Notes |
|---|---|
| Box, Sphere, Capsule, Cylinder | Cheap and robust. Capsules and cylinders stand along Y. |
| Convex Hull | The smallest convex shape around the entity's mesh: a good fit for most moving objects. |
| Convex Decomposition | The mesh split into convex parts (V-HACD): concave objects (a cup, a chair) that still move. Slower to build. |
| Mesh | The mesh's triangles as they are: exact, for things that don't move (terrain, buildings). |
| Optimized | A simplified shell around the entity's mesh **and its children's**: an object of many parts (a car, a building) in one shape, less detailed than its meshes and cheap in a game, for moving bodies too. |

**Fit To Mesh** sizes the box, sphere, capsule or cylinder to the entity's mesh; turn it off to
set **Size**, **Radius** and **Height** yourself. **Center** moves the shape from the entity's
origin. The entity's scale scales its collider; a negative scale mirrors a mesh-made one.

An **Optimized** collider covers its meshes, never cutting into them: each of its pieces has
a face along each of a set of directions, touching the meshes there (along the axes always, so
a body's bottom is its mesh's lowest point and it rests where the mesh would). **Faces** (8 to
128) is how many each piece has: more fit closer. **Parts** (1 to 16) is how many convex
pieces it's made of: one wraps it all, more follow its hollows (an arch, a courtyard).
**Mesh Layers** says whose meshes it wraps among its children's: leave a car's wheels out (its
springs hold it up, not its shell) by putting them on a layer of their own. Children with a
rigid body of their own are left out. It's made from its meshes as they are when it's made:
children moving afterwards (wheels turning) don't make it again.

The selected entity's colliders are drawn in green in the Scene view, mesh colliders as their
real shape (the triangles, the convex hull, or each convex part). The Scene view's **Gizmos**
menu (the box button on its toolbar) draws every collider (the physics debug view).

### Triggers

A collider with **Is Trigger** doesn't collide: it reports what enters and leaves it
(`on_trigger_enter`, `on_trigger_exit`). Checkpoints, pickups, damage zones.

### Physics material

A **physics material** (`.uphysmat`, *Create > Physics Material* in the Project panel) says how
a collider touches others:

- **Friction**: how much it resists sliding (0 ice, around 0.6 wood, 1 rubber).
- **Bounciness**: how much it bounces back (0 not at all, 1 without losing speed).
- **Friction Combine** and **Bounce Combine**: how two colliders' values combine when they
  touch: **Average**, **Minimum**, **Multiply** or **Maximum**.

Colliders name theirs in **Material**; one shared by many (Ice, Rubber, Wood) changes them all
at once. Colliders that name none use the physics settings' **Default Material**, and without
one, friction 0.6 and no bounce.

## Layers and the collision matrix

Each entity's [layer](scenes-and-entities.md#tags-and-layers) decides what its colliders meet.
**Edit > Project Settings > Physics** (the physics settings asset,
`Assets/Settings/Physics.uphysics` in a new project) has the **layer collision matrix**: untick a pair and
those layers pass through each other (player bullets through the player, debris through
pickups). Rays and overlap queries take a mask of layers too: they find the colliders on those
layers, whatever the matrix says the layers meet.

## Steps and interpolation

Physics advances in fixed **steps** (every 0.02 s, 50 a second, by default: *Fixed Timestep* in
the physics settings, from 0.001 s, a thousand a second, for driving simulators, to 0.1 s), whatever the frame rate, so it behaves the same on every machine. A
frame runs as many steps as the time that passed needs (at most *Max Steps Per Frame*). With
**Interpolate**, a dynamic body is drawn between its last two steps, as far as the frame is
past the last one, so it moves smoothly on a 144 Hz screen too. Scripts' `update` and
`post_update` see it where it's drawn; `physics_update` sees it where the physics has it (a
controller that measures and pushes, like a car's suspension, measures the real pose).
*Solver Iterations* trades
time for stiffer stacks and joints. *Gravity* is in meters per second², down by default.

## Determinism

**Determinism** (in the physics settings) is *Disabled* by default: scripts' `update` and
animation follow the frames, as smooth as the screen. **Local** makes the game run the same
every time it gets the same input, on the same machine and build: for replays, simulations
and tests that compare runs.

- Everything runs in fixed steps of *Fixed Timestep*: each step is a whole frame of the game
  (`update`, `physics_update` and `post_update` once each, animation, characters, physics), and
  `dt` is always the step. A frame shorter than a step runs none (what's drawn stays), and
  its input waits for the next step, presses included.
- `math.random` starts from the same seed.
- Bodies, colliders and the contacts scripts hear go in a set order. (This one holds when it's
  disabled too.)

**Cross-platform** goes further: the same game, the same input, the same result on every
platform (Windows, Linux, macOS; x86 or ARM) running the same version of the game. For
lockstep multiplayer (each player's machine runs the game from everyone's input) and replays
shared between players. On top of what Local does:

- Physics is computed the same way everywhere (Rapier's enhanced determinism: its maths in
  Rust, without the processor's vector shortcuts, in a stable order). This is on for every
  game: one player runs them all, determinism or not.
- Scripts' maths (`math.sin`, `math.cos`, `math.atan`, `math.exp`, `math.log`, `math.pow`,
  `vector.angle`…) and the engine's (turning, rotations, animation) are computed in Rust
  (libm), not by each system's C library, whose last bits differ. Also for every game.
- **Avoid the `^` operator** with a fractional exponent in scripts: Luau computes it with the
  system's own `pow`. Use `math.pow(x, y)` (squares and the like: `x * x`).

Everything else a game does in the same order with the same numbers (addition,
multiplication, division, square roots) comes out the same on every processor.

## Character controller

A **Character Controller** walks an entity over the world without physics pushing it around.
Scripts move it ([`self.character:move`](../scripting/physics.md#charactercontroller)); it

- slides along walls instead of stopping dead;
- climbs steps up to **Step Offset** meters and slopes up to **Slope Limit** degrees;
- stays on the ground going down slopes and steps (**Snap To Ground**);
- keeps a thin gap (**Skin Width**) from what it touches, so it doesn't get stuck.

Its shape is a capsule: **Height**, **Radius** and **Center**. It doesn't fall by itself: add
gravity to the motion you give it each frame (see the example in the scripting reference).
Colliders on its children (a shield it carries) move with it and never stand in its way.

## Joints

A **Joint** ties the entity's rigid body to another's (**Connected**), or to the world when
empty.

| Kind | Allows | Use |
|---|---|---|
| Fixed | Nothing: held as one. | Breakable assemblies, welding. |
| Hinge | Turning around **Axis**, within limits if **Use Limits**. | Doors, wheels, levers. |
| Ball | Turning any way around the anchor. | Chains, ragdoll shoulders. |
| Slider | Sliding along **Axis**, within limits. | Drawers, pistons. |
| Spring | Pulled towards **Rest Length**, with **Stiffness** and **Damping**. | Suspensions, bouncy attachments. |

**Anchor** and **Connected Anchor** are where the joint is on each body (from each entity's
origin, scaled with it). The bodies keep the way they are turned to each other when the joint
is made: a hinge on a turned door turns about the door's own axis. **Collide Connected** lets
the two bodies still collide with each other.

### Motors

A hinge or a slider can have a **Motor**:

| Motor | Does | Use |
|---|---|---|
| Off | Nothing: it moves as it's pushed. | |
| Speed | Turns (degrees a second) or slides (meters a second) at **Motor Speed**. | Wheels, fans, conveyor rollers, winches. |
| Position | Goes to **Motor Target** (degrees or meters from where the joint was made), no faster than **Motor Speed**, slowing as it gets there, and holds it. | Doors, drawbridges, lifts, robot arms. |

Positive is the entity turning about **Axis** (right-handed: counterclockwise looking down
the axis), or sliding along it, from the other body; limits are measured the same way.
**Motor Force** is the most it pushes with: newton-meters for a hinge, newtons for a slider.
Too little and it can't lift what it carries: a door motor that holds a door may not lift a
drawbridge.

### Breaking

A joint with a **Break Force** (newtons) or **Break Torque** (newton-meters) breaks when it
holds its bodies harder than that: it switches itself off, its bodies go free, and its
entity's scripts hear `on_joint_break`. 0 never breaks. The torque is the twist at the joint:
a 10 kg beam held out 2 m from a fixed joint twists it by about 200 N·m (its weight, 98 N,
times 1 m to its middle). A joint holding a body up holds its weight, mass × 9.81 newtons:
set the force above that, and below what a hit should take.

What a joint holds can be far more than what hangs from it. A rope bridge or a chain built
straight drops into its sag and swings, its joints pulling with tens of times a plank's
weight as it does (eight 1 kg planks: up to some 560 N). Watch what it holds while playing
(`Physics.joint_force` in a script) and set the break force above that.

## Stats

While playing, the Game view's **Stats** show the number of bodies, colliders, contacts and
joints, and how long the last physics step took.

## Cloth

A **Cloth** component on an entity with a Mesh Renderer simulates its mesh as cloth while the
game runs: curtains, flags, banners, capes, a tablecloth. Its vertices fall and swing, held
together by the mesh's edges (stretch) and by the edges across its folds (bending), blown by
the wind and kept out of the colliders around it. Vertices split at seams move as one. It's
stepped with the physics, after the bodies, and drawn between steps as bodies are.

| Setting | Meaning |
|---|---|
| Pins | What holds it: **Top**, its highest vertices as it starts (within *Pin Band* of its height: a curtain's rail, a flag's pole); **Vertex Color**, the vertices whose colour's red is under a half (painted in a modelling tool); **None**, it falls whole. Held vertices go where the entity takes them. |
| Stretch | How much its edges hold their length, 0 to 1. |
| Bend | How much its folds hold their angle: silk low, canvas high. |
| Damping | How quickly it settles (the share of its speed lost a second, about). |
| Gravity Scale | Times the project's gravity. |
| Wind, Turbulence | The wind on it (world, meters a second), and how much it gusts and veers. |
| Drag | How much the air pushes it, and holds it back as it moves. |
| Collide, Collision Layers | Kept out of the colliders on those layers (not its own entity's), *Thickness* meters away; *Friction* how much it holds where it touches. |
| Substeps | Small steps a physics step: more hold it stiffer and steadier, and cost more. |

Its cost grows with the mesh's vertices and the substeps: a few hundred to a couple of
thousand vertices suit it (model cloth for it, rather than simulate a detailed mesh). It
doesn't collide with itself, and a skinned mesh hangs from its pins as the entity carries
them, not as its bones pose it. Motion made elsewhere can be baked and played instead, as a
[vertex cache](animation.md#vertex-caches).

## Wheel Collider

Vehicles: a Rigid Body (the car, with a collider of its own for its body) and, on children
where its wheels are, **Wheel Colliders**. Each sweeps its tyre down (the body's down) from
where it is: a cylinder *Radius* round and *Width* wide, so it climbs kerbs by their edges
(*Width* 0: a ray, cheaper). The wheel hangs up to *Suspension Distance* below, and a spring
holds the body up over it: *Spring* (newtons for each meter pressed) and *Damper* (newton
seconds a meter, which keeps it from bouncing).

Its tyre grips by how much it slips. *Tyre Model* picks how: **Simple** (below), easy to
tune and right for most games, or **Magic Formula** (further down), for simulators.

- **Along the way it rolls**: its spin against the ground's speed. Grip rises up to
  *Forward Slip Peak* (0.1: spinning 10 % faster or slower than the ground), then falls.
- **Sideways**: the angle it slides at. Grip peaks at *Side Slip Peak* (degrees).
- **Strength**: at the peak it grips *Forward Grip* and *Side Grip* times the load on it.
  Well past the peak, sliding, *Slide Grip* of that is left.
- **Both at once**: they share what the tyre holds, so braking hard in a bend makes it
  slide sooner.
- **The surface**: grip goes up and down with the friction of the ground collider's physics
  material (the default material grips as set).
- **Rolling**: *Rolling Resistance* (a share of the load) slows it.

The wheel spins of its own, with its *Mass*. Torque spins it up: too much and it spins
faster than the ground (wheelspin). The brake slows it: too much and it locks and slides.
A braked car stands still on a slope. The wheel itself touches nothing: only its tyre's
sweep does.

### Magic Formula tyres

With *Tyre Model* on **Magic Formula**, a tyre grips as Pacejka's Magic Formula says, the
curve racing simulators use: `D · sin(C · atan(B·x − E·(B·x − atan(B·x))))` times the load,
`x` being the slip ratio along the way it rolls (*Longitudinal*) and the slip angle in
radians sideways (*Lateral*). Each has its four numbers: *Stiffness* (B, how steeply grip
rises), *Shape* (C, about 1.65 along and 1.3 sideways), *Peak* (D, the most it grips) and
*Curvature* (E, how it falls away past the peak). Tyre makers' data, or a simulator's, fills
them in.

- **Load Sensitivity** and **Nominal Load**: a tyre grips less, for its load, the more load
  it carries (0.1: 10 % less at twice *Nominal Load*, in newtons). So the heavier side of a
  car in a bend doesn't gain all the grip the lighter side loses: weight transfer matters,
  and anti-roll bars and springs tune the balance between the axles.
- **Relaxation Length**: the meters a tyre rolls before its sideways grip builds up, as
  real tyres do. It steadies cars at low speed (0: at once).
- **Both at once**: an ellipse, each direction's own most.

### Anti-roll bars

An **Anti-Roll Bar** joins two wheels of an axle (*Left* and *Right*, their entities) and
resists the body leaning: when one is pressed more than the other, *Stiffness* newtons for
each meter of difference move from the lighter one to the heavier. Put one for each axle on
the car's body or on children of it. Stiffer at the front, a car understeers more; stiffer at
the rear, it oversteers more.

Scripts drive it: *Motor Torque* (newton meters, positive forward), *Brake Torque* and
*Steer Angle* (degrees, positive to the right). They read what it's doing: whether it's on
the ground, where, the load on it, how it slips. See [Scripting › Physics](../scripting/physics.md#wheelcollider).

