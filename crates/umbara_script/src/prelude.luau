-- The Lua side of Umbara's script API. Run once per runtime with the `engine` table, whose
-- functions reach the scene only while a frame runs.
local engine = ...

local api = {}

-- While a script loads, the engine's live tables (Time, Graphics) answer nil: Luau resolves a
-- global path like `Time.time` once, when a script loads, and would keep that value.
local loading = false
api.set_loading = function(on)
	loading = on
end

-- Script instances by entity and script name, for get_component.
local registry = {}
-- Every script instance of each entity (two of one script too): marked gone with it.
local instances_of = {}
-- What scripts made elements with, by entity: their events' functions (UI.button's
-- `on_click`, the others' `on_value_changed`), called after the entity's own scripts.
local ui_handlers: { [number]: { [string]: (any) -> () } } = {}

-- Whether a script instance is still there (its entity wasn't destroyed or left behind by a
-- scene change, its script wasn't removed).
local function instance_alive(inst)
	return not rawget(inst, "__gone") and engine.exists(rawget(inst, "__id"))
end

-- The ids of the entities with a script named `name` (in no order).
local function scripted(name)
	local ids = {}
	for id, scripts in registry do
		if scripts[name] then
			table.insert(ids, id)
		end
	end
	return ids
end

local make_entity
local unknown_component

local function make_transform(id)
	local methods = {}
	function methods:translate(v)
		engine.translate(id, v)
	end
	function methods:rotate(v)
		engine.rotate(id, v)
	end
	function methods:look_at(target)
		engine.look_at(id, target)
	end
	for _, kind in
		{
			"transform_point",
			"inverse_transform_point",
			"transform_direction",
			"inverse_transform_direction",
			"transform_vector",
			"inverse_transform_vector",
		}
	do
		methods[kind] = function(_, v)
			return engine.tf_apply(id, kind, v)
		end
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			return engine.get(id, k)
		end,
		__newindex = function(_, k, v)
			engine.set(id, k, v)
		end,
		__tostring = function()
			return "Transform(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A rigid body (self.rigidbody): its velocities, and forces to push it with.
local function make_rigidbody(id)
	local methods = {}
	function methods:add_force(v, mode)
		engine.rb_force(id, "add_force", v, nil, mode)
	end
	function methods:add_force_at(v, point, mode)
		engine.rb_force(id, "add_force", v, point, mode)
	end
	function methods:add_torque(v, mode)
		engine.rb_force(id, "add_torque", v, nil, mode)
	end
	function methods:move_position(p)
		engine.rb_move(id, p, nil)
	end
	function methods:move_rotation(r)
		engine.rb_move(id, nil, r)
	end
	function methods:sleep()
		engine.rb_sleep(id, true)
	end
	function methods:wake_up()
		engine.rb_sleep(id, false)
	end
	-- The body's own (in the world at once); its other fields (gravity_scale, linear_damping,
	-- freeze_rotation_x…) are its Rigid Body's.
	local physical = { velocity = true, angular_velocity = true, mass = true, center_of_mass = true, inertia = true }
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			local v = engine.rb_get(id, k)
			if v ~= nil then
				return v
			end
			return engine.component_get(id, "RigidBody", k)
		end,
		__newindex = function(_, k, v)
			if physical[k] then
				engine.rb_set(id, k, v)
			else
				engine.component_set(id, "RigidBody", k, v)
			end
		end,
		__tostring = function()
			return "RigidBody(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A character controller (self.character): moved by scripts over the world.
local function make_character(id)
	local methods = {}
	function methods:move(motion)
		local m = engine.character_move(id, motion)
		if m == nil then
			return nil
		end
		-- What it ran into: on_controller_hit on the entity's scripts, now.
		local hits = m.hits
		m.hits = {}
		local scripts = registry[id]
		for i, h in hits do
			local hit = {
				entity = make_entity(h.id),
				point = h.point,
				normal = h.normal,
				move_direction = if vector.magnitude(motion) > 0 then vector.normalize(motion) else motion,
				move_length = vector.magnitude(m.moved),
			}
			m.hits[i] = hit
			if scripts then
				for _, inst in scripts do
					local f = inst.on_controller_hit
					if type(f) == "function" and inst.enabled ~= false then
						local ok, err = pcall(f, inst, hit)
						if not ok then
							engine.log("error", tostring(err))
						end
					end
				end
			end
		end
		return m
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			local v = engine.character_get(id, k)
			if v ~= nil then
				return v
			end
			-- Its fields (height, slope_limit, step_offset…).
			return engine.component_get(id, "CharacterController", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "CharacterController", k, v)
		end,
		__tostring = function()
			return "CharacterController(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- An audio clip as a string: a GUID, or an asset a field points at.
-- An asset (a Texture(), a Material()…) as its GUID; a declaration's value (Color(1, 0, 0))
-- as its value; anything else as it is.
local function asset_guid(v)
	if type(v) == "table" then
		local g = rawget(v, "guid")
		if g ~= nil then
			return g
		end
		if rawget(v, "__field") == true then
			return rawget(v, "default")
		end
	end
	return v
end

local function clip_guid(clip)
	if type(clip) == "table" then
		return clip.guid
	end
	return clip
end

-- An Audio Source (self.audio): play, stop, pause and resume it; its fields (clip, volume,
-- pitch, looping…) read and set by name.
local function make_audio(id)
	local methods = {}
	function methods:play()
		engine.audio_cmd(id, "play")
	end
	function methods:stop()
		engine.audio_cmd(id, "stop")
	end
	function methods:pause()
		engine.audio_cmd(id, "pause")
	end
	function methods:resume()
		engine.audio_cmd(id, "resume")
	end
	function methods:play_one_shot(clip, volume, pitch, params)
		engine.audio_one_shot(id, clip_guid(clip), nil, volume, pitch, params)
	end
	-- A synth's parameter, gliding to `value`; kept for when it plays again.
	function methods:set(name, value)
		engine.audio_synth(id, "set", name, value)
	end
	-- Fires a synth's event (a backfire, a hit).
	function methods:trigger(name)
		engine.audio_synth(id, "trigger", name)
	end
	-- Plays from the start, rising from silence over `duration` seconds.
	function methods:fade_in(duration)
		engine.audio_fade(id, "in", duration or 1)
	end
	-- Goes silent over `duration` seconds, then stops.
	function methods:fade_out(duration)
		engine.audio_fade(id, "out", duration or 1)
	end
	-- Goes to `share` of its volume (0 to 1) over `duration` seconds.
	function methods:fade_to(share, duration)
		engine.audio_fade(id, "to", duration or 1, share)
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			if k == "is_playing" then
				return engine.audio_playing(id)
			end
			if k == "time" then
				local t = engine.audio_time(id, nil)
				return t
			end
			if k == "length" then
				local _, l = engine.audio_time(id, nil)
				return l
			end
			local v = engine.component_get(id, "AudioSource", k)
			return v
		end,
		__newindex = function(_, k, v)
			if k == "time" then
				engine.audio_time(id, v)
				return
			end
			if k == "clip" then
				v = clip_guid(v)
			end
			engine.component_set(id, "AudioSource", k, v)
		end,
		__tostring = function()
			return "AudioSource(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- An Animation component (self.animation): play, stop, pause and resume its clip, read
-- and set its time; its fields (clip, looping, speed…) read and set by name.
local function make_animation(id)
	local methods = {}
	function methods:play(clip)
		if clip ~= nil then
			engine.component_set(id, "Animation", "clip", clip_guid(clip))
		end
		engine.anim_cmd(id, "play")
	end
	function methods:stop()
		engine.anim_cmd(id, "stop")
	end
	function methods:pause()
		engine.anim_cmd(id, "pause")
	end
	-- Fades into `clip` over `duration` seconds from what plays now, playing it.
	function methods:crossfade(clip, duration)
		engine.anim_crossfade(id, clip_guid(clip) or "", duration or 0.25)
	end
	function methods:resume()
		engine.anim_cmd(id, "resume")
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			if k == "time" or k == "is_playing" or k == "length" then
				return engine.anim_get(id, k)
			end
			return engine.component_get(id, "Animation", k)
		end,
		__newindex = function(_, k, v)
			if k == "time" then
				engine.anim_set_time(id, v)
			else
				if k == "clip" then
					v = clip_guid(v)
				end
				engine.component_set(id, "Animation", k, v)
			end
		end,
		__tostring = function()
			return "Animation(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A Particle System (self.particles): play, stop, emit, clear; how many are alive and
-- whether it's emitting; its fields (rate, color, …) read and set by name.
local function make_particles(id)
	local methods = {}
	function methods:play()
		engine.particles_cmd(id, "play")
	end
	function methods:stop()
		engine.particles_cmd(id, "stop")
	end
	function methods:emit(count, with)
		engine.particles_cmd(id, "emit", count or 1, with)
	end
	function methods:clear()
		engine.particles_cmd(id, "clear")
	end
	function methods:pause()
		engine.particles_cmd(id, "pause")
	end
	function methods:resume()
		engine.particles_cmd(id, "resume")
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			if k == "count" or k == "is_playing" or k == "is_paused" or k == "is_alive" then
				return engine.particles_get(id, k)
			end
			return engine.component_get(id, "Particle System", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Particle System", k, asset_guid(v))
		end,
		__tostring = function()
			return "ParticleSystem(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- An Animator (self.animator): its parameters set and read, its current state, a jump to
-- a state; its fields (controller, speed) read and set by name.
local function make_animator(id)
	local methods = {}
	function methods:set_float(name, v)
		engine.animator_set(id, name, v)
	end
	function methods:set_integer(name, v)
		engine.animator_set(id, name, v)
	end
	function methods:set_bool(name, v)
		engine.animator_set(id, name, v)
	end
	function methods:set_trigger(name)
		engine.animator_set(id, name, true)
	end
	function methods:reset_trigger(name)
		engine.animator_set(id, name, false)
	end
	function methods:get_float(name)
		return engine.animator_get(id, name) or 0
	end
	function methods:get_integer(name)
		return math.floor(engine.animator_get(id, name) or 0)
	end
	function methods:get_bool(name)
		return (engine.animator_get(id, name) or 0) ~= 0
	end
	-- Layers by name or number (the base one, 0, when nil).
	function methods:crossfade(state, duration, layer)
		return engine.animator_crossfade(id, state, duration or 0.25, layer)
	end
	function methods:current_state(layer)
		return engine.animator_state(id, layer)
	end
	function methods:set_layer_weight(layer, weight)
		engine.animator_layer_weight(id, layer, weight)
	end
	function methods:get_layer_weight(layer)
		return engine.animator_layer_weight(id, layer)
	end
	function methods:play(state, layer)
		return engine.animator_play(id, state, layer)
	end
	function methods:state_info(layer)
		return engine.animator_info(id, layer)
	end
	function methods:is_in_state(name, layer)
		local i = engine.animator_info(id, layer)
		return i ~= nil and i.name == name
	end
	function methods:is_in_transition(layer)
		local i = engine.animator_info(id, layer)
		return i ~= nil and i.in_transition
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			if k == "state" then
				return engine.animator_get(id, "@state")
			end
			return engine.component_get(id, "Animator", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Animator", k, v)
		end,
		__tostring = function()
			return "Animator(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- Material properties set by scripts: on one renderer (`id`), or every material's (nil).
local function material_api(id)
	local api_ = {}
	function api_.set_float(_, name, v)
		engine.material_prop(id, "number", name, v)
	end
	api_.set_int = api_.set_float
	function api_.set_bool(_, name, v)
		engine.material_prop(id, "number", name, v)
	end
	function api_.set_color(_, name, c, alpha)
		engine.material_prop(id, "color", name, c, alpha)
	end
	function api_.set_vector(_, name, v, w)
		engine.material_prop(id, "vector", name, v, w)
	end
	function api_.set_texture(_, name, t)
		engine.material_prop(id, "texture", name, asset_guid(t))
	end
	function api_.get_property(_, name)
		return engine.material_prop(id, "get", name, nil)
	end
	function api_.clear_property(_, name)
		engine.material_prop(id, "clear", name or "", nil)
	end
	return api_
end

-- A Mesh Renderer (self.renderer): its material's properties for it alone; its fields
-- (material, color, enabled…) read and set by name.
local function make_renderer(id)
	local methods = material_api(id)
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			end
			if k == "exists" then
				return engine.has_component(id, "Mesh Renderer")
			end
			return engine.component_get(id, "Mesh Renderer", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Mesh Renderer", k, asset_guid(v))
		end,
		__tostring = function()
			return "MeshRenderer(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A Line Renderer (self.line): its points one by one; its fields (points, width, color…)
-- read and set by name.
local function make_line(id)
	local methods = {}
	function methods:set_point(i, p)
		local pts = engine.component_get(id, "Line Renderer", "points") or {}
		pts[i] = p
		engine.component_set(id, "Line Renderer", "points", pts)
	end
	function methods:get_point(i)
		local pts = engine.component_get(id, "Line Renderer", "points") or {}
		return pts[i]
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif k == "point_count" then
				return #(engine.component_get(id, "Line Renderer", "points") or {})
			elseif k == "exists" then
				return engine.has_component(id, "Line Renderer")
			end
			return engine.component_get(id, "Line Renderer", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Line Renderer", k, asset_guid(v))
		end,
		__tostring = function()
			return "LineRenderer(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A Trail Renderer (self.trail): its fields (emitting, time, width…), and clearing it.
local function make_trail(id)
	local methods = {}
	function methods:clear()
		engine.trail_clear(id)
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif k == "exists" then
				return engine.has_component(id, "Trail Renderer")
			end
			return engine.component_get(id, "Trail Renderer", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Trail Renderer", k, asset_guid(v))
		end,
		__tostring = function()
			return "TrailRenderer(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- The interface: what has the focus (the keyboard's and gamepads' Submit acts on it),
-- what's under the pointer.
api.UI = setmetatable({
	-- Gives an element the focus (nil: none).
	focus = function(entity)
		engine.ui_focus(if entity then entity.id else nil)
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "focused" or k == "hovered" then
			local id = engine.ui_get(k)
			return if id then make_entity(id) else nil
		elseif k == "pointer_over_ui" then
			local _, over = engine.ui_get(k)
			return over
		end
		return nil
	end,
})

-- A Wheel Collider (self.wheel): its fields (motor_torque, brake_torque, steer_angle…) read
-- and set by name; what it's doing; its pose for its mesh.
-- A Spline (self.spline): its length, places along it (by distance) and the nearest to a
-- point; its fields (points, closed, mode) read and set by name.
local function make_spline(id)
	local methods = {}
	function methods:at(distance)
		return engine.spline_query(id, "at", distance)
	end
	function methods:nearest(point)
		return engine.spline_query(id, "nearest", point)
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif k == "length" then
				return engine.spline_query(id, "length", nil)
			elseif k == "exists" then
				return engine.has_component(id, "Spline")
			end
			return engine.component_get(id, "Spline", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Spline", k, v)
		end,
		__tostring = function()
			return "Spline(" .. engine.get_name(id) .. ")"
		end,
	})
end

local function make_wheel(id)
	local methods = {}
	function methods:get_world_pose()
		return engine.wheel_get(id, "pose")
	end
	local live = { is_grounded = true, rpm = true, compression = true }
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif live[k] then
				return engine.wheel_get(id, k)
			elseif k == "hit" then
				local h = engine.wheel_get(id, "hit")
				if h == nil then
					return nil
				end
				return {
					point = h.point,
					normal = h.normal,
					entity = if h.id then make_entity(h.id) else nil,
					force = h.force,
					forward_slip = h.forward_slip,
					sideways_slip = h.sideways_slip,
					forward_dir = h.forward_dir,
					sideways_dir = h.sideways_dir,
				}
			elseif k == "exists" then
				return engine.has_component(id, "Wheel Collider")
			end
			return engine.component_get(id, "Wheel Collider", k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, "Wheel Collider", k, v)
		end,
		__tostring = function()
			return "WheelCollider(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A Nav Agent (self.agent): where it's going (destination, set to send it; nil stops it),
-- how it's doing (arrived, velocity, path…), and its fields (speed, stopping_distance…).
local function make_agent(id)
	local methods = {}
	function methods:stop()
		engine.nav_agent_set_destination(id, nil)
	end
	function methods:warp(position)
		engine.nav_agent_warp(id, position)
	end
	local live = {
		destination = true,
		arrived = true,
		reachable = true,
		velocity = true,
		desired_velocity = true,
		remaining_distance = true,
		path = true,
		on_navmesh = true,
		on_link = true,
		link_progress = true,
	}
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif live[k] then
				return engine.nav_agent_get(id, k)
			elseif k == "exists" then
				return engine.has_component(id, "Nav Agent")
			end
			return engine.component_get(id, "Nav Agent", k)
		end,
		__newindex = function(_, k, v)
			if k == "destination" then
				engine.nav_agent_set_destination(id, v)
			elseif live[k] then
				error("agent." .. k .. " can't be set", 2)
			else
				engine.component_set(id, "Nav Agent", k, v)
			end
		end,
		__tostring = function()
			return "NavAgent(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- A post-processing Volume (self.post_volume: not a sound's volume): its fields (weight,
-- priority, profile…) read and set by name, and its profile's effects as it has them
-- (post_volume.bloom.intensity), changed for it alone; reset takes them back to its profile's.
local function make_volume(id)
	local effects = {}
	local function effect(name: string, settings)
		return setmetatable({}, {
			__index = function(_, k)
				if settings[k] == nil then
					error(`{name} has no setting "{tostring(k)}"`, 2)
				end
				return engine.volume_effect(id, "get", name, k, nil)
			end,
			__newindex = function(_, k, v)
				local kind = settings[k]
				if kind == nil then
					error(`{name} has no setting "{tostring(k)}"`, 2)
				end
				-- `Color(1, 0, 0)`: its colour.
				if type(v) == "table" and rawget(v, "__field") == true then
					v = v.default
				end
				if v == nil then
					engine.volume_effect(id, "reset", name, k, nil)
					return
				end
				if type(kind) == "table" then
					if not table.find(kind, v) then
						error(`{name}.{k} must be one of: {table.concat(kind, ", ")}`, 2)
					end
				elseif type(v) ~= kind or (kind == "number" and v ~= v) then
					error(`{name}.{k} must be a {kind}`, 2)
				end
				engine.volume_effect(id, "set", name, k, v)
			end,
			__tostring = function()
				return `{name}({engine.get_name(id)})`
			end,
		})
	end
	local methods = {}
	function methods:reset(name: string?, setting: string?)
		if name ~= nil and engine.post_settings[name] == nil then
			error(`a volume has no effect "{tostring(name)}"`, 2)
		end
		engine.volume_effect(id, "reset", name or "", setting or "", nil)
	end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then
				return methods[k]
			elseif k == "exists" then
				return engine.has_component(id, "Volume")
			end
			local settings = engine.post_settings[k]
			if settings then
				local e = effects[k]
				if e == nil then
					e = effect(k, settings)
					effects[k] = e
				end
				return e
			end
			return engine.component_get(id, "Volume", k)
		end,
		__newindex = function(_, k, v)
			if engine.post_settings[k] then
				error(`a volume's {k} can't be set: set its settings ({k}.enabled…)`, 2)
			end
			engine.component_set(id, "Volume", k, asset_guid(v))
		end,
		__tostring = function()
			return "PostVolume(" .. engine.get_name(id) .. ")"
		end,
	})
end

-- Every material's values for properties it doesn't set itself.
local globals = material_api(nil)
api.Shader = {
	set_global_float = function(name, v)
		globals.set_float(nil, name, v)
	end,
	set_global_color = function(name, c, alpha)
		globals.set_color(nil, name, c, alpha)
	end,
	set_global_vector = function(name, v, w)
		globals.set_vector(nil, name, v, w)
	end,
	set_global_texture = function(name, t)
		globals.set_texture(nil, name, t)
	end,
	get_global = function(name)
		return globals.get_property(nil, name)
	end,
	clear_global = function(name)
		globals.clear_property(nil, name)
	end,
}

-- A built-in component (Light, Camera, MeshRenderer…): its fields read and set by name.
-- Settings of a component's own (a particle system's `noise`, a wheel's `lateral` friction):
-- their fields read and set by name, on the component (`ps.noise.strength = 2`). Rust hands
-- these out for such a field.
engine.nested = function(id, name, path)
	return setmetatable({}, {
		__index = function(_, k)
			return engine.component_get(id, name, path .. "." .. k)
		end,
		__newindex = function(_, k, v)
			engine.component_set(id, name, path .. "." .. k, asset_guid(v))
		end,
		__tostring = function()
			return name .. "." .. path .. "(" .. engine.get_name(id) .. ")"
		end,
	})
end

local function make_component(id, name)
	local probe = string.lower(string.gsub(name, "%s", "")) == "reflectionprobe"
	return setmetatable({}, {
		__index = function(_, k)
			-- A realtime probe set to capture when scripts ask.
			if probe and k == "render" then
				return function()
					engine.probe_render(id)
				end
			end
			return engine.component_get(id, name, k)
		end,
		__newindex = function(_, k, v)
			-- An asset (a field's Texture(), Material()…) is its GUID to a component.
			engine.component_set(id, name, k, asset_guid(v))
		end,
		__tostring = function()
			return name .. "(" .. engine.get_name(id) .. ")"
		end,
	})
end

local function wrap(id)
	if id == nil then
		return nil
	end
	return make_entity(id)
end

-- Classes loaded, by script name and their GUID, for add_component (and by GUID, for
-- Scene.instantiate's scripts).
local classes = {}
local class_guids = {}
local classes_by_guid = {}
-- Scripts added by add_component this frame, for Rust to run.
local added = {}
-- The game's scripts no entity has yet, by name: their code compiled, run (and their class
-- known) the first time add_component adds one.
local lazy_classes = {}

-- A component's handle holds only its entity's id, so one per id does for every script and
-- every read (`other.transform`, every frame): made the first time it's asked for, kept while
-- anything holds it, and forgotten when its entity goes.
local kept_handles = {}
local function kept(make)
	local known = setmetatable({}, { __mode = "v" })
	table.insert(kept_handles, known)
	return function(id)
		local h = known[id]
		if h == nil then
			h = make(id)
			known[id] = h
		end
		return h
	end
end
make_transform = kept(make_transform)
make_rigidbody = kept(make_rigidbody)
make_renderer = kept(make_renderer)
make_line = kept(make_line)
make_trail = kept(make_trail)
make_spline = kept(make_spline)
make_wheel = kept(make_wheel)
make_agent = kept(make_agent)
make_volume = kept(make_volume)
make_character = kept(make_character)
make_audio = kept(make_audio)
make_animation = kept(make_animation)
make_animator = kept(make_animator)
make_particles = kept(make_particles)

-- Built-in components with more than fields (a renderer's material properties, a body's
-- forces…), by name as written or shown, lower case without spaces: get_component gives
-- the same as entity.renderer, entity.rigidbody…
local component_handles = {
	transform = make_transform,
	rigidbody = make_rigidbody,
	meshrenderer = make_renderer,
	linerenderer = make_line,
	trailrenderer = make_trail,
	spline = make_spline,
	wheelcollider = make_wheel,
	navagent = make_agent,
	volume = make_volume,
	charactercontroller = make_character,
	audiosource = make_audio,
	animation = make_animation,
	animator = make_animator,
	particlesystem = make_particles,
}

-- Names of the game's other scripts (WebAssembly modules) that get_component knows.
local known_names = {}
function api.know_name(name)
	known_names[name] = true
end
-- A component or script by a name there's none of (misspelt): said once.
local warned_names = {}
unknown_component = function(name)
	if type(name) ~= "string" or classes[name] or lazy_classes[name] or known_names[name] or warned_names[name] then
		return
	end
	if engine.component_known(name) then
		return
	end
	warned_names[name] = true
	engine.log("warn", `get_component("{name}"): there's no component or script called that: it's always nil`)
end

-- An entity's handle holds only its id, so one per id does for every script: made once (its
-- methods are many closures) and kept while anything holds it.
local entity_handles = setmetatable({}, { __mode = "v" })
make_entity = function(id)
	local known = entity_handles[id]
	if known then
		return known
	end
	local methods = {}
	function methods:destroy(delay)
		engine.destroy(id, delay)
	end
	function methods:get_component(name)
		local scripts = registry[id]
		if scripts and scripts[name] then
			return scripts[name]
		end
		if engine.has_component(id, name) then
			local make = component_handles[string.lower(string.gsub(name, "%s", ""))]
			if make then
				return make(id)
			end
			return make_component(id, name)
		end
		unknown_component(name)
		return nil
	end
	-- On it or below it (in order), on it or above it.
	function methods:get_component_in_children(name)
		for _, c in engine.subtree_ids(id) do
			local found = make_entity(c):get_component(name)
			if found ~= nil then
				return found
			end
		end
		return nil
	end
	function methods:get_components_in_children(name)
		local out = {}
		for _, c in engine.subtree_ids(id) do
			local found = make_entity(c):get_component(name)
			if found ~= nil then
				table.insert(out, found)
			end
		end
		return out
	end
	function methods:get_component_in_parent(name)
		local at = id
		while at ~= nil do
			local found = make_entity(at):get_component(name)
			if found ~= nil then
				return found
			end
			at = engine.parent(at)
		end
		return nil
	end
	-- A copy of it and what's under it (Scene.clone).
	function methods:clone(position, rotation, parent)
		return api.Scene.clone(make_entity(id), position, rotation, parent)
	end
	function methods:add_component(name)
		local class = classes[name]
		local lazy = lazy_classes[name]
		if class == nil and lazy then
			lazy_classes[name] = nil
			local ok, made = pcall(lazy.fn)
			if not ok or type(made) ~= "table" then
				error(`the script {name} couldn't be loaded: {made}`, 2)
			end
			api.register_class(name, lazy.guid, made)
			class = made
		end
		if class then
			local slot = engine.add_script_slot(id, class_guids[name])
			if slot == nil then
				return nil
			end
			local inst = api.instance(class, id, {}, slot, name)
			table.insert(added, { inst = inst, class = class, id = id, slot = slot, guid = class_guids[name], name = name })
			return inst
		end
		if engine.add_component(id, name) then
			return make_component(id, name)
		end
		error("there is no component or script called '" .. tostring(name) .. "'", 2)
	end
	function methods:remove_component(name)
		-- A script, by its name: its slot is emptied, and it hears on_disable and on_destroy
		-- at the frame's end.
		local scripts = registry[id]
		local inst = scripts and scripts[name]
		if inst then
			scripts[name] = nil
			rawset(inst, "__gone", true)
			engine.remove_script_slot(id, rawget(inst, "__slot"))
			return
		end
		engine.remove_component(id, name)
	end
	function methods:compare_tag(tag)
		return engine.get_tag(id) == tag
	end
	-- A child by name, or further down by a path of names: "Model/Armature/Hips".
	function methods:find(path)
		local at = id
		for name in string.gmatch(path, "[^/]+") do
			local next_id = nil
			for _, c in ipairs(engine.children(at)) do
				if engine.get_name(c) == name then
					next_id = c
					break
				end
			end
			if next_id == nil then
				return nil
			end
			at = next_id
		end
		return make_entity(at)
	end
	-- The first entity named `name` anywhere under it (depth first, in order).
	function methods:find_descendant(name)
		local function search(at)
			for _, c in ipairs(engine.children(at)) do
				if engine.get_name(c) == name then
					return c
				end
				local found = search(c)
				if found then
					return found
				end
			end
			return nil
		end
		local found = search(id)
		return if found then make_entity(found) else nil
	end
	local handle = setmetatable({}, {
		__index = function(_, k)
			if k == "id" then
				return id
			elseif k == "name" then
				return engine.get_name(id)
			elseif k == "transform" then
				return make_transform(id)
			elseif k == "rigidbody" then
				return make_rigidbody(id)
			elseif k == "renderer" then
				return make_renderer(id)
			elseif k == "line" then
				return make_line(id)
			elseif k == "wheel" then
				return make_wheel(id)
			elseif k == "agent" then
				return make_agent(id)
			elseif k == "post_volume" then
				return make_volume(id)
			elseif k == "spline" then
				return make_spline(id)
			elseif k == "trail" then
				return make_trail(id)
			elseif k == "character" then
				return make_character(id)
			elseif k == "audio" then
				return make_audio(id)
			elseif k == "animation" then
				return make_animation(id)
			elseif k == "animator" then
				return make_animator(id)
			elseif k == "particles" then
				return make_particles(id)
			elseif k == "exists" then
				return engine.exists(id)
			elseif k == "active" then
				return engine.get_active(id, false)
			elseif k == "active_in_hierarchy" then
				return engine.get_active(id, true)
			elseif k == "tag" then
				return engine.get_tag(id)
			elseif k == "layer" then
				return engine.get_layer(id)
			elseif k == "parent" then
				return wrap(engine.parent(id))
			elseif k == "children" then
				local out = {}
				for i, c in ipairs(engine.children(id)) do
					out[i] = make_entity(c)
				end
				return out
			end
			return methods[k]
		end,
		__newindex = function(_, k, v)
			if k == "name" then
				engine.set_name(id, v)
			elseif k == "active" then
				engine.set_active(id, v)
			elseif k == "tag" then
				engine.set_tag(id, v)
			elseif k == "layer" then
				engine.set_layer(id, v)
			elseif k == "parent" then
				engine.set_parent(id, if v == nil then nil else v.id)
			else
				error("an entity has no field '" .. tostring(k) .. "' to set", 2)
			end
		end,
		__eq = function(a, b)
			return a.id == b.id
		end,
		__tostring = function()
			return "Entity(" .. engine.get_name(id) .. ")"
		end,
	})
	entity_handles[id] = handle
	return handle
end

local function show(...)
	local parts = {}
	for i = 1, select("#", ...) do
		parts[i] = tostring((select(i, ...)))
	end
	return table.concat(parts, "  ")
end

-- Field declarations: `Rotator.target = Entity()`, `Rotator.speed = Range(90, 0, 360)`.
-- A declaration is a table the inspector reads; an instance sees its value (or the default).
local function field(kind, default, extra)
	local f = { __field = true, kind = kind, default = default }
	if extra then
		for k, v in pairs(extra) do
			f[k] = v
		end
	end
	return f
end

local function is_field(v)
	return type(v) == "table" and rawget(v, "__field") == true
end

local function kind_of(v)
	local t = typeof(v)
	if t == "number" then
		return "number"
	elseif t == "boolean" then
		return "bool"
	elseif t == "string" then
		return "text"
	elseif t == "vector" then
		return "vector"
	end
	return "unknown"
end

-- `Entity("Rigidbody", "Car")`: only entities with those components or scripts, in the inspector.
api.Entity = function(...)
	return field("entity", nil, { requires = { ... } })
end
api.Prefab = function()
	return field("asset", nil, { asset = "prefab" })
end
api.AudioClip = function()
	return field("asset", nil, { asset = "audio" })
end
api.AnimationClip = function()
	return field("asset", nil, { asset = "animation" })
end
api.DataFile = function()
	return field("asset", nil, { asset = "data" })
end
api.Material = function()
	return field("asset", nil, { asset = "material" })
end
api.Font = function()
	return field("asset", nil, { asset = "font" })
end
api.AnimatorController = function()
	return field("asset", nil, { asset = "animator" })
end
-- A curve: keys { {time, value}, … } (0 to 1 when none), smooth or straight between them.
api.Curve = function(keys, smooth)
	return field("curve", engine.make_curve(keys, smooth))
end
-- A gradient: keys { {time, color, opacity?}, … } (white when none).
api.Gradient = function(keys)
	return field("gradient", engine.make_gradient(keys))
end
-- A graph the Inspector draws (not a value): `draw(self)`, given the entity's fields, returns
-- its lines; `height` in pixels.
api.Graph = function(draw, height)
	return field("graph", nil, { draw = draw, height = height })
end
-- Layers (a mask, as Layers.mask makes): every layer unless `default` says.
api.LayerMask = function(default)
	return field("layer_mask", default or 4294967295)
end
-- A colour made at run time works as the vector it holds: `Color(1, 1, 1) * 0.5`, `c.x`, `c.r`.
local ColorField = {}
local function color_vector(v)
	if type(v) == "table" and rawget(v, "__field") == true then
		return v.default
	end
	return v
end
ColorField.__add = function(a, b)
	return color_vector(a) + color_vector(b)
end
ColorField.__sub = function(a, b)
	return color_vector(a) - color_vector(b)
end
ColorField.__mul = function(a, b)
	return color_vector(a) * color_vector(b)
end
ColorField.__div = function(a, b)
	return color_vector(a) / color_vector(b)
end
ColorField.__unm = function(a)
	return -a.default
end
ColorField.__eq = function(a, b)
	return color_vector(a) == color_vector(b)
end
local COLOR_PARTS = { x = "x", y = "y", z = "z", r = "x", g = "y", b = "z" }
ColorField.__index = function(c, k)
	local part = COLOR_PARTS[k]
	if part then
		return rawget(c, "default")[part]
	end
	return nil
end
ColorField.__tostring = function(c)
	local v = c.default
	return string.format("Color(%g, %g, %g)", v.x, v.y, v.z)
end
api.Color = function(r, g, b)
	return setmetatable(field("color", vector.create(r or 1, g or 1, b or 1)), ColorField)
end
-- A script's class: `local Player = GameScript()`. A plain table, typed for --!strict (its own
-- fields, its methods' `self.entity`, `self.transform`…).
api.GameScript = function()
	return {}
end
api.Range = function(default, min, max)
	return field("number", default, { min = min, max = max })
end
api.Enum = function(default, options)
	return field("enum", default, { options = options })
end
api.List = function(item)
	return field("list", nil, { item = item })
end
-- Any value or declaration with options: header, tooltip, min and max, integer, hide; and what the
-- Inspector draws: group (a fold), space, separator, image (a path under Assets/, and
-- image_height), note.
api.Field = function(value, options)
	local f
	if is_field(value) then
		f = table.clone(value)
	else
		f = field(kind_of(value), value)
	end
	for k, v in pairs(options or {}) do
		f[k] = v
	end
	return f
end

-- What an instance sees for a declared field nobody set.
local function default_of(f)
	if f.kind == "list" then
		return {}
	end
	if f.integer and type(f.default) == "number" then
		return math.round(f.default)
	end
	return f.default
end

api.Time = setmetatable({}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "dt" or k == "delta" then
			return engine.dt
		elseif k == "time" then
			return engine.time
		elseif k == "frame" then
			return engine.frame
		elseif k == "unscaled_dt" then
			return engine.unscaled_dt
		elseif k == "unscaled_time" then
			return engine.unscaled_time
		elseif k == "time_scale" then
			return engine.time_scale
		elseif k == "fixed_dt" then
			return engine.fixed_dt
		end
		return nil
	end,
	__newindex = function(_, k, v)
		if k == "time_scale" then
			engine.time_scale = engine.set_time_scale(v)
		elseif k == "fixed_dt" then
			engine.fixed_dt = engine.set_fixed_dt(v)
		else
			error("Time." .. tostring(k) .. " can't be set", 2)
		end
	end,
})

-- Input actions (the project's .uinput) for player `player`.
local function read_action(name, player)
	local x, y, kind = engine.input_read(name, player)
	if kind == "vector" then
		return vector.create(x, y, 0)
	end
	return x
end

-- Callbacks on actions: { action, phase, fn, owner (a script instance, or nil), active }.
local handlers = {}

-- An Input.on listener: `stop()` and it's called no more.
local InputListener = {}
InputListener.__index = InputListener
function InputListener:stop()
	self.active = false
end
-- Called when an interactive rebind ends.
local rebind_done = nil

local function matches(handler_action, event_action)
	local h = string.lower(handler_action)
	local e = string.lower(event_action)
	if h == e then
		return true
	end
	-- "Jump" matches "Gameplay/Jump".
	local slash = string.find(e, "/", 1, true)
	return slash ~= nil and string.sub(e, slash + 1) == h
end

local function player_object(n)
	return {
		read = function(name)
			return read_action(name, n)
		end,
		pressed = function(name)
			return engine.input_state(name, n, "pressed")
		end,
		released = function(name)
			return engine.input_state(name, n, "released")
		end,
		held = function(name)
			return engine.input_state(name, n, "held")
		end,
		scheme = function()
			return engine.input_scheme(n)
		end,
		number = n,
	}
end

api.Input = {
	-- Actions, player 1's.
	read = function(name)
		return read_action(name, 1)
	end,
	pressed = function(name)
		return engine.input_state(name, 1, "pressed")
	end,
	released = function(name)
		return engine.input_state(name, 1, "released")
	end,
	held = function(name)
		return engine.input_state(name, 1, "held")
	end,
	-- Calls fn(value, context) when the action is performed (or "started", "canceled"),
	-- until the listener it returns is stopped.
	on = function(name, fn, phase)
		local h = setmetatable({ action = name, phase = phase or "performed", fn = fn, active = true }, InputListener)
		table.insert(handlers, h)
		return h
	end,
	enable_map = function(name)
		return engine.input_map(name, "enable")
	end,
	disable_map = function(name)
		return engine.input_map(name, "disable")
	end,
	switch_map = function(name)
		return engine.input_map(name, "switch")
	end,
	map_enabled = function(name)
		return engine.input_map(name, "query")
	end,
	-- "Keyboard&Mouse" or "Gamepad": what player 1 is using now.
	scheme = function()
		return engine.input_scheme(1)
	end,
	player = function(n)
		return player_object(n or 1)
	end,
	players = function()
		return engine.input_players()
	end,
	-- Bindings, counted from 1; `part` for composites ("up", "positive"…).
	binding = function(name, index, part)
		return engine.input_binding(name, index or 1, part, false)
	end,
	binding_name = function(name, index, part)
		return engine.input_binding(name, index or 1, part, true)
	end,
	rebind = function(name, index, path, part)
		return engine.input_rebind(name, index or 1, path, part)
	end,
	-- The next control pressed becomes the binding (Escape cancels); done(path or nil).
	start_rebind = function(name, index, done, part)
		rebind_done = done
		return engine.input_start_rebind(name, index or 1, part)
	end,
	cancel_rebind = function()
		rebind_done = nil
		engine.input_cancel_rebind()
	end,
	rebinding = function()
		return engine.input_rebinding()
	end,
	reset_bindings = function(name)
		engine.input_reset(name)
	end,
	-- Devices, directly.
	key = function(name)
		return engine.key(name, "down")
	end,
	key_pressed = function(name)
		return engine.key(name, "pressed")
	end,
	key_released = function(name)
		return engine.key(name, "released")
	end,
	mouse_button = function(n)
		return engine.mouse_button(n or 0)
	end,
	mouse_position = function()
		return engine.mouse_position()
	end,
	mouse_delta = function()
		return engine.mouse_delta()
	end,
	mouse_wheel = function()
		return engine.mouse_wheel()
	end,
	gamepad_button = function(name, pad)
		return engine.gamepad_button(name, "down", pad)
	end,
	gamepad_button_pressed = function(name, pad)
		return engine.gamepad_button(name, "pressed", pad)
	end,
	gamepad_axis = function(name, pad)
		return engine.gamepad_axis(name, pad)
	end,
	gamepad_connected = function(pad)
		return engine.gamepad_connected(pad)
	end,
	-- A gamepad shaking: its strong (low) and weak (high) motors, 0 to 1, for `seconds`
	-- (0.1 by default: asked each frame, it goes on). 0, 0 stops it.
	rumble = function(strong, weak, seconds, pad)
		engine.gamepad_rumble(strong, weak, seconds, pad)
	end,
}

-- What happened to actions this frame, from Rust: runs the callbacks.
function api.dispatch_input(events)
	for _, ev in ipairs(events) do
		if ev.phase == "rebound" then
			local done = rebind_done
			rebind_done = nil
			if done then
				-- Its error is the script's, not the frame's: the rest still runs.
				local ok, err = pcall(done, ev.path)
				if not ok then
					engine.log("error", tostring(err))
				end
			end
		else
			-- A 2D action's value is a vector, even when it lies along x.
			local value = if ev.kind == "vector" then vector.create(ev.x, ev.y, 0) else ev.x
			local context = { action = ev.action, phase = ev.phase, player = ev.player }
			local keep = {}
			for _, h in ipairs(handlers) do
				local alive = h.active and (h.owner == nil or instance_alive(h.owner))
				if alive then
					table.insert(keep, h)
					if h.phase == ev.phase and matches(h.action, ev.action) then
						-- Each callback has the whole time a script call has.
						engine.rearm()
						local ok, err = pcall(h.fn, value, context)
						if not ok then
							engine.log("error", tostring(err))
						end
					end
				end
			end
			handlers = keep
		end
	end
end

api.Log = {
	info = function(...)
		engine.log("info", show(...))
	end,
	warn = function(...)
		engine.log("warn", show(...))
	end,
	error = function(...)
		engine.log("error", show(...))
	end,
}

-- The project's graphics settings (Project Settings > Graphics): set by the host, changed by
-- scripts (an options menu), read back by the host after the frame.
local graphics = {
	render_scale = 1,
	upscaler = "Bilinear",
	sharpness = 0.6,
	shadows = "Medium",
	shadow_distance = 60,
	shadow_cascades = 3,
	cascade_split = 0.7,
	shadow_filtering = "PerLight",
	shadow_softness = 1,
	texture_quality = "High",
	reflection_probes = true,
	occlusion_culling = true,
	order_independent_transparency = false,
	vsync = false,
	frame_generation = "Off",
	hdr_output = "Off",
	paper_white = 200,
	peak_brightness = 0,
	ray_tracing = false,
}
local graphics_changed = false
local graphics_choices = {
	upscaler = { "Point", "Bilinear", "DittoSR" },
	shadows = { "Off", "Low", "Medium", "High" },
	shadow_filtering = { "PerLight", "Hard", "Soft", "PCSS" },
	frame_generation = { "Off", "2x", "3x", "4x", "Auto" },
	hdr_output = { "Off", "On", "Auto" },
	texture_quality = { "VeryLow", "Low", "Medium", "High" },
}
api.set_graphics = function(t)
	for k, v in t do
		graphics[k] = v
	end
	graphics_changed = false
end
api.take_graphics = function()
	if not graphics_changed then
		return nil
	end
	graphics_changed = false
	local copy = {}
	for k, v in graphics do
		copy[k] = v
	end
	return copy
end
-- The scene's own lighting: its sky, ambient light, reflections and fog, read and changed
-- while the game runs (`Lighting.fog = false`, `Lighting.sky = "Gradient"`).
api.Lighting = setmetatable({}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		return engine.lighting("get", k)
	end,
	__newindex = function(_, k, v)
		if not engine.lighting("set", k, asset_guid(v)) then
			error(`Lighting.{tostring(k)} can't be set to {tostring(v)}`, 2)
		end
	end,
})

api.Graphics = setmetatable({}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "hdr_supported" then
			return engine.window_get("hdr")
		end
		return graphics[k]
	end,
	__newindex = function(_, k, v)
		local old = graphics[k]
		if k == "hdr_supported" then
			error("Graphics.hdr_supported can't be changed", 2)
		end
		if old == nil then
			error(`Graphics has no setting "{tostring(k)}"`, 2)
		end
		local choices = graphics_choices[k]
		if choices then
			if not table.find(choices, v) then
				error(`Graphics.{k} must be one of: {table.concat(choices, ", ")}`, 2)
			end
		elseif type(v) ~= type(old) then
			error(`Graphics.{k} must be a {type(old)}`, 2)
		elseif type(v) == "number" and not (v > -math.huge and v < math.huge) then
			error(`Graphics.{k} must be a finite number`, 2)
		end
		if k == "render_scale" then
			v = math.clamp(v, 0.25, 1)
		elseif k == "sharpness" then
			v = math.clamp(v, 0, 1)
		elseif k == "shadow_distance" then
			v = math.max(v, 1)
		elseif k == "paper_white" then
			v = math.clamp(v, 10, 10000)
		elseif k == "peak_brightness" then
			v = math.clamp(v, 0, 10000)
		end
		graphics[k] = v
		graphics_changed = true
	end,
})

-- The project's layer names (Project Settings > Tags and Layers), set by the host.
local layer_names = {}
-- Layers named by Layers.mask that there are none of: said once.
local warned_layers = {}
api.set_layer_names = function(names)
	layer_names = names
end
api.Layers = {
	-- Layer `n`'s name ("Water"), or nil if it has none.
	name = function(n)
		local s = layer_names[n + 1]
		if s == nil or s == "" then
			return nil
		end
		return s
	end,
	-- The layer named `name`, or nil.
	index = function(name)
		for i, s in ipairs(layer_names) do
			if s ~= "" and s == name then
				return i - 1
			end
		end
		return nil
	end,
	-- A mask of the layers named, for when something filters by layer.
	mask = function(...)
		local m = 0
		for _, name in ipairs({ ... }) do
			local found = false
			for i, s in ipairs(layer_names) do
				if s ~= "" and s == name then
					m = bit32.bor(m, bit32.lshift(1, i - 1))
					found = true
				end
			end
			if not found and not warned_layers[name] then
				warned_layers[name] = true
				engine.log("warn", `Layers.mask: there's no layer "{tostring(name)}" (Project Settings > Tags and Layers): it's left out`)
			end
		end
		return m
	end,
}

api.Scene = {
	find = function(name)
		return wrap(engine.find(name))
	end,
	find_all = function(name)
		local out = {}
		for i, id in ipairs(engine.find_all(name)) do
			out[i] = make_entity(id)
		end
		return out
	end,
	-- The first entity tagged `tag`, and all of them.
	find_with_tag = function(tag)
		return wrap(engine.find_with_tag(tag)[1])
	end,
	find_all_with_tag = function(tag)
		local out = {}
		for i, id in ipairs(engine.find_with_tag(tag)) do
			out[i] = make_entity(id)
		end
		return out
	end,
	spawn = function(name, mesh)
		return wrap(engine.spawn(name or "Entity", mesh))
	end,
	-- A copy of a prefab (a field set in the inspector), optionally placed and turned, and
	-- under `parent` (then where it's placed is the parent's own space). Its scripts are
	-- there at once (get_component finds them; they wake up with this frame's others).
	instantiate = function(prefab, position, rotation, parent)
		if prefab == nil then
			error("Scene.instantiate needs a prefab (set the field in the inspector)", 2)
		end
		local id = engine.instantiate(prefab.guid, position, rotation, parent and parent.id)
		if id == nil then
			return nil
		end
		for _, spec in ipairs(engine.script_specs(id)) do
			local c = classes_by_guid[spec.guid]
			if c then
				local inst = api.instance(c.class, spec.id, spec.fields, spec.slot, c.name)
				table.insert(added, { inst = inst, class = c.class, id = spec.id, slot = spec.slot, guid = spec.guid, name = c.name })
			end
		end
		return wrap(id)
	end,
	-- A copy of an entity and what's under it, scripts and all (their fields as they are now),
	-- placed right after it, or at `position` / under `parent`.
	clone = function(entity, position, rotation, parent)
		if entity == nil then
			error("Scene.clone needs an entity", 2)
		end
		local id = engine.clone_entity(entity.id, position, rotation, parent and parent.id)
		if id == nil then
			return nil
		end
		local from = engine.subtree_ids(entity.id)
		local to = engine.subtree_ids(id)
		for _, spec in ipairs(engine.script_specs(id)) do
			local c = classes_by_guid[spec.guid]
			if c then
				local inst = api.instance(c.class, spec.id, spec.fields, spec.slot, c.name)
				-- The original's plain values as they are now (numbers, text, vectors…).
				local k = table.find(to, spec.id)
				local original = k and registry[from[k]] and registry[from[k]][c.name]
				if original then
					for key, v in pairs(original) do
						local t = type(v)
						if type(key) == "string" and string.sub(key, 1, 1) ~= "_"
							and (t == "number" or t == "boolean" or t == "string" or t == "vector")
						then
							rawset(inst, key, v)
						end
					end
				end
				table.insert(added, { inst = inst, class = c.class, id = spec.id, slot = spec.slot, guid = spec.guid, name = c.name })
			end
		end
		return wrap(id)
	end,
	-- The first instance of a script (by its name) on an active entity, in hierarchy order;
	-- all of them.
	-- (Asked of the entities with that script, not of every entity in the scene.)
	find_object = function(name)
		local first = engine.order_active(scripted(name))[1]
		return if first then registry[first][name] else nil
	end,
	find_objects = function(name)
		local out = {}
		for _, id in engine.order_active(scripted(name)) do
			table.insert(out, registry[id][name])
		end
		return out
	end,
	-- Active entities with a built-in component ("Light", "Rigid Body"…).
	find_with_component = function(name)
		local out = {}
		for _, id in engine.walk_ids() do
			if engine.has_component(id, name) then
				table.insert(out, make_entity(id))
			end
		end
		return out
	end,
	-- Removes an entity (and what's under it) at the end of the frame, or after `delay`.
	destroy = function(entity, delay)
		if entity ~= nil then
			engine.destroy(entity.id, delay)
		end
	end,
	-- Switches to another scene (by its name) once this frame ends.
	load = function(name)
		engine.scene_load(name, false, false)
	end,
	-- Adds another scene's entities to this one, once this frame ends.
	load_additive = function(name)
		engine.scene_load(name, true, false)
	end,
	-- Loads a scene over the next frames: its progress, whether it's done, and whether it may
	-- take over once loaded (allow_activation).
	load_async = function(name, additive)
		local id = engine.scene_load(name, additive == true, true)
		-- How it ended, kept once seen: the engine forgets loads that ended long ago.
		local ended = nil
		return setmetatable({}, {
			__index = function(_, k)
				if ended == nil and engine.load_op(id, "is_done", nil) then
					ended = {}
					for _, key in { "progress", "is_done", "error", "allow_activation" } do
						ended[key] = engine.load_op(id, key, nil)
					end
				end
				if ended then
					return ended[k]
				end
				return engine.load_op(id, k, nil)
			end,
			__newindex = function(_, k, v)
				if k ~= "allow_activation" then
					error(`a scene load's {tostring(k)} can't be set`, 2)
				end
				engine.load_op(id, k, v == true)
			end,
		})
	end,
	-- Takes away what a scene loaded on top of this one brought.
	unload = function(name)
		return engine.scene_unload(name)
	end,
	-- The entity (its topmost parent, with everything under it) lives on when another scene
	-- is loaded.
	dont_destroy = function(entity)
		if entity ~= nil then
			engine.scene_dont_destroy(entity.id)
		end
	end,
	-- The scene playing, then those loaded on top of it.
	loaded = function()
		return engine.scene_names()
	end,
}
setmetatable(api.Scene, {
	__index = function(_, k)
		if k == "name" and not loading then
			return engine.scene_names()[1]
		end
		return nil
	end,
})

-- The game's view: its size in points (as Input.mouse_position counts), and the pointer:
-- locked (hidden, held in the middle, the mouse only turning things) and shown or not.
-- Lines to see what scripts compute: drawn over the editor's views while playing, for a
-- frame or `duration` seconds.
api.Debug = {
	draw_line = function(from, to, color, duration)
		engine.debug_draw("line", from, to, nil, nil, color, duration)
	end,
	draw_ray = function(origin, direction, color, duration)
		engine.debug_draw("ray", origin, direction, nil, nil, color, duration)
	end,
	draw_sphere = function(center, radius, color, duration)
		engine.debug_draw("sphere", center, radius, nil, nil, color, duration)
	end,
	draw_box = function(center, size, rotation, color, duration)
		engine.debug_draw("box", center, size, nil, rotation, color, duration)
	end,
	draw_capsule = function(point1, point2, radius, color, duration)
		engine.debug_draw("capsule", point1, point2, radius, nil, color, duration)
	end,
}

-- The application: where it runs, what it is, quitting, the frame rate.
api.App = setmetatable({
	quit = function()
		engine.app_quit()
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		return engine.app_get(k)
	end,
	__newindex = function(_, k, v)
		if k == "target_fps" then
			if type(v) ~= "number" then
				error("App.target_fps is a number (0: as fast as it can)", 2)
			end
			engine.app_set_fps(v)
		else
			error(`App.{tostring(k)} can't be changed`, 2)
		end
	end,
})

local window_keys = { fullscreen = true, resolution = true, dpi_scale = true, refresh_rate = true }

local cursor = { cursor_locked = false, cursor_visible = true }
api.cursor = function()
	return cursor.cursor_locked, cursor.cursor_visible
end
api.Screen = setmetatable({
	-- A window size (pixels); full screen or not, if said.
	set_resolution = function(width, height, fullscreen)
		engine.window_set(fullscreen, width, height)
	end,
	-- What the display can show.
	resolutions = function()
		return engine.window_get("resolutions")
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if cursor[k] ~= nil then
			return cursor[k]
		end
		if window_keys[k] then
			return engine.window_get(k)
		end
		local w, h = engine.screen_size()
		if k == "width" then
			return w
		elseif k == "height" then
			return h
		end
		return nil
	end,
	__newindex = function(_, k, v)
		if k == "fullscreen" then
			if type(v) ~= "boolean" then
				error("Screen.fullscreen is true or false", 2)
			end
			engine.window_set(v, nil, nil)
			return
		end
		if cursor[k] == nil then
			error(`Screen.{k} can't be changed`, 2)
		end
		if type(v) ~= "boolean" then
			error(`Screen.{k} is true or false`, 2)
		end
		cursor[k] = v
	end,
})

-- Cameras and the screen: the ray under a point of it (the pointer's), where a point of the
-- world shows. Through the main camera unless `camera` (an entity with one) is given.
api.Camera = {
	main = function()
		return wrap(engine.main_camera())
	end,
	screen_to_ray = function(x, y, camera)
		return engine.screen_to_ray(x, y, camera and camera.id)
	end,
	screen_to_world = function(x, y, depth, camera)
		return engine.screen_to_world(x, y, depth, camera and camera.id)
	end,
	world_to_screen = function(position, camera)
		return engine.world_to_screen(position, camera and camera.id)
	end,
}

api.print = function(...)
	engine.log("info", show(...))
end

-- How long a wait is: `default` when not given, none when negative or not a number (NaN).
local function wait_length(n, default)
	if n == nil then
		return default
	end
	if type(n) ~= "number" or n ~= n or n < 0 then
		return 0
	end
	return n
end

-- Coroutines: `wait(seconds)` and `wait_frames(n)` inside one, pausing the coroutine.
api.wait = function(seconds)
	if not coroutine.isyieldable() then
		error("wait() works inside a coroutine (self:start_coroutine)", 2)
	end
	coroutine.yield({ seconds = wait_length(seconds, 0) })
end

-- Seconds of real time, whatever the time scale (a pause menu, a slow-motion effect's end).
api.wait_realtime = function(seconds)
	if not coroutine.isyieldable() then
		error("wait_realtime() works inside a coroutine (self:start_coroutine)", 2)
	end
	coroutine.yield({ real_seconds = wait_length(seconds, 0) })
end

api.wait_frames = function(n)
	if not coroutine.isyieldable() then
		error("wait_frames() works inside a coroutine (self:start_coroutine)", 2)
	end
	coroutine.yield({ frames = wait_length(n, 1) })
end

local function resume(entry, ...)
	local ok, request = coroutine.resume(entry.co, ...)
	if not ok then
		entry.dead = true
		error(request, 0)
	end
	if coroutine.status(entry.co) == "dead" then
		entry.dead = true
		return
	end
	entry.wake_time = -1
	entry.wake_frame = -1
	entry.wake_real = -1
	if type(request) == "table" and request.seconds then
		entry.wake_time = engine.time + request.seconds
	elseif type(request) == "table" and request.real_seconds then
		entry.wake_real = engine.unscaled_time + request.real_seconds
	elseif type(request) == "table" and request.frames then
		entry.wake_frame = engine.frame + request.frames
	else
		entry.wake_frame = engine.frame + 1
	end
end

-- What every script instance can do besides its own functions.
local script_base = {}

function script_base:start_coroutine(fn, ...)
	local list = rawget(self, "__coroutines")
	if list == nil then
		list = {}
		rawset(self, "__coroutines", list)
	end
	local entry = { co = coroutine.create(fn), wake_time = -1, wake_frame = -1, wake_real = -1 }
	table.insert(list, entry)
	resume(entry, ...)
	return entry
end

function script_base:stop_coroutine(entry)
	if entry then
		entry.dead = true
	end
end

function script_base:stop_all_coroutines()
	-- Those the frame is stepping through now too (stopped from inside one).
	local list = rawget(self, "__coroutines")
	if list then
		for _, e in list do
			e.dead = true
		end
	end
	rawset(self, "__coroutines", {})
end

-- Calls a function (or a method, by name) after `delay` seconds, and every `every` seconds
-- after that if given.
function script_base:invoke(what, delay, every)
	return self:start_coroutine(function()
		api.wait(delay or 0)
		repeat
			if type(what) == "string" then
				self[what](self)
			else
				what(self)
			end
			if every then
				api.wait(every)
			end
		until not every
	end)
end

function script_base:get_component(name)
	return make_entity(rawget(self, "__id")):get_component(name)
end

-- Input.on for this script: the callback goes when the script does (its entity destroyed or
-- left behind by a scene change, the script removed), or its listener is stopped.
function script_base:on_input(name, fn, phase)
	local h = setmetatable({
		action = name,
		phase = phase or "performed",
		fn = function(value, context)
			fn(self, value, context)
		end,
		owner = self,
		active = true,
	}, InputListener)
	table.insert(handlers, h)
	return h
end

-- Runs the instance's coroutines that are due.
function api.step_coroutines(inst)
	local list = rawget(inst, "__coroutines")
	if list == nil then
		return
	end
	local n = #list
	local keep = {}
	for i = 1, n do
		local e = list[i]
		if not e.dead then
			local due = (e.wake_time >= 0 and engine.time >= e.wake_time)
				or (e.wake_real >= 0 and engine.unscaled_time >= e.wake_real)
				or (e.wake_frame >= 0 and engine.frame >= e.wake_frame)
			if due then
				resume(e)
			end
			if not e.dead then
				table.insert(keep, e)
			end
		end
	end
	-- Started while these ran.
	local now = rawget(inst, "__coroutines")
	if now == list then
		for i = n + 1, #list do
			table.insert(keep, list[i])
		end
		rawset(inst, "__coroutines", keep)
	end
end

-- An entity a field points at.
function api.entity_ref(id)
	return make_entity(id)
end

-- A hit from Rust ({id, point, normal, distance}) with its entity.
local function as_hit(h)
	if h == nil then
		return nil
	end
	-- The engine's table made the hit (no second one).
	h.entity = make_entity(h.id)
	h.id = nil
	return h
end

local function as_entities(ids)
	local out = {}
	for i, id in ids do
		out[i] = make_entity(id)
	end
	return out
end

-- What a collision callback receives.
function api.collision(id, point, normal, impulse, relative_velocity)
	return {
		entity = make_entity(id),
		point = point,
		normal = normal,
		impulse = impulse or 0,
		relative_velocity = relative_velocity or vector.zero,
	}
end

-- Physics queries: rays, shapes and overlaps, by layer mask (Layers.mask; all when nil).
local function layer_number(l)
	if type(l) == "number" then
		return l
	end
	local n = api.Layers.index(l)
	if n == nil then
		error(`there's no layer named "{tostring(l)}"`, 3)
	end
	return n
end

-- The ground: the terrains side by side as one.
api.Terrain = table.freeze({
	height_at = function(x, z)
		return engine.terrain_height(x, z)
	end,
	normal_at = function(x, z)
		return engine.terrain_normal(x, z)
	end,
	weights_at = function(x, z)
		return engine.terrain_weights(x, z)
	end,
	raycast = function(origin, direction, max_distance)
		local h = engine.terrain_raycast(origin, direction, max_distance)
		if h == nil then
			return nil
		end
		return { entity = make_entity(h.id), point = h.point, distance = h.distance }
	end,
	raise = function(position, radius, amount, falloff)
		return engine.terrain_brush("raise", position, radius, amount, nil, falloff)
	end,
	lower = function(position, radius, amount, falloff)
		return engine.terrain_brush("raise", position, radius, -amount, nil, falloff)
	end,
	flatten = function(position, radius, height, strength, falloff)
		return engine.terrain_brush("flatten", position, radius, height, strength, falloff)
	end,
	smooth = function(position, radius, strength, falloff)
		return engine.terrain_brush("smooth", position, radius, strength, nil, falloff)
	end,
	noise = function(position, radius, amount, scale, falloff)
		return engine.terrain_brush("noise", position, radius, amount, scale, falloff)
	end,
	paint = function(position, radius, layer, strength, falloff)
		return engine.terrain_brush("paint", position, radius, layer, strength, falloff)
	end,
})

-- The scene's navmesh: paths across it, points on it.
api.Navigation = table.freeze({
	-- Whether the scene has a navmesh (loaded).
	is_ready = function()
		return engine.nav_ready()
	end,
	-- The corners of the shortest path from one point to another (both taken to the
	-- navmesh), and whether it gets there; nil if either is nowhere near it.
	path = function(from, to)
		return engine.nav_path(from, to)
	end,
	-- The point of the navmesh nearest a point (within `reach` of it), or nil.
	nearest = function(point, reach)
		return engine.nav_nearest(point, reach)
	end,
	-- Whether a straight walk along the ground from one point to another is clear: nil if
	-- it is, else where it meets the edge of the walkable ground ({position, normal,
	-- distance}).
	raycast = function(from, to)
		return engine.nav_raycast(from, to)
	end,
	-- A random point of the navmesh (within `radius` of `around`, when given).
	random_point = function(around, radius)
		return engine.nav_random_point(around, radius, math.random())
	end,
})

api.Physics = setmetatable({
	raycast = function(origin, direction, max_distance, mask, hit_triggers)
		return as_hit(engine.physics_raycast(origin, direction, max_distance, mask, hit_triggers, false))
	end,
	raycast_all = function(origin, direction, max_distance, mask, hit_triggers)
		local out = {}
		for i, h in engine.physics_raycast(origin, direction, max_distance, mask, hit_triggers, true) do
			out[i] = as_hit(h)
		end
		return out
	end,
	-- Many rays at once (worked out on the worker threads when there are many): what each
	-- meets, or false, in the same order.
	raycast_batch = function(origins, directions, max_distance, mask, hit_triggers)
		local out = engine.physics_raycast_batch(origins, directions, max_distance, mask, hit_triggers)
		for i, h in out do
			if h then
				out[i] = as_hit(h)
			end
		end
		return out
	end,
	spherecast = function(origin, radius, direction, max_distance, mask, hit_triggers)
		return as_hit(engine.physics_spherecast(origin, radius, direction, max_distance, mask, hit_triggers))
	end,
	overlap_sphere = function(center, radius, mask, hit_triggers)
		return as_entities(engine.physics_overlap("sphere", center, radius, nil, mask, hit_triggers))
	end,
	overlap_box = function(center, half_size, rotation, mask, hit_triggers)
		return as_entities(engine.physics_shape("overlap", "box", center, half_size, rotation, nil, nil, mask, hit_triggers))
	end,
	overlap_capsule = function(point1, point2, radius, mask, hit_triggers)
		return as_entities(engine.physics_shape("overlap", "capsule", point1, point2, radius, nil, nil, mask, hit_triggers))
	end,
	boxcast = function(center, half_size, direction, rotation, max_distance, mask, hit_triggers)
		return as_hit(engine.physics_shape("cast", "box", center, half_size, rotation, direction, max_distance, mask, hit_triggers))
	end,
	capsulecast = function(point1, point2, radius, direction, max_distance, mask, hit_triggers)
		return as_hit(engine.physics_shape("cast", "capsule", point1, point2, radius, direction, max_distance, mask, hit_triggers))
	end,
	-- The first thing between two points.
	linecast = function(from, to, mask, hit_triggers)
		local d = to - from
		local len = vector.magnitude(d)
		if len <= 0 then
			return nil
		end
		return as_hit(engine.physics_raycast(from, d, len, mask, hit_triggers, false))
	end,
	check_sphere = function(center, radius, mask, hit_triggers)
		return engine.physics_shape("check", "sphere", center, radius, nil, nil, nil, mask, hit_triggers)
	end,
	check_box = function(center, half_size, rotation, mask, hit_triggers)
		return engine.physics_shape("check", "box", center, half_size, rotation, nil, nil, mask, hit_triggers)
	end,
	check_capsule = function(point1, point2, radius, mask, hit_triggers)
		return engine.physics_shape("check", "capsule", point1, point2, radius, nil, nil, mask, hit_triggers)
	end,
	-- Two entities' colliders pass through each other (or touch again with `false`).
	ignore_collision = function(a, b, ignore)
		if a and b then
			engine.physics_ignore(a.id, b.id, ignore ~= false)
		end
	end,
	is_ignoring = function(a, b)
		return a ~= nil and b ~= nil and engine.physics_ignore(a.id, b.id, nil)
	end,
	-- The entity's Joint: its hinge's angle or slider's distance, and what it held with.
	joint_position = function(entity)
		if entity == nil then
			return nil
		end
		local at = engine.physics_joint(entity.id)
		return at
	end,
	joint_force = function(entity)
		if entity == nil then
			return 0, 0
		end
		local _, force, torque = engine.physics_joint(entity.id)
		return force, torque
	end,
	-- Layers by name or number.
	ignore_layer_collision = function(a, b, ignore)
		engine.physics_layers(layer_number(a), layer_number(b), ignore == false)
	end,
	layers_collide = function(a, b)
		return engine.physics_layers(layer_number(a), layer_number(b), nil)
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "gravity" then
			return engine.physics_gravity(nil)
		end
		return nil
	end,
	__newindex = function(_, k, v)
		if k == "gravity" then
			engine.physics_gravity(v)
		else
			error(`Physics has no setting "{tostring(k)}"`, 2)
		end
	end,
})

-- Sounds that aren't an entity's: one-shots, here or at a point, and the game's volume.
api.Audio = setmetatable({
	play_clip = function(clip, volume, pitch, params)
		engine.audio_one_shot(nil, clip_guid(clip), nil, volume, pitch, params)
	end,
	play_clip_at = function(clip, position, volume, pitch, params)
		engine.audio_one_shot(nil, clip_guid(clip), position, volume, pitch, params)
	end,
	-- A bus's filter: "lowpass" (muffled) or "highpass" (thin), at `cutoff` hertz, reached
	-- over `duration` seconds.
	set_bus_filter = function(bus, kind, cutoff, duration, resonance)
		engine.audio_bus_effect(bus, kind, cutoff, resonance, nil, duration)
	end,
	clear_bus_filter = function(bus, duration)
		engine.audio_bus_effect(bus, "off", nil, nil, nil, duration)
	end,
	-- A bus's reverb: how much is heard (0 to 1), how big the room (0 to 1), how dull its
	-- echoes (0 to 1), reached over `duration` seconds.
	set_bus_reverb = function(bus, mix, room, damping, duration)
		engine.audio_bus_effect(bus, "reverb", mix, room, damping, duration)
	end,
	-- A bus's volume (effects, music, voice, interface), reached over `duration` seconds.
	set_bus_volume = function(bus, volume, duration)
		engine.audio_bus(bus, volume, duration)
	end,
	get_bus_volume = function(bus)
		return engine.audio_bus(bus)
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "volume" then
			return engine.audio_volume(nil)
		end
		return nil
	end,
	__newindex = function(_, k, v)
		if k == "volume" then
			engine.audio_volume(v)
		else
			error(`Audio has no setting "{tostring(k)}"`, 2)
		end
	end,
})

-- Data files: JSON, CSV and text from the project's assets, by field or by path.
local function data_key(file)
	if type(file) == "table" and file.guid then
		return file.guid
	end
	if type(file) ~= "string" then
		error("a data file is a DataFile() field or a path under Assets/", 3)
	end
	return file
end
api.Data = {
	text = function(file)
		return engine.data_text(data_key(file))
	end,
	json = function(file)
		return engine.data_json(data_key(file))
	end,
	csv = function(file, header)
		return engine.data_csv(data_key(file), header)
	end,
	parse_json = function(text)
		return engine.parse_json(text)
	end,
	to_json = function(value, pretty)
		return engine.to_json(value, pretty)
	end,
	parse_csv = function(text, header)
		return engine.parse_csv(text, header)
	end,
}

-- Saved games: values kept between sessions, by key, in named slots.
api.Save = setmetatable({
	get = function(key, default)
		return engine.save_get(key, default)
	end,
	set = function(key, value)
		engine.save_set(key, value)
	end,
	has = function(key)
		return engine.save_has(key)
	end,
	delete = function(key)
		return engine.save_delete(key)
	end,
	clear = function()
		engine.save_clear()
	end,
	keys = function()
		return engine.save_keys()
	end,
	write = function()
		engine.save_write()
	end,
	slots = function()
		return engine.save_slots()
	end,
	delete_slot = function(name)
		engine.save_delete_slot(name)
	end,
}, {
	__index = function(_, k)
		if k == "slot" then
			return engine.save_slot(nil)
		end
		return nil
	end,
	__newindex = function(_, k, v)
		if k == "slot" then
			engine.save_slot(v)
		else
			error(`Save has no setting "{tostring(k)}"`, 2)
		end
	end,
})

-- An asset a field points at (a prefab, a texture…).
function api.asset_ref(guid)
	return setmetatable({ guid = guid }, {
		__tostring = function()
			return "Asset(" .. guid .. ")"
		end,
	})
end

-- A class Rust loaded, so add_component can make instances of it.
function api.set_lazy_class(name, guid, fn)
	if classes[name] == nil then
		lazy_classes[name] = { guid = guid, fn = fn }
	end
end

-- Another scene took over with nothing living on: every class is forgotten, to be loaded
-- again (the new scene's) as on a first load.
function api.forget_classes()
	classes = {}
	class_guids = {}
	classes_by_guid = {}
	lazy_classes = {}
end

function api.register_class(name, guid, class)
	classes[name] = class
	class_guids[name] = guid
	classes_by_guid[guid] = { class = class, name = name }
end

-- The scripts add_component made this frame.
function api.take_added()
	local out = added
	added = {}
	return out
end

-- An entity is gone: its scripts can't be found any more, their callbacks go, and so do the
-- functions its interface element was made with.
function api.forget(id)
	local list = instances_of[id]
	if list then
		for _, inst in list do
			rawset(inst, "__gone", true)
		end
	end
	instances_of[id] = nil
	registry[id] = nil
	ui_handlers[id] = nil
	for _, known in kept_handles do
		known[id] = nil
	end
end

-- What each instance has: its entity and its components, by name.
local handles = {
	entity = make_entity,
	transform = make_transform,
	rigidbody = make_rigidbody,
	renderer = make_renderer,
	line = make_line,
	wheel = make_wheel,
	agent = make_agent,
	post_volume = make_volume,
	spline = make_spline,
	trail = make_trail,
	character = make_character,
	audio = make_audio,
	animation = make_animation,
	animator = make_animator,
	particles = make_particles,
}

-- Reads go to the script's table (declared fields giving their default), then to what every
-- script can do; `enabled` is the script's checkbox. The entity and its components
-- (self.transform, self.spline…) are made the first time they're read and kept in the
-- instance, unless the script declares that name itself: its field
-- (`LapTimer.spline = DataFile()`) or its own value wins.
local function metatable_for(class, id, slot)
	return {
		__index = function(t, k)
			if k == "enabled" then
				return engine.slot_enabled(id, slot)
			end
			local make = handles[k]
			if make ~= nil and rawget(class, k) == nil then
				local h = make(id)
				rawset(t, k, h)
				return h
			end
			local v = class[k]
			if v ~= nil then
				if is_field(v) then
					return default_of(v)
				end
				return v
			end
			return script_base[k]
		end,
		__newindex = function(t, k, v)
			if k == "enabled" then
				engine.set_slot_enabled(id, slot, v)
			else
				rawset(t, k, v)
			end
		end,
	}
end

-- An instance of a script on an entity: its fields over the script's table.
function api.instance(class, id, fields, slot, name)
	local inst = {}
	for k, v in pairs(class) do
		if is_field(v) and v.kind == "list" then
			inst[k] = {}
		end
	end
	for k, v in pairs(fields) do
		-- A whole number's field (`integer = true`) reads whole, whatever the scene kept.
		local f = rawget(class, k)
		if type(v) == "number" and is_field(f) and f.integer then
			v = math.round(v)
		end
		inst[k] = v
	end
	rawset(inst, "__slot", slot or 0)
	rawset(inst, "__id", id)
	setmetatable(inst, metatable_for(class, id, slot or 0))
	instances_of[id] = instances_of[id] or {}
	table.insert(instances_of[id], inst)
	if name then
		registry[id] = registry[id] or {}
		registry[id][name] = inst
	end
	return inst
end

-- ---- Meshes and textures made by scripts ----

-- A colour as given: a vector, or a field's declaration (`Color(1, 0, 0)`).
local function color_of(c)
	if is_field(c) then
		return c.default
	end
	return c
end

local GeneratedMesh = {}
GeneratedMesh.__index = GeneratedMesh
function GeneratedMesh:set(data)
	engine.mesh_set(self.guid, data)
end
function GeneratedMesh:get()
	return engine.mesh_get(self.guid)
end
function GeneratedMesh:destroy()
	engine.generated_remove(self.guid)
end
-- Changes, each done to the mesh itself (what draws it shows it from the next frame), each
-- giving the mesh back so they chain: `Mesh.box():transform(…):project_uvs()`.
function GeneratedMesh:transform(position, rotation, scale)
	engine.mesh_edit(self.guid, "transform", { position = position, rotation = rotation, scale = scale })
	return self
end
function GeneratedMesh:recalculate_normals(angle)
	engine.mesh_edit(self.guid, "normals", { angle = angle })
	return self
end
function GeneratedMesh:flip()
	engine.mesh_edit(self.guid, "flip", nil)
	return self
end
function GeneratedMesh:project_uvs(options)
	engine.mesh_edit(self.guid, "project_uvs", options)
	return self
end
function GeneratedMesh:transform_uvs(options)
	engine.mesh_edit(self.guid, "transform_uvs", options)
	return self
end
function GeneratedMesh:unwrap_lightmap()
	engine.mesh_edit(self.guid, "unwrap", nil)
	return self
end
function GeneratedMesh:paint(color, alpha)
	engine.mesh_edit(self.guid, "paint", { color = color_of(color), alpha = alpha })
	return self
end
function GeneratedMesh:copy()
	return setmetatable({ guid = engine.mesh_copy(self.guid) }, GeneratedMesh)
end
function GeneratedMesh:bounds()
	return engine.mesh_info(self.guid)
end
-- Saved as a model of one part (see Model.save).
function GeneratedMesh:save(path, options)
	local part = table.clone(options or {})
	part.mesh = self
	return api.Model.save(path, { part })
end
GeneratedMesh.__tostring = function(m)
	return "Mesh(" .. m.guid .. ")"
end


local GeneratedTexture = {}
GeneratedTexture.__index = GeneratedTexture
function GeneratedTexture:set_pixel(x, y, color, alpha)
	engine.texture_pixel(self.guid, x, y, color_of(color), alpha)
end
function GeneratedTexture:get_pixel(x, y)
	return engine.texture_pixel(self.guid, x, y, nil, nil)
end
function GeneratedTexture:fill(color, alpha)
	engine.texture_fill(self.guid, color_of(color), alpha)
end
function GeneratedTexture:set_pixels(colors, alphas)
	local list = table.create(#colors)
	for i, c in ipairs(colors) do
		list[i] = color_of(c)
	end
	engine.texture_set_pixels(self.guid, list, alphas)
end
-- What was drawn into it, shown from the next frame on.
function GeneratedTexture:apply()
	engine.texture_apply(self.guid, self.filter, self.wrap)
end
function GeneratedTexture:destroy()
	engine.generated_remove(self.guid)
end
-- Saved into the project as a PNG (in the editor and from the command line).
function GeneratedTexture:save(path, options)
	local kind = options and options.kind
	return engine.texture_save(self.guid, path, kind, self.filter, self.wrap)
end
GeneratedTexture.__tostring = function(t)
	return "Texture(" .. t.guid .. ")"
end

local function made_mesh(guid)
	return setmetatable({ guid = guid }, GeneratedMesh)
end

-- A part of a merge or a model: a mesh, or a table with one (`mesh`) and its placement.
local function mesh_part(p, what)
	if getmetatable(p) == GeneratedMesh then
		return { guid = p.guid }
	end
	if type(p) ~= "table" or getmetatable(p.mesh) ~= GeneratedMesh then
		error(what .. ": each part is a mesh, or a table with a mesh (`{ mesh = m, position = … }`)", 3)
	end
	local out = table.clone(p)
	out.guid = p.mesh.guid
	out.mesh = nil
	return out
end

-- `Mesh()` declares a field; `Mesh.create { … }` makes one, and so do the rest.
api.Mesh = setmetatable({
	create = function(data)
		local guid = engine.mesh_set(nil, data or {})
		return made_mesh(guid)
	end,
	box = function(options)
		return made_mesh(engine.mesh_make("box", nil, nil, options))
	end,
	plane = function(options)
		return made_mesh(engine.mesh_make("plane", nil, nil, options))
	end,
	sphere = function(options)
		return made_mesh(engine.mesh_make("sphere", nil, nil, options))
	end,
	cylinder = function(options)
		return made_mesh(engine.mesh_make("cylinder", nil, nil, options))
	end,
	torus = function(options)
		return made_mesh(engine.mesh_make("torus", nil, nil, options))
	end,
	extrude = function(shape, options)
		return made_mesh(engine.mesh_make("extrude", shape, nil, options))
	end,
	lathe = function(profile, options)
		return made_mesh(engine.mesh_make("lathe", profile, nil, options))
	end,
	loft = function(rings, options)
		return made_mesh(engine.mesh_make("loft", rings, nil, options))
	end,
	sweep = function(profile, path, options)
		return made_mesh(engine.mesh_make("sweep", profile, path, options))
	end,
	merge = function(parts)
		local list = table.create(#parts)
		for i, p in ipairs(parts) do
			list[i] = mesh_part(p, "Mesh.merge")
		end
		return made_mesh(engine.mesh_merge(list))
	end,
}, {
	__call = function()
		return field("asset", nil, { asset = "mesh" })
	end,
})

-- Models saved into the project from meshes made here (in the editor and from the command
-- line): imported, placed and built like any other.
api.Model = {
	save = function(path, parts)
		local list = table.create(#parts)
		for i, p in ipairs(parts) do
			list[i] = mesh_part(p, "Model.save")
			if type(p) == "table" and getmetatable(p) ~= GeneratedMesh and type(p.material) == "table" then
				local m = table.clone(p.material)
				m.color = color_of(m.color)
				m.emission = color_of(m.emission)
				list[i].material = m
			end
		end
		return engine.model_save(path, list)
	end,
}

-- 2D outlines and paths for the shapes meshes are made from (points as vectors' x and y, or
-- x, y and z for paths).
local function arc_points(radius, from, to, segments, centre)
	local out = table.create(segments + 1)
	local c = centre or vector.zero
	for i = 0, segments do
		local a = math.rad(from + (to - from) * i / segments)
		out[i + 1] = c + vector.create(math.cos(a) * radius, math.sin(a) * radius, 0)
	end
	return out
end

api.Shape = {
	-- Counter-clockwise, its first point on +x.
	circle = function(radius, segments)
		local s = segments or 24
		local pts = arc_points(radius, 0, 360, s)
		table.remove(pts)
		return pts
	end,
	-- Centred, counter-clockwise from the bottom left.
	rect = function(width, height)
		local w, h = width / 2, height / 2
		return {
			vector.create(-w, -h, 0), vector.create(w, -h, 0),
			vector.create(w, h, 0), vector.create(-w, h, 0),
		}
	end,
	rounded_rect = function(width, height, radius, segments)
		local w, h = width / 2, height / 2
		local r = math.min(radius, w, h)
		local s = segments or 4
		local out = {}
		local corners = {
			{ vector.create(w - r, -h + r, 0), -90 },
			{ vector.create(w - r, h - r, 0), 0 },
			{ vector.create(-w + r, h - r, 0), 90 },
			{ vector.create(-w + r, -h + r, 0), 180 },
		}
		for _, c in ipairs(corners) do
			for _, p in ipairs(arc_points(r, c[2], c[2] + 90, s, c[1])) do
				table.insert(out, p)
			end
		end
		return out
	end,
	-- Points round an arc (degrees, anticlockwise from +x), both ends included.
	arc = function(radius, from, to, segments, centre)
		return arc_points(radius, from, to, segments or 16, centre)
	end,
	-- A smooth curve through the points (Catmull-Rom), `steps` points between each two;
	-- `loop`: it goes round.
	smooth = function(points, steps, loop)
		local n = #points
		local s = steps or 8
		local out = {}
		local function at(i)
			if loop then
				return points[((i - 1) % n) + 1]
			end
			return points[math.clamp(i, 1, n)]
		end
		local last = if loop then n else n - 1
		for i = 1, last do
			local p0, p1, p2, p3 = at(i - 1), at(i), at(i + 1), at(i + 2)
			for k = 0, s - 1 do
				local t = k / s
				local t2, t3 = t * t, t * t * t
				out[#out + 1] = 0.5 * ((2 * p1) + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t2 + (3 * p1 - p0 - 3 * p2 + p3) * t3)
			end
		end
		if not loop then
			out[#out + 1] = points[n]
		end
		return out
	end,
}

-- `Texture()` declares a field; `Texture.create(width, height)` makes one.
api.Texture = setmetatable({
	create = function(width, height, options)
		local guid = engine.texture_new(width, height)
		local t = setmetatable({ guid = guid, width = width, height = height }, GeneratedTexture)
		if options then
			t.filter = options.filter
			t.wrap = options.wrap
		end
		return t
	end,
}, {
	__call = function()
		return field("asset", nil, { asset = "texture" })
	end,
})

-- ---- Networking: HTTP requests and connections, answered in later frames ----

-- What's waiting for the network, by id: requests and connections.
local net_objects = {}

local function net_call(obj, name, ...)
	local f = rawget(obj, name)
	if f then
		engine.rearm()
		local ok, err = pcall(f, ...)
		if not ok then
			engine.log("error", tostring(err))
		end
	end
end

-- Waits (inside a coroutine) until `obj.done` or `obj.open`/`obj.closed`.
local function net_wait(obj, until_fn)
	if not coroutine.isyieldable() then
		error("wait() works inside a coroutine (self:start_coroutine)", 3)
	end
	while not until_fn(obj) do
		coroutine.yield({ frames = 1 })
	end
	return obj
end

local HttpRequest = {}
HttpRequest.__index = HttpRequest
function HttpRequest:wait()
	return net_wait(self, function(r)
		return r.done
	end)
end
function HttpRequest:json()
	if not self.body then
		return nil
	end
	return engine.parse_json(self.body)
end

local function http_request(options)
	if type(options) ~= "table" or type(options.url) ~= "string" then
		error("Http.request takes { url = ..., method, headers, body, timeout }", 3)
	end
	local body = options.body
	if type(body) == "table" then
		body = engine.to_json(body, false)
	end
	local headers = options.headers or {}
	if type(options.body) == "table" and headers["Content-Type"] == nil then
		headers = table.clone(headers)
		headers["Content-Type"] = "application/json"
	end
	local id = engine.net_http({
		url = options.url,
		method = options.method or "GET",
		headers = headers,
		body = body or "",
		timeout = options.timeout or 30,
	})
	local r = setmetatable({
		id = id,
		url = options.url,
		done = false,
		ok = false,
		status = 0,
		on_done = options.on_done,
	}, HttpRequest)
	net_objects[id] = r
	return r
end

api.Http = {
	request = function(options)
		return http_request(options)
	end,
	get = function(url, options)
		local o = table.clone(options or {})
		o.url = url
		o.method = "GET"
		return http_request(o)
	end,
	post = function(url, body, options)
		local o = table.clone(options or {})
		o.url = url
		o.method = "POST"
		o.body = body
		return http_request(o)
	end,
}

-- A connection: TCP, WebSocket or a WebRTC data channel (and a UDP socket, whose sends say
-- where to).
local Connection = {}
Connection.__index = Connection

function Connection:send(data, host, port)
	local to = nil
	if host ~= nil then
		to = tostring(host) .. ":" .. tostring(port or 0)
	end
	local ok, err = engine.net_send(self.id, tostring(data), false, to)
	if not ok then
		error(err, 2)
	end
end

function Connection:send_text(text)
	local ok, err = engine.net_send(self.id, tostring(text), true, nil)
	if not ok then
		error(err, 2)
	end
end

-- The next message (WebSocket, data channel, UDP: as sent; TCP: what has come so far), and
-- who sent it (UDP), or nil.
function Connection:receive()
	local m = table.remove(self._inbox, 1)
	if m == nil then
		return nil
	end
	return m.data, m.from
end

-- TCP: messages with their length in front (`send_message`), whole.
function Connection:send_message(data)
	data = tostring(data)
	self:send(string.pack(">I4", #data) .. data)
end

function Connection:receive_message()
	while true do
		local m = table.remove(self._inbox, 1)
		if m == nil then
			break
		end
		self._stream = self._stream .. m.data
	end
	if #self._stream < 4 then
		return nil
	end
	local n = string.unpack(">I4", self._stream)
	if #self._stream < 4 + n then
		return nil
	end
	local msg = string.sub(self._stream, 5, 4 + n)
	self._stream = string.sub(self._stream, 5 + n)
	return msg
end

function Connection:close()
	if not self.closed then
		self.closed = true
		self.open = false
		engine.net_close(self.id)
		net_objects[self.id] = nil
	end
end

function Connection:wait()
	return net_wait(self, function(c)
		return c.open or c.closed
	end)
end

-- WebRTC: the steps of agreeing a connection with the other peer, through a server of the
-- game's own (signals go out by `on_signal`).
function Connection:offer()
	local ok, err = engine.net_signal(self.id, "offer", "")
	if not ok then
		error(err, 2)
	end
end
function Connection:answer(offer)
	local ok, err = engine.net_signal(self.id, "answer", tostring(offer))
	if not ok then
		error(err, 2)
	end
end
function Connection:accept(answer)
	local ok, err = engine.net_signal(self.id, "accept", tostring(answer))
	if not ok then
		error(err, 2)
	end
end
function Connection:add_candidate(candidate)
	local ok, err = engine.net_signal(self.id, "candidate", tostring(candidate))
	if not ok then
		error(err, 2)
	end
end

local function new_connection(id, kind, address, options)
	local c = setmetatable({
		id = id,
		kind = kind,
		address = address,
		open = false,
		closed = false,
		_inbox = {},
		_stream = "",
	}, Connection)
	if options then
		for k, v in pairs(options) do
			c[k] = v
		end
	end
	net_objects[id] = c
	return c
end

local function net_open(kind, address, options, level)
	local id, err = engine.net_open(kind, address)
	if id == nil then
		error(err, level)
	end
	return new_connection(id, kind, address, options)
end

local Listener = {}
Listener.__index = Listener
function Listener:accept()
	return table.remove(self._pending, 1)
end
function Listener:close()
	if not self.closed then
		self.closed = true
		engine.net_close(self.id)
		net_objects[self.id] = nil
	end
end

api.Net = {
	tcp = function(host, port, options)
		return net_open("tcp", tostring(host) .. ":" .. tostring(port), options, 3)
	end,
	udp = function(port, options)
		return net_open("udp", tostring(port or 0), options, 3)
	end,
	websocket = function(url, options)
		return net_open("websocket", url, options, 3)
	end,
	peer = function(options)
		local config = ""
		if options and options.ice_servers then
			config = engine.to_json({ ice_servers = options.ice_servers }, false)
		end
		return net_open("webrtc", config, options, 3)
	end,
	listen = function(port, options)
		local id, err = engine.net_listen(port or 0)
		if id == nil then
			error(err, 2)
		end
		local l = setmetatable({ id = id, kind = "listener", open = false, closed = false, _pending = {} }, Listener)
		if options then
			for k, v in pairs(options) do
				l[k] = v
			end
		end
		net_objects[id] = l
		return l
	end,
}

-- What the network did since the last frame, from Rust: the objects' state and callbacks.
function api.dispatch_net()
	local events = engine.net_poll()
	for _, ev in ipairs(events) do
		local obj = net_objects[ev.id]
		if obj ~= nil then
			if ev.type == "response" then
				obj.done = true
				obj.ok = ev.ok
				obj.status = ev.status or 0
				obj.body = ev.body
				obj.headers = ev.headers or {}
				obj.error = ev.error
				net_objects[ev.id] = nil
				net_call(obj, "on_done", obj)
			elseif ev.type == "open" then
				obj.open = true
				obj.local_address = ev.address
				net_call(obj, "on_open", obj)
			elseif ev.type == "data" then
				if obj.on_message then
					net_call(obj, "on_message", ev.data, ev.from)
				else
					table.insert(obj._inbox, { data = ev.data, from = ev.from })
				end
			elseif ev.type == "accepted" then
				local c = new_connection(ev.conn, "tcp", ev.from, nil)
				c.open = true
				if obj.on_connection then
					net_call(obj, "on_connection", c)
				else
					table.insert(obj._pending, c)
				end
			elseif ev.type == "signal" then
				net_call(obj, "on_signal", ev.kind, ev.text)
			elseif ev.type == "closed" then
				obj.open = false
				obj.closed = true
				obj.error = ev.error
				net_objects[ev.id] = nil
				net_call(obj, "on_close", ev.error)
			end
		end
	end
end

-- The web page the game runs in: messages to and from its JavaScript (`umbara.send`,
-- `umbara.on`, `umbara.handle`). Listeners: { name, fn, owner (a script instance, or nil) }.
local page_listeners = {}
-- Messages that came with nobody listening for their name, kept for the first who does
-- (a page may speak before the scene's scripts have started).
local page_waiting = {}
local PAGE_WAITING_MAX = 64
-- Calls the page hasn't answered yet, by id.
local page_calls = {}

local PageListener = {}
PageListener.__index = PageListener
function PageListener:stop()
	self.active = false
end

local function page_listen(name, fn, owner)
	if type(name) ~= "string" or type(fn) ~= "function" then
		error("Page.on(name, fn): a message's name and the function that hears it", 3)
	end
	local listener = setmetatable({ name = name, fn = fn, owner = owner, active = true }, PageListener)
	table.insert(page_listeners, listener)
	-- What came before anyone listened.
	local waiting = page_waiting[name]
	if waiting then
		page_waiting[name] = nil
		for _, data in ipairs(waiting) do
			local ok, err = pcall(fn, data)
			if not ok then
				engine.log("error", tostring(err))
			end
		end
	end
	return listener
end

local PageCall = {}
PageCall.__index = PageCall
function PageCall:wait()
	return net_wait(self, function(c)
		return c.done
	end)
end

api.Page = setmetatable({
	send = function(name, data)
		if type(name) ~= "string" then
			error("Page.send(name, data): a message's name", 2)
		end
		engine.page_send(name, data)
	end,
	on = function(name, fn)
		return page_listen(name, fn, nil)
	end,
	call = function(name, data, options)
		if type(name) ~= "string" then
			error("Page.call(name, data): the name of a page's handler", 2)
		end
		local call = setmetatable({
			name = name,
			done = false,
			ok = false,
			on_done = options and options.on_done,
		}, PageCall)
		page_calls[engine.page_call(name, data)] = call
		return call
	end,
}, {
	__index = function(_, k)
		if loading then
			return nil
		end
		if k == "available" then
			return engine.page_url() ~= nil
		elseif k == "url" then
			return engine.page_url() or ""
		elseif k == "query" then
			return engine.page_query()
		end
		return nil
	end,
})

-- Page.on for this script: the function goes when the script does (its entity destroyed or
-- left behind by a scene change, the script removed).
function script_base:on_page(name, fn)
	return page_listen(name, function(data)
		fn(self, data)
	end, self)
end

-- What the page sent since the last frame, and its answers, from Rust.
function api.dispatch_page()
	local events = engine.page_poll()
	for _, ev in ipairs(events) do
		if ev.type == "message" then
			local heard = false
			local keep = {}
			for _, l in ipairs(page_listeners) do
				if l.active and (l.owner == nil or instance_alive(l.owner)) then
					table.insert(keep, l)
					if l.name == ev.name then
						heard = true
						engine.rearm()
						local ok, err = pcall(l.fn, ev.data)
						if not ok then
							engine.log("error", tostring(err))
						end
					end
				end
			end
			page_listeners = keep
			if not heard then
				local waiting = page_waiting[ev.name] or {}
				if #waiting < PAGE_WAITING_MAX then
					table.insert(waiting, ev.data)
				end
				page_waiting[ev.name] = waiting
			end
		elseif ev.type == "answer" then
			local call = page_calls[ev.id]
			if call then
				page_calls[ev.id] = nil
				call.done = true
				call.ok = ev.ok
				call.value = ev.value
				call.error = ev.error
				net_call(call, "on_done", call)
			end
		end
	end
end

-- After a script is edited while playing: its instances pick up the new functions.
function api.rebind(inst, class)
	setmetatable(inst, metatable_for(class, rawget(inst, "__id"), rawget(inst, "__slot") or 0))
end

-- UI: interface made from scripts. Each element is an entity with a UI Rect (and its
-- component: an image, a text, a line), under a canvas or another element, placed by an
-- anchor preset; the rest of `props` are its component's fields. And points for UI Lines.
local UI_ANCHORS = {
	top_left = { 0, 0 },
	top = { 0.5, 0 },
	top_right = { 1, 0 },
	left = { 0, 0.5 },
	center = { 0.5, 0.5 },
	right = { 1, 0.5 },
	bottom_left = { 0, 1 },
	bottom = { 0.5, 1 },
	bottom_right = { 1, 1 },
}
-- Stretched along an edge or across: anchors from, to; the pivot in the middle of the span.
local UI_STRETCH = {
	stretch = { { 0, 0 }, { 1, 1 } },
	stretch_top = { { 0, 0 }, { 1, 0 } },
	stretch_bottom = { { 0, 1 }, { 1, 1 } },
	stretch_left = { { 0, 0 }, { 0, 1 } },
	stretch_right = { { 1, 0 }, { 1, 1 } },
	stretch_horizontal = { { 0, 0.5 }, { 1, 0.5 } },
	stretch_vertical = { { 0.5, 0 }, { 0.5, 1 } },
}
local UI_RECT_KEYS = { name = true, anchor = true, pivot = true, position = true, size = true, effects = true }

local function ui_vec(x, y)
	return vector.create(x, y, 0)
end

-- Its UI Rect: the anchor (a preset's name; a point; { min = , max = }), the pivot (the
-- preset's point unless given), position and size (a stretched one's size is added to its
-- span, 0 unless given).
local function ui_place(id: number, props, size: vector, kind: string)
	local a = props.anchor or "center"
	local amin, amax, pivot, sz = nil, nil, nil, size
	if type(a) == "string" then
		local p = UI_ANCHORS[a]
		local s = UI_STRETCH[a]
		if p then
			amin = ui_vec(p[1], p[2])
			amax, pivot = amin, amin
		elseif s then
			amin, amax = ui_vec(s[1][1], s[1][2]), ui_vec(s[2][1], s[2][2])
			pivot = (amin + amax) * 0.5
			sz = vector.zero
		else
			error(`UI.{kind}: no anchor "{a}" (top_left, top, top_right, left, center, right, bottom_left, bottom, bottom_right, stretch, stretch_top…)`, 3)
		end
	elseif type(a) == "vector" then
		amin, amax, pivot = a, a, a
	elseif type(a) == "table" then
		amin, amax = a.min or a[1], a.max or a[2]
		pivot = (amin + amax) * 0.5
		if amin ~= amax then
			sz = vector.zero
		end
	else
		error(`UI.{kind}: anchor must be a preset's name, a point or \{ min = , max = \}`, 3)
	end
	engine.add_component(id, "UI Rect")
	engine.component_set(id, "UI Rect", "anchor_min", amin)
	engine.component_set(id, "UI Rect", "anchor_max", amax)
	engine.component_set(id, "UI Rect", "pivot", props.pivot or pivot)
	engine.component_set(id, "UI Rect", "position", props.position or vector.zero)
	engine.component_set(id, "UI Rect", "size", props.size or sz)
end

-- Sets `props`' fields on the entity's `component` (asset fields by their asset, colours by
-- Color(), points as vectors); an unknown field is an error.
local function ui_fields(id: number, component: string, props, skip, kind: string)
	for k, v in props do
		if not (skip and skip[k]) then
			local ok, err = pcall(engine.component_set, id, component, k, asset_guid(v))
			if not ok then
				error(`UI.{kind}: {component} can't take {k} = {tostring(v)}`, 3)
			end
		end
	end
end

function api.ui_handler(id: number, event: string, value: any)
	local h = ui_handlers[id]
	local f = h and h[event]
	if f then
		f(value)
	end
end

local UI_EVENT_KEYS = { on_click = true, on_value_changed = true, on_submit = true }

-- Takes the event functions out of `props` (kept for the element `id`), and what goes to a
-- label instead of the control.
local function ui_handlers_of(id: number, props)
	local plain = {}
	local handlers = nil
	for k, v in props do
		if UI_EVENT_KEYS[k] then
			if type(v) ~= "function" then
				error(`UI: {k} must be a function`, 4)
			end
			handlers = handlers or {}
			handlers[k] = v
		else
			plain[k] = v
		end
	end
	if handlers then
		ui_handlers[id] = handlers
	end
	return plain
end

-- A label inside a control: a child stretched over it (`inset` pixels in from the left and
-- right), its text centred or left.
local function ui_label(parent_id: number, text: string, props, inset: number, align: string)
	local id = engine.spawn("Label", nil)
	engine.set_parent(id, parent_id)
	engine.add_component(id, "UI Rect")
	engine.component_set(id, "UI Rect", "anchor_min", vector.zero)
	engine.component_set(id, "UI Rect", "anchor_max", ui_vec(1, 1))
	engine.component_set(id, "UI Rect", "pivot", ui_vec(0.5, 0.5))
	engine.component_set(id, "UI Rect", "position", ui_vec(inset / 2, 0))
	engine.component_set(id, "UI Rect", "size", ui_vec(-inset, 0))
	engine.add_component(id, "UI Text")
	engine.component_set(id, "UI Text", "text", text)
	engine.component_set(id, "UI Text", "align", align)
	engine.component_set(id, "UI Text", "font_size", props.font_size or 28)
	if props.text_color then
		engine.component_set(id, "UI Text", "color", props.text_color)
	end
	return id
end

local function ui_make(kind: string, parent, props, component: string?, size: vector, defaults)
	props = props or {}
	if parent == nil then
		error(`UI.{kind} needs a parent: a canvas (UI.canvas) or another element`, 3)
	end
	local id = engine.spawn(props.name or kind, nil)
	engine.set_parent(id, parent.id)
	ui_place(id, props, size, kind)
	if component then
		engine.add_component(id, component)
		if defaults then
			for k, v in defaults do
				if props[k] == nil then
					engine.component_set(id, component, k, v)
				end
			end
		end
		ui_fields(id, component, props, UI_RECT_KEYS, kind)
	end
	if props.effects then
		engine.add_component(id, "UI Effects")
		ui_fields(id, "UI Effects", props.effects, nil, kind)
	end
	return make_entity(id)
end

-- Added to UI (beside focus, focused, hovered…).
for k, v in {
	-- A canvas at the top of the scene (a screen's, scaled with it from 1920 × 1080 unless
	-- `props` say otherwise).
	canvas = function(props)
		props = props or {}
		local id = engine.spawn(props.name or "Canvas", nil)
		engine.add_component(id, "Canvas")
		engine.component_set(id, "Canvas", "scale_mode", "ScaleWithScreenSize")
		engine.component_set(id, "Canvas", "reference_width", 1920)
		engine.component_set(id, "Canvas", "reference_height", 1080)
		engine.component_set(id, "Canvas", "match_width_or_height", 1)
		ui_fields(id, "Canvas", props, { name = true }, "canvas")
		return make_entity(id)
	end,
	-- An element with nothing drawn: a group to place others in.
	element = function(parent, props)
		return ui_make("element", parent, props, nil, ui_vec(100, 100))
	end,
	image = function(parent, props)
		return ui_make("image", parent, props, "UI Image", ui_vec(100, 100), { raycast_target = false })
	end,
	text = function(parent, props)
		return ui_make("text", parent, props, "UI Text", ui_vec(320, 60))
	end,
	line = function(parent, props)
		return ui_make("line", parent, props, "UI Line", ui_vec(320, 160))
	end,
	-- A button: an image (its colour changing as it's hovered and pressed) with its `text`
	-- in the middle; `on_click` is called when it's clicked.
	button = function(parent, props)
		props = props or {}
		local text, font_size, text_color = props.text or "Button", props.font_size, props.text_color
		local p = table.clone(props)
		p.text, p.font_size, p.text_color = nil, nil, nil
		local made = ui_make("button", parent, { name = props.name or "Button", effects = props.effects }, nil, ui_vec(320, 80))
		local id = made.id
		p = ui_handlers_of(id, p)
		ui_place(id, p, ui_vec(320, 80), "button")
		engine.add_component(id, "UI Image")
		engine.add_component(id, "UI Button")
		ui_fields(id, "UI Button", p, UI_RECT_KEYS, "button")
		ui_label(id, text, { font_size = font_size, text_color = text_color }, 0, "Center")
		return made
	end,
	-- A checkbox with its `text` beside it; `on_value_changed(is_on)`.
	toggle = function(parent, props)
		props = props or {}
		local text, font_size, text_color = props.text or "Toggle", props.font_size, props.text_color
		local p = table.clone(props)
		p.text, p.font_size, p.text_color = nil, nil, nil
		local made = ui_make("toggle", parent, { name = props.name or "Toggle", effects = props.effects }, nil, ui_vec(240, 40))
		local id = made.id
		p = ui_handlers_of(id, p)
		ui_place(id, p, ui_vec(240, 40), "toggle")
		engine.add_component(id, "UI Toggle")
		ui_fields(id, "UI Toggle", p, UI_RECT_KEYS, "toggle")
		ui_label(id, text, { font_size = font_size, text_color = text_color }, 52, "Left")
		return made
	end,
	-- A slider from `min` to `max` (`value`); `on_value_changed(value)`.
	slider = function(parent, props)
		props = props or {}
		local made = ui_make("slider", parent, { name = props.name or "Slider", effects = props.effects }, nil, ui_vec(320, 32))
		local id = made.id
		local p = ui_handlers_of(id, props)
		ui_place(id, p, ui_vec(320, 32), "slider")
		engine.add_component(id, "UI Slider")
		ui_fields(id, "UI Slider", p, UI_RECT_KEYS, "slider")
		return made
	end,
	-- A choice from `options` (texts; `value` from 1); `on_value_changed(index)`.
	dropdown = function(parent, props)
		props = props or {}
		local made = ui_make("dropdown", parent, { name = props.name or "Dropdown", effects = props.effects }, nil, ui_vec(360, 56))
		local id = made.id
		local p = ui_handlers_of(id, props)
		ui_place(id, p, ui_vec(360, 56), "dropdown")
		engine.add_component(id, "UI Dropdown")
		ui_fields(id, "UI Dropdown", p, UI_RECT_KEYS, "dropdown")
		return made
	end,
	-- Points along an arc round `center` (`radius`: a number, or a vector for an ellipse),
	-- from `from` to `to` degrees (0 to the right, growing clockwise as the screen's y goes
	-- down), `segments` of it (enough to look round by default).
	arc = function(center: vector, radius, from: number, to: number, segments: number?)
		local r = if type(radius) == "vector" then radius else ui_vec(radius, radius)
		local n = segments or math.max(8, math.ceil(math.abs(to - from) / 4))
		local out = table.create(n + 1)
		for i = 0, n do
			local a = math.rad(from + (to - from) * i / n)
			out[i + 1] = center + ui_vec(math.cos(a) * r.x, math.sin(a) * r.y)
		end
		return out
	end,
	-- Points round a whole circle (for a closed line).
	circle = function(center: vector, radius, segments: number?)
		local r = if type(radius) == "vector" then radius else ui_vec(radius, radius)
		local n = segments or 64
		local out = table.create(n)
		for i = 0, n - 1 do
			local a = math.pi * 2 * i / n
			out[i + 1] = center + ui_vec(math.cos(a) * r.x, math.sin(a) * r.y)
		end
		return out
	end,
	-- Adds a point to a UI Line's (an entity with one), keeping at most `max` (the oldest
	-- go): a chart scrolling as values come.
	add_point = function(line, point: vector, max: number?)
		local pts = engine.component_get(line.id, "UI Line", "points")
		if pts == nil then
			error("UI.add_point: that entity has no UI Line", 2)
		end
		table.insert(pts, point)
		if max then
			while #pts > max do
				table.remove(pts, 1)
			end
		end
		engine.component_set(line.id, "UI Line", "points", pts)
	end,
} do
	rawset(api.UI, k, v)
end

return api
