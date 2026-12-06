# Navigation

Characters that find their own way: an enemy that chases the player round the crates, a
crowd that crosses a square without walking through each other, a guard that patrols. The
ground they can walk is baked into a **navmesh** (polygons over every floor, slope and step
an agent fits on), and **Nav Agents** walk it: given a destination, they work out the way,
follow it, turn the corners, slow down to stop, and step round each other.

## The navmesh

*Window > Navigation* opens a tab beside the Inspector. **Bake** turns the scene into
`<Scene> NavMesh.unav` beside it and points the scene at it; players load it with the scene.
Bake again after moving what's walked on: the navmesh doesn't follow the scene by itself.

What's walked on: the colliders that don't move (with no Rigid Body, or a static one), not
triggers, on the **Layers** the tab picks, and terrains. Their tops become ground where:

- the slope is no steeper than **Max Slope**;
- there's **Height** of room above (no walking under a table);
- it's **Radius** from a wall or a drop (the agent's middle never comes closer: its body
  doesn't scrape the wall);
- a step up or down is no higher than **Step Height** (stairs are walked, a wall is not).

With *Show the navmesh in the Scene view* on, the ground agents can walk is drawn over the
scene in blue, its edges against walls brighter, and its links as arcs.

| Setting | |
|---|---|
| Radius | How far agents keep from walls. The navmesh is baked for one size of agent: bake for the widest, or narrow agents keep further from walls than they need. |
| Height | The room agents need above the ground. |
| Step Height | The highest step they climb (and drop down). |
| Max Slope | The steepest ground they walk (degrees). |
| Cell Size | The ground is sampled in cells this wide: smaller follows walls more closely, and bakes slower. About half the radius is a good start; a third for tight corridors. |
| Cell Height | And this tall: steps are measured in it. |
| Tile Size | The navmesh is cut in square tiles this many cells across. An obstacle that moves bakes its tiles again, so smaller tiles carve faster; bigger ones make fewer, larger polygons. |
| Min Region Area | Islands of ground smaller than this (square meters) are left out: tops of walls, crates nobody climbs. |
| Layers | The collider layers walked on, and in the way. |

Baking is quick: a level of a hundred tiles takes a few hundredths of a second. The CLI does
the same: [`umbara-cli navmesh`](../command-line.md#navmesh).

### Nav Area

A box where walking costs more, or isn't allowed: mud, deep water, a flower bed. **Cost**
multiplies the length walked inside it (3: agents walk three times as far round to avoid
it, and cross it when the way round is longer). Untick **Walkable** to cut it out of the
navmesh altogether. Its **Size** is in the entity's space: it turns and scales with it.
Areas are baked: bake again after moving one.

### Nav Link

A way across what can't be walked: a gap jumped, a ladder, a drop from a ledge, a door to a
roof. It runs from the entity to **End** (in the entity's space); both ends must be near the
navmesh. **Bidirectional** links are crossed both ways; one-way links only from the entity to
its end (a drop). **Cost** multiplies their length when choosing the way, like an area's.

An agent crossing a link follows an arc from end to end at its speed. Scripts on the agent
hear `on_nav_link_start(link)` as it steps on and `on_nav_link_end(link)` as it steps off,
for playing a jump or a climb (see [Navigation in scripts](../scripting/navigation.md)).

### Nav Obstacle

Something agents walk round that moves: a car, a crate pushed about, a closing gate. With
**Carve** on, once it has stood still for a quarter of a second it cuts its box (and the
agent's radius round it) out of the navmesh, and agents find another way; when it moves off,
the navmesh is mended behind it. Only the tiles under it are baked again, while the game
runs. Without Carve (or while it moves) agents only steer round it as they come close: they
don't look for another way, so a carved obstacle is better for anything that blocks a
corridor.

## Nav Agent

An entity with a **Nav Agent** walks the navmesh. Give it a destination from a script
(`self.agent.destination = target`) and it goes there:

| Setting | |
|---|---|
| Speed | Its top speed (m/s). |
| Acceleration | How quickly it speeds up, slows down and turns its velocity. It starts slowing down just in time to stop at its destination. |
| Angular Speed | How fast it turns to face where it's going (degrees a second), with **Update Rotation** on. |
| Stopping Distance | How near is there. |
| Radius, Height | Its size, for keeping out of other agents' way. |
| Avoidance | Steers round other agents and obstacles as they come close. Agents walking at each other both give way to the same side, and pass without a dance. |
| Base Offset | How far above the navmesh its position is (its feet are at the navmesh: 0 for a model whose origin is at its feet, half its height for a capsule centred on its middle). |

An agent with a **Character Controller** moves through it: it slides along walls, climbs
steps and is pushed back by what it runs into like a player. Without one, it's put on the
navmesh each frame.

The ground has to be baked first: an agent off the navmesh (or in a scene with none) stands
still, and a warning in the Console says so.

## Practical notes

- **Bake again after moving walls and floors.** What moves while the game runs and blocks
  the way should be a Nav Obstacle that carves.
- **Agents too close to walls, or squeezing through gaps they shouldn't?** Their Radius is
  bigger than the one baked: bake with the largest agent's.
- **Gaps in the navmesh at doorways** are usually doors narrower than two radii, or a
  threshold higher than the Step Height.
- **Thin slivers along walls** are normal: the navmesh is cut into convex pieces, and some
  are long. Agents still walk straight across them.
- **Chasing something solid** (the player): its collider is in the way of an agent with a
  Character Controller, which pushes against it. Set its Stopping Distance to about the two
  radii added up, and it stops beside it (`arrived`).
- **A ledge the agents should jump down**: a one-way Nav Link from the top to the bottom.
