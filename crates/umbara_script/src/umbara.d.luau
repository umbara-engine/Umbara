-- Umbara's script API, for luau-lsp: autocompletion and type checks in an external editor.
-- Written by the editor into Library/Types/ (Assets > Open Script Project); don't edit it.

-- A rotation: `q * r` turns by r, then q; `q * v` turns a vector. Angles in degrees.
declare extern type Quat with
	x: number
	y: number
	z: number
	w: number
	function inverse(self): Quat
	function normalized(self): Quat
	-- Euler angles, as transform.rotation holds them.
	function to_euler(self): vector
	function to_angle_axis(self): (number, vector)
	function dot(self, other: Quat): number
	function angle_to(self, other: Quat): number
	function __mul(self, other: Quat): Quat
	function __mul(self, other: vector): vector
end

declare Quat: {
	identity: Quat,
	new: (x: number, y: number, z: number, w: number) -> Quat,
	from_euler: (degrees: vector) -> Quat,
	angle_axis: (degrees: number, axis: vector) -> Quat,
	-- Facing `forward` (an entity faces its -Z), its top towards `up` (+Y if not given).
	look_rotation: (forward: vector, up: vector?) -> Quat,
	from_to: (from: vector, to: vector) -> Quat,
	slerp: (a: Quat, b: Quat, t: number) -> Quat,
	rotate_towards: (from: Quat, to: Quat, max_degrees: number) -> Quat,
	angle: (a: Quat, b: Quat) -> number,
}

-- Maths scripts keep needing. Angles in degrees; numbers or vectors where both make sense.
declare Maths: {
	move_towards: (<T>(current: T, target: T, max_delta: number) -> T),
	move_towards_angle: (current: number, target: number, max_delta: number) -> number,
	lerp_angle: (a: number, b: number, t: number) -> number,
	-- The shortest turn from `a` to `b` (-180 to 180).
	delta_angle: (a: number, b: number) -> number,
	inverse_lerp: (a: number, b: number, value: number) -> number,
	ping_pong: (t: number, length: number) -> number,
	-- `t` wrapped into 0 to `length`.
	wrap: (t: number, length: number) -> number,
	smooth_step: (a: number, b: number, t: number) -> number,
	approximately: (a: number, b: number, epsilon: number?) -> boolean,
	-- Eases towards `target` (in about `smooth_time` seconds) like a damped spring: the new
	-- value and velocity, to pass back next time. `dt` is the frame's unless given.
	smooth_damp: (<T>(current: T, target: T, velocity: T, smooth_time: number, max_speed: number?, dt: number?) -> (T, T)),
	smooth_damp_angle: (current: number, target: number, velocity: number, smooth_time: number, max_speed: number?, dt: number?) -> (number, number),
	project: (v: vector, on: vector) -> vector,
	project_on_plane: (v: vector, normal: vector) -> vector,
	reflect: (v: vector, normal: vector) -> vector,
	angle: (a: vector, b: vector) -> number,
	-- Positive turning anticlockwise about `axis` (seen from its tip).
	signed_angle: (a: vector, b: vector, axis: vector) -> number,
	clamp_magnitude: (v: vector, max_length: number) -> vector,
	distance: (a: vector, b: vector) -> number,
	slerp: (a: vector, b: vector, t: number) -> vector,
	-- Colours: hue, saturation and value 0 to 1; "#rrggbb".
	hsv: (h: number, s: number, v: number) -> vector,
	to_hsv: (color: vector) -> (number, number, number),
	hex: (text: string) -> vector,
	to_hex: (color: vector) -> string,
	-- A curve or a gradient made by a script: keys as Curve() and Gradient() take them.
	curve: (keys: { { number } }?, smooth: boolean?) -> Curve,
	-- Two forms, not an optional argument: strict mode then types a key's mixed values
	-- ({ 0, vector, 1 }) by what's expected, not by its first.
	gradient: ((keys: { { any } }) -> Gradient) & (() -> Gradient),
}

-- Random numbers, called with a dot: `Random.range(1, 2)`.
export type RandomGenerator = {
	-- 0 to 1 (1 never).
	value: () -> number,
	range: (min: number, max: number) -> number,
	-- A whole number from `min` to `max`, both included.
	integer: (min: number, max: number) -> number,
	-- True `probability` (0 to 1) of the time.
	chance: (probability: number) -> boolean,
	on_unit_sphere: () -> vector,
	inside_unit_sphere: () -> vector,
	-- x and y inside the unit circle, z 0.
	inside_unit_circle: () -> vector,
	rotation: () -> Quat,
	color: () -> vector,
	seed: (seed: number) -> (),
	pick: <T>(list: { T }) -> T?,
	shuffle: <T>(list: { T }) -> { T },
}

-- The game's generator; `Random.new(seed)` makes others (the same numbers from the same seed).
declare Random: RandomGenerator & { new: (seed: number?) -> RandomGenerator }

declare extern type Plane with
	normal: vector
	distance: number
	-- Positive on the side its normal points to.
	function distance_to(self, point: vector): number
	function closest_point(self, point: vector): vector
	function side(self, point: vector): boolean
	-- How far along the ray it is met, or nil.
	function raycast(self, origin: vector, direction: vector): number?
	function flipped(self): Plane
end

declare Plane: {
	new: (normal: vector, point: vector?) -> Plane,
	from_points: (a: vector, b: vector, c: vector) -> Plane,
}

-- A box lined up with the world's axes.
declare extern type Bounds with
	min: vector
	max: vector
	center: vector
	size: vector
	extents: vector
	function contains(self, point: vector): boolean
	function intersects(self, other: Bounds): boolean
	function encapsulate(self, what: vector | Bounds): Bounds
	function expand(self, by: number | vector): Bounds
	function closest_point(self, point: vector): vector
	function distance(self, point: vector): number
	-- Where the ray enters it (0 from inside), or nil.
	function raycast(self, origin: vector, direction: vector): number?
end

declare Bounds: {
	new: (center: vector, size: vector?) -> Bounds,
	from_min_max: (min: vector, max: vector) -> Bounds,
	around: (points: { vector }) -> Bounds?,
}

-- A number along a span (Curve() fields, Maths.curve).
declare extern type Curve with
	smooth: boolean
	-- { {time, value}, … } by time.
	keys: { { number } }
	function evaluate(self, t: number): number
end

-- A colour and an opacity along a span (Gradient() fields, Maths.gradient).
declare extern type Gradient with
	keys: { { any } }
	function evaluate(self, t: number): (vector, number)
end

declare extern type Transform with
	position: vector
	-- Euler angles in degrees (Y, then X, then Z), relative to the parent.
	rotation: vector
	scale: vector
	world_position: vector
	world_rotation: vector
	quaternion: Quat
	world_quaternion: Quat
	forward: vector
	right: vector
	up: vector
	function translate(self, offset: vector): ()
	function rotate(self, degrees: vector): ()
	function look_at(self, point: vector): ()
	-- Between the entity's space and the world's: points (moved, turned and scaled),
	-- directions (turned only) and vectors (turned and scaled).
	function transform_point(self, point: vector): vector
	function inverse_transform_point(self, point: vector): vector
	function transform_direction(self, direction: vector): vector
	function inverse_transform_direction(self, direction: vector): vector
	function transform_vector(self, v: vector): vector
	function inverse_transform_vector(self, v: vector): vector
end

-- How a force is applied: "force" (newtons, over the next physics step), "impulse" (at once),
-- "acceleration" or "velocity_change" (the same two, whatever the mass).
export type ForceMode = "force" | "impulse" | "acceleration" | "velocity_change"

declare extern type RigidBody with
	velocity: vector
	angular_velocity: vector
	mass: number
	-- Where it balances, in its own space; setting it (or inertia) gives the Rigid Body its own.
	center_of_mass: vector
	world_center_of_mass: vector
	-- Its rotational inertia about its own axes (kg·m²).
	inertia: vector
	is_sleeping: boolean
	exists: boolean
	-- Its Rigid Body's fields.
	enabled: boolean
	body_type: "Dynamic" | "Kinematic" | "Static"
	auto_center_of_mass: boolean
	auto_inertia: boolean
	linear_damping: number
	angular_damping: number
	gravity_scale: number
	interpolate: boolean
	continuous: boolean
	freeze_position_x: boolean
	freeze_position_y: boolean
	freeze_position_z: boolean
	freeze_rotation_x: boolean
	freeze_rotation_y: boolean
	freeze_rotation_z: boolean
	function add_force(self, force: vector, mode: ForceMode?): ()
	function add_force_at(self, force: vector, point: vector, mode: ForceMode?): ()
	function add_torque(self, torque: vector, mode: ForceMode?): ()
	function move_position(self, position: vector): ()
	function move_rotation(self, degrees: vector): ()
	function sleep(self): ()
	function wake_up(self): ()
end

-- What a character ran into while moving (on_controller_hit gets it too).
export type ControllerHit = {
	entity: Entity,
	point: vector,
	-- The surface's, pointing out of it.
	normal: vector,
	move_direction: vector,
	move_length: number,
}

-- What a move did: where it went, and what it touched below (the ground), above and at its
-- sides.
export type CharacterMove = {
	grounded: boolean,
	moved: vector,
	below: boolean,
	above: boolean,
	sides: boolean,
	hits: { ControllerHit },
}

declare extern type CharacterController with
	is_grounded: boolean
	velocity: vector
	-- What its last move touched.
	collision_flags: { below: boolean, above: boolean, sides: boolean }
	-- Its Character Controller's fields.
	enabled: boolean
	height: number
	radius: number
	center: vector
	step_offset: number
	slope_limit: number
	skin_width: number
	snap_to_ground: number
	function move(self, motion: vector): CharacterMove
end

declare extern type Asset with
	guid: string
end

-- An entity's Audio Source: the component's fields, and playing it.
declare extern type AudioSource with
	clip: string | Asset
	volume: number
	pitch: number
	looping: boolean
	play_on_start: boolean
	mute: boolean
	streaming: boolean
	spatial: boolean
	min_distance: number
	max_distance: number
	enabled: boolean
	is_playing: boolean
	-- Where it is in its clip, in seconds; setting it jumps there.
	time: number
	-- How long its clip is, in seconds (0 until it plays).
	length: number
	function play(self): ()
	function stop(self): ()
	function pause(self): ()
	function resume(self): ()
	-- `params`: a synth's parameters to start with ({ pitch = 2 }).
	function play_one_shot(self, clip: string | Asset, volume: number?, pitch: number?, params: { [string]: number }?): ()
	-- A synth's parameter, gliding to `value` (kept for when it plays again).
	function set(self, name: string, value: number): ()
	-- Fires a synth's event (a backfire, a hit).
	function trigger(self, name: string): ()
	-- Plays from the start, rising from silence over `duration` seconds (1 by default).
	function fade_in(self, duration: number?): ()
	-- Goes silent over `duration` seconds (1 by default), then stops.
	function fade_out(self, duration: number?): ()
	-- Goes to `share` (0 to 1) of its volume over `duration` seconds (1 by default).
	function fade_to(self, share: number, duration: number?): ()
	-- Its component's other fields.
	bus: "Effects" | "Music" | "Voice" | "Interface"
end

-- An entity's Animation component: playing its clip, its time; the component's fields.
export type ParticleEmit = {
	position: vector?,
	velocity: vector?,
	color: vector?,
	alpha: number?,
	size: number?,
	lifetime: number?,
}

-- An entity's Particle System (self.particles): its fields by name, and what it does.
declare extern type ParticleEmitter with
	enabled: boolean
	rate: number
	duration: number
	looping: boolean
	max_particles: number
	lifetime_min: number
	lifetime_max: number
	speed_min: number
	speed_max: number
	size_min: number
	size_max: number
	end_size: number
	color: vector
	end_color: vector
	opacity: number
	end_opacity: number
	intensity: number
	gravity: number
	drag: number
	radius: number
	angle: number
	world_space: boolean
	-- How many are alive, and whether it's emitting (read only).
	count: number
	is_playing: boolean
	is_paused: boolean
	-- Emitting, or with particles alive.
	is_alive: boolean
	-- Starts emitting from the beginning of its cycle.
	function play(self): ()
	-- Stops emitting; those alive live out their lives.
	function stop(self): ()
	-- `count` (1 if not given) particles now, playing or not: a puff, a burst of sparks.
	-- `with` sets what they start with: position and velocity (the world's), color (and
	-- alpha) multiplying the system's, size, lifetime.
	function emit(self, count: number?, with: ParticleEmit?): ()
	-- Time stands still for it and its particles; and goes on again.
	function pause(self): ()
	function resume(self): ()
	-- Every particle gone at once.
	function clear(self): ()
	-- Its component's other fields.
	play_on_start: boolean
	bursts: { { time: number, count: number } }
	shape: "Point" | "Sphere" | "Hemisphere" | "Cone" | "Box"
	box_size: vector
	size_over_life: { { time: number, value: number } }
	color_over_life: { { time: number, color: vector, opacity: number } }
	spin_min: number
	spin_max: number
	noise: { enabled: boolean, strength: number, frequency: number, scroll_speed: number }
	collision: { enabled: boolean, bounce: number, dampen: number, lifetime_loss: number, kill: boolean }
	trails: { enabled: boolean, length: number, width: number, points: number }
	sub_emitter: { enabled: boolean, on: "Death" | "Collision", count: number }
	blend: "Alpha" | "Additive"
	render: "Billboard" | "Stretched" | "Mesh"
	stretch: number
	mesh: string
	texture: string
	texture_sheet: { enabled: boolean, columns: number, rows: number, mode: "OverLifetime" | "Fps", fps: number, random_start: boolean }
end

-- An entity's Mesh Renderer: its fields, and its material's properties for it alone (its
-- material asset is untouched; other renderers using it don't change). Properties by the
-- names the shader declares ("base_color", "emission", "smoothness"…).
declare extern type MeshRenderer with
	enabled: boolean
	material: string | Asset
	mesh: string | GeneratedMesh
	color: vector
	cast_shadows: boolean
	receive_shadows: boolean
	exists: boolean
	function set_float(self, name: string, value: number): ()
	function set_int(self, name: string, value: number): ()
	function set_bool(self, name: string, value: boolean): ()
	-- sRGB, `alpha` 1 if not given.
	function set_color(self, name: string, color: vector, alpha: number?): ()
	function set_vector(self, name: string, v: vector, w: number?): ()
	function set_texture(self, name: string, texture: (string | Asset)?): ()
	-- What a script set (numbers; vectors and their 4th value; textures' GUIDs), or nil.
	function get_property(self, name: string): ...any
	-- Back to the material's value (all of them if no name).
	function clear_property(self, name: string?): ()
	-- Its component's other fields.
	texture: string
	receive_decals: boolean
	-- The light layers it's on, a bit each (with Light Layers on in the graphics settings).
	light_layers: number
	-- The entity its light and reflection probes are read at (its id when read); set an
	-- entity, or nil for its own place.
	probe_anchor: (number | Entity)?
end

-- An entity's Wheel Collider: a wheel of the Rigid Body above it.
-- A place along a spline, in the world: where, which way it goes, how wide.
export type SplinePlace = {
	position: vector,
	forward: vector,
	right: vector,
	up: vector,
	width: number,
	-- How far along, in meters (wrapped round a closed spline).
	distance: number,
}

-- An entity's Spline: how long it is, places along it, the nearest to a point.
declare extern type Spline with
	-- Meters, in the entity's space.
	length: number
	closed: boolean
	exists: boolean
	function at(self, distance: number): SplinePlace
	-- How far along the place nearest `point` is, and that place.
	function nearest(self, point: vector): (number, vector)
	-- Its component's other fields.
	points: { { position: vector, tilt: number, width: number } }
	mode: "Smooth" | "Linear"
end

declare extern type PostVolume with
	enabled: boolean
	mode: "Global" | "Local"
	-- The profile (a `.upost`'s GUID; empty: the graphics settings' default one).
	profile: string
	-- How much it counts (0 to 1); higher priorities blend over lower ones.
	weight: number
	priority: number
	-- A local volume's shape, its size (box) or radius (sphere), and how far outside it it
	-- fades in.
	shape: "Box" | "Sphere"
	size: vector
	radius: number
	blend_distance: number
	exists: boolean
	-- Its effects back to its profile's: every one, an effect's settings, or one setting.
	function reset(self, effect: string?, setting: string?): ()
	-- Its profile's effects as this volume has them: what scripts set on it, or its profile's.
	-- Set for it alone (the profile asset and other volumes using it stay as they are).
	tonemapping: {
		enabled: boolean,
		mode: "None" | "Neutral" | "Agx" | "Aces" | "Lookup",
		contribution: number,
	}
	exposure: {
		enabled: boolean,
		mode: "Fixed" | "Automatic",
		compensation: number,
		min_ev: number,
		max_ev: number,
		adaptation_speed: number,
	}
	local_exposure: {
		enabled: boolean,
		strength: number,
		limit: number,
	}
	bloom: {
		enabled: boolean,
		intensity: number,
		threshold: number,
		scatter: number,
		tint: vector,
	}
	color_adjustments: {
		enabled: boolean,
		temperature: number,
		tint: number,
		contrast: number,
		saturation: number,
		shadows_tint: vector,
		highlights_tint: vector,
	}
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
	vignette: {
		enabled: boolean,
		intensity: number,
		smoothness: number,
		color: vector,
		rounded: boolean,
	}
	chromatic_aberration: {
		enabled: boolean,
		intensity: number,
	}
	ambient_occlusion: {
		enabled: boolean,
		mode: "Off" | "Gtao" | "Cortao",
		quality: "Low" | "Medium" | "High",
		intensity: number,
		radius: number,
		denoise: boolean,
		resolution: "Full" | "Half",
	}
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
	motion_blur: {
		enabled: boolean,
		intensity: number,
	}
	sharpening: {
		enabled: boolean,
		sharpness: number,
	}
	volumetric_fog: {
		enabled: boolean,
		density: number,
		base_height: number,
		height_falloff: number,
		anisotropy: number,
		tint: vector,
		sky_light: number,
		max_distance: number,
		quality: "Low" | "Medium" | "High",
	}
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
	-- How it's moving, and how it wants to (before steering round others).
	velocity: vector
	desired_velocity: vector
	-- How far it still has to go, and the corners of the way there (from where it is).
	remaining_distance: number
	path: { vector }
	-- It's on the navmesh (not lost off it).
	on_navmesh: boolean
	-- Crossing a Nav Link, and how far across (0 to 1).
	on_link: boolean
	link_progress: number
	-- Stops where it is (its destination nil).
	function stop(self): ()
	-- Puts it somewhere else at once (its way there worked out again from there).
	function warp(self, position: vector): ()
	-- Its component's fields.
	enabled: boolean
	speed: number
	acceleration: number
	angular_speed: number
	stopping_distance: number
	radius: number
	height: number
	avoidance: boolean
	update_rotation: boolean
	base_offset: number
	exists: boolean
end

declare extern type WheelCollider with
	enabled: boolean
	radius: number
	-- The tyre's width (swept as a cylinder; 0: a ray), and its mass (kilograms).
	width: number
	mass: number
	-- How far it hangs below where it is; its spring (N/m) and damper (N·s/m).
	suspension_distance: number
	spring: number
	damper: number
	-- Its grip at the peak slips (times the load), where they are (a share of the
	-- ground's speed; degrees sideways), and what's left sliding (a share of the peak's).
	forward_grip: number
	side_grip: number
	forward_slip_peak: number
	side_slip_peak: number
	slide_grip: number
	-- What rolling costs (a share of the load).
	rolling_resistance: number
	-- Newton meters (positive forward), and degrees (positive right).
	motor_torque: number
	brake_torque: number
	steer_angle: number
	-- What it's doing (read only).
	is_grounded: boolean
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
	exists: boolean
	-- Its centre and rotation (the body's, steered, spun): for its mesh.
	function get_world_pose(self): (vector, Quat)
	-- Its component's other fields.
	tyre_model: "Simple" | "MagicFormula"
	longitudinal: { stiffness: number, shape: number, peak: number, curvature: number }
	lateral: { stiffness: number, shape: number, peak: number, curvature: number }
	load_sensitivity: number
	nominal_load: number
	relaxation_length: number
end

-- An entity's Line Renderer: a ribbon through its points.
declare extern type LineRenderer with
	enabled: boolean
	points: { vector }
	point_count: number
	world_space: boolean
	closed: boolean
	width: number
	width_curve: Curve
	color: Gradient
	-- Its colour's brightness: above 1 it glows (with bloom).
	intensity: number
	material: string | Asset
	exists: boolean
	-- One point (from 1), set or read.
	function set_point(self, index: number, point: vector): ()
	function get_point(self, index: number): vector?
	-- Its component's other fields.
	alignment: "View" | "TransformZ"
	texture_mode: "Stretch" | "Tile"
	cast_shadows: boolean
end

-- An entity's Trail Renderer: a ribbon left behind it as it moves.
declare extern type TrailRenderer with
	enabled: boolean
	emitting: boolean
	time: number
	min_vertex_distance: number
	width: number
	width_curve: Curve
	color: Gradient
	-- Its colour's brightness: above 1 it glows (with bloom).
	intensity: number
	material: string | Asset
	exists: boolean
	-- Every point gone at once (a teleport).
	function clear(self): ()
	-- Its component's other fields.
	texture_mode: "Stretch" | "Tile"
	cast_shadows: boolean
	alignment: "View" | "TransformZ"
end

declare extern type AnimationPlayer with
	clip: string | Asset
	play_on_start: boolean
	looping: boolean
	speed: number
	enabled: boolean
	time: number
	is_playing: boolean
	length: number
	function play(self, clip: (string | Asset)?): ()
	-- Fades into `clip` over `duration` seconds (0.25 if not given) from what plays now.
	function crossfade(self, clip: string | Asset, duration: number?): ()
	function stop(self): ()
	function pause(self): ()
	function resume(self): ()
	-- Its component's other fields.
	apply_root_motion: boolean
	root_bone: string
	retarget: boolean
	unscaled_time: boolean
end

-- Where an Animator's layer is in its state. `normalized_time`: how many times through
-- (0.5 halfway the first time; looping states go past 1, others stop there).
export type AnimatorStateInfo = {
	name: string,
	time: number,
	length: number,
	normalized_time: number,
	looping: boolean,
	speed: number,
	in_transition: boolean,
	transition_progress: number,
	previous: string?,
}

-- An entity's Animator: its controller's parameters and state.
declare extern type AnimatorPlayer with
	controller: string
	speed: number
	enabled: boolean
	-- The current state's name.
	state: string?
	function set_float(self, name: string, value: number): ()
	function set_integer(self, name: string, value: number): ()
	function set_bool(self, name: string, value: boolean): ()
	function set_trigger(self, name: string): ()
	function reset_trigger(self, name: string): ()
	function get_float(self, name: string): number
	function get_integer(self, name: string): number
	function get_bool(self, name: string): boolean
	-- Layers by name or number: 0 (or nil) is the base one.
	function play(self, state: string, layer: (string | number)?): boolean
	-- Fades into `state` over `duration` seconds (0.25 if not given), from wherever it is.
	function crossfade(self, state: string, duration: number?, layer: (string | number)?): boolean
	function current_state(self, layer: (string | number)?): string?
	function set_layer_weight(self, layer: string | number, weight: number): ()
	function get_layer_weight(self, layer: string | number): number?
	function state_info(self, layer: (string | number)?): AnimatorStateInfo?
	function is_in_state(self, name: string, layer: (string | number)?): boolean
	function is_in_transition(self, layer: (string | number)?): boolean
	-- Its component's other fields.
	apply_root_motion: boolean
	root_bone: string
	retarget: boolean
	unscaled_time: boolean
end

declare extern type Entity with
	id: number
	name: string
	transform: Transform
	rigidbody: RigidBody
	renderer: MeshRenderer
	line: LineRenderer
	trail: TrailRenderer
	wheel: WheelCollider
	agent: NavAgent
	-- Its post-processing Volume (not a sound's volume: that's audio.volume).
	post_volume: PostVolume
	spline: Spline
	character: CharacterController
	audio: AudioSource
	animation: AnimationPlayer
	animator: AnimatorPlayer
	particles: ParticleEmitter
	exists: boolean
	active: boolean
	active_in_hierarchy: boolean
	tag: string
	layer: number
	parent: Entity?
	children: { Entity }
	function destroy(self, delay: number?): ()
	function get_component(self, name: string): any
	function add_component(self, name: string): any
	function remove_component(self, name: string): ()
	function compare_tag(self, tag: string): boolean
	-- A child by name, or further down by a path of names ("Model/Armature/Hips").
	function find(self, path: string): Entity?
	-- The first entity with that name anywhere under it.
	function find_descendant(self, name: string): Entity?
	-- A component or script on it or below it (in hierarchy order); all of them; on it or
	-- above it.
	function get_component_in_children(self, name: string): any
	function get_components_in_children(self, name: string): { any }
	function get_component_in_parent(self, name: string): any
	-- A copy of it and what's under it (Scene.clone).
	function clone(self, position: vector?, rotation: vector?, parent: Entity?): Entity?
end

declare extern type Coroutine with
end

-- What `self` has in a script's functions besides the script's own fields.
-- `impulse`: how hard they hit (newton seconds); `relative_velocity`: how fast the other came
-- at this entity there, just before.
export type Collision = {
	entity: Entity,
	point: vector,
	normal: vector,
	impulse: number,
	relative_velocity: vector,
}

export type GameScript = {
	entity: Entity,
	transform: Transform,
	rigidbody: RigidBody,
	renderer: MeshRenderer,
	line: LineRenderer,
	trail: TrailRenderer,
	wheel: WheelCollider,
	agent: NavAgent,
	post_volume: PostVolume,
	spline: Spline,
	character: CharacterController,
	audio: AudioSource,
	animation: AnimationPlayer,
	animator: AnimatorPlayer,
	particles: ParticleEmitter,
	enabled: boolean,
	start_coroutine: (self: any, fn: (...any) -> (), ...any) -> Coroutine,
	stop_coroutine: (self: any, coroutine: Coroutine) -> (),
	stop_all_coroutines: (self: any) -> (),
	invoke: (self: any, what: string | (self: any) -> (), delay: number?, every: number?) -> Coroutine,
	get_component: (self: any, name: string) -> any,
	on_input: (self: any, action: string, fn: (self: any, value: any, context: InputContext) -> (), phase: string?) -> InputListener,
	on_page: (self: any, name: string, fn: (self: any, data: any) -> ()) -> PageListener,
	-- The lifecycle, typed so that `function Player:update(dt)` knows what `self` is.
	init: (self: GameScript) -> (),
	on_enable: (self: GameScript) -> (),
	start: (self: GameScript) -> (),
	physics_update: (self: GameScript, dt: number) -> (),
	update: (self: GameScript, dt: number) -> (),
	post_update: (self: GameScript, dt: number) -> (),
	on_disable: (self: GameScript) -> (),
	on_destroy: (self: GameScript) -> (),
	on_collision_enter: (self: GameScript, collision: Collision) -> (),
	on_collision_stay: (self: GameScript, collision: Collision) -> (),
	on_collision_exit: (self: GameScript, collision: Collision) -> (),
	on_trigger_enter: (self: GameScript, other: Entity) -> (),
	on_trigger_stay: (self: GameScript, other: Entity) -> (),
	on_trigger_exit: (self: GameScript, other: Entity) -> (),
	-- The game's window got or lost focus; was minimized (paused) or came back; the game
	-- is stopping.
	on_application_focus: (self: GameScript, focused: boolean) -> (),
	on_application_pause: (self: GameScript, paused: boolean) -> (),
	on_application_quit: (self: GameScript) -> (),
	-- The entity's Character Controller ran into something while moving.
	on_controller_hit: (self: GameScript, hit: ControllerHit) -> (),
	-- The entity's Nav Agent began or ended crossing a Nav Link (the link's entity).
	on_nav_link_start: (self: GameScript, link: Entity) -> (),
	on_nav_link_end: (self: GameScript, link: Entity) -> (),
	-- The entity's Joint broke: it held harder than its Break Force (newtons) or Break Torque
	-- (newton-meters), and is switched off.
	on_joint_break: (self: GameScript, force: number, torque: number) -> (),
	-- A clip of the entity's Animation or Animator played past one of its events.
	on_animation_event: (self: GameScript, name: string, value: string) -> (),
	-- The entity's Animator started or left a state (`layer` 0 is the base one).
	on_state_enter: (self: GameScript, state: string, layer: number) -> (),
	on_state_exit: (self: GameScript, state: string, layer: number) -> (),
	-- Its Particle System stopped (ran its course, or was stopped) and its last particle died.
	on_particle_system_stopped: (self: GameScript) -> (),
	-- A UI Button on the entity was clicked.
	on_click: (self: GameScript) -> (),
	-- A UI Toggle (boolean), Slider (number) or Input Field (string) on it changed.
	on_value_changed: (self: GameScript, value: any) -> (),
	-- Enter in a UI Input Field on it.
	on_submit: (self: GameScript, text: string) -> (),
	-- The pointer over its UI element (or one under it whose scripts don't hear it).
	on_pointer_enter: (self: GameScript, pointer: PointerEvent) -> (),
	on_pointer_exit: (self: GameScript, pointer: PointerEvent) -> (),
	on_pointer_down: (self: GameScript, pointer: PointerEvent) -> (),
	on_pointer_up: (self: GameScript, pointer: PointerEvent) -> (),
	on_pointer_click: (self: GameScript, pointer: PointerEvent) -> (),
	on_begin_drag: (self: GameScript, pointer: PointerEvent) -> (),
	on_drag: (self: GameScript, pointer: PointerEvent) -> (),
	on_end_drag: (self: GameScript, pointer: PointerEvent) -> (),
	-- The script's own fields and functions.
	[string]: any,
}

declare Time: {
	dt: number,
	delta: number,
	time: number,
	frame: number,
	unscaled_dt: number,
	unscaled_time: number,
	time_scale: number,
	fixed_dt: number,
}

export type InputContext = { action: string, phase: string, player: number }

export type InputPlayer = {
	read: (action: string) -> any,
	pressed: (action: string) -> boolean,
	released: (action: string) -> boolean,
	held: (action: string) -> boolean,
	scheme: () -> string,
	number: number,
}

-- An Input.on (or self:on_input) callback: `stop()` and it's called no more.
export type InputListener = {
	action: string,
	phase: string,
	active: boolean,
	stop: (self: InputListener) -> (),
}

declare Input: {
	read: (action: string) -> any,
	pressed: (action: string) -> boolean,
	released: (action: string) -> boolean,
	held: (action: string) -> boolean,
	on: (action: string, fn: (value: any, context: InputContext) -> (), phase: string?) -> InputListener,
	enable_map: (name: string) -> boolean,
	disable_map: (name: string) -> boolean,
	switch_map: (name: string) -> boolean,
	map_enabled: (name: string) -> boolean,
	scheme: () -> string,
	player: (n: number?) -> InputPlayer,
	players: () -> number,
	binding: (action: string, index: number?, part: string?) -> string?,
	binding_name: (action: string, index: number?, part: string?) -> string?,
	rebind: (action: string, index: number, path: string, part: string?) -> boolean,
	start_rebind: (action: string, index: number?, done: ((path: string?) -> ())?, part: string?) -> boolean,
	cancel_rebind: () -> (),
	rebinding: () -> boolean,
	reset_bindings: (action: string?) -> (),
	key: (name: string) -> boolean,
	key_pressed: (name: string) -> boolean,
	key_released: (name: string) -> boolean,
	mouse_button: (button: number?) -> boolean,
	mouse_position: () -> (number, number),
	mouse_delta: () -> (number, number),
	mouse_wheel: () -> number,
	gamepad_button: (name: string, pad: number?) -> boolean,
	gamepad_button_pressed: (name: string, pad: number?) -> boolean,
	gamepad_axis: (name: string, pad: number?) -> number,
	gamepad_connected: (pad: number?) -> boolean,
	-- A gamepad shaking: its strong (low) and weak (high) motors, 0 to 1, for `seconds` (0.1 by
	-- default: asked each frame, it goes on). 0, 0 stops it. `pad`: 1 (player 1) by default.
	rumble: (strong: number, weak: number?, seconds: number?, pad: number?) -> (),
}

declare Log: {
	info: (...any) -> (),
	warn: (...any) -> (),
	error: (...any) -> (),
}

-- A scene loading over several frames. `progress` goes 0 to 1 (0.9 while it waits for
-- allow_activation); `error` says why it couldn't.
export type SceneLoad = {
	progress: number,
	is_done: boolean,
	allow_activation: boolean,
	error: string?,
}

declare Scene: {
	find: (name: string) -> Entity?,
	find_all: (name: string) -> { Entity },
	find_with_tag: (tag: string) -> Entity?,
	find_all_with_tag: (tag: string) -> { Entity },
	spawn: (name: string?, mesh: string?) -> Entity,
	-- Its scripts are there at once (get_component finds them this frame). Under `parent`,
	-- `position` and `rotation` are the parent's own space.
	instantiate: (prefab: Asset, position: vector?, rotation: vector?, parent: Entity?) -> Entity?,
	destroy: (entity: Entity?, delay: number?) -> (),
	-- A copy of an entity and what's under it, scripts and all (their plain fields as they
	-- are now), right after it, or at `position` / under `parent`.
	clone: (entity: Entity, position: vector?, rotation: vector?, parent: Entity?) -> Entity?,
	-- A script's first instance (by its name) on an active entity; all of them.
	find_object: (name: string) -> any,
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
	sky: "Procedural" | "Physical" | "Gradient" | "Hdri" | "Color",
	sky_tint: vector,
	ground_color: vector,
	atmosphere: number,
	sun_size: number,
	haze: number,
	clouds: boolean,
	cloud_coverage: number,
	cloud_density: number,
	cloud_height: number,
	cloud_thickness: number,
	cloud_wind_speed: number,
	-- Degrees round from +Z towards +X: where the wind blows them.
	cloud_wind_direction: number,
	cloud_shadows: number,
	gradient_top: vector,
	gradient_horizon: vector,
	gradient_bottom: vector,
	hdri: any,
	hdri_rotation: number,
	hdri_exposure: number,
	sky_color: vector,
	ambient: "Sky" | "Gradient" | "Color",
	ambient_intensity: number,
	ambient_color: vector,
	reflection_intensity: number,
	fog: boolean,
	fog_mode: "Linear" | "Exponential" | "ExponentialSquared",
	fog_color: vector,
	fog_density: number,
	fog_start: number,
	fog_end: number,
	-- The scene's realtime global illumination, on or off.
	realtime_gi: boolean,
	[string]: any,
}

declare Graphics: {
	-- The share of the screen's resolution the 3D view is drawn at (0.25 to 1).
	render_scale: number,
	upscaler: "Point" | "Bilinear" | "DittoSR",
	-- DittoSR's sharpening (0 to 1).
	sharpness: number,
	shadows: "Off" | "Low" | "Medium" | "High",
	shadow_distance: number,
	-- The sun's shadow maps along the view (1 to 4).
	shadow_cascades: number,
	-- Where they split: 0 evenly, 1 logarithmically (sharp close up).
	cascade_split: number,
	-- Each light's own filtering, or every shadow the same way.
	shadow_filtering: "PerLight" | "Hard" | "Soft" | "PCSS",
	-- How wide soft shadows' edges are (0.25 to 4).
	shadow_softness: number,
	reflection_probes: boolean,
	occlusion_culling: boolean,
	order_independent_transparency: boolean,
	vsync: boolean,
	-- Images made between each two frames drawn: two to four times the frames shown, a frame
	-- later. Auto: as many as bring the game up to the screen's refresh rate.
	frame_generation: "Off" | "2x" | "3x" | "4x" | "Auto",
	-- Reflections set to Ray Traced trace through the scene (off: screen-space).
	ray_tracing: boolean,
}

export type RaycastHit = { entity: Entity, point: vector, normal: vector, distance: number }

-- Sounds that aren't an entity's, and the game's volume (0 to 1).
declare Audio: {
	volume: number,
	-- `params`: a synth's parameters to start with ({ pitch = 2 }).
	play_clip: (clip: string | Asset, volume: number?, pitch: number?, params: { [string]: number }?) -> (),
	play_clip_at: (clip: string | Asset, position: vector, volume: number?, pitch: number?, params: { [string]: number }?) -> (),
	-- A bus's filter: "lowpass" (muffled: underwater) or "highpass" (thin: a radio), at
	-- `cutoff` hertz, reached over `duration` seconds.
	set_bus_filter: (bus: string, kind: string, cutoff: number?, duration: number?, resonance: number?) -> (),
	clear_bus_filter: (bus: string, duration: number?) -> (),
	-- A bus's reverb: how much is heard, how big the room, how dull its echoes (each 0 to 1).
	set_bus_reverb: (bus: string, mix: number, room: number?, damping: number?, duration: number?) -> (),
	-- A bus: "effects", "music", "voice" or "interface". Its volume (0 to 1), reached over
	-- `duration` seconds.
	set_bus_volume: (bus: string, volume: number, duration: number?) -> (),
	get_bus_volume: (bus: string) -> number,
}

-- What a saved value can be: booleans, numbers, strings, vectors, and plain tables of them.
export type SaveValue = boolean | number | string | vector | { [any]: any }

-- Saved games: values kept between sessions, by key, in named slots (files written by
-- `write()`, when the slot changes and when the game stops).
declare Save: {
	-- The slot reads and writes go to ("save" at first); setting it switches slot.
	slot: string,
	get: <T>(key: string, default: T?) -> any,
	set: (key: string, value: SaveValue?) -> (),
	has: (key: string) -> boolean,
	delete: (key: string) -> boolean,
	clear: () -> (),
	keys: () -> { string },
	write: () -> (),
	slots: () -> { string },
	delete_slot: (name: string) -> (),
}

-- Data files (.json, .csv, .txt) the game carries: a DataFile() field, or a path under
-- Assets/ ("Levels/one.json"). JSON becomes tables (arrays from 1, null as nil); CSV rows are
-- lists of fields, or records keyed by the first row with `header`; fields that read as
-- numbers are numbers.
declare Data: {
	text: (file: string | Asset) -> string?,
	json: (file: string | Asset) -> any,
	csv: (file: string | Asset, header: boolean?) -> { any },
	parse_json: (text: string) -> any,
	to_json: (value: any, pretty: boolean?) -> string,
	parse_csv: (text: string, header: boolean?) -> { any },
}

-- An HTTP request on its way: `done` once answered (or failed: `error`).
export type HttpRequest = {
	url: string,
	done: boolean,
	-- Answered with a 2xx status.
	ok: boolean,
	status: number,
	body: string?,
	headers: { [string]: string },
	error: string?,
	on_done: ((request: HttpRequest) -> ())?,
	-- Inside a coroutine: waits for the answer.
	wait: (self: HttpRequest) -> HttpRequest,
	-- The body read as JSON.
	json: (self: HttpRequest) -> any,
}

export type HttpOptions = {
	method: string?,
	headers: { [string]: string }?,
	-- Text, or a table sent as JSON.
	body: (string | { [any]: any })?,
	-- Seconds (30).
	timeout: number?,
	on_done: ((request: HttpRequest) -> ())?,
}

declare Http: {
	request: (options: HttpOptions & { url: string }) -> HttpRequest,
	get: (url: string, options: HttpOptions?) -> HttpRequest,
	post: (url: string, body: (string | { [any]: any })?, options: HttpOptions?) -> HttpRequest,
}

-- A connection (TCP, WebSocket, a WebRTC data channel) or a UDP socket.
export type Connection = {
	kind: string,
	address: string,
	open: boolean,
	closed: boolean,
	error: string?,
	-- Where a UDP socket or a listener is (with its port), once open.
	local_address: string?,
	on_open: ((connection: Connection) -> ())?,
	-- Each message as it comes (otherwise kept for `receive`).
	on_message: ((data: string, from: string?) -> ())?,
	on_close: ((error: string?) -> ())?,
	-- WebRTC: an offer, answer or candidate to hand the other peer.
	on_signal: ((kind: string, text: string) -> ())?,
	-- UDP: where to (host and port).
	send: (self: Connection, data: string, host: string?, port: number?) -> (),
	send_text: (self: Connection, text: string) -> (),
	receive: (self: Connection) -> (string?, string?),
	send_message: (self: Connection, data: string) -> (),
	receive_message: (self: Connection) -> string?,
	close: (self: Connection) -> (),
	wait: (self: Connection) -> Connection,
	offer: (self: Connection) -> (),
	answer: (self: Connection, offer: string) -> (),
	accept: (self: Connection, answer: string) -> (),
	add_candidate: (self: Connection, candidate: string) -> (),
}

export type Listener = {
	open: boolean,
	closed: boolean,
	local_address: string?,
	on_connection: ((connection: Connection) -> ())?,
	accept: (self: Listener) -> Connection?,
	close: (self: Listener) -> (),
}

declare Net: {
	tcp: (host: string, port: number, options: { [string]: any }?) -> Connection,
	udp: (port: number?, options: { [string]: any }?) -> Connection,
	websocket: (url: string, options: { [string]: any }?) -> Connection,
	peer: (options: { ice_servers: { string }?, [string]: any }?) -> Connection,
	listen: (port: number?, options: { [string]: any }?) -> Listener,
}

-- A Page.on listener: `stop()` and it hears no more.
export type PageListener = {
	name: string,
	active: boolean,
	stop: (self: PageListener) -> (),
}

-- A call to the page on its way: `done` once answered (or failed: `error`).
export type PageCall = {
	name: string,
	done: boolean,
	-- Answered (its handler's value, or what its promise resolved to: `value`).
	ok: boolean,
	value: any,
	error: string?,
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
	raise: (position: vector, radius: number, amount: number, falloff: number?) -> boolean,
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
	raycast: (origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	raycast_all: (origin: vector, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> { RaycastHit },
	raycast_batch: (origins: { vector }, directions: { vector }, max_distance: number?, mask: number?, hit_triggers: boolean?) -> { RaycastHit | false },
	spherecast: (origin: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	overlap_sphere: (center: vector, radius: number, mask: number?, hit_triggers: boolean?) -> { Entity },
	overlap_box: (center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?) -> { Entity },
	-- A capsule: the centres of its two ends, and its radius.
	overlap_capsule: (point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?) -> { Entity },
	boxcast: (center: vector, half_size: vector, direction: vector, rotation: (vector | Quat)?, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	capsulecast: (point1: vector, point2: vector, radius: number, direction: vector, max_distance: number?, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	-- The first thing between two points.
	linecast: (from: vector, to: vector, mask: number?, hit_triggers: boolean?) -> RaycastHit?,
	check_sphere: (center: vector, radius: number, mask: number?, hit_triggers: boolean?) -> boolean,
	check_box: (center: vector, half_size: vector, rotation: (vector | Quat)?, mask: number?, hit_triggers: boolean?) -> boolean,
	check_capsule: (point1: vector, point2: vector, radius: number, mask: number?, hit_triggers: boolean?) -> boolean,
	-- Two entities' colliders pass through each other (`ignore` false: they touch again).
	ignore_collision: (a: Entity, b: Entity, ignore: boolean?) -> (),
	is_ignoring: (a: Entity, b: Entity) -> boolean,
	-- The entity's Joint: how far its hinge has turned (degrees) or its slider slid (meters)
	-- from where it was made (nil without a working hinge or slider); and the force (newtons)
	-- and torque (newton-meters) it held its bodies with in the last physics step.
	joint_position: (entity: Entity) -> number?,
	joint_force: (entity: Entity) -> (number, number),
	-- Layers by name or number, while playing.
	ignore_layer_collision: (a: string | number, b: string | number, ignore: boolean?) -> (),
	layers_collide: (a: string | number, b: string | number) -> boolean,
}

-- The game's view, in points (as Input.mouse_position counts, from the top left), and the
-- pointer.
-- A size of the screen, in pixels.
export type Resolution = { width: number, height: number, refresh_rate: number }

declare Screen: {
	width: number,
	height: number,
	-- The window's size in pixels (`width` and `height` are points: pixels / dpi_scale).
	resolution: Resolution,
	-- Full screen (on the window's display) or a window. Can be set.
	fullscreen: boolean,
	dpi_scale: number,
	refresh_rate: number,
	-- A window size; with `fullscreen`, full screen at that resolution.
	set_resolution: (width: number, height: number, fullscreen: boolean?) -> (),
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
	focused: Entity?,
	hovered: Entity?,
	-- The pointer is over the interface (the game shouldn't take its clicks).
	pointer_over_ui: boolean,
	-- Gives an element the focus (nil: none).
	focus: (entity: Entity?) -> (),
	canvas: (props: { [string]: any }?) -> Entity,
	element: (parent: Entity, props: { [string]: any }?) -> Entity,
	image: (parent: Entity, props: { [string]: any }?) -> Entity,
	text: (parent: Entity, props: { [string]: any }?) -> Entity,
	line: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A button with `text` in it; `on_click` (a function) when it's clicked.
	button: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A checkbox with `text` beside it; `on_value_changed(is_on)`.
	toggle: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A slider (`min`, `max`, `value`); `on_value_changed(value)`.
	slider: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- A choice from `options` (`value` from 1); `on_value_changed(index)`.
	dropdown: (parent: Entity, props: { [string]: any }?) -> Entity,
	-- Points along an arc (degrees, 0 to the right, clockwise as y goes down), round a
	-- circle; a point added to a UI Line's, keeping at most `max`.
	arc: (center: vector, radius: number | vector, from: number, to: number, segments: number?) -> { vector },
	circle: (center: vector, radius: number | vector, segments: number?) -> { vector },
	add_point: (line: Entity, point: vector, max: number?) -> (),
}

-- Values for every material's shader property of that name its material doesn't set itself
-- (a wind strength, a global tint, a time of day).
declare Shader: {
	set_global_float: (name: string, value: number) -> (),
	set_global_color: (name: string, color: vector, alpha: number?) -> (),
	set_global_vector: (name: string, v: vector, w: number?) -> (),
	set_global_texture: (name: string, texture: (string | Asset)?) -> (),
	get_global: (name: string) -> ...any,
	clear_global: (name: string?) -> (),
}

-- Lines to see what scripts compute, drawn over the editor's Scene and Game views while
-- playing (not in built games): for the frame, or `duration` seconds. White if no colour.
declare Debug: {
	draw_line: (from: vector, to: vector, color: vector?, duration: number?) -> (),
	draw_ray: (origin: vector, direction: vector, color: vector?, duration: number?) -> (),
	draw_sphere: (center: vector, radius: number, color: vector?, duration: number?) -> (),
	draw_box: (center: vector, size: vector, rotation: (vector | Quat)?, color: vector?, duration: number?) -> (),
	-- The centres of its two ends, and its radius.
	draw_capsule: (point1: vector, point2: vector, radius: number, color: vector?, duration: number?) -> (),
}

-- The application: where it runs, what it is, quitting, the frame rate.
declare App: {
	-- "windows", "linux", "macos" or "web".
	platform: string,
	-- Playing in the editor (not a built game).
	is_editor: boolean,
	name: string,
	version: string,
	-- The system's language ("es-ES", "en-US"…).
	language: string,
	-- Frames a second to aim for; 0, as many as it can (or as VSync allows). Can be set.
	target_fps: number,
	focused: boolean,
	paused: boolean,
	-- Stops the game (in the editor, stops playing). Scripts' on_application_quit runs.
	quit: () -> (),
}

-- Through the main camera, or `camera` (an entity with one).
declare Camera: {
	main: () -> Entity?,
	-- The ray under a point of the screen: where it starts and its direction.
	screen_to_ray: (x: number, y: number, camera: Entity?) -> (vector, vector),
	-- The point `depth` in front of the camera under a point of the screen.
	screen_to_world: (x: number, y: number, depth: number, camera: Entity?) -> vector,
	-- Where a point shows: x, y on the screen and z its depth; nil behind the camera.
	world_to_screen: (position: vector, camera: Entity?) -> vector?,
}

declare Layers: {
	name: (index: number) -> string?,
	index: (name: string) -> number?,
	mask: (...string) -> number,
}

declare function wait(seconds: number?): ()
declare function wait_frames(frames: number?): ()
-- Seconds of real time, whatever Time.time_scale says.
declare function wait_realtime(seconds: number?): ()

-- Field declarations: each returns what an instance sees.
-- A script's class, typed so that in --!strict its methods know `self`: `local Player = GameScript()`.
declare function GameScript(): GameScript
-- With names (`Entity("Rigidbody")`, `Entity("Car")`), the inspector offers only entities with
-- those components or scripts.
declare function Entity(...: string): Entity?
declare function Prefab(): Asset?
declare function AudioClip(): Asset?
declare function AnimationClip(): Asset?
declare function DataFile(): Asset?
declare function Material(): Asset?
-- A mesh made by a script: `renderer.mesh = mesh`. Its changes are done to it and give it
-- back, so they chain.
export type GeneratedMesh = {
	guid: string,
	-- Its vertices and triangles again (the same table `Mesh.create` takes).
	set: (self: GeneratedMesh, data: MeshDataTable) -> (),
	get: (self: GeneratedMesh) -> MeshDataTable?,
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
	mode: string?,
	axis: string?,
	scale: (vector | number)?,
	offset: vector?,
	position: vector?,
	rotation: (vector | Quat)?,
	set: number?,
}

-- A mesh placed for `Mesh.merge`.
export type MeshPlacement = {
	mesh: GeneratedMesh,
	position: vector?,
	rotation: (vector | Quat)?,
	scale: (vector | number)?,
}

-- A model's material as its file has it (a project material can replace it).
export type ModelMaterial = {
	name: string?,
	color: vector?,
	alpha: number?,
	metallic: number?,
	roughness: number?,
	emission: vector?,
}

-- What a part of a saved model is besides its mesh.
export type ModelPartOptions = {
	-- Its entity's name when placed.
	name: string?,
	position: vector?,
	rotation: (vector | Quat)?,
	scale: (vector | number)?,
	-- A material of the project (its path under Assets/) or one of the model's own.
	material: (string | ModelMaterial)?,
	-- The collider placing it adds: "mesh", "convex" or "box".
	collider: string?,
	-- The collider's physics material (its path under Assets/).
	physics_material: string?,
	trigger: boolean?,
	-- Placed switched off: a collider's shape alone.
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
	caps: boolean?,
	flip: boolean?,
	-- Smooth where faces meet at less than this many degrees (60).
	smooth: number?,
}

export type MeshDataTable = {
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
	alphas: { number }?,
}

-- A texture made by a script: drawn into pixel by pixel, shown once applied
-- (`renderer:set_texture("base_map", texture)`).
export type GeneratedTexture = {
	guid: string,
	width: number,
	height: number,
	-- "point" (blocky) or nil (smooth), set before apply.
	filter: string?,
	-- "clamp" or nil (repeat).
	wrap: string?,
	-- x and y from 0, from the top left.
	set_pixel: (self: GeneratedTexture, x: number, y: number, color: vector, alpha: number?) -> (),
	get_pixel: (self: GeneratedTexture, x: number, y: number) -> (vector?, number?),
	fill: (self: GeneratedTexture, color: vector, alpha: number?) -> (),
	-- Row by row from the top left.
	set_pixels: (self: GeneratedTexture, colors: { vector }, alphas: { number }?) -> (),
	apply: (self: GeneratedTexture) -> (),
	destroy: (self: GeneratedTexture) -> (),
	-- Saved into the project as a PNG (`kind`: "color", "normal" or "data"): its GUID.
	save: (self: GeneratedTexture, path: string, options: { kind: string? }?) -> string,
}

-- `Mesh()`: a field for a model's mesh or a built-in one. `Mesh.create { … }`: one made here.
declare Mesh: typeof(setmetatable(
	{} :: {
		create: (data: MeshDataTable) -> GeneratedMesh,
		-- Centred; `bevel` rounds its edges in `segments` steps.
		box: (options: { size: (vector | number)?, bevel: number?, segments: number? }?) -> GeneratedMesh,
		-- On y = 0 facing up: `size` across x and z, in `cells` squares each way.
		plane: (options: { size: (vector | number)?, cells: number? }?) -> GeneratedMesh,
		sphere: (options: { radius: number?, segments: number?, rings: number? }?) -> GeneratedMesh,
		-- Standing on y = 0; `top_radius` 0 makes a cone.
		cylinder: (options: { radius: number?, top_radius: number?, height: number?, segments: number?, caps: boolean? }?) -> GeneratedMesh,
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
	save: (path: string, parts: { ModelPart }) -> string,
}
-- Outlines and paths for the shapes meshes are made from.
declare Shape: {
	-- Counter-clockwise, from +x.
	circle: (radius: number, segments: number?) -> { vector },
	rect: (width: number, height: number) -> { vector },
	rounded_rect: (width: number, height: number, radius: number, segments: number?) -> { vector },
	-- Degrees anticlockwise from +x, both ends included.
	arc: (radius: number, from: number, to: number, segments: number?, centre: vector?) -> { vector },
	-- A smooth curve through the points, `steps` between each two.
	smooth: (points: { vector }, steps: number?, loop: boolean?) -> { vector },
}
-- `Texture()`: a field for an image. `Texture.create(width, height)`: one drawn here.
declare Texture: typeof(setmetatable(
	{} :: { create: (width: number, height: number, options: { filter: string?, wrap: string? }?) -> GeneratedTexture },
	{} :: { __call: (any) -> Asset? }
))
declare function Font(): Asset?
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
declare function Color(r: number?, g: number?, b: number?): vector
declare function Range(default: number, min: number, max: number): number
declare function Enum(default: string, options: { string }): string
declare function List<T>(item: T): { T }
declare function Field<T>(value: T, options: { header: string?, tooltip: string?, min: number?, max: number?, integer: boolean?, hide: boolean?, group: string?, space: number?, separator: boolean?, image: string?, image_height: number?, note: string? }?): T
