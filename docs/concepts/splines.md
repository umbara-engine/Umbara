# Splines

A **Spline** is a smooth curve through points: a road, a river's course, a fence line, a
rail, the line cars or a camera follow. With a **Spline Mesh** on the same entity, a mesh is
laid along it (a road's surface, or a mesh repeated and bent along the curve: barriers,
kerbs, fences), drawn by the entity's Mesh Renderer and made solid by its Collider.

**Entity > Spline > Spline** makes a curve; **Entity > Spline > Road** makes a curve with a
road along it: a Spline, a Spline Mesh, a Mesh Renderer (give it a material) and a Collider
whose shape is *Mesh*, so cars drive on it.

## Editing the curve

With the entity selected, the Scene view shows its curve and its points:

- **Drag a point** to move it along the ground (at its height).
- **Shift+drag** moves it up and down.
- **Ctrl+drag** a point adds a new one after it, and drags that.

The Inspector lists the points, each with its **Position** (in the entity's space), **Tilt**
(degrees the curve leans there, about where it goes: a banked turn) and **Width** (how wide
what's laid along it is there, 1 as set). Points are added and removed there too. Moving,
turning or scaling the entity moves the whole curve.

| Field | Meaning |
|---|---|
| Points | The points it passes through, in order. |
| Closed | From the last point back to the first: a circuit. |
| Mode | *Smooth*: a curve through every point (Catmull-Rom). *Linear*: straight from point to point. |

## Spline Mesh

| Field | Meaning |
|---|---|
| Shape | *Road*: a flat strip. *Mesh*: a mesh repeated along the curve, each copy bent to follow it. |
| Width | Road: meters across (each point's *Width* scales it). |
| Mesh | Mesh: what's repeated. Its Z axis goes along the curve, its X across (scaled by the points' *Width*), its Y up. |
| Spacing | Mesh: meters left between one copy and the next (fence posts apart). |
| Stretch | Mesh: copies stretched a little so a whole number of them fills the curve exactly. |
| Resolution | Road: meters between its cross-sections (smaller: smoother curves, more triangles). |
| UV Length | Road: meters along per repeat of its texture (its texture goes across once). |

The mesh is made again whenever the curve, the settings or the source mesh change, while
editing and while the game runs; it isn't saved (it's made from the curve when the scene
opens). Its Mesh Renderer draws it whatever mesh the renderer names, and its Collider (shape
*Mesh* or *Convex Hull*) takes it. A sharp bend in a wide road folds its inside edge over
itself: give tight corners more points, or a narrower width there.

## From scripts

`self.spline` (and `entity.spline`) reads a curve: how long it is, places along it, and how
far along the place nearest a point is. A car following a racing line, a camera on a rail:

```lua
local Follower = GameScript()
Follower.track = Entity("Spline")
Follower.speed = 12

function Follower:update(dt)
    local spline = self.track.spline
    self.distance = ((self.distance or 0) + self.speed * dt) % spline.length
    local place = spline:at(self.distance)
    self.transform.position = place.position + place.up * 0.5
    self.transform:look_at(place.position + place.forward)
end

return Follower
```

| Member | Meaning |
|---|---|
| `length` | How long it is, in meters (in the entity's space). |
| `at(distance)` | The place `distance` meters along (wrapping round a closed spline): `position`, `forward`, `right`, `up` (in the world), `width` and `distance`. |
| `nearest(point)` | How far along the place nearest `point` (in the world) is, and that place's position. |
| `closed`, `mode` | The component's fields, read and set. |
