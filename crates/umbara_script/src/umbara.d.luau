-- Umbara's script API, for luau-lsp: autocompletion and type checks in an external editor.
-- Written by the editor into Library/Types/ (Assets > Open Script Project); don't edit it.

-- A rotation: `q * r` turns by r, then q; `q * v` turns a vector. Angles in degrees.
declare extern type Quat with
	-- Its x number, one of the four that make it (not an angle).
	x: number
	-- Its y number, one of the four that make it (not an angle).
	y: number
	-- Its z number, one of the four that make it (not an angle).
	z: number
	-- Its w number, one of the four that make it (not an angle).
	w: number
	-- Gives the opposite turn.
	function inverse(self): Quat
	-- Gives it scaled back to unit length: a clean rotation again after rounding builds up.
	function normalized(self): Quat
	-- Euler angles, as transform.rotation holds them.
	function to_euler(self): vector
	-- Gives its angle in degrees and the axis it turns about.
	function to_angle_axis(self): (number, vector)
	-- Gives the dot product of the two rotations' four numbers (1 or -1: the same turn).
	function dot(self, other: Quat): number
	-- Gives the angle between it and `other`, in degrees.
	function angle_to(self, other: Quat): number
	function __mul(self, other: Quat): Quat
	function __mul(self, other: vector): vector
end

declare Quat: {
	-- No rotation.
	identity: Quat,
	-- Makes a rotation from its four numbers (not from angles).
	new: (x: number, y: number, z: number, w: number) -> Quat,
	-- Makes a rotation from Euler angles in degrees, as `transform.rotation` holds them.
	from_euler: (degrees: vector) -> Quat,
	-- Makes a turn of `degrees` about `axis`.
	angle_axis: (degrees: number, axis: vector) -> Quat,
	-- Facing `forward` (an entity faces its -Z), its top towards `up` (+Y if not given).
	look_rotation: (forward: vector, up: vector?) -> Quat,
	-- Makes the shortest turn from direction `from` to direction `to`.
	from_to: (from: vector, to: vector) -> Quat,
	-- Blends from `a` to `b` as `t` goes 0 to 1, the shortest way round.
	slerp: (a: Quat, b: Quat, t: number) -> Quat,
	-- Turns `from` towards `to` by at most `max_degrees`, never past it.
	rotate_towards: (from: Quat, to: Quat, max_degrees: number) -> Quat,
	-- Gives the angle between two rotations, in degrees.
	angle: (a: Quat, b: Quat) -> number,
}

-- Maths scripts keep needing. Angles in degrees; numbers or vectors where both make sense.
declare Maths: {
	-- Moves `current` towards `target` by at most `max_delta`, never past it (numbers or vectors).
	move_towards: (<T>(current: T, target: T, max_delta: number) -> T),
	-- Moves an angle towards `target` by at most `max_delta` degrees, the short way round.
	move_towards_angle: (current: number, target: number, max_delta: number) -> number,
	-- Blends angle `a` to `b` as `t` goes 0 to 1, the short way round.
	lerp_angle: (a: number, b: number, t: number) -> number,
	-- The shortest turn from `a` to `b` (-180 to 180).
	delta_angle: (a: number, b: number) -> number,
	-- Gives where `value` lies between `a` and `b`, 0 to 1 (clamped).
	inverse_lerp: (a: number, b: number, value: number) -> number,
	-- Gives `t` going back and forth between 0 and `length`.
	ping_pong: (t: number, length: number) -> number,
	-- `t` wrapped into 0 to `length`.
	wrap: (t: number, length: number) -> number,
	-- Blends from `a` to `b` as `t` goes 0 to 1, easing in and out.
	smooth_step: (a: number, b: number, t: number) -> number,
	-- Checks whether two numbers are equal but for rounding (within `epsilon`, if given).
	approximately: (a: number, b: number, epsilon: number?) -> boolean,
	-- Eases towards `target` (in about `smooth_time` seconds) like a damped spring: the new
	-- value and velocity, to pass back next time. `dt` is the frame's unless given.
	smooth_damp: (<T>(current: T, target: T, velocity: T, smooth_time: number, max_speed: number?, dt: number?) -> (T, T)),
	-- Eases an angle towards `target` as `smooth_damp` does, the short way round: the new
	-- angle and velocity, to pass back next time.
	smooth_damp_angle: (current: number, target: number, velocity: number, smooth_time: number, max_speed: number?, dt: number?) -> (number, number),
	-- Gives `v`'s part along `on`.
	project: (v: vector, on: vector) -> vector,
	-- Gives `v` with its part along `normal` taken out (sliding along a wall).
	project_on_plane: (v: vector, normal: vector) -> vector,
	-- Gives `v` bounced off a surface facing `normal`.
	reflect: (v: vector, normal: vector) -> vector,
	-- Gives the angle between two directions, in degrees (0 to 180).
	angle: (a: vector, b: vector) -> number,
	-- Gives the angle from `a` to `b` in degrees, positive turning anticlockwise about `axis`
	-- (seen from its tip).
	signed_angle: (a: vector, b: vector, axis: vector) -> number,
	-- Gives `v`, no longer than `max_length`.
	clamp_magnitude: (v: vector, max_length: number) -> vector,
	-- Gives the distance between two points.
	distance: (a: vector, b: vector) -> number,
	-- Turns direction `a` towards `b` by `t` (0 to 1) of the way, blending their lengths too.
	slerp: (a: vector, b: vector, t: number) -> vector,
	-- Makes a colour from hue, saturation and value (each 0 to 1).
	hsv: (h: number, s: number, v: number) -> vector,
	-- Gives a colour's hue, saturation and value (each 0 to 1).
	to_hsv: (color: vector) -> (number, number, number),
	-- Makes a colour from text like "#ff8800" (or "#rgb"); an error if it isn't one.
	hex: (text: string) -> vector,
	-- Gives a colour as text, "#rrggbb".
	to_hex: (color: vector) -> string,
	-- Makes a curve in a script: keys `{ {time, value}, … }` as Curve() takes them (0 to 1 if
	-- none); `smooth` eases through them.
	curve: (keys: { { number } }?, smooth: boolean?) -> Curve,
	-- Makes a gradient in a script: keys `{ {time, color, opacity?}, … }` as Gradient() takes
	-- them (white if none). Two forms, so strict mode types each key's mixed values right.
	gradient: ((keys: { { any } }) -> Gradient) & (() -> Gradient),
}

-- Random numbers, called with a dot: `Random.range(1, 2)`.
export type RandomGenerator = {
	-- 0 to 1 (1 never).
	value: () -> number,
	-- Gives a number between `min` and `max`.
	range: (min: number, max: number) -> number,
	-- A whole number from `min` to `max`, both included.
	integer: (min: number, max: number) -> number,
	-- True `probability` (0 to 1) of the time.
	chance: (probability: number) -> boolean,
	-- Gives a direction, 1 long, any way round.
	on_unit_sphere: () -> vector,
	-- Gives a point inside the unit sphere.
	inside_unit_sphere: () -> vector,
	-- x and y inside the unit circle, z 0.
	inside_unit_circle: () -> vector,
	-- Gives a rotation, any way round.
	rotation: () -> Quat,
	-- Gives any colour (red, green and blue each 0 to 1).
	color: () -> vector,
	-- Starts the generator again from `seed`: the same seed gives the same numbers.
	seed: (seed: number) -> (),
	-- Gives one of the list's items (nil if it's empty).
	pick: <T>(list: { T }) -> T?,
	-- Mixes the list's items, in place, and gives it back.
	shuffle: <T>(list: { T }) -> { T },
}

-- The game's generator; `Random.new(seed)` makes others (the same numbers from the same seed).
declare Random: RandomGenerator & { new: (seed: number?) -> RandomGenerator }

-- A flat surface without end: a normal, and a distance from the origin along it.
declare extern type Plane with
	-- The direction it faces.
	normal: vector
	-- Its distance from the origin, along its normal.
	distance: number
	-- Gives how far `point` is from it: positive on the side its normal points to.
	function distance_to(self, point: vector): number
	-- Gives the point on it straight below `point`.
	function closest_point(self, point: vector): vector
	-- Checks whether `point` is on the side its normal points to.
	function side(self, point: vector): boolean
	-- How far along the ray it is met, or nil.
	function raycast(self, origin: vector, direction: vector): number?
	-- Gives the same plane facing the other way.
	function flipped(self): Plane
end

declare Plane: {
	-- Makes a plane facing `normal` through `point` (the origin if not given).
	new: (normal: vector, point: vector?) -> Plane,
	-- Makes the plane through three points, facing the side they go round anticlockwise from.
	from_points: (a: vector, b: vector, c: vector) -> Plane,
}

-- A box lined up with the world's axes.
declare extern type Bounds with
	-- Its lowest corner (the smallest x, y and z).
	min: vector
	-- Its highest corner (the largest x, y and z).
	max: vector
	-- Its middle.
	center: vector
	-- Its size along each axis.
	size: vector
	-- Half its size along each axis.
	extents: vector
	-- Checks whether `point` is inside it.
	function contains(self, point: vector): boolean
	-- Checks whether it and `other` overlap.
	function intersects(self, other: Bounds): boolean
	-- Gives a bigger box, holding a point or another box too.
	function encapsulate(self, what: vector | Bounds): Bounds
	-- Gives it bigger by `by` across (a number, or a vector per axis), half on each side.
	function expand(self, by: number | vector): Bounds
	-- Gives the point in it nearest `point` (`point` itself when inside).
	function closest_point(self, point: vector): vector
	-- Gives how far `point` is from it (0 inside).
	function distance(self, point: vector): number
	-- Where the ray enters it (0 from inside), or nil.
	function raycast(self, origin: vector, direction: vector): number?
end

declare Bounds: {
	-- Makes a box around `center`, `size` across (none: a point).
	new: (center: vector, size: vector?) -> Bounds,
	-- Makes a box from two opposite corners.
	from_min_max: (min: vector, max: vector) -> Bounds,
	-- Makes the smallest box around the points (nil if there are none).
	around: (points: { vector }) -> Bounds?,
}

-- A number along a span (Curve() fields, Maths.curve).
declare extern type Curve with
	-- Whether it eases smoothly through its keys rather than in straight lines.
	smooth: boolean
	-- { {time, value}, … } by time.
	keys: { { number } }
	-- Gives its value at `t`.
	function evaluate(self, t: number): number
end

-- A colour and an opacity along a span (Gradient() fields, Maths.gradient).
declare extern type Gradient with
	-- Its keys, `{ {time, color, opacity}, … }`.
	keys: { { any } }
	-- Gives its colour and opacity at `t`.
	function evaluate(self, t: number): (vector, number)
end

-- Where an entity is (`self.transform`): positions in meters, angles in degrees.
declare extern type Transform with
	-- Its position relative to its parent, in meters.
	position: vector
	-- Euler angles in degrees (Y, then X, then Z), relative to the parent.
	rotation: vector
	-- Its scale, relative to its parent.
	scale: vector
	-- Its position in the world, in meters.
	world_position: vector
	-- Its rotation in the world, as Euler angles in degrees.
	world_rotation: vector
	-- Its rotation relative to its parent, as a Quat.
	quaternion: Quat
	-- Its rotation in the world, as a Quat.
	world_quaternion: Quat
	-- Its forward direction (its -Z axis), in the world.
	forward: vector
	-- Its right direction (its +X axis), in the world.
	right: vector
	-- Its up direction (its +Y axis), in the world.
	up: vector
	-- Moves it by `offset`, in its parent's space.
	function translate(self, offset: vector): ()
	-- Turns it by Euler angles in degrees, about its own axes.
	function rotate(self, degrees: vector): ()
	-- Turns it so its forward (-Z) points at a world position.
	function look_at(self, point: vector): ()
	-- Converts a point in the entity's space to the world's (moved, turned and scaled with it).
	function transform_point(self, point: vector): vector
	-- Converts a world point to the entity's space (z below 0 is in front of it).
	function inverse_transform_point(self, point: vector): vector
	-- Converts a direction in the entity's space to the world's (turned only).
	function transform_direction(self, direction: vector): vector
	-- Converts a world direction to the entity's space (turned only).
	function inverse_transform_direction(self, direction: vector): vector
	-- Converts a vector in the entity's space to the world's (turned and scaled, not moved).
	function transform_vector(self, v: vector): vector
	-- Converts a world vector to the entity's space (turned and scaled, not moved).
	function inverse_transform_vector(self, v: vector): vector
end

-- How a force is applied: "force" (newtons, over the next physics step), "impulse" (at once),
-- "acceleration" or "velocity_change" (the same two, whatever the mass).
export type ForceMode = "force" | "impulse" | "acceleration" | "velocity_change"

-- An entity's rigid body in the physics world (`self.rigidbody`), and its Rigid Body's fields.
declare extern type RigidBody with
	-- Its velocity, in meters per second.
	velocity: vector
	-- How fast it turns about each axis, in radians per second.
	angular_velocity: vector
	-- Its mass, in kilograms.
	mass: number
	-- Where it balances, in its own space; setting it (or inertia) gives the Rigid Body its own.
	center_of_mass: vector
	-- Where it balances, in the world: as it's drawn in update, as physics has it in
	-- physics_update.
	world_center_of_mass: vector
	-- Its rotational inertia about its own axes (kg·m²).
	inertia: vector
	-- Whether it's resting asleep (costing nothing) until something wakes it.
	is_sleeping: boolean
	-- Whether the entity has a rigid body in the physics world.
	exists: boolean
	-- Whether its Rigid Body is on (this and the fields below are the component's).
	enabled: boolean
	-- How it moves: "Dynamic" by physics, "Kinematic" by its Transform, "Static" never.
	body_type: "Dynamic" | "Kinematic" | "Static"
	-- Whether its centre of mass is worked out from its colliders (off: `center_of_mass`).
	auto_center_of_mass: boolean
	-- Whether its inertia is worked out from its colliders (off: `inertia`).
	auto_inertia: boolean
	-- How quickly it slows down moving, as through air (0: not at all).
	linear_damping: number
	-- How quickly it slows down turning, as through air (0: not at all).
	angular_damping: number
	-- How much gravity pulls it: 1 as everything else, 0 it floats, 2 twice as hard.
	gravity_scale: number
	-- Whether its motion is smoothed between physics steps (they run at a fixed rate).
	interpolate: boolean
	-- Whether it uses continuous collision detection: fast, it doesn't pass through thin bodies.
	continuous: boolean
	-- Whether its movement along X is locked.
	freeze_position_x: boolean
	-- Whether its movement along Y is locked.
	freeze_position_y: boolean
	-- Whether its movement along Z is locked.
	freeze_position_z: boolean
	-- Whether its rotation about X is locked.
	freeze_rotation_x: boolean
	-- Whether its rotation about Y is locked.
	freeze_rotation_y: boolean
	-- Whether its rotation about Z is locked.
	freeze_rotation_z: boolean
	-- Pushes it by `force`: newtons over the next physics step unless `mode` says otherwise.
	function add_force(self, force: vector, mode: ForceMode?): ()
	-- Pushes it at a world `point`, so it turns as well as moves.
	function add_force_at(self, force: vector, point: vector, mode: ForceMode?): ()
	-- Turns it by `torque`, applied as `mode` says ("force" by default).
	function add_torque(self, torque: vector, mode: ForceMode?): ()
	-- Moves it to `position`: a kinematic body by the next step (pushing what's in the way),
	-- others at once.
	function move_position(self, position: vector): ()
	-- Turns it to Euler angles `degrees`: a kinematic body by the next step, others at once.
	function move_rotation(self, degrees: vector): ()
	-- Puts it to sleep: it rests, costing nothing, until something wakes it.
	function sleep(self): ()
	-- Wakes it, so physics moves it again.
	function wake_up(self): ()
end

-- What a character ran into while moving (on_controller_hit gets it too).
export type ControllerHit = {
	-- The entity it ran into.
	entity: Entity,
	-- Where they touched, in the world.
	point: vector,
	-- The surface's, pointing out of it.
	normal: vector,
	-- The direction it was moving in (1 long).
	move_direction: vector,
	-- How far the move took it, in meters.
	move_length: number,
}

-- What a move did: where it went, and what it touched below (the ground), above and at its
-- sides.
export type CharacterMove = {
	-- Whether it ended on the ground.
	grounded: boolean,
	-- How far it went, in meters.
	moved: vector,
	-- Whether it touched the ground.
	below: boolean,
	-- Whether it touched a ceiling.
	above: boolean,
	-- Whether it touched a wall.
	sides: boolean,
	-- What it ran into, one hit for each collider.
	hits: { ControllerHit },
}

-- An entity's Character Controller (`self.character`): moving it, and the component's fields.
declare extern type CharacterController with
	-- Whether its last move ended on the ground.
	is_grounded: boolean
	-- How fast its last move took it, in meters per second.
	velocity: vector
	-- What its last move touched.
	collision_flags: { below: boolean, above: boolean, sides: boolean }
	-- Whether its Character Controller is on (this and the fields below are the component's).
	enabled: boolean
	-- Its capsule's height, ends included, in meters.
	height: number
	-- Its capsule's radius, in meters.
	radius: number
	-- Its capsule's centre, from the entity's position.
	center: vector
	-- The highest step it walks up, in meters.
	step_offset: number
	-- The steepest slope it climbs, in degrees.
	slope_limit: number
	-- The thin gap it keeps from what it touches, against getting stuck (meters).
	skin_width: number
	-- How high a step or slope it stays on the ground going down, in meters (0: off).
	snap_to_ground: number
	-- Moves it by `motion` (meters, this frame), sliding along walls and up steps and slopes.
	function move(self, motion: vector): CharacterMove
end

-- An asset in the project, as a field that points at one gives it.
declare extern type Asset with
	-- Its GUID, the string that names it in the project.
	guid: string
end

-- An entity's Audio Source: the component's fields, and playing it.
declare extern type AudioSource with
	-- The clip it plays: its GUID, or a field that points at one.
	clip: string | Asset
	-- Its volume, 0 to 1.
	volume: number
	-- How fast it plays: 1 as recorded, 2 an octave up, 0.5 an octave down.
	pitch: number
	-- Whether it starts over when it ends.
	looping: boolean
	-- Whether it plays when the game starts, or when the entity appears.
	play_on_start: boolean
	-- Whether it's silent while still playing on.
	mute: boolean
	-- Whether its clip is decoded as it plays, a little at a time (music, long ambience).
	streaming: boolean
	-- Whether it's heard from where the entity is (off: the same wherever the listener is).
	spatial: boolean
	-- The distance up to which a spatial sound is heard at full volume, in meters.
	min_distance: number
	-- The distance at which a spatial sound has faded to silence, in meters.
	max_distance: number
	-- Whether a spatial sound is muffled and quieter when colliders stand between it and the
	-- listener (on the listener's occlusion layers).
	occlusion: boolean
	-- How muffled it gets fully hidden, 0 to 1.
	occlusion_strength: number
	-- How much of a spatial sound reaches the reverb of the Reverb Zones the listener is in,
	-- 0 to 1.
	reverb_send: number
	-- Whether its Audio Source is on.
	enabled: boolean
	-- Whether it plays now (false once a clip ends without looping, or when paused).
	is_playing: boolean
	-- Where it is in its clip, in seconds; setting it jumps there.
	time: number
	-- How long its clip is, in seconds (0 until it plays).
	length: number
	-- Plays its clip from the start, stopping what it was playing.
	function play(self): ()
	-- Stops it.
	function stop(self): ()
	-- Pauses it, to go on with `resume`.
	function pause(self): ()
	-- Goes on from where it was paused.
	function resume(self): ()
	-- Plays another clip once over what it plays, with its place and pitch (times `pitch`);
	-- `params`: a synth's parameters to start with ({ pitch = 2 }).
	function play_one_shot(self, clip: string | Asset, volume: number?, pitch: number?, params: { [string]: number }?): ()
	-- Moves a synth's parameter, gliding to `value` (kept for when it plays again).
	function set(self, name: string, value: number): ()
	-- Fires a synth's event (a backfire, a hit).
	function trigger(self, name: string): ()
	-- Plays from the start, rising from silence over `duration` seconds (1 by default).
	function fade_in(self, duration: number?): ()
	-- Goes silent over `duration` seconds (1 by default), then stops.
	function fade_out(self, duration: number?): ()
	-- Goes to `share` (0 to 1) of its volume over `duration` seconds (1 by default).
	function fade_to(self, share: number, duration: number?): ()
	-- The part of the mix it goes through (Effects by default); each bus has its own volume.
	bus: "Effects" | "Music" | "Voice" | "Interface"
end

-- What `emit` gives the particles it makes; what's left out comes from the system.
export type ParticleEmit = {
	-- Where they start, in the world (instead of the emitter's shape).
	position: vector?,
	-- How fast and which way they start, in the world (instead of the emitter's speed).
	velocity: vector?,
	-- A colour multiplying the system's over their life.
	color: vector?,
	-- An opacity (0 to 1, 1 if not given) multiplying the system's; only with `color`.
	alpha: number?,
	-- Their size, instead of the system's.
	size: number?,
	-- How long they live, in seconds.
	lifetime: number?,
}

-- An entity's Particle System (self.particles): its fields by name, and what it does.
declare extern type ParticleEmitter with
	-- Whether the Particle System is on.
	enabled: boolean
	-- Particles born each second while it plays.
	rate: number
	-- The seconds one cycle lasts (bursts are timed within it).
	duration: number
	-- Whether its cycle starts again when it ends; off, it stops emitting then.
	looping: boolean
	-- The most particles alive at once (up to 65,536); new ones take the oldest's place.
	max_particles: number
	-- The shortest a particle lives, in seconds (each picks a lifetime between min and max).
	lifetime_min: number
	-- The longest a particle lives, in seconds (each picks a lifetime between min and max).
	lifetime_max: number
	-- The slowest a particle leaves, in meters per second, along the shape's direction.
	speed_min: number
	-- The fastest a particle leaves, in meters per second, along the shape's direction.
	speed_max: number
	-- The smallest a particle is as it's born, in meters.
	size_min: number
	-- The largest a particle is as it's born, in meters.
	size_max: number
	-- A particle's size as it dies, as a share of its first (0 shrinks to nothing, 2 doubles).
	-- Size Over Life, when it has points, takes its place.
	end_size: number
	-- Particles' colour as they're born (mixed towards the end colour over their life).
	color: vector
	-- Particles' colour as they die.
	end_color: vector
	-- Particles' opacity as they're born, from 0 to 1.
	opacity: number
	-- Particles' opacity as they die, from 0 to 1.
	end_opacity: number
	-- Their colour multiplied by this: over 1, brighter than white, for bloom to catch.
	intensity: number
	-- The world's gravity's pull on them: 0 none, 1 as a falling stone, below 0 rising.
	gravity: number
	-- How quickly they slow down (0: not at all).
	drag: number
	-- The radius of the Sphere or Hemisphere they're born in, or of the Cone's base, in meters.
	radius: number
	-- The Cone's opening from its axis, in degrees.
	angle: number
	-- Whether particles stay where they are in the world when it moves; off, they move with it.
	world_space: boolean
	-- How many particles are alive (read only; not counting a sub-emitter's).
	count: number
	-- Whether it's emitting (read only).
	is_playing: boolean
	-- Whether it's paused, time standing still for it and its particles (read only).
	is_paused: boolean
	-- Emitting, or with particles alive.
	is_alive: boolean
	-- Starts emitting from the beginning of its cycle.
	function play(self): ()
	-- Stops emitting; those alive live out their lives.
	function stop(self): ()
	-- Emits `count` (1 if not given) particles now, playing or not: a puff, a burst of sparks.
	-- `with` sets what they start with: position and velocity (the world's), color (and
	-- alpha) multiplying the system's, size, lifetime.
	function emit(self, count: number?, with: ParticleEmit?): ()
	-- Pauses it: time stands still for it and its particles.
	function pause(self): ()
	-- Lets time go on again for it and its particles, after a pause.
	function resume(self): ()
	-- Removes every particle at once.
	function clear(self): ()
	-- Whether it starts emitting when the game starts; off, a script plays it.
	play_on_start: boolean
	-- Particles born all at once: `count` of them, `time` seconds into its cycle.
	bursts: { { time: number, count: number } }
	-- Where particles are born and which way they go, in the entity's space (a Cone faces -Z).
	shape: "Point" | "Sphere" | "Hemisphere" | "Cone" | "Box"
	-- The Box shape's size, in meters.
	box_size: vector
	-- Particles' size over their life: points of `time` (0 born, 1 dying) and `value`, a share
	-- of their first size. With points, used instead of the end size.
	size_over_life: { { time: number, value: number } }
	-- Particles' colour and opacity over their life (`time` 0 to 1). With points, used instead
	-- of the colour, end colour, opacity and end opacity.
	color_over_life: { { time: number, color: vector, opacity: number } }
	-- The slowest a particle spins, in degrees a second (from a random start).
	spin_min: number
	-- The fastest a particle spins, in degrees a second (from a random start).
	spin_max: number
	-- The Noise module: a swirl that pushes them about (`strength` in meters a second, each
	-- second; higher `frequency`, tighter swirls).
	noise: { enabled: boolean, strength: number, frequency: number, scroll_speed: number }
	-- The Collision module: they bounce off the surfaces the camera sees (only what's on screen).
	collision: { enabled: boolean, bounce: number, dampen: number, lifetime_loss: number, kill: boolean }
	-- The Trails module: a ribbon behind each (`length` in seconds, `width` a share of its size,
	-- 2 to 32 `points`).
	trails: { enabled: boolean, length: number, width: number, points: number }
	-- The Sub Emitter module: the first child with a Particle System gets `count` particles
	-- where each of these dies or touches something.
	sub_emitter: { enabled: boolean, on: "Death" | "Collision", count: number }
	-- How they mix with what's behind: Alpha, over it by their opacity; Additive, added to it.
	blend: "Alpha" | "Additive"
	-- How each is drawn: a Billboard facing the eye, Stretched along its motion, or a Mesh.
	render: "Billboard" | "Stretched" | "Mesh"
	-- When Stretched: how much longer a particle is drawn for each meter a second of its speed.
	stretch: number
	-- When rendered as Mesh: the mesh drawn for each particle.
	mesh: string
	-- Its picture (its alpha shapes the particles); with none, a soft round dot.
	texture: string
	-- The Texture Sheet module: the texture as a grid of frames shown in turn, over a particle's
	-- life or at `fps`.
	texture_sheet: { enabled: boolean, columns: number, rows: number, mode: "OverLifetime" | "Fps", fps: number, random_start: boolean }
end

-- An entity's Mesh Renderer: its fields, and its material's properties for it alone (its
-- material asset is untouched; other renderers using it don't change). Properties by the
-- names the shader declares ("base_color", "emission", "smoothness"…).
declare extern type MeshRenderer with
	-- Whether it's drawn.
	enabled: boolean
	-- Its material (a GUID, or a Material() field); with none, the Default material.
	material: string | Asset
	-- Its mesh: a built-in shape ("sphere"…), a mesh asset's GUID, or a generated mesh.
	mesh: string | GeneratedMesh
	-- A colour its material is tinted by (multiplied in).
	color: vector
	-- Whether it casts shadows.
	cast_shadows: boolean
	-- Whether shadows fall on it.
	receive_shadows: boolean
	-- Whether its entity has a Mesh Renderer (false once it's removed or the entity destroyed).
	exists: boolean
	-- Sets a number property of its material, for this renderer alone. Properties go by the
	-- names its shader declares: Standard's `smoothness`, `emission_intensity`, its layers'
	-- (`clearcoat`, `sheen`, `anisotropy`, `transmission`, `specular` and their settings)...
	function set_float(self, name: string, value: number): ()
	-- Sets a whole-number property (or a choice, by its number from 0), for this renderer alone.
	function set_int(self, name: string, value: number): ()
	-- Sets a toggle property of its material, for this renderer alone.
	function set_bool(self, name: string, value: boolean): ()
	-- Sets a colour property for this renderer alone: sRGB, `alpha` 1 if not given.
	function set_color(self, name: string, color: vector, alpha: number?): ()
	-- Sets a vector property for this renderer alone (`w`, its 4th value, if given).
	function set_vector(self, name: string, v: vector, w: number?): ()
	-- Sets a texture property for this renderer alone (a Texture() field or a GUID; nil: none).
	function set_texture(self, name: string, texture: (string | Asset)?): ()
	-- Returns what a script set (numbers; vectors and their 4th value; textures' GUIDs), or nil.
	function get_property(self, name: string): ...any
	-- Puts a property back to the material's value (all of them if no name).
	function clear_property(self, name: string?): ()
	-- A texture used instead of its material's main one (empty: the material's own).
	texture: string
	-- Whether decals land on it (off for characters and moving things).
	receive_decals: boolean
	-- The light layers it's on, a bit each (with Light Layers on in the graphics settings).
	light_layers: number
	-- The entity its light and reflection probes are read at (its id when read); set an
	-- entity, or nil for its own place.
	probe_anchor: (number | Entity)?
end

-- A place along a spline, in the world: where, which way it goes, how wide.
export type SplinePlace = {
	-- The place's position, in world space.
	position: vector,
	-- The way the spline goes there, a unit direction in world space.
	forward: vector,
	-- The way across the spline there, to its right (world space, leaning with its tilt).
	right: vector,
	-- The spline's up there (world space, leaning with its tilt).
	up: vector,
	-- How wide what's laid along it is there (its points' width: 1 as set).
	width: number,
	-- How far along, in meters (wrapped round a closed spline).
	distance: number,
}

-- An entity's Spline: how long it is, places along it, the nearest to a point.
declare extern type Spline with
	-- Meters, in the entity's space.
	length: number
	-- Whether it runs from its last point back to its first: a circuit.
	closed: boolean
	-- Whether its entity has a Spline (false once it's removed or the entity destroyed).
	exists: boolean
	-- Returns the place `distance` meters along it (wrapping round a closed spline).
	function at(self, distance: number): SplinePlace
	-- How far along the place nearest `point` is, and that place.
	function nearest(self, point: vector): (number, vector)
	-- Its points in order: `position` (in the entity's space), `tilt` (degrees it leans there)
	-- and `width` (1: as set).
	points: { { position: vector, tilt: number, width: number } }
	-- How it goes from point to point: Smooth, a curve through every one; Linear, straight.
	mode: "Smooth" | "Linear"
end

-- An entity's post-processing Volume (self.post_volume): its fields, and its profile's effects
-- as it has them, set for it alone (the profile asset and other volumes stay as they are).
declare extern type PostVolume with
	-- Whether the volume takes part in what cameras show.
	enabled: boolean
	-- Global: every camera, wherever it is. Local: cameras inside its shape, and near it.
	mode: "Global" | "Local"
	-- The profile (a `.upost`'s GUID; empty: the graphics settings' default one).
	profile: string
	-- How much it counts, from 0 to 1.
	weight: number
	-- Its priority: volumes with a higher one blend over those with a lower one.
	priority: number
	-- A local volume's shape, moved, turned and scaled with its entity.
	shape: "Box" | "Sphere"
	-- A local Box volume's size, in meters.
	size: vector
	-- A local Sphere volume's radius, in meters.
	radius: number
	-- How far outside its shape a local volume fades in, in meters (0: only inside).
	blend_distance: number
	-- Whether its entity has a Volume (false once it's removed or the entity destroyed).
	exists: boolean
	-- Puts its effects back to its profile's: every one, an effect's settings, or one setting.
	function reset(self, effect: string?, setting: string?): ()
	-- Tonemapping as this volume has it: how HDR light maps to the screen (`contribution`,
	-- 0 to 1, for Lookup).
	tonemapping: {
		enabled: boolean,
		mode: "None" | "Neutral" | "Agx" | "Aces" | "Lookup",
		contribution: number,
	}
	-- Exposure as this volume has it: `compensation` in stops (+1 doubles the brightness),
	-- Fixed or Automatic (adapting between `min_ev` and `max_ev`).
	exposure: {
		enabled: boolean,
		mode: "Fixed" | "Automatic",
		compensation: number,
		min_ev: number,
		max_ev: number,
		adaptation_speed: number,
	}
	-- Local exposure as this volume has it: each area brought towards mid grey (`strength`
	-- 0 to 1; `limit` in stops).
	local_exposure: {
		enabled: boolean,
		strength: number,
		limit: number,
	}
	-- Bloom as this volume has it: light above `threshold` glowing into its surroundings.
	bloom: {
		enabled: boolean,
		intensity: number,
		threshold: number,
		scatter: number,
		tint: vector,
	}
	-- Colour adjustments as this volume has them: white balance, contrast and saturation
	-- (-1 to 1), shadows' and highlights' tints.
	color_adjustments: {
		enabled: boolean,
		temperature: number,
		tint: number,
		contrast: number,
		saturation: number,
		shadows_tint: vector,
		highlights_tint: vector,
	}
	-- Advanced colour grading as this volume has it: channel mixer, lift, gamma and gain,
	-- hue shift (degrees) and how much of its lookup table shows.
	color_grading: {
		enabled: boolean,
		red_out: vector,
		green_out: vector,
		blue_out: vector,
		lift: vector,
		gamma: vector,
		gain: vector,
		hue_shift: number,
		lookup_contribution: number,
	}
	-- The vignette as this volume has it: the image's edges darkened (`rounded`: a circle).
	vignette: {
		enabled: boolean,
		intensity: number,
		smoothness: number,
		color: vector,
		rounded: boolean,
	}
	-- Chromatic aberration as this volume has it: colours split towards the edges (0 to 1).
	chromatic_aberration: {
		enabled: boolean,
		intensity: number,
	}
	-- Ambient occlusion as this volume has it: creases and corners darkened (`radius` in meters).
	ambient_occlusion: {
		enabled: boolean,
		mode: "Off" | "Gtao" | "Cortao",
		quality: "Low" | "Medium" | "High",
		intensity: number,
		radius: number,
		denoise: boolean,
		resolution: "Full" | "Half",
	}
	-- Screen-space global illumination as this volume has it: light bouncing off what's on
	-- screen onto what's near it.
	global_illumination: {
		enabled: boolean,
		intensity: number,
		resolution: "Full" | "Half" | "Third" | "Quarter",
		rays: number,
		steps: number,
		radius: number,
		thickness: number,
		radiance_clamp: number,
		max_distance: number,
		diffuse_reflectance: number,
		refine_hits: boolean,
		hit_rejection: number,
		spatial_radius: number,
		temporal_smoothing: boolean,
		temporal_weight: number,
		ambient_override: boolean,
		ambient_removal: number,
		ambient_reflectance: number,
		keep_shadows: number,
		debug: boolean,
	}
	-- Reflections as this volume has them: screen-space or ray-traced (`distance` in meters).
	reflections: {
		enabled: boolean,
		tracing: "ScreenSpace" | "RayTraced",
		intensity: number,
		distance: number,
		quality: "Low" | "Medium" | "High",
		thickness: number,
		max_roughness: number,
		blur: number,
	}
	-- Depth of field as this volume has it: what's nearer or farther than the focus blurs
	-- (distances in meters).
	depth_of_field: {
		enabled: boolean,
		mode: "Manual" | "Physical",
		focus_distance: number,
		focus_distance_mode: "Volume" | "Camera",
		quality: "Low" | "Medium" | "High",
		focus_range: number,
		near_transition: number,
		far_transition: number,
		near_blur: number,
		far_blur: number,
		focal_length: number,
		aperture: number,
		max_blur: number,
	}
	-- Motion blur as this volume has it: `intensity` is the share of a frame's motion smeared.
	motion_blur: {
		enabled: boolean,
		intensity: number,
	}
	-- Contrast adaptive sharpening as this volume has it (`sharpness` 0 to 1).
	sharpening: {
		enabled: boolean,
		sharpness: number,
	}
	-- Volumetric fog as this volume has it: fog lit by the sun, the sky and point and spot
	-- lights, thicker low down (`density` per meter).
	volumetric_fog: {
		enabled: boolean,
		density: number,
		base_height: number,
		height_falloff: number,
		anisotropy: number,
		tint: vector,
		sky_light: number,
		local_lights: number,
		max_distance: number,
		quality: "Low" | "Medium" | "High",
	}
	-- God rays as this volume has them: shafts of sunlight streaming from the bright sky on
	-- screen.
	god_rays: {
		enabled: boolean,
		intensity: number,
		threshold: number,
		ray_length: number,
		decay: number,
		quality: "Low" | "Medium" | "High",
		tint: vector,
	}
end

-- A Nav Agent (self.agent): it walks the scene's navmesh to its destination.
declare extern type NavAgent with
	-- Where it's going: set it to send it there (nil stops it where it is).
	destination: vector?
	-- It has no destination, or it's there (or as near as it can get).
	arrived: boolean
	-- Its destination can be reached (when it can't, it goes as near as it can).
	reachable: boolean
	-- How it's moving now, in meters a second (read only).
	velocity: vector
	-- How it wants to move, before steering round others (read only).
	desired_velocity: vector
	-- How far it still has to go, in meters (read only).
	remaining_distance: number
	-- The corners of the way to its destination, from where it is (read only).
	path: { vector }
	-- It's on the navmesh (not lost off it).
	on_navmesh: boolean
	-- Whether it's crossing a Nav Link (read only).
	on_link: boolean
	-- How far across the Nav Link it's crossing it is, from 0 to 1 (read only).
	link_progress: number
	-- Stops where it is (its destination nil).
	function stop(self): ()
	-- Puts it somewhere else at once (its way there worked out again from there).
	function warp(self, position: vector): ()
	-- Whether the Nav Agent is on.
	enabled: boolean
	-- Its top speed, in meters per second.
	speed: number
	-- How fast it changes its velocity, in meters per second squared (it slows in time to stop).
	acceleration: number
	-- How fast it turns to face where it's going, in degrees a second (with `update_rotation`).
	angular_speed: number
	-- How near its destination counts as there, in meters.
	stopping_distance: number
	-- Its radius in meters, for steering round other agents (walls are kept off as baked).
	radius: number
	-- Its height in meters, for steering round other agents.
	height: number
	-- Whether it steers round other agents and obstacles as they come close.
	avoidance: boolean
	-- Whether it turns to face where it's going.
	update_rotation: boolean
	-- How far above the navmesh its position is, in meters (0 for a model whose origin is at
	-- its feet).
	base_offset: number
	-- Whether its entity has a Nav Agent (false once it's removed or the entity destroyed).
	exists: boolean
end

-- An entity's Wheel Collider: a tyre on a spring, for vehicles.
declare extern type WheelCollider with
	-- Whether the Wheel Collider is switched on.
	enabled: boolean
	-- The wheel's radius, in meters.
	radius: number
	-- The tyre's width in meters, swept as a cylinder (0: a ray, cheaper).
	width: number
	-- The wheel's mass in kilograms: how quickly torque and the ground spin it.
	mass: number
	-- How far the wheel hangs below where it is when nothing presses it, in meters.
	suspension_distance: number
	-- Its spring's stiffness, in newtons for each meter pressed.
	spring: number
	-- Its spring's damper, in newton seconds a meter: what keeps it from bouncing.
	damper: number
	-- Its grip at the peak along the way it rolls, times the load on it (1: as much as the load).
	forward_grip: number
	-- Its grip at the peak sideways, times the load on it (1: as much as the load).
	side_grip: number
	-- Where grip along the way it rolls peaks: the share it spins faster or slower than the
	-- ground (0.1: 10%).
	forward_slip_peak: number
	-- The sideways slip angle where grip peaks, in degrees.
	side_slip_peak: number
	-- The grip left sliding well past the peak, a share of the peak's.
	slide_grip: number
	-- What rolling costs (a share of the load).
	rolling_resistance: number
	-- Its engine's torque, in newton meters (positive forward).
	motor_torque: number
	-- Its brake's torque, in newton meters; it also holds the car still on a slope.
	brake_torque: number
	-- Where it points, in degrees (positive to the right).
	steer_angle: number
	-- Whether its tyre meets the ground (read only).
	is_grounded: boolean
	-- How fast it spins, in turns a minute (positive rolling forward; read only).
	rpm: number
	-- How far its spring is pressed: 0 hanging free, 1 all the way.
	compression: number
	-- Where its tyre meets the ground: the load on it (newtons), how it slips (0 rolling,
	-- above 0 spinning, -1 locked; degrees sideways), and which ways it rolls and slides.
	hit: {
		point: vector,
		normal: vector,
		entity: Entity?,
		force: number,
		forward_slip: number,
		sideways_slip: number,
		forward_dir: vector,
		sideways_dir: vector,
	}?
	-- Whether the entity has a Wheel Collider.
	exists: boolean
	-- Its centre and rotation (the body's, steered, spun): for its mesh.
	function get_world_pose(self): (vector, Quat)
	-- How its grip is worked out: a simple curve (easy to tune) or Pacejka's Magic Formula
	-- (simulators).
	tyre_model: "Simple" | "MagicFormula"
	-- Magic Formula numbers along the way it rolls (by slip ratio): stiffness (B), shape (C),
	-- peak (D) and curvature (E).
	longitudinal: { stiffness: number, shape: number, peak: number, curvature: number }
	-- Magic Formula numbers sideways (by slip angle, in radians): stiffness (B), shape (C),
	-- peak (D) and curvature (E).
	lateral: { stiffness: number, shape: number, peak: number, curvature: number }
	-- Magic Formula: how much less it grips, for its load, as the load grows (0.1: 10% less
	-- at twice `nominal_load`).
	load_sensitivity: number
	-- Magic Formula: the load `load_sensitivity` is measured from, in newtons.
	nominal_load: number
	-- Magic Formula: meters the tyre rolls before its sideways grip builds up (0: at once).
	relaxation_length: number
end

-- An entity's Line Renderer: a ribbon through its points.
declare extern type LineRenderer with
	-- Whether the Line Renderer is switched on.
	enabled: boolean
	-- The points it goes through, in order (in the world or the entity's space, as
	-- `world_space` says).
	points: { vector }
	-- How many points it has (read only).
	point_count: number
	-- Whether its points are world positions; otherwise in the entity's space, moving and
	-- turning with it.
	world_space: boolean
	-- Whether its last point joins the first.
	closed: boolean
	-- Its width, in meters (times `width_curve`).
	width: number
	-- Its width along its length (0 at its start, 1 at its end), times `width`.
	width_curve: Curve
	-- Its colour and opacity along its length.
	color: Gradient
	-- Its colour's brightness: above 1 it glows (with bloom).
	intensity: number
	-- The material it's drawn with, tinted by its colours; empty: unlit, as see-through as its
	-- colour says.
	material: string | Asset
	-- Whether the entity has a Line Renderer.
	exists: boolean
	-- Sets one point (counting from 1).
	function set_point(self, index: number, point: vector): ()
	-- Gives one point (counting from 1), or nil if there's none.
	function get_point(self, index: number): vector?
	-- Which way it faces: `View` the camera; `TransformZ` flat, facing along the entity's Z
	-- (marks on a floor).
	alignment: "View" | "TransformZ"
	-- How its material's texture is laid along it: once along it (`Stretch`) or once every
	-- width (`Tile`).
	texture_mode: "Stretch" | "Tile"
	-- Whether it casts shadows.
	cast_shadows: boolean
end

-- An entity's Trail Renderer: a ribbon left behind it as it moves.
declare extern type TrailRenderer with
	-- Whether the Trail Renderer is switched on.
	enabled: boolean
	-- Whether it leaves points behind (off: what's there fades away).
	emitting: boolean
	-- How long a point lasts, in seconds.
	time: number
	-- How far the entity moves before a point stays behind, in meters.
	min_vertex_distance: number
	-- Its width, in meters (times `width_curve`).
	width: number
	-- Its width over a point's life (0 new, 1 about to go), times `width`.
	width_curve: Curve
	-- Its colour and opacity over a point's life (fading out by default).
	color: Gradient
	-- Its colour's brightness: above 1 it glows (with bloom).
	intensity: number
	-- The material it's drawn with, tinted by its colours; empty: unlit, as see-through as its
	-- colour says.
	material: string | Asset
	-- Whether the entity has a Trail Renderer.
	exists: boolean
	-- Every point gone at once (a teleport).
	function clear(self): ()
	-- How its material's texture is laid along it: once along it (`Stretch`) or once every
	-- width (`Tile`).
	texture_mode: "Stretch" | "Tile"
	-- Whether it casts shadows.
	cast_shadows: boolean
	-- Which way it faces: `View` the camera; `TransformZ` flat along the entity's Z (skid
	-- marks, footprints).
	alignment: "View" | "TransformZ"
end

-- An entity's Animation component: one clip, played, paused and scrubbed.
declare extern type AnimationPlayer with
	-- The clip it plays: a clip asset or its GUID.
	clip: string | Asset
	-- Whether it plays when the game starts, or when the entity appears.
	play_on_start: boolean
	-- Whether it starts over at the end; off, it stops on its last frame.
	looping: boolean
	-- How fast it plays: 1 as made, 2 twice as fast, negative backwards.
	speed: number
	-- Whether the Animation component is switched on.
	enabled: boolean
	-- Where it is in the clip, in seconds; set it to jump there (scrub), playing or not.
	time: number
	-- Whether it's playing (a clip that doesn't loop stops at its end).
	is_playing: boolean
	-- The clip's length, in seconds.
	length: number
	-- Plays from the start: its own clip, or `clip` (an asset or its GUID) if given.
	function play(self, clip: (string | Asset)?): ()
	-- Fades into `clip` over `duration` seconds (0.25 if not given) from what plays now.
	function crossfade(self, clip: string | Asset, duration: number?): ()
	-- Stops and goes back to the start (the values at time 0).
	function stop(self): ()
	-- Holds the clip where it is.
	function pause(self): ()
	-- Goes on playing from where it was paused.
	function resume(self): ()
	-- Whether the clip's walk moves the entity (root motion) instead of walking off it.
	apply_root_motion: boolean
	-- The bone that carries root motion, by path (`Armature/Hips`); empty: the hips.
	root_bone: string
	-- Whether the clip, made for another skeleton, is fitted to this one by body part.
	retarget: boolean
	-- Whether it plays in real time, whatever `Time.time_scale` says (a pause menu's
	-- animations).
	unscaled_time: boolean
end

-- Where an Animator's layer is in its state. `normalized_time`: how many times through
-- (0.5 halfway the first time; looping states go past 1, others stop there).
export type AnimatorStateInfo = {
	-- The state's name.
	name: string,
	-- Seconds into the state.
	time: number,
	-- The state's length in seconds (a blend's, as its weights are now).
	length: number,
	-- How many times through (0.5: halfway the first time); only looping states go past 1.
	normalized_time: number,
	-- Whether the state loops.
	looping: boolean,
	-- The state's speed, as its controller sets it (1 as made).
	speed: number,
	-- Whether the layer is fading into this state.
	in_transition: boolean,
	-- How far the fade into this state has gone, 0 to 1.
	transition_progress: number,
	-- The state it's fading from, or nil.
	previous: string?,
}

-- An entity's Animator: its controller's parameters and state.
declare extern type AnimatorPlayer with
	-- The animator controller it plays (an asset reference).
	controller: string
	-- How fast it plays: 1 as made, 2 twice as fast.
	speed: number
	-- Whether the Animator is switched on.
	enabled: boolean
	-- The current state's name.
	state: string?
	-- Sets a number parameter.
	function set_float(self, name: string, value: number): ()
	-- Sets a whole-number parameter.
	function set_integer(self, name: string, value: number): ()
	-- Sets a true-or-false parameter.
	function set_bool(self, name: string, value: boolean): ()
	-- Sets a trigger; the transition it causes clears it.
	function set_trigger(self, name: string): ()
	-- Clears a trigger before a transition uses it.
	function reset_trigger(self, name: string): ()
	-- Reads a number parameter (0 if there's none).
	function get_float(self, name: string): number
	-- Reads a whole-number parameter (rounded down; 0 if there's none).
	function get_integer(self, name: string): number
	-- Reads a true-or-false parameter (false if there's none).
	function get_bool(self, name: string): boolean
	-- Jumps to `state` from its start; `layer` by name or number (0 or nil: the base one).
	-- False if there's no such state or layer.
	function play(self, state: string, layer: (string | number)?): boolean
	-- Fades into `state` over `duration` seconds (0.25 if not given), from wherever it is.
	function crossfade(self, state: string, duration: number?, layer: (string | number)?): boolean
	-- Gives the name of a layer's current state (the base layer's if `layer` is nil), or nil.
	function current_state(self, layer: (string | number)?): string?
	-- Sets how much a layer counts, 0 to 1.
	function set_layer_weight(self, layer: string | number, weight: number): ()
	-- Gives how much a layer counts, 0 to 1 (nil without a controller).
	function get_layer_weight(self, layer: string | number): number?
	-- Gives where a layer is in its state (the base layer if `layer` is nil), or nil.
	function state_info(self, layer: (string | number)?): AnimatorStateInfo?
	-- Tells whether a layer (the base one if nil) is in the state `name`.
	function is_in_state(self, name: string, layer: (string | number)?): boolean
	-- Tells whether a layer (the base one if nil) is fading into its state.
	function is_in_transition(self, layer: (string | number)?): boolean
	-- Whether the clips' walk moves the entity (root motion) instead of walking off it.
	apply_root_motion: boolean
	-- The bone that carries root motion, by path (`Armature/Hips`); empty: the hips.
	root_bone: string
	-- Whether the clips, made for another skeleton, are fitted to this one by body part.
	retarget: boolean
	-- Whether it plays in real time, whatever `Time.time_scale` says (a pause menu's
	-- animations).
	unscaled_time: boolean
end

-- An entity in the scene: its components, its place in the hierarchy and its state.
declare extern type Entity with
	-- Its identifier, stable across saving and loading.
	id: number
	-- Its name.
	name: string
	-- Its Transform: where it is.
	transform: Transform
	-- Its Rigid Body; `exists` on it says whether it has one.
	rigidbody: RigidBody
	-- Its Mesh Renderer, with material properties for this renderer alone.
	renderer: MeshRenderer
	-- Its Line Renderer.
	line: LineRenderer
	-- Its Trail Renderer.
	trail: TrailRenderer
	-- Its Wheel Collider.
	wheel: WheelCollider
	-- Its Nav Agent.
	agent: NavAgent
	-- Its post-processing Volume (not a sound's volume: that's audio.volume).
	post_volume: PostVolume
	-- Its Spline.
	spline: Spline
	-- Its Character Controller.
	character: CharacterController
	-- Its Audio Source.
	audio: AudioSource
	-- Its Animation component.
	animation: AnimationPlayer
	-- Its Animator.
	animator: AnimatorPlayer
	-- Its Particle System.
	particles: ParticleEmitter
	-- Whether it's still there: false once destroyed.
	exists: boolean
	-- Its own active state (a parent can still make it inactive).
	active: boolean
	-- Whether it's active, and all its parents too (read only).
	active_in_hierarchy: boolean
	-- Its tag.
	tag: string
	-- Its layer, 0 to 31.
	layer: number
	-- The entity it's under, or nil at the top of the scene (nil moves it there).
	parent: Entity?
	-- The entities right under it, in order.
	children: { Entity }
	-- Destroys it and its children, now or after `delay` seconds.
	function destroy(self, delay: number?): ()
	-- Gives a built-in component ("Light") or a script instance ("Health") on it, or nil.
	function get_component(self, name: string): any
	-- Adds a built-in component or a script (with its defaults) and returns it.
	function add_component(self, name: string): any
	-- Removes a built-in component, or a script by its name.
	function remove_component(self, name: string): ()
	-- Tells whether it has that tag.
	function compare_tag(self, tag: string): boolean
	-- A child by name, or further down by a path of names ("Model/Armature/Hips").
	function find(self, path: string): Entity?
	-- The first entity with that name anywhere under it.
	function find_descendant(self, name: string): Entity?
	-- Finds a component or script on it or below it (in hierarchy order), or nil.
	function get_component_in_children(self, name: string): any
	-- Finds every component or script of that name on it and below it.
	function get_components_in_children(self, name: string): { any }
	-- Finds a component or script on it or above it, or nil.
	function get_component_in_parent(self, name: string): any
	-- A copy of it and what's under it (Scene.clone).
	function clone(self, position: vector?, rotation: vector?, parent: Entity?): Entity?
end

-- A running coroutine, as `start_coroutine` and `invoke` give it (for `stop_coroutine`).
declare extern type Coroutine with
end

-- A contact, as `on_collision_enter`, `on_collision_stay` and `on_collision_exit` get it.
export type Collision = {
	-- The other entity.
	entity: Entity,
	-- Where they touch.
	point: vector,
	-- The contact's normal, pointing towards this entity.
	normal: vector,
	-- How hard they hit, in newton seconds (mass times change of speed); zero on stay and exit.
	impulse: number,
	-- How fast the other came at this entity there, just before; zero on stay and exit.
	relative_velocity: vector,
}

-- What `self` has in a script's functions besides the script's own fields; its lifecycle
-- functions are typed so that `function Player:update(dt)` knows what `self` is.
export type GameScript = {
	-- The entity the script is on.
	entity: Entity,
	-- Its entity's Transform.
	transform: Transform,
	-- Its entity's Rigid Body; `exists` on it says whether there is one.
	rigidbody: RigidBody,
	-- Its entity's Mesh Renderer.
	renderer: MeshRenderer,
	-- Its entity's Line Renderer.
	line: LineRenderer,
	-- Its entity's Trail Renderer.
	trail: TrailRenderer,
	-- Its entity's Wheel Collider.
	wheel: WheelCollider,
	-- Its entity's Nav Agent.
	agent: NavAgent,
	-- Its entity's post-processing Volume (not a sound's volume: that's audio.volume).
	post_volume: PostVolume,
	-- Its entity's Spline.
	spline: Spline,
	-- Its entity's Character Controller.
	character: CharacterController,
	-- Its entity's Audio Source.
	audio: AudioSource,
	-- Its entity's Animation component.
	animation: AnimationPlayer,
	-- Its entity's Animator.
	animator: AnimatorPlayer,
	-- Its entity's Particle System.
	particles: ParticleEmitter,
	-- Whether this script runs (its checkbox in the Inspector).
	enabled: boolean,
	-- Starts `fn(...)` as a coroutine now; it runs until its first `wait`. Returns the
	-- coroutine.
	start_coroutine: (self: any, fn: (...any) -> (), ...any) -> Coroutine,
	-- Stops one of this script's coroutines.
	stop_coroutine: (self: any, coroutine: Coroutine) -> (),
	-- Stops all of this script's coroutines.
	stop_all_coroutines: (self: any) -> (),
	-- Calls `what` (a function, or a method's name) after `delay` seconds, then every
	-- `every` seconds if given. Returns its coroutine.
	invoke: (self: any, what: string | (self: any) -> (), delay: number?, every: number?) -> Coroutine,
	-- Gives a built-in component or a script instance on its entity, or nil.
	get_component: (self: any, name: string) -> any,
	-- Calls `fn` when an input action is performed (or `phase`: "started", "canceled"),
	-- while the script is there. Returns a listener.
	on_input: (self: any, action: string, fn: (self: any, value: any, context: InputContext) -> (), phase: string?) -> InputListener,
	-- Calls `fn` when the web page sends a message named `name`, while the script is there.
	on_page: (self: any, name: string, fn: (self: any, data: any) -> ()) -> PageListener,
	-- Called once, when the entity is first active, before any `start`.
	init: (self: GameScript) -> (),
	-- Called when the script starts running, and each time it's enabled again.
	on_enable: (self: GameScript) -> (),
	-- Called once, before its first `update`; other entities' `init` has run by then.
	start: (self: GameScript) -> (),
	-- Called every physics step, `dt` seconds (`Time.fixed_dt`) apart: apply forces here.
	physics_update: (self: GameScript, dt: number) -> (),
	-- Called every frame, `dt` seconds after the last.
	update: (self: GameScript, dt: number) -> (),
	-- Called every frame after every `update`: for cameras following things.
	post_update: (self: GameScript, dt: number) -> (),
	-- Called when the script stops running: disabled, or its entity deactivated or destroyed.
	on_disable: (self: GameScript) -> (),
	-- Called when the entity is destroyed, or the script removed.
	on_destroy: (self: GameScript) -> (),
	-- Called when its colliders start touching another's.
	on_collision_enter: (self: GameScript, collision: Collision) -> (),
	-- Called every physics step while its colliders touch another's.
	on_collision_stay: (self: GameScript, collision: Collision) -> (),
	-- Called when its colliders stop touching another's.
	on_collision_exit: (self: GameScript, collision: Collision) -> (),
	-- Called when it and a trigger (either one) start overlapping; `other` is the other entity.
	on_trigger_enter: (self: GameScript, other: Entity) -> (),
	-- Called every physics step while it and a trigger overlap.
	on_trigger_stay: (self: GameScript, other: Entity) -> (),
	-- Called when it and a trigger stop overlapping.
	on_trigger_exit: (self: GameScript, other: Entity) -> (),
	-- Called when the game's window gets (`focused` true) or loses focus.
	on_application_focus: (self: GameScript, focused: boolean) -> (),
	-- Called when the game's window is minimized (`paused` true) or brought back.
	on_application_pause: (self: GameScript, paused: boolean) -> (),
	-- Called when the game is stopping.
	on_application_quit: (self: GameScript) -> (),
	-- The entity's Character Controller ran into something while moving.
	on_controller_hit: (self: GameScript, hit: ControllerHit) -> (),
	-- Called when the entity's Nav Agent steps onto a Nav Link (`link`, the link's entity).
	on_nav_link_start: (self: GameScript, link: Entity) -> (),
	-- Called when the entity's Nav Agent steps off a Nav Link (`link`, the link's entity).
	on_nav_link_end: (self: GameScript, link: Entity) -> (),
	-- The entity's Joint broke: it held harder than its Break Force (newtons) or Break Torque
	-- (newton-meters), and is switched off.
	on_joint_break: (self: GameScript, force: number, torque: number) -> (),
	-- A clip of the entity's Animation or Animator played past one of its events.
	on_animation_event: (self: GameScript, name: string, value: string) -> (),
	-- Called when the entity's Animator goes into a state (`layer` 0 is the base one).
	on_state_enter: (self: GameScript, state: string, layer: number) -> (),
	-- Called when the entity's Animator leaves a state (`layer` 0 is the base one).
	on_state_exit: (self: GameScript, state: string, layer: number) -> (),
	-- Its Particle System stopped (ran its course, or was stopped) and its last particle died.
	on_particle_system_stopped: (self: GameScript) -> (),
	-- A UI Button on the entity was clicked.
	on_click: (self: GameScript) -> (),
	-- A UI Toggle (boolean), Slider (number) or Input Field (string) on it changed.
	on_value_changed: (self: GameScript, value: any) -> (),
	-- Enter in a UI Input Field on it.
	on_submit: (self: GameScript, text: string) -> (),
	-- Called when the pointer comes over its UI element (or one under it whose scripts don't
	-- hear it).
	on_pointer_enter: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when the pointer leaves its UI element.
	on_pointer_exit: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when the pointer is pressed on its UI element.
	on_pointer_down: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when the pointer is released after being pressed on its UI element.
	on_pointer_up: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when its UI element is clicked: pressed and released without dragging.
	on_pointer_click: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when a drag starts on its UI element.
	on_begin_drag: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called every time the pointer moves while dragging its UI element.
	on_drag: (self: GameScript, pointer: PointerEvent) -> (),
	-- Called when a drag on its UI element ends.
	on_end_drag: (self: GameScript, pointer: PointerEvent) -> (),
	-- The script's own fields and functions.
	[string]: any,
}

declare Time: {
	-- Seconds since the last frame, scaled by `time_scale` (the fixed step in `physics_update`).
	dt: number,
	-- The same as `dt`: seconds since the last frame, scaled by `time_scale`.
	delta: number,
	-- Game time since the game started, in seconds, scaled by `time_scale`.
	time: number,
	-- Frames since the game started (scene changes don't reset it).
	frame: number,
	-- The last frame's real seconds, whatever `time_scale` is.
	unscaled_dt: number,
	-- Real seconds since the game started, whatever `time_scale` is: menus that move while paused.
	unscaled_time: number,
	-- How fast game time runs: 1 is normal speed, 0.5 slow motion, 0 pauses (never below 0).
	time_scale: number,
	-- Seconds between fixed (physics) steps: 1/50 unless set, kept between 0.001 and 1.
	fixed_dt: number,
}

export type InputContext = { action: string, phase: string, player: number }

export type InputPlayer = {
	-- Returns the action's value for this player now: a number (button 0 to 1, axis -1 to 1)
	-- or a vector for 2D actions.
	read: (action: string) -> any,
	-- Returns whether this player pressed the action this frame.
	pressed: (action: string) -> boolean,
	-- Returns whether this player released the action this frame.
	released: (action: string) -> boolean,
	-- Returns whether this player holds the action down.
	held: (action: string) -> boolean,
	-- Returns what this player is using now: "Keyboard&Mouse" or "Gamepad".
	scheme: () -> string,
	-- The player's number: 1, 2…
	number: number,
}

-- An Input.on (or self:on_input) callback: `stop()` and it's called no more.
export type InputListener = {
	-- The action listened to, as it was given to `Input.on`.
	action: string,
	-- The phase it's called on: "performed" (the default), "started" or "canceled".
	phase: string,
	-- Whether it's still called: false once stopped.
	active: boolean,
	-- Stops the listener: its callback is called no more.
	stop: (self: InputListener) -> (),
}

declare Input: {
	-- Returns the action's value now (player 1's): a number (button 0 to 1, axis -1 to 1) or a
	-- vector for 2D actions like Move. By name ("Jump") or with its map ("Gameplay/Jump").
	read: (action: string) -> any,
	-- Returns whether the action was pressed this frame (player 1's).
	pressed: (action: string) -> boolean,
	-- Returns whether the action was released this frame (player 1's).
	released: (action: string) -> boolean,
	-- Returns whether the action is held down (player 1's).
	held: (action: string) -> boolean,
	-- Calls `fn(value, context)` when the action is performed (or on `phase`: "started",
	-- "canceled"), across scene changes too, until the listener it returns is stopped.
	on: (action: string, fn: (value: any, context: InputContext) -> (), phase: string?) -> InputListener,
	-- Turns a map's actions on; false if there's no such map.
	enable_map: (name: string) -> boolean,
	-- Turns a map's actions off; false if there's no such map.
	disable_map: (name: string) -> boolean,
	-- Turns that map on and every other off (gameplay to menu and back); false if there's no
	-- such map.
	switch_map: (name: string) -> boolean,
	-- Returns whether a map is on (false if there's no such map).
	map_enabled: (name: string) -> boolean,
	-- Returns what player 1 is using now: "Keyboard&Mouse" or "Gamepad".
	scheme: () -> string,
	-- Returns player `n`'s view of the actions (1 by default), for local multiplayer.
	player: (n: number?) -> InputPlayer,
	-- Returns how many players there are: one per connected device, at least 1.
	players: () -> number,
	-- Returns the control path of an action's binding ("<Keyboard>/space"), counted from 1, or nil.
	-- `part` names a composite's part ("up", "left"…).
	binding: (action: string, index: number?, part: string?) -> string?,
	-- Returns an action's binding as a readable name ("Space", "A"), or nil if there's no such
	-- binding.
	binding_name: (action: string, index: number?, part: string?) -> string?,
	-- Binds an action's binding (counted from 1) to another control path; false if there's no
	-- such binding. Players' changes are saved by built games.
	rebind: (action: string, index: number, path: string, part: string?) -> boolean,
	-- Waits for the player to press something and binds that; calls `done(path)`, or `done(nil)` if
	-- canceled with Escape. False if there's no such binding.
	start_rebind: (action: string, index: number?, done: ((path: string?) -> ())?, part: string?) -> boolean,
	-- Stops waiting for a control to rebind to.
	cancel_rebind: () -> (),
	-- Returns whether it's waiting for a control to rebind to.
	rebinding: () -> boolean,
	-- Puts bindings back as the input actions asset has them: one action's, or all when nil.
	reset_bindings: (action: string?) -> (),
	-- Returns whether a key is down, by name ("w", "space", "left", "shift", "escape"…).
	key: (name: string) -> boolean,
	-- Returns whether a key was pressed this frame, by name ("space", "f1"…).
	key_pressed: (name: string) -> boolean,
	-- Returns whether a key was released this frame, by name ("space", "f1"…).
	key_released: (name: string) -> boolean,
	-- Returns whether a mouse button is down: 0 left (the default), 1 right, 2 middle.
	mouse_button: (button: number?) -> boolean,
	-- Returns the pointer's position, `x, y`, from the top left of the game's view.
	mouse_position: () -> (number, number),
	-- Returns how far the mouse moved this frame: `x, y`.
	mouse_delta: () -> (number, number),
	-- Returns how far the mouse wheel scrolled this frame.
	mouse_wheel: () -> number,
	-- Returns whether a gamepad button is down, by position: "south" (A), "east" (B), "start",
	-- "dpad_up"… `pad`: 1 by default.
	gamepad_button: (name: string, pad: number?) -> boolean,
	-- Returns whether a gamepad button was pressed this frame, by position ("south", "east"…).
	-- `pad`: 1 by default.
	gamepad_button_pressed: (name: string, pad: number?) -> boolean,
	-- Returns a gamepad axis past the dead zones: "left_x", "left_y", "right_x", "right_y" (-1 to 1),
	-- "left_trigger", "right_trigger" (0 to 1). `pad`: 1 by default.
	gamepad_axis: (name: string, pad: number?) -> number,
	-- Returns whether that gamepad (1 by default) is connected.
	gamepad_connected: (pad: number?) -> boolean,
	-- A gamepad shaking: its strong (low) and weak (high) motors, 0 to 1, for `seconds` (0.1 by
	-- default: asked each frame, it goes on). 0, 0 stops it. `pad`: 1 (player 1) by default.
	rumble: (strong: number, weak: number?, seconds: number?, pad: number?) -> (),
}

declare Log: {
	-- Logs information to the Console (the standard output in built games); values separated by
	-- two spaces. The same as `print`.
	info: (...any) -> (),
	-- Logs a warning: something looks wrong but the game goes on.
	warn: (...any) -> (),
	-- Logs an error. With Error Pause on, the editor pauses the game.
	error: (...any) -> (),
}

-- A scene loading over several frames. `progress` goes 0 to 1 (0.9 while it waits for
-- allow_activation); `error` says why it couldn't.
export type SceneLoad = {
	-- How far it's got, 0 to 1 (0.9 while it waits for `allow_activation`).
	progress: number,
	-- Whether it has ended: the scene took over, or it failed (`error`).
	is_done: boolean,
	-- Whether the loaded scene may take over: true unless set false (a loading screen waiting
	-- for a key).
	allow_activation: boolean,
	-- Why it couldn't load, or nil.
	error: string?,
}

declare Scene: {
	-- Returns the first entity with that name, in hierarchy order, or nil. Not free in a large
	-- scene: find once, in `start`.
	find: (name: string) -> Entity?,
	-- Returns every entity with that name.
	find_all: (name: string) -> { Entity },
	-- Returns the first entity with a tag, or nil.
	find_with_tag: (tag: string) -> Entity?,
	-- Returns every entity with a tag.
	find_all_with_tag: (tag: string) -> { Entity },
	-- Makes a new entity at the origin, with a Mesh Renderer showing `mesh` if given: "cube",
	-- "sphere", "capsule", "cylinder", "plane" or a model's ("<guid>#m0").
	spawn: (name: string?, mesh: string?) -> Entity,
	-- Its scripts are there at once (get_component finds them this frame). Under `parent`,
	-- `position` and `rotation` are the parent's own space.
	instantiate: (prefab: Asset, position: vector?, rotation: vector?, parent: Entity?) -> Entity?,
	-- Destroys an entity and its children at the end of the frame, or after `delay` seconds.
	destroy: (entity: Entity?, delay: number?) -> (),
	-- A copy of an entity and what's under it, scripts and all (their plain fields as they
	-- are now), right after it, or at `position` / under `parent`.
	clone: (entity: Entity, position: vector?, rotation: vector?, parent: Entity?) -> Entity?,
	-- A script's first instance (by its name) on an active entity, in hierarchy order.
	find_object: (name: string) -> any,
	-- Every instance of a script (by its name) on active entities, in hierarchy order.
	find_objects: (name: string) -> { any },
	-- Active entities with a built-in component ("Light", "Rigid Body"…).
	find_with_component: (name: string) -> { Entity },
	-- Switches to another scene once this frame ends (what dont_destroy kept lives on).
	load: (name: string) -> (),
	-- Adds another scene's entities to this one once this frame ends.
	load_additive: (name: string) -> (),
	-- Loads a scene over the next frames (a loading screen shows its progress).
	load_async: (name: string, additive: boolean?) -> SceneLoad,
	-- Takes away what a scene loaded on top of this one brought; false if none.
	unload: (name: string) -> boolean,
	-- The entity (its topmost parent, with everything under it) lives on in the next scene.
	dont_destroy: (entity: Entity?) -> (),
	-- The scene playing, then those loaded on top of it.
	loaded: () -> { string },
	-- The scene playing.
	name: string,
}

-- The scene's own lighting (Window > Lighting), read and changed while the game runs.
declare Lighting: {
	-- What fills the background: a sky worked out from the sun, a gradient, an HDRI image or
	-- one colour.
	sky: "Procedural" | "Physical" | "Gradient" | "Hdri" | "Color",
	-- The Procedural sky's colour.
	sky_tint: vector,
	-- The ground's colour under the Procedural and Physical skies.
	ground_color: vector,
	-- How much air the light crosses under the Procedural and Physical skies: 1 is Earth's.
	atmosphere: number,
	-- The size of the sun's disc in the Procedural and Physical skies.
	sun_size: number,
	-- The Physical sky's haze (dust, water; 1 a clear day): a paler sky and a glow round the sun.
	haze: number,
	-- Whether the Physical sky has a layer of volumetric clouds.
	clouds: boolean,
	-- How much of the sky the clouds cover: 0.2 a few, 0.5 broken cloud, 1 overcast.
	cloud_coverage: number,
	-- How thick the clouds are: 1 cumulus, less for thin, see-through cloud, more for storm cloud.
	cloud_density: number,
	-- The height of the clouds' base, in meters (1500 by default).
	cloud_height: number,
	-- How thick the cloud layer is, in meters (1500 by default).
	cloud_thickness: number,
	-- The speed of the wind that carries the clouds, in meters a second.
	cloud_wind_speed: number,
	-- Degrees round from +Z towards +X: where the wind blows them.
	cloud_wind_direction: number,
	-- How dark the clouds' shadows on the ground are (0: none).
	cloud_shadows: number,
	-- The Gradient sky's colour above (also the gradient ambient light's).
	gradient_top: vector,
	-- The Gradient sky's colour at the horizon (also the gradient ambient light's).
	gradient_horizon: vector,
	-- The Gradient sky's colour below (also the gradient ambient light's).
	gradient_bottom: vector,
	-- The HDRI sky's panoramic image: a texture's GUID (or "path:Skies/Dusk.hdr").
	hdri: any,
	-- How far the HDRI sky is turned round the vertical, in degrees.
	hdri_rotation: number,
	-- How much the HDRI sky is brightened, in stops (0: as it is).
	hdri_exposure: number,
	-- The Color sky's one colour.
	sky_color: vector,
	-- Where the ambient light comes from: the sky, the gradient's three colours, or one colour.
	ambient: "Sky" | "Gradient" | "Color",
	-- How strong the ambient light is (1 as it comes).
	ambient_intensity: number,
	-- The ambient light's colour when `ambient` is "Color".
	ambient_color: vector,
	-- How strongly the sky shows in shiny surfaces (1 as it is).
	reflection_intensity: number,
	-- Whether distant surfaces blend into the fog colour.
	fog: boolean,
	-- How the fog thickens: linearly from `fog_start` to `fog_end`, or exponentially by `fog_density`.
	fog_mode: "Linear" | "Exponential" | "ExponentialSquared",
	-- The colour distant surfaces blend into.
	fog_color: vector,
	-- How thick Exponential and Exponential Squared fog is.
	fog_density: number,
	-- Where Linear fog starts, in meters from the camera.
	fog_start: number,
	-- Where Linear fog is whole, in meters from the camera.
	fog_end: number,
	-- The scene's realtime global illumination, on or off.
	realtime_gi: boolean,
	[string]: any,
}

declare Graphics: {
	-- The share of the screen's resolution the 3D view is drawn at (0.25 to 1).
	render_scale: number,
	-- How the 3D view is brought up to the screen's size: square pixels, smoothly stretched, or
	-- rebuilt from several frames (DittoSR).
	upscaler: "Point" | "Bilinear" | "DittoSR",
	-- DittoSR's sharpening (0 to 1).
	sharpness: number,
	-- The shadow maps' quality: Low 1024 pixels, Medium 2048, High 4096, or no shadows.
	shadows: "Off" | "Low" | "Medium" | "High",
	-- How far from the camera the sun's shadows reach, in meters: shorter is sharper.
	shadow_distance: number,
	-- The sun's shadow maps along the view (1 to 4).
	shadow_cascades: number,
	-- Where they split: 0 evenly, 1 logarithmically (sharp close up).
	cascade_split: number,
	-- Each light's own filtering, or every shadow the same way.
	shadow_filtering: "PerLight" | "Hard" | "Soft" | "PCSS",
	-- How wide soft shadows' edges are (0.25 to 4).
	shadow_softness: number,
	-- The size textures with mipmaps are drawn at: High their full size, Medium half as wide
	-- and high, Low a quarter, VeryLow an eighth (less memory; the interface's pictures keep
	-- theirs).
	texture_quality: "VeryLow" | "Low" | "Medium" | "High",
	-- Whether shiny surfaces reflect baked reflection probes.
	reflection_probes: boolean,
	-- Whether objects hidden behind others are left undrawn (found on the GPU; a frame or two late).
	occlusion_culling: boolean,
	-- Whether transparent surfaces blend in any order (off: sorted far to near, object by object).
	order_independent_transparency: boolean,
	-- Whether frames wait for the screen's refresh: no tearing, never faster than it refreshes.
	vsync: boolean,
	-- Images made between each two frames drawn: two to four times the frames shown, a frame
	-- later. Auto: as many as bring the game up to the screen's refresh rate.
	frame_generation: "Off" | "2x" | "3x" | "4x" | "Auto",
	-- HDR output: highlights brighter than white where the display can show them (otherwise
	-- SDR). Auto: only when the display is in HDR. The player only (the editor stays SDR).
	hdr_output: "Off" | "On" | "Auto",
	-- HDR output: how bright white is, in nits (10 to 10,000; about 200 for a room).
	paper_white: number,
	-- HDR output: the brightest highlights, in nits (never past what the display says); 0 the
	-- display's own (1000 where it doesn't say).
	peak_brightness: number,
	-- Whether the window can show HDR (its display is in HDR or could be). Read only.
	hdr_supported: boolean,
	-- Reflections set to Ray Traced trace through the scene (off: screen-space).
	ray_tracing: boolean,
	-- With ray_tracing, on ray-tracing hardware: the sun's shadows traced through the scene.
	ray_traced_shadows: boolean,
}

export type RaycastHit = { entity: Entity, point: vector, normal: vector, distance: number }

-- Sounds that aren't an entity's, and the game's volume (0 to 1).
declare Audio: {
	-- The game's overall volume, 0 to 1.
	volume: number,
	-- Plays a clip once, heard as it is (interface sounds); a synth starts with `params`
	-- ({ pitch = 2 }).
	play_clip: (clip: string | Asset, volume: number?, pitch: number?, params: { [string]: number }?) -> (),
	-- Plays a clip once from a point in the world, spatial (an explosion where it happens).
	play_clip_at: (clip: string | Asset, position: vector, volume: number?, pitch: number?, params: { [string]: number }?) -> (),
	-- A bus's filter: "lowpass" (muffled: underwater) or "highpass" (thin: a radio), at
	-- `cutoff` hertz, reached over `duration` seconds.
	set_bus_filter: (bus: string, kind: string, cutoff: number?, duration: number?, resonance: number?) -> (),
	-- Takes a bus's filter away, over `duration` seconds.
	clear_bus_filter: (bus: string, duration: number?) -> (),
	-- A bus's reverb: how much is heard, how big the room, how dull its echoes (each 0 to 1).
	set_bus_reverb: (bus: string, mix: number, room: number?, damping: number?, duration: number?) -> (),
	-- A bus: "effects", "music", "voice" or "interface". Its volume (0 to 1), reached over
	-- `duration` seconds.
	set_bus_volume: (bus: string, volume: number, duration: number?) -> (),
	-- Returns a bus's volume, 0 to 1.
	get_bus_volume: (bus: string) -> number,
}

-- What a saved value can be: booleans, numbers, strings, vectors, and plain tables of them.
export type SaveValue = boolean | number | string | vector | { [any]: any }

-- Saved games: values kept between sessions, by key, in named slots (files written by
-- `write()`, when the slot changes and when the game stops).
declare Save: {
	-- The slot reads and writes go to ("save" at first); setting it switches slot.
	slot: string,
	-- Returns the value saved as `key` (a copy), or `default` (nil if not given).
	get: <T>(key: string, default: T?) -> any,
	-- Saves `value` as `key` in the slot; nil deletes it. Kept in memory until written.
	set: (key: string, value: SaveValue?) -> (),
	-- Returns whether `key` has a value.
	has: (key: string) -> boolean,
	-- Deletes `key`; true if it had a value.
	delete: (key: string) -> boolean,
	-- Deletes every key in the slot.
	clear: () -> (),
	-- Returns the slot's keys, in name order.
	keys: () -> { string },
	-- Writes the slot's changes to disk now: at checkpoints, so a crash doesn't lose progress.
	write: () -> (),
	-- Returns the slots there are, in name order.
	slots: () -> { string },
	-- Deletes a slot's file (the current slot is emptied).
	delete_slot: (name: string) -> (),
}

-- Data files (.json, .csv, .txt) the game carries: a DataFile() field, or a path under
-- Assets/ ("Levels/one.json"). JSON becomes tables (arrays from 1, null as nil); CSV rows are
-- lists of fields, or records keyed by the first row with `header`; fields that read as
-- numbers are numbers.
declare Data: {
	-- Returns a data file's text, or nil if there's no such file.
	text: (file: string | Asset) -> string?,
	-- Returns a data file's JSON as Luau values (arrays from 1, null as nil); bad JSON is an error.
	json: (file: string | Asset) -> any,
	-- Returns a CSV file's rows: lists of fields, or records keyed by the first row with `header`.
	csv: (file: string | Asset, header: boolean?) -> { any },
	-- Reads text (a saved string, a web reply) as JSON.
	parse_json: (text: string) -> any,
	-- Turns a value into JSON text (vectors as [x, y, z]); `pretty` breaks it into indented lines.
	to_json: (value: any, pretty: boolean?) -> string,
	-- Reads text as CSV: rows as lists of fields, or records keyed by the first row with `header`.
	parse_csv: (text: string, header: boolean?) -> { any },
}

-- An HTTP request on its way: `done` once answered (or failed: `error`).
export type HttpRequest = {
	-- The address asked.
	url: string,
	-- Whether it's over: answered, or failed (`error`).
	done: boolean,
	-- Answered with a 2xx status.
	ok: boolean,
	-- The HTTP status: 0 until answered, or when there's no answer.
	status: number,
	-- What the server sent, as a string (binary data too).
	body: string?,
	-- The answer's headers, by name.
	headers: { [string]: string },
	-- Why there's no answer (no network, a bad address, the time ran out); a 404 is an answer.
	error: string?,
	-- A function called with the request when it's done.
	on_done: ((request: HttpRequest) -> ())?,
	-- Inside a coroutine: waits for the answer.
	wait: (self: HttpRequest) -> HttpRequest,
	-- The body read as JSON.
	json: (self: HttpRequest) -> any,
}

export type HttpOptions = {
	-- The HTTP method: "GET" unless given.
	method: string?,
	-- Headers to send, by name.
	headers: { [string]: string }?,
	-- Text, or a table sent as JSON.
	body: (string | { [any]: any })?,
	-- Seconds (30).
	timeout: number?,
	-- A function called with the request when it's done.
	on_done: ((request: HttpRequest) -> ())?,
}

declare Http: {
	-- Sends any request: `{ url, method = "GET", headers = {}, body = "", timeout = 30 }`.
	request: (options: HttpOptions & { url: string }) -> HttpRequest,
	-- Sends a GET request; returns it at once, answered in a later frame.
	get: (url: string, options: HttpOptions?) -> HttpRequest,
	-- Sends a POST request; a table `body` goes as JSON (Content-Type: application/json).
	post: (url: string, body: (string | { [any]: any })?, options: HttpOptions?) -> HttpRequest,
}

-- A connection (TCP, WebSocket, a WebRTC data channel) or a UDP socket.
export type Connection = {
	-- The connection's kind: "tcp", "udp", "websocket" or "webrtc".
	kind: string,
	-- What it was opened to ("host:port", a URL); an accepted connection's, the other end's.
	address: string,
	-- Whether it's connected (a UDP socket: bound).
	open: boolean,
	-- Whether it has closed (by either end, or by failing).
	closed: boolean,
	-- Why it closed when it wasn't asked to; nil otherwise.
	error: string?,
	-- Where a UDP socket or a listener is (with its port), once open.
	local_address: string?,
	-- Called with the connection once it's open.
	on_open: ((connection: Connection) -> ())?,
	-- Each message as it comes (otherwise kept for `receive`).
	on_message: ((data: string, from: string?) -> ())?,
	-- Called when the other end closes it or it fails, with why.
	on_close: ((error: string?) -> ())?,
	-- WebRTC: an offer, answer or candidate to hand the other peer.
	on_signal: ((kind: string, text: string) -> ())?,
	-- Sends a string (binary data too); a UDP socket says where to (host and port).
	send: (self: Connection, data: string, host: string?, port: number?) -> (),
	-- Sends a text message (WebSocket or data channel; `send` sends binary).
	send_text: (self: Connection, text: string) -> (),
	-- Takes the next message, and who sent it (UDP: "host:port"); nil when none has come.
	-- TCP: what has come so far.
	receive: (self: Connection) -> (string?, string?),
	-- TCP: sends a whole message (its length in front), for `receive_message` at the other end.
	send_message: (self: Connection, data: string) -> (),
	-- TCP: takes the next whole message sent by `send_message`, or nil until it has all come.
	receive_message: (self: Connection) -> string?,
	-- Closes it.
	close: (self: Connection) -> (),
	-- Inside a coroutine: waits until it's open or closed, and returns it.
	wait: (self: Connection) -> Connection,
	-- WebRTC: makes an offer for the other peer (it comes out through `on_signal`).
	offer: (self: Connection) -> (),
	-- WebRTC: answers the other peer's offer (the answer comes out through `on_signal`).
	answer: (self: Connection, offer: string) -> (),
	-- WebRTC: takes the other peer's answer to this one's offer.
	accept: (self: Connection, answer: string) -> (),
	-- WebRTC: adds one of the other peer's candidates (a way it can be reached).
	add_candidate: (self: Connection, candidate: string) -> (),
}

export type Listener = {
	-- Whether it's listening.
	open: boolean,
	-- Whether it has closed.
	closed: boolean,
	-- Where it listens (with its port: the one picked for port 0), once open.
	local_address: string?,
	-- Called with each connection made to it (otherwise kept for `accept`).
	on_connection: ((connection: Connection) -> ())?,
	-- Takes the next connection made to it, or nil.
	accept: (self: Listener) -> Connection?,
	-- Stops listening.
	close: (self: Listener) -> (),
}

declare Net: {
	-- Opens a TCP connection to a host and port (not in browsers). `options`: fields to set on it,
	-- such as `on_open`.
	tcp: (host: string, port: number, options: { [string]: any }?) -> Connection,
	-- Opens a UDP socket bound to `port` (0 or nil: any free one); not in browsers.
	udp: (port: number?, options: { [string]: any }?) -> Connection,
	-- Opens a WebSocket to a `ws://` or `wss://` URL.
	websocket: (url: string, options: { [string]: any }?) -> Connection,
	-- Makes a WebRTC peer (browsers only), with `ice_servers` ("stun:…" addresses).
	peer: (options: { ice_servers: { string }?, [string]: any }?) -> Connection,
	-- Listens for TCP connections on `port` (0 or nil: a free one, in `local_address`); not in
	-- browsers.
	listen: (port: number?, options: { [string]: any }?) -> Listener,
}

-- A Page.on listener: `stop()` and it hears no more.
export type PageListener = {
	-- The message name it listens for.
	name: string,
	-- Whether it still listens (false once stopped).
	active: boolean,
	-- Stops it: it hears no more messages.
	stop: (self: PageListener) -> (),
}

-- A call to the page on its way: `done` once answered (or failed: `error`).
export type PageCall = {
	-- The name of the page's handler it asks.
	name: string,
	-- Whether it's been answered, or has failed.
	done: boolean,
	-- Answered (its handler's value, or what its promise resolved to: `value`).
	ok: boolean,
	-- What the page's handler returned (or what its promise resolved to).
	value: any,
	-- Why it failed: no handler for the name, the handler threw or its promise was rejected,
	-- no page.
	error: string?,
	-- Called with the call when it's done.
	on_done: ((call: PageCall) -> ())?,
	-- Inside a coroutine: waits for the answer.
	wait: (self: PageCall) -> PageCall,
}

-- The web page the game runs in (a web build): messages to and from its JavaScript, which
-- has `umbara.send`, `umbara.on` and `umbara.handle`. Data crosses as JSON (tables, strings,
-- numbers, booleans, nil). Outside a page messages go nowhere and calls fail.
declare Page: {
	-- Whether the game runs in a web page.
	available: boolean,
	-- The page's address ("" outside one).
	url: string,
	-- The address's parameters (`?level=3` → { level = "3" }).
	query: { [string]: string },
	-- A message for the page's `umbara.on(name, fn)`.
	send: (name: string, data: any?) -> (),
	-- Calls `fn(data)` for each message the page sends with this name (`umbara.send`).
	on: (name: string, fn: (data: any) -> ()) -> PageListener,
	-- Asks the page's `umbara.handle(name, fn)`: its answer comes later.
	call: (name: string, data: any?, options: { on_done: ((call: PageCall) -> ())? }?) -> PageCall,
}

export type TerrainHit = { entity: Entity, point: vector, distance: number }

-- The ground: the terrains side by side as one (heights in the world; x and z anywhere over
-- them). Brushes change it while playing, across the terrains' edges, and say whether they
-- touched any; the changes aren't saved. `falloff`: 0 hard edged, 1 fading from the middle
-- (0.5 when nil).
declare Terrain: {
	-- The ground's height at (x, z), nil off the terrains.
	height_at: (x: number, z: number) -> number?,
	-- Which way the ground faces at (x, z).
	normal_at: (x: number, z: number) -> vector?,
	-- The four layers' shares at (x, z) (adding up to 1).
	weights_at: (x: number, z: number) -> { number }?,
	-- Where a ray first meets the ground (the terrains only, not other colliders).
	raycast: (origin: vector, direction: vector, max_distance: number?) -> TerrainHit?,
	-- Raises the ground by `amount` meters in its middle, within `radius` meters of `position`.
	raise: (position: vector, radius: number, amount: number, falloff: number?) -> boolean,
	-- Lowers the ground by `amount` meters in its middle, within `radius` meters of `position`.
	lower: (position: vector, radius: number, amount: number, falloff: number?) -> boolean,
	-- Towards a height in the world, by a share (1 when nil).
	flatten: (position: vector, radius: number, height: number, strength: number?, falloff: number?) -> boolean,
	-- Towards the heights round each, by a share (0.5 when nil).
	smooth: (position: vector, radius: number, strength: number?, falloff: number?) -> boolean,
	-- Up and down by noise: meters, and its features' size in meters (8 when nil).
	noise: (position: vector, radius: number, amount: number, scale: number?, falloff: number?) -> boolean,
	-- A layer (its number from 1, or its name) up by a share (1 when nil), the others down.
	paint: (position: vector, radius: number, layer: number | string, strength: number?, falloff: number?) -> boolean,
}

declare Navigation: {
	-- Whether the scene has a navmesh (baked, loaded).
	is_ready: () -> boolean,
	-- The corners of the shortest walk from one point to another (both taken to the
	-- navmesh), and whether it gets there (else it goes as near as it can); nil if either
	-- point is nowhere near the navmesh.
	path: (from: vector, to: vector) -> ({ vector }?, boolean?),
	-- The point of the navmesh nearest a point (within `reach` of it), or nil.
	nearest: (point: vector, reach: number?) -> vector?,
	-- Whether walking straight along the ground from one point to another is clear: nil if
	-- it is, else where it meets the edge of the walkable ground.
	raycast: (from: vector, to: vector) -> { position: vector, normal: vector, distance: number }?,
	-- A random point of the navmesh (within `radius` of `around`, when given; 10 m if not).
	random_point: (around: vector?, radius: number?) -> vector?,
}

declare Physics: {
	-- Meters per second², down.
	gravity: vector,
	-- Casts a ray: the nearest collider it meets, or nil. `mask`: layers (all when nil); triggers
	-- count only with `hit_triggers`.
	raycast: (origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- Casts a ray: everything it meets, nearest first.
	raycast_all: (origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> { RaycastHit },
	-- Casts many rays at once (`origins[i]` along `directions[i]`): each one's hit, in order, or
	-- false where it meets nothing.
	raycast_batch: (origins: { vector }, directions: { vector }, max_distance: number?, mask: number?, hit_triggers: boolean?) -> { RaycastHit | false },
	-- Moves a sphere along a direction: the first collider it meets (`distance`: how far its
	-- centre went), or nil.
	spherecast: (origin: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- Lists the entities whose colliders overlap a sphere.
	overlap_sphere: (center: vector, radius: number, mask: number?, hit_triggers: boolean?) -> { Entity },
	-- Lists the entities whose colliders overlap a box (`half_size`: half its size; `rotation`:
	-- degrees or a Quat).
	overlap_box: (center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?) -> { Entity },
	-- Lists the entities whose colliders overlap a capsule (the centres of its two ends, and its
	-- radius).
	overlap_capsule: (point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?) -> { Entity },
	-- Moves a box (turned by `rotation`: degrees or a Quat) along a direction: the first collider
	-- it meets, or nil.
	boxcast: (center: vector, half_size: vector, direction: vector, rotation: (vector | Quat)?, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- Moves a capsule (the centres of its two ends, and its radius) along a direction: the first
	-- collider it meets, or nil.
	capsulecast: (point1: vector, point2: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- The first thing between two points.
	linecast: (from: vector, to: vector, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- Checks whether any collider overlaps a sphere (cheaper than listing them).
	check_sphere: (center: vector, radius: number, mask: number?, hit_triggers: boolean?) -> boolean,
	-- Checks whether any collider overlaps a box (`half_size`: half its size; `rotation`: degrees
	-- or a Quat).
	check_box: (center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?) -> boolean,
	-- Checks whether any collider overlaps a capsule (the centres of its two ends, and its radius).
	check_capsule: (point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?) -> boolean,
	-- Two entities' colliders pass through each other (`ignore` false: they touch again).
	ignore_collision: (a: Entity, b: Entity, ignore: boolean?) -> (),
	-- Checks whether two entities' colliders pass through each other (see `ignore_collision`).
	is_ignoring: (a: Entity, b: Entity) -> boolean,
	-- The entity's Joint: how far its hinge has turned (degrees) or its slider slid (meters)
	-- since it was made; nil without a working hinge or slider.
	joint_position: (entity: Entity) -> number?,
	-- The force (newtons) and torque (newton-meters) the entity's Joint held its bodies with in the
	-- last physics step; 0, 0 without one.
	joint_force: (entity: Entity) -> (number, number),
	-- Makes two layers pass through each other while playing (`ignore` false: they collide
	-- again). Layers by name or number.
	ignore_layer_collision: (a: string | number, b: string | number, ignore: boolean?) -> (),
	-- Checks whether two layers collide now (by name or number).
	layers_collide: (a: string | number, b: string | number) -> boolean,
}

-- A size of the screen, in pixels.
export type Resolution = { width: number, height: number, refresh_rate: number }

-- The game's view, in points (as Input.mouse_position counts, from the top left), and the
-- pointer.
declare Screen: {
	-- The width of the game's view, in points (pixels / `dpi_scale`).
	width: number,
	-- The height of the game's view, in points (pixels / `dpi_scale`).
	height: number,
	-- The window's size in pixels (`width` and `height` are points: pixels / dpi_scale).
	resolution: Resolution,
	-- Full screen (on the window's display) or a window. Can be set.
	fullscreen: boolean,
	-- Pixels per point: the system's display scale.
	dpi_scale: number,
	-- The display's refresh rate, times a second.
	refresh_rate: number,
	-- A window size; with `fullscreen`, full screen at that resolution.
	set_resolution: (width: number, height: number, fullscreen: boolean?) -> (),
	-- Lists the sizes the display can show, largest first.
	resolutions: () -> { Resolution },
	-- The pointer held in the middle of the view and hidden (the mouse only moves Look);
	-- the game's window lets it go while it's in the background.
	cursor_locked: boolean,
	-- Whether the pointer shows (a locked one never does).
	cursor_visible: boolean,
}

-- Where the pointer is over an element: screen pixels, and how far it moved since the
-- last event in the element's reference pixels (what moves its UI Rect along).
export type PointerEvent = { position: vector, delta: vector }

-- The interface: what has the focus (Submit acts on it), what's under the pointer.
-- Interface made from scripts: each element an entity with a UI Rect under a canvas or another
-- element. `props`: name, anchor (a preset: "top_left", "top", "top_right", "left", "center",
-- "right", "bottom_left", "bottom", "bottom_right", "stretch", "stretch_top", "stretch_bottom",
-- "stretch_left", "stretch_right", "stretch_horizontal", "stretch_vertical"; a point; or
-- { min = , max = }), pivot, position, size, effects (UI Effects' fields), and the element's
-- component's fields (an image's color, alpha, texture…; a text's text, font_size…; a line's
-- points, width, space…).
declare UI: {
	-- The element with the focus (what Submit acts on), or nil.
	focused: Entity?,
	-- The element under the pointer, or nil.
	hovered: Entity?,
	-- The pointer is over the interface (the game shouldn't take its clicks).
	pointer_over_ui: boolean,
	-- Gives an element the focus (nil: none).
	focus: (entity: Entity?) -> (),
	-- Makes a canvas at the top of the scene (screen space, scaled with it from 1920 × 1080).
	canvas: (props: { [string]: any }?) -> Entity,
	-- Makes an element with nothing drawn: a group to place others in.
	element: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- Makes an image (it lets clicks through unless `raycast_target = true`).
	image: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- Makes a text (`text`, `font_size`, `align`…).
	text: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- Makes a UI Line (`points`, `width`, `space`…).
	line: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A button with `text` in it; `on_click` (a function) when it's clicked.
	button: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A checkbox with `text` beside it; `on_value_changed(is_on)`.
	toggle: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A slider (`min`, `max`, `value`); `on_value_changed(value)`.
	slider: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A choice from `options` (`value` from 1); `on_value_changed(index)`.
	dropdown: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- Gives points along an arc (degrees, 0 to the right, clockwise as y goes down; `radius`: a
	-- vector for an ellipse).
	arc: (center: vector, radius: number | vector, from: number, to: number, segments: number?) -> { vector },
	-- Gives points round a whole circle, for a closed line (`radius`: a vector for an ellipse).
	circle: (center: vector, radius: number | vector, segments: number?) -> { vector },
	-- Adds a point to a UI Line's, keeping at most `max` (the oldest go): a chart scrolling as
	-- values come.
	add_point: (line: Entity, point: vector, max: number?) -> (),
}

-- Values for every material's shader property of that name its material doesn't set itself
-- (a wind strength, a global tint, a time of day).
declare Shader: {
	-- Sets a number for every material's property of that name that it doesn't set itself.
	set_global_float: (name: string, value: number) -> (),
	-- Sets a colour (and opacity) for every material's property of that name that it doesn't set
	-- itself.
	set_global_color: (name: string, color: vector, alpha: number?) -> (),
	-- Sets a vector (and its fourth value, `w`) for every material's property of that name that it
	-- doesn't set itself.
	set_global_vector: (name: string, v: vector, w: number?) -> (),
	-- Sets a texture for every material's property of that name that it doesn't set itself.
	set_global_texture: (name: string, texture: (string | Asset)?) -> (),
	-- Reads a global: a number; a vector and its fourth value; a texture's GUID. nil when unset.
	get_global: (name: string) -> ...any,
	-- Takes a global away (all of them when `name` is nil). Globals outlive scene changes.
	clear_global: (name: string?) -> (),
}

-- Lines to see what scripts compute, drawn over the editor's Scene and Game views while
-- playing (not in built games): for the frame, or `duration` seconds. White if no colour.
declare Debug: {
	-- Draws a line between two points.
	draw_line: (from: vector, to: vector, color: vector?, duration: number?) -> (),
	-- Draws a line from `origin` to `origin + direction`.
	draw_ray: (origin: vector, direction: vector, color: vector?, duration: number?) -> (),
	-- Draws a sphere as three circles round its centre.
	draw_sphere: (center: vector, radius: number, color: vector?, duration: number?) -> (),
	-- Draws a box's edges: `size` its whole size, `rotation` degrees or a Quat.
	draw_box: (center: vector, size: vector, rotation: (vector | Quat)?, color: vector?, duration: number?) -> (),
	-- Draws a capsule: the centres of its two ends, and its radius.
	draw_capsule: (point1: vector, point2: vector, radius: number, color: vector?, duration: number?) -> (),
}

-- The application: where it runs, what it is, quitting, the frame rate.
declare App: {
	-- "windows", "linux", "macos" or "web".
	platform: string,
	-- Playing in the editor (not a built game).
	is_editor: boolean,
	-- The game's name, as Build Settings has it.
	name: string,
	-- The game's version, as Build Settings has it.
	version: string,
	-- The system's language ("es-ES", "en-US"…).
	language: string,
	-- Frames a second to aim for; 0, as many as it can (or as VSync allows). Can be set.
	target_fps: number,
	-- Whether the game's window has the focus.
	focused: boolean,
	-- Whether the game's window is minimised (out of sight).
	paused: boolean,
	-- Stops the game (in the editor, stops playing). Scripts' on_application_quit runs.
	quit: () -> (),
}

-- Through the main camera, or `camera` (an entity with one).
declare Camera: {
	-- Finds the main camera (the first enabled one), or nil.
	main: () -> Entity?,
	-- The ray under a point of the screen: where it starts and its direction.
	screen_to_ray: (x: number, y: number, camera: Entity?) -> (vector, vector),
	-- The point `depth` in front of the camera under a point of the screen.
	screen_to_world: (x: number, y: number, depth: number, camera: Entity?) -> vector,
	-- Where a point shows: x, y on the screen and z its depth; nil behind the camera.
	world_to_screen: (position: vector, camera: Entity?) -> vector?,
}

declare Layers: {
	-- Gives layer `index`'s name, or nil if it has none.
	name: (index: number) -> string?,
	-- Gives the number of the layer called `name`, or nil.
	index: (name: string) -> number?,
	-- Makes a mask with the named layers' bits set, for physics queries and culling masks. A name
	-- that's no layer is left out.
	mask: (...string) -> number,
}

-- Inside a coroutine: pauses it for `seconds` of game time (scaled by Time.time_scale).
declare function wait(seconds: number?): ()
-- Inside a coroutine: pauses it for `frames` frames (1 when nil).
declare function wait_frames(frames: number?): ()
-- Inside a coroutine: pauses it for `seconds` of real time, whatever Time.time_scale says.
declare function wait_realtime(seconds: number?): ()

-- Field declarations: each returns what an instance sees.

-- A script's class, typed so that in --!strict its methods know `self`: `local Player = GameScript()`.
declare function GameScript(): GameScript
-- Declares a field for an entity of the scene. With names (`Entity("Rigidbody")`,
-- `Entity("Car")`), the inspector offers only entities with those components or scripts.
declare function Entity(...: string): Entity?
-- Declares a field for a prefab asset, for Scene.instantiate.
declare function Prefab(): Asset?
-- Declares a field for a sound.
declare function AudioClip(): Asset?
-- Declares a field for an animation clip.
declare function AnimationClip(): Asset?
-- Declares a field for a data file (.json, .csv or .txt), for Data.
declare function DataFile(): Asset?
-- Declares a field for a material, to give a renderer.
declare function Material(): Asset?
-- A mesh made by a script: `renderer.mesh = mesh`. Its changes are done to it and give it
-- back, so they chain.
export type GeneratedMesh = {
	-- The mesh's id: what a renderer's `mesh` holds.
	guid: string,
	-- Its vertices and triangles again (the same table `Mesh.create` takes).
	set: (self: GeneratedMesh, data: MeshDataTable) -> (),
	-- Gives back its vertices and triangles (the table `set` takes); nil once destroyed.
	get: (self: GeneratedMesh) -> MeshDataTable?,
	-- Frees it.
	destroy: (self: GeneratedMesh) -> (),
	-- Moved, turned (a Quat or degrees) and scaled (a number or a vector), in that order
	-- backwards: scaled, turned, then moved.
	transform: (self: GeneratedMesh, position: vector?, rotation: (vector | Quat)?, scale: (vector | number)?) -> GeneratedMesh,
	-- Normals worked out again: smooth where faces meet at less than `angle` degrees (60),
	-- sharp elsewhere; 0: every face flat.
	recalculate_normals: (self: GeneratedMesh, angle: number?) -> GeneratedMesh,
	-- Facing the other way (its triangles turned round).
	flip: (self: GeneratedMesh) -> GeneratedMesh,
	-- Texture coordinates laid on by a projection (see the docs).
	project_uvs: (self: GeneratedMesh, options: UvProjection?) -> GeneratedMesh,
	-- Texture coordinates scaled, turned (degrees) and moved; `set` 2: the lightmap's.
	transform_uvs: (self: GeneratedMesh, options: { scale: (vector | number)?, rotation: number?, offset: vector?, set: number? }) -> GeneratedMesh,
	-- A second set of texture coordinates, for its lightmap: faces laid flat without overlap.
	unwrap_lightmap: (self: GeneratedMesh) -> GeneratedMesh,
	-- Every vertex this colour (and opacity): materials that use vertex colours show it.
	paint: (self: GeneratedMesh, color: vector, alpha: number?) -> GeneratedMesh,
	-- Makes another mesh, the same.
	copy: (self: GeneratedMesh) -> GeneratedMesh,
	-- Its corners' lowest and highest x, y and z, and how many vertices and triangles it has.
	bounds: (self: GeneratedMesh) -> (vector, vector, number, number),
	-- Saved into the project as a model of one part (see Model.save): its GUID.
	save: (self: GeneratedMesh, path: string, part: ModelPartOptions?) -> string,
}

-- How `project_uvs` lays texture coordinates: `mode` "box" (each face from the axis it
-- faces most), "planar" (along `axis` "x", "y" or "z"), "cylindrical" (round y) or
-- "spherical"; `scale` meters a tile (turns for the round ones); the projector placed at
-- `position` and `rotation`; `set` 2 for the lightmap's coordinates.
export type UvProjection = {
	-- "box" (the default: each face from the axis it faces most), "planar", "cylindrical" or
	-- "spherical".
	mode: string?,
	-- "planar"'s axis: "x", "y" (from above) or "z".
	axis: string?,
	-- The meters a tile takes (a number, or x and y); turns round for the round modes.
	scale: (vector | number)?,
	-- How far the texture coordinates are moved.
	offset: vector?,
	-- Where the projector is.
	position: vector?,
	-- How the projector is turned (degrees or a Quat).
	rotation: (vector | Quat)?,
	-- 2 writes the second set (the lightmap's) instead of the first.
	set: number?,
}

-- A mesh placed for `Mesh.merge`.
export type MeshPlacement = {
	-- The mesh placed.
	mesh: GeneratedMesh,
	-- Where it goes in the merged mesh.
	position: vector?,
	-- How it's turned (degrees or a Quat).
	rotation: (vector | Quat)?,
	-- How it's scaled (a number or a vector).
	scale: (vector | number)?,
}

-- A model's material as its file has it (a project material can replace it).
export type ModelMaterial = {
	-- The material's name: parts whose material has the same name share it.
	name: string?,
	-- Its colour (red, green and blue, 0 to 1).
	color: vector?,
	-- Its opacity, 0 to 1.
	alpha: number?,
	-- How metallic it is, 0 to 1.
	metallic: number?,
	-- How rough it is, 0 (smooth) to 1.
	roughness: number?,
	-- The colour it glows.
	emission: vector?,
}

-- What a part of a saved model is besides its mesh.
export type ModelPartOptions = {
	-- Its entity's name when placed.
	name: string?,
	-- Where it sits in the model.
	position: vector?,
	-- How it's turned in the model (degrees or a Quat).
	rotation: (vector | Quat)?,
	-- How it's scaled in the model (a number or a vector).
	scale: (vector | number)?,
	-- A material of the project (its path under Assets/) or one of the model's own.
	material: (string | ModelMaterial)?,
	-- The collider placing it adds: "mesh", "convex" or "box".
	collider: string?,
	-- The collider's physics material (its path under Assets/).
	physics_material: string?,
	-- Whether its collider is a trigger.
	trigger: boolean?,
	-- Not drawn: with a `collider`, that collider alone (an invisible wall); without one, placed
	-- switched off.
	hidden: boolean?,
}

export type ModelPart = ModelPartOptions & { mesh: GeneratedMesh }

-- How `Mesh.sweep` lays its profile along the path.
export type SweepOptions = {
	-- Each point's up (the profile's y): a loop's, towards its middle.
	ups: { vector }?,
	-- The first point's up when `ups` isn't given (then carried without twisting): +Y.
	up: vector?,
	-- Each point's bank, degrees clockwise looking along the path.
	rolls: { number }?,
	-- Each point's size for the profile.
	scales: { number }?,
	-- The profile goes round (a pipe) rather than being a strip (a road).
	closed: boolean?,
	-- The path goes round.
	loop: boolean?,
	-- Whether a closed profile's two ends are closed with flat faces.
	caps: boolean?,
	-- Whether it faces the other way.
	flip: boolean?,
	-- Smooth where faces meet at less than this many degrees (60).
	smooth: number?,
}

export type MeshDataTable = {
	-- The corners, as vectors, in the entity's space.
	vertices: { vector },
	-- Three corners (1-based vertex numbers) per triangle, counter-clockwise seen from its
	-- front.
	triangles: { number },
	-- Missing: worked out (smooth).
	normals: { vector }?,
	-- Each vertex's texture coordinates, in x and y.
	uvs: { vector }?,
	-- A second set, for a lightmap.
	uvs2: { vector }?,
	-- Each vertex's colour (and opacity).
	colors: { vector }?,
	-- Each vertex's opacity, 0 to 1.
	alphas: { number }?,
}

-- A texture made by a script: drawn into pixel by pixel, shown once applied
-- (`renderer:set_texture("base_map", texture)`).
export type GeneratedTexture = {
	-- The texture's id: what a material's texture property holds.
	guid: string,
	-- Its width in pixels.
	width: number,
	-- Its height in pixels.
	height: number,
	-- "point" (blocky) or nil (smooth), set before apply.
	filter: string?,
	-- "clamp" or nil (repeat).
	wrap: string?,
	-- x and y from 0, from the top left.
	set_pixel: (self: GeneratedTexture, x: number, y: number, color: vector, alpha: number?) -> (),
	-- Reads a pixel's colour and opacity (x and y from 0, from the top left); nil outside it.
	get_pixel: (self: GeneratedTexture, x: number, y: number) -> (vector?, number?),
	-- Paints every pixel one colour (and opacity).
	fill: (self: GeneratedTexture, color: vector, alpha: number?) -> (),
	-- Row by row from the top left.
	set_pixels: (self: GeneratedTexture, colors: { vector }, alphas: { number }?) -> (),
	-- Shows what was drawn, from the next frame (it sends the whole texture: draw, then apply once).
	apply: (self: GeneratedTexture) -> (),
	-- Frees it.
	destroy: (self: GeneratedTexture) -> (),
	-- Saved into the project as a PNG (`kind`: "color", "normal" or "data"): its GUID.
	save: (self: GeneratedTexture, path: string, options: { kind: string? }?) -> string,
}

-- `Mesh()`: a field for a model's mesh or a built-in one. `Mesh.create { … }`: one made here.
declare Mesh: typeof(setmetatable(
	{} :: {
		-- Makes a mesh from its vertices and triangles (see MeshDataTable).
		create: (data: MeshDataTable) -> GeneratedMesh,
		-- Centred; `bevel` rounds its edges in `segments` steps.
		box: (options: { size: (vector | number)?, bevel: number?, segments: number? }?) -> GeneratedMesh,
		-- On y = 0 facing up: `size` across x and z, in `cells` squares each way.
		plane: (options: { size: (vector | number)?, cells: number? }?) -> GeneratedMesh,
		-- Makes a sphere, centred (`radius` 0.5, 24 `segments`, 12 `rings` by default).
		sphere: (options: { radius: number?, segments: number?, rings: number? }?) -> GeneratedMesh,
		-- Standing on y = 0; `top_radius` 0 makes a cone.
		cylinder: (options: { radius: number?, top_radius: number?, height: number?, segments: number?, caps: boolean? }?) -> GeneratedMesh,
		-- Makes a ring round y (`radius` 1 to the tube's middle, `tube` 0.25 by default).
		torus: (options: { radius: number?, tube: number?, segments: number?, sides: number? }?) -> GeneratedMesh,
		-- A shape (x, y) pushed back along -z by `depth`.
		extrude: (shape: { vector }, options: { depth: number?, bevel: number?, segments: number?, caps: boolean? }?) -> GeneratedMesh,
		-- A profile (x out, y up) turned round y.
		lathe: (profile: { vector }, options: { segments: number?, angle: number?, smooth: number? }?) -> GeneratedMesh,
		-- A surface through rings of points (each as many).
		loft: (rings: { { vector } }, options: { closed: boolean?, loop: boolean?, caps: boolean?, flip: boolean?, smooth: number? }?) -> GeneratedMesh,
		-- A profile (x right, y up) carried along a path.
		sweep: (profile: { vector }, path: { vector }, options: SweepOptions?) -> GeneratedMesh,
		-- One mesh of several, each placed.
		merge: (parts: { GeneratedMesh | MeshPlacement }) -> GeneratedMesh,
	},
	{} :: { __call: (any) -> Asset? }
))
-- Models saved into the project (in the editor and from the command line), from meshes
-- made by scripts: a part each, with its material and collider. Gives the model's GUID.
declare Model: {
	-- Saves the parts as a binary glTF (`.glb`) under Assets/ and gives its GUID.
	save: (path: string, parts: { ModelPart }) -> string,
}
-- Outlines and paths for the shapes meshes are made from.
declare Shape: {
	-- Makes a circle's outline (24 points when nil), counter-clockwise from +x.
	circle: (radius: number, segments: number?) -> { vector },
	-- Makes a rectangle's outline, centred, counter-clockwise from the bottom left.
	rect: (width: number, height: number) -> { vector },
	-- Makes a rectangle's outline with rounded corners (`segments` steps each, 4 by default),
	-- centred.
	rounded_rect: (width: number, height: number, radius: number, segments: number?) -> { vector },
	-- Makes an arc's points: degrees anticlockwise from +x, both ends included.
	arc: (radius: number, from: number, to: number, segments: number?, centre: vector?) -> { vector },
	-- A smooth curve through the points, `steps` between each two.
	smooth: (points: { vector }, steps: number?, loop: boolean?) -> { vector },
}
-- `Texture()`: a field for an image. `Texture.create(width, height)`: one drawn here.
declare Texture: typeof(setmetatable(
	{} :: { create: (width: number, height: number, options: { filter: string?, wrap: string? }?) -> GeneratedTexture },
	{} :: { __call: (any) -> Asset? }
))
-- Declares a field for a font, for a UI text.
declare function Font(): Asset?
-- Declares a field for an animator controller, for an Animator.
declare function AnimatorController(): Asset?
-- A number along a span, set in the inspector: keys { {time, value}, … }.
declare function Curve(keys: { { number } }?, smooth: boolean?): Curve
-- A colour and opacity along a span: keys { {time, color, opacity?}, … }.
declare Gradient: ((keys: { { any } }) -> Gradient) & (() -> Gradient)
-- A graph the Inspector draws from the entity's fields: `draw(self)` returns its lines,
-- { { name, unit, color, points = { {x, y}, … } }, …, x_unit, caption }. Not a value: an
-- instance reads nil.
declare function Graph(draw: (self: any) -> { [any]: any }, height: number?): any
-- Layers, as a mask (Layers.mask): all of them unless `default` says.
declare function LayerMask(default: number?): number
-- Declares a colour field with a picker: red, green and blue 0 to 1 (white when nil).
declare function Color(r: number?, g: number?, b: number?): vector
-- Declares a number field with a slider from `min` to `max`.
declare function Range(default: number, min: number, max: number): number
-- Declares a field for a choice among `options` (strings).
declare function Enum(default: string, options: { string }): string
-- Declares a list field of the item's kind: `List(Entity())`, `List(0)`.
declare function List<T>(item: T): { T }
-- Declares a field with options: header, tooltip, bounds, whole numbers only (`integer`),
-- hidden; and its layout (group, space, separator, image, note).
declare function Field<T>(value: T, options: { header: string?, tooltip: string?, min: number?, max: number?, integer: boolean?, hide: boolean?, group: string?, space: number?, separator: boolean?, image: string?, image_height: number?, note: string? }?): T
