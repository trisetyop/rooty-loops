"""
Blender headless script untuk merender seamless loop 3D motion graphic
"Patah Hati Neon" (hujan + genangan + aspal basah + lampu neon + bulan buatan).

Cara menjalankan (Blender 3.6 / 4.x / 5.x):
    blender --background --python scripts/blender_neon_loop.py

Tes satu frame dulu (disarankan):
    blender --background --python blender_neon_loop.py -- --test

Frame PNG disimpan di folder blender_frames dan render bisa dilanjutkan.
Hapus folder itu kalau setelan diubah. ffmpeg di PATH dipakai untuk bloom + MP4.

Output:
    assets/blender_bg_loop.mp4
    (1280x720, 24 fps, 155 frame = ~6.46s seamless 2-bar loop @ 74.56 BPM)
"""
import math
import os
import random
import shutil
import subprocess
import sys

import bpy

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUTPUT_PATH = os.path.join(REPO, "assets", "blender_bg_loop.mp4")
W, H = 1280, 720
FPS = 24
BPM = 74.56
BAR_SECS = 4.0 * 60.0 / BPM
LOOP_BARS = 2
N_FRAMES = int(round(LOOP_BARS * BAR_SECS * FPS))
USE_CYCLES = True    # False = EEVEE (jauh lebih cepat, kurang realistis)
SAMPLES = 96
TEST_FRAME = 40
TILE_LEN = 24.0      # jarak tempuh kamera per loop
LAMP_SPACING = 12.0  # pola berulang tiap 2 lampu = TILE_LEN (seamless)

# --- Setelan hujan & genangan ---
RAIN_DROPS = 700      # tetes per blok per lapisan (naikkan = hujan lebih lebat)
RAIN_BLOCK_H = 6.0    # tinggi satu blok hujan
RAIN_WIND = 0.06      # kemiringan hujan
PUDDLE_LEVEL = 0.53   # turunkan = genangan lebih luas
RIPPLE_CYCLES = 7     # riak per loop (harus bilangan bulat)
RIPPLE_CELL = 0.75    # TILE_LEN / RIPPLE_CELL harus bilangan bulat


def clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def make_emission_mat(name, color, strength=8.0):
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    nodes = mat.node_tree.nodes
    nodes.clear()
    out = nodes.new("ShaderNodeOutputMaterial")
    emit = nodes.new("ShaderNodeEmission")
    emit.inputs["Color"].default_value = (*color, 1.0)
    emit.inputs["Strength"].default_value = strength
    mat.node_tree.links.new(emit.outputs["Emission"], out.inputs["Surface"])
    return mat


def make_wet_asphalt_mat():
    """Aspal basah + genangan + riak. Mengembalikan (material, node_waktu)."""
    mat = bpy.data.materials.new(name="WetAsphalt")
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    link = nt.links.new

    def plug(socket, value):
        if isinstance(value, (int, float)):
            socket.default_value = value
        else:
            link(value, socket)

    def math_node(op, a, b=None):
        n = nt.nodes.new("ShaderNodeMath")
        n.operation = op
        plug(n.inputs[0], a)
        if b is not None:
            plug(n.inputs[1], b)
        return n.outputs[0]

    def combine(x, y, z=0.0):
        n = nt.nodes.new("ShaderNodeCombineXYZ")
        for sock, val in zip(n.inputs, (x, y, z)):
            plug(sock, val)
        return n.outputs[0]

    def separate(vec):
        n = nt.nodes.new("ShaderNodeSeparateXYZ")
        link(vec, n.inputs[0])
        return n.outputs

    def remap(value, from_min, from_max, to_min, to_max):
        n = nt.nodes.new("ShaderNodeMapRange")
        n.clamp = True
        plug(n.inputs["Value"], value)
        n.inputs["From Min"].default_value = from_min
        n.inputs["From Max"].default_value = from_max
        n.inputs["To Min"].default_value = to_min
        n.inputs["To Max"].default_value = to_max
        return n.outputs["Result"]

    geo = nt.nodes.new("ShaderNodeNewGeometry")
    pos = separate(geo.outputs["Position"])
    x, y = pos[0], pos[1]

    # Koordinat melingkar: noise berulang persis tiap TILE_LEN
    radius = TILE_LEN / (2.0 * math.pi)
    angle = math_node("MULTIPLY", y, 1.0 / radius)
    loop_vec = combine(
        x,
        math_node("MULTIPLY", math_node("COSINE", angle), radius),
        math_node("MULTIPLY", math_node("SINE", angle), radius),
    )

    def noise(scale, detail):
        n = nt.nodes.new("ShaderNodeTexNoise")
        link(loop_vec, n.inputs["Vector"])
        n.inputs["Scale"].default_value = scale
        n.inputs["Detail"].default_value = detail
        return n.outputs["Fac"]

    # Mask genangan: 0 = aspal basah, 1 = air
    puddle = remap(noise(0.32, 3.0), PUDDLE_LEVEL - 0.02, PUDDLE_LEVEL + 0.02, 0.0, 1.0)
    grain = noise(14.0, 6.0)

    # Riak tetesan: satu cincin membesar per sel grid
    time = nt.nodes.new("ShaderNodeValue")
    cells_y = round(TILE_LEN / RIPPLE_CELL)

    def ripples(offset):
        u = math_node("ADD", math_node("MULTIPLY", x, 1.0 / RIPPLE_CELL), offset)
        v = math_node("ADD", math_node("MULTIPLY", y, 1.0 / RIPPLE_CELL), offset)
        ix = math_node("FLOOR", u)
        iy = math_node("FLOOR", v)
        wrapped = math_node("SUBTRACT", iy, math_node(
            "MULTIPLY", math_node("FLOOR", math_node("DIVIDE", math_node("ADD", iy, 0.5), cells_y)), cells_y))
        white = nt.nodes.new("ShaderNodeTexWhiteNoise")
        white.noise_dimensions = "3D"
        link(combine(ix, wrapped, offset), white.inputs["Vector"])
        rnd = separate(white.outputs["Color"])

        def local(coord, cell, r):
            center = math_node("ADD", math_node("MULTIPLY", r, 0.5), 0.25)
            return math_node("SUBTRACT", math_node("SUBTRACT", coord, cell), center)

        dx = local(u, ix, rnd[0])
        dy = local(v, iy, rnd[1])
        dist = math_node("SQRT", math_node("ADD", math_node("MULTIPLY", dx, dx), math_node("MULTIPLY", dy, dy)))
        phase = math_node("FRACT", math_node("ADD", math_node("MULTIPLY", time.outputs[0], RIPPLE_CYCLES), rnd[2]))
        gap = math_node("ABSOLUTE", math_node("SUBTRACT", dist, math_node("MULTIPLY", phase, 0.25)))
        ring = remap(gap, 0.0, 0.035, 1.0, 0.0)
        return math_node("MULTIPLY", ring, math_node("SUBTRACT", 1.0, phase))

    ring_mask = math_node("MULTIPLY", math_node("ADD", ripples(0.0), ripples(0.5)), puddle)

    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.inputs["Base Color"].default_value = (0.015, 0.018, 0.032, 1.0)
    link(remap(puddle, 0.0, 1.0, 0.36, 0.015), bsdf.inputs["Roughness"])
    link(remap(puddle, 0.0, 1.0, 0.2, 0.7), bsdf.inputs["Metallic"])

    # Butiran aspal hilang di bawah air, diganti riak
    bump_road = nt.nodes.new("ShaderNodeBump")
    bump_road.inputs["Distance"].default_value = 0.05
    link(math_node("SUBTRACT", 1.0, puddle), bump_road.inputs["Strength"])
    link(grain, bump_road.inputs["Height"])
    bump_water = nt.nodes.new("ShaderNodeBump")
    bump_water.inputs["Strength"].default_value = 0.6
    bump_water.inputs["Distance"].default_value = 0.03
    link(ring_mask, bump_water.inputs["Height"])
    link(bump_road.outputs["Normal"], bump_water.inputs["Normal"])
    link(bump_water.outputs["Normal"], bsdf.inputs["Normal"])

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    link(bsdf.outputs["BSDF"], out.inputs["Surface"])
    return mat, time


def make_rain_layer(name, mat, seed, width, length):
    """Satu mesh berisi ribuan garis hujan, berulang di sumbu Y dan Z."""
    rng = random.Random(seed)
    drops = [(rng.uniform(-9.0, 9.0), rng.uniform(0.0, TILE_LEN),
              rng.uniform(0.0, RAIN_BLOCK_H)) for _ in range(RAIN_DROPS)]
    verts, faces = [], []
    for tile in range(7):
        for level in range(4):
            for x, y, z in drops:
                y2 = y + tile * TILE_LEN
                z2 = z + level * RAIN_BLOCK_H
                x2 = x + RAIN_WIND * z  # miring, tetap berulang di Z
                top = x2 + RAIN_WIND * length
                i = len(verts)
                verts += [(x2 - width, y2, z2), (x2 + width, y2, z2),
                          (top + width, y2, z2 + length), (top - width, y2, z2 + length)]
                faces.append((i, i + 1, i + 2, i + 3))
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(verts, [], faces)
    mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def setup_engine(scene):
    if USE_CYCLES:
        scene.render.engine = "CYCLES"
        c = scene.cycles
        c.samples = SAMPLES
        c.use_adaptive_sampling = True
        c.use_denoising = True
        c.max_bounces = 6
        c.transparent_max_bounces = 64  # banyak garis hujan bertumpuk
        c.sample_clamp_indirect = 8.0   # redam bintik terang (fireflies)
        prefs = bpy.context.preferences.addons["cycles"].preferences
        for backend in ("OPTIX", "CUDA", "HIP", "METAL", "ONEAPI"):
            try:
                prefs.compute_device_type = backend
            except TypeError:
                continue
            prefs.get_devices()
            if any(d.type == backend for d in prefs.devices):
                for d in prefs.devices:
                    d.use = d.type == backend
                c.device = "GPU"
                print("Render GPU:", backend)
                break
    else:
        for engine in ("BLENDER_EEVEE_NEXT", "BLENDER_EEVEE"):
            try:
                scene.render.engine = engine
                break
            except TypeError:
                continue
        for attr in ("use_ssr", "use_raytracing", "use_bloom"):
            if hasattr(scene.eevee, attr):
                setattr(scene.eevee, attr, True)
    scene.render.use_lock_interface = True
    try:
        scene.view_settings.view_transform = "AgX"  # highlight neon lebih alami
    except TypeError:
        scene.view_settings.view_transform = "Filmic"


def add_mesh(name, verts, faces, mat):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(verts, [], faces)
    mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def add_windows():
    """Jendela gedung: sebagian menyala hangat/dingin, sebagian gelap."""
    mats = [make_emission_mat("WinWarm", (1.0, 0.55, 0.22), 1.6),
            make_emission_mat("WinDim", (1.0, 0.42, 0.18), 0.35),
            make_emission_mat("WinCool", (0.35, 0.6, 1.0), 0.8)]
    buckets = [([], []) for _ in mats]
    for ti in range(18):
        for side in (-1, 1):
            rng = random.Random((ti % 2) * 10 + side)  # berulang tiap TILE_LEN
            b_h = 10.0 + ((ti % 2) * 2 + (0 if side < 0 else 1)) * 3.5
            x = side * 8.98
            for col in range(6):
                for row in range(int((b_h - 2.0) / 1.5)):
                    if rng.random() > 0.3:
                        continue
                    verts, faces = buckets[rng.randrange(3)]
                    y = ti * LAMP_SPACING + 1.4 + col * 1.7
                    z = 1.6 + row * 1.5
                    i = len(verts)
                    verts += [(x, y, z), (x, y + 0.9, z), (x, y + 0.9, z + 0.8), (x, y, z + 0.8)]
                    faces.append((i, i + 1, i + 2, i + 3))
    for k, (mat, (verts, faces)) in enumerate(zip(mats, buckets)):
        add_mesh(f"Windows{k}", verts, faces, mat)


def add_city(dark_mat):
    """Menara atas, deretan gedung kedua & ketiga, dan siluet kota di ujung jalan."""
    lit = [make_emission_mat("CityWarm", (1.0, 0.6, 0.28), 1.2),
           make_emission_mat("CityCool", (0.4, 0.65, 1.0), 0.9)]
    red = make_emission_mat("RoofRed", (1.0, 0.05, 0.03), 5.0)

    def new_group():
        return {m: ([], []) for m in [dark_mat, red] + lit}

    def quad(group, mat, pts):
        verts, faces = group[mat]
        i = len(verts)
        verts += pts
        faces.append((i, i + 1, i + 2, i + 3))

    def box(group, mat, x, y, z, sx, sy, sz):
        v = [(x + dx * sx / 2, y + dy * sy / 2, z + dz * sz) for dz in (0, 1)
             for dx, dy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        for f in ((0, 1, 2, 3), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)):
            quad(group, mat, [v[i] for i in f])

    def front_windows(group, rng, x, y, sx, z0, z1, chance):
        # menghadap kamera (bidang X-Z)
        for c in range(int(sx / 1.4)):
            for r in range(int((z1 - z0) / 1.6)):
                if rng.random() < chance:
                    wx, wz = x - sx / 2 + 0.3 + c * 1.4, z0 + 0.4 + r * 1.6
                    quad(group, rng.choice(lit), [(wx, y, wz), (wx + 0.7, y, wz),
                                                  (wx + 0.7, y, wz + 0.8), (wx, y, wz + 0.8)])

    def building(group, rng, x, y, sx, sy, h, chance):
        box(group, dark_mat, x, y, 0.0, sx, sy, h)
        front_windows(group, rng, x, y - sy / 2 - 0.02, sx, 1.0, h, chance)
        top = h
        if rng.random() < 0.7:  # tingkat atas yang lebih ramping
            extra = rng.uniform(3.0, 9.0)
            box(group, dark_mat, x, y, h, sx * 0.6, sy * 0.6, extra)
            front_windows(group, rng, x, y - sy * 0.3 - 0.02, sx * 0.6, h, h + extra, chance)
            top += extra
        if rng.random() < 0.4:  # antena + lampu merah
            box(group, dark_mat, x, y, top, 0.12, 0.12, 4.0)
            box(group, red, x, y, top + 4.0, 0.3, 0.3, 0.3)

    # Deretan samping: berulang tiap TILE_LEN (ti % 2) agar loop tetap mulus
    near = new_group()
    for ti in range(18):
        y = ti * LAMP_SPACING
        for side in (-1, 1):
            rng = random.Random(500 + (ti % 2) * 10 + side)
            building(near, rng, side * rng.uniform(20.0, 23.0), y + 3.0,
                     rng.uniform(6.0, 9.0), 8.0, rng.uniform(14.0, 28.0), 0.22)
            building(near, rng, side * rng.uniform(32.0, 40.0), y + 9.0,
                     rng.uniform(8.0, 12.0), 9.0, rng.uniform(22.0, 44.0), 0.14)

    # Siluet jauh: ikut bergerak bersama kamera, seperti bulan
    far = new_group()
    rng = random.Random(900)
    x = -90.0
    while x < 90.0:
        w = rng.uniform(5.0, 11.0)
        building(far, rng, x + w / 2, rng.uniform(190.0, 215.0), w, 6.0,
                 rng.uniform(8.0, 34.0), 0.12)
        x += w + rng.uniform(0.3, 2.0)

    far_objs = []
    for label, group in (("Side", near), ("Far", far)):
        for k, (mat, (verts, faces)) in enumerate(group.items()):
            obj = add_mesh(f"City{label}{k}", verts, faces, mat)
            if label == "Far":
                far_objs.append(obj)
    return far_objs


def add_splashes(mat, groups=6):
    """Percikan kecil di jalan; tiap frame hanya satu grup yang tampil."""
    objs = []
    for g in range(groups):
        rng = random.Random(100 + g)
        spots = [(rng.uniform(-6.0, 6.0), rng.uniform(0.0, TILE_LEN)) for _ in range(220)]
        verts, faces = [], []
        for tile in range(4):
            for x, y in spots:
                for _ in range(4):
                    r = random.Random(f"{x}{y}{len(faces) % 4}")
                    dx, h = r.uniform(-0.06, 0.06), r.uniform(0.025, 0.08)
                    y2 = y + tile * TILE_LEN
                    i = len(verts)
                    verts += [(x + dx * 0.4, y2, 0.01), (x + dx * 0.4 + 0.004, y2, 0.01), (x + dx, y2, h)]
                    faces.append((i, i + 1, i + 2))
        objs.append(add_mesh(f"Splash{g}", verts, faces, mat))
    return objs


def make_rain_mat():
    mat = make_emission_mat("Rain", (0.55, 0.68, 0.95), strength=0.8)
    nt = mat.node_tree
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
    emit = next(n for n in nt.nodes if n.type == "EMISSION")
    clear = nt.nodes.new("ShaderNodeBsdfTransparent")
    mix = nt.nodes.new("ShaderNodeMixShader")
    mix.inputs["Fac"].default_value = 0.35
    nt.links.new(clear.outputs[0], mix.inputs[1])
    nt.links.new(emit.outputs[0], mix.inputs[2])
    nt.links.new(mix.outputs[0], out.inputs["Surface"])
    if hasattr(mat, "blend_method") and not USE_CYCLES:
        mat.blend_method = "BLEND"
    return mat


def add_haze():
    """Kabut tipis agar lampu punya halo."""
    mat = bpy.data.materials.new("Haze")
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Color"].default_value = (0.55, 0.6, 0.85, 1.0)
    vol.inputs["Density"].default_value = 0.007
    vol.inputs["Anisotropy"].default_value = 0.5
    nt.links.new(vol.outputs["Volume"], out.inputs["Volume"])
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(0.0, 90.0, 11.0))
    box = bpy.context.active_object
    box.scale = (90.0, 240.0, 24.0)
    box.data.materials.append(mat)


def build_scene():
    clear_scene()
    scene = bpy.context.scene
    setup_engine(scene)
    scene.render.resolution_x = W
    scene.render.resolution_y = H
    scene.render.resolution_percentage = 100
    scene.render.fps = FPS
    scene.frame_start = 1
    scene.frame_end = N_FRAMES

    world = bpy.data.worlds.new("MidnightWorld")
    scene.world = world
    world.use_nodes = True
    bg = world.node_tree.nodes.get("Background")
    if bg:
        bg.inputs["Color"].default_value = (0.015, 0.016, 0.045, 1.0)
        bg.inputs["Strength"].default_value = 0.6

    road_mat, ripple_time = make_wet_asphalt_mat()
    pink_mat = make_emission_mat("NeonPink", (1.0, 0.16, 0.56), strength=7.0)
    cyan_mat = make_emission_mat("NeonCyan", (0.15, 0.85, 1.0), strength=6.0)
    moon_mat = make_emission_mat("ArtificialMoon", (0.85, 0.78, 1.0), strength=3.0)
    rain_mat = make_rain_mat()
    dark_mat = bpy.data.materials.new("DarkBuilding")
    dark_mat.use_nodes = True
    bsdf = dark_mat.node_tree.nodes.get("Principled BSDF")
    if bsdf:
        bsdf.inputs["Base Color"].default_value = (0.018, 0.020, 0.036, 1.0)
        bsdf.inputs["Roughness"].default_value = 0.45

    bpy.ops.mesh.primitive_plane_add(size=1.0, location=(0.0, 80.0, 0.0))
    road = bpy.context.active_object
    road.scale = (100.0, 260.0, 1.0)
    road.data.materials.append(road_mat)

    for ti in range(18):
        y = ti * LAMP_SPACING
        for side in (-1, 1):
            b_h = 10.0 + ((ti % 2) * 2 + (0 if side < 0 else 1)) * 3.5
            bpy.ops.mesh.primitive_cube_add(size=1.0, location=(side * 12.5, y + 6.0, b_h * 0.5))
            bldg = bpy.context.active_object
            bldg.scale = (7.0, 11.0, b_h)
            bldg.data.materials.append(dark_mat)

            bpy.ops.mesh.primitive_cylinder_add(radius=0.07, depth=6.4, location=(side * 5.6, y, 3.2))
            bpy.context.active_object.data.materials.append(dark_mat)

            tube_mat = pink_mat if (ti + (0 if side < 0 else 1)) % 2 == 0 else cyan_mat
            bpy.ops.mesh.primitive_cylinder_add(radius=0.09, depth=2.6, location=(side * 4.5, y, 6.2), rotation=(0.0, math.pi / 2.0, 0.0))
            bpy.context.active_object.data.materials.append(tube_mat)

        bpy.ops.mesh.primitive_plane_add(size=1.0, location=(0.0, y, 0.01))
        dash = bpy.context.active_object
        dash.scale = (0.14, 3.2, 1.0)
        dash.data.materials.append(pink_mat if ti % 2 == 0 else cyan_mat)

    bpy.ops.mesh.primitive_uv_sphere_add(segments=32, ring_count=16, radius=7.5, location=(14.0, 150.0, 26.0))
    moon = bpy.context.active_object
    moon.data.materials.append(moon_mat)

    add_windows()
    far_city = add_city(dark_mat)
    add_haze()
    splashes = add_splashes(rain_mat)

    # Dua lapisan hujan: (objek, jumlah blok yang ditempuh per loop, bilangan bulat)
    rain_layers = [
        (make_rain_layer("RainNear", rain_mat, 1, 0.005, 0.45), 9),
        (make_rain_layer("RainFar", rain_mat, 2, 0.003, 0.30), 7),
    ]

    cam_data = bpy.data.cameras.new("Camera")
    cam_data.lens = 28.0
    cam = bpy.data.objects.new("Camera", cam_data)
    scene.collection.objects.link(cam)
    scene.camera = cam
    cam_data.dof.use_dof = True
    cam_data.dof.focus_distance = 9.0
    cam_data.dof.aperture_fstop = 2.2

    # Semua gerak dihitung per frame: konstan dan loop sempurna di semua versi
    def animate(sc, *_):
        t = (sc.frame_current - 1) / N_FRAMES
        a = 2.0 * math.pi * t
        # Goyangan handheld: frekuensi bilangan bulat agar tetap loop
        sx = 0.025 * math.sin(2 * a) + 0.008 * math.sin(7 * a + 1.3)
        sz = 0.015 * math.sin(3 * a + 0.5) + 0.005 * math.sin(11 * a)
        cam.location = (sx, t * TILE_LEN, 1.55 + sz)  # rendah: pantulan lebih kuat
        cam.rotation_euler = (math.radians(89.5) + 0.004 * math.sin(3 * a),
                              0.003 * math.sin(2 * a + 1.0), 0.003 * math.sin(a))
        for g, obj in enumerate(splashes):
            obj.hide_render = obj.hide_viewport = g != sc.frame_current % len(splashes)
        moon.location = (14.0, 150.0 + t * TILE_LEN, 26.0)
        ripple_time.outputs[0].default_value = t
        for obj in far_city:
            obj.location = (0.0, t * TILE_LEN, 0.0)
        for layer, blocks in rain_layers:
            fall = (t * blocks * RAIN_BLOCK_H) % RAIN_BLOCK_H
            layer.location = (-RAIN_WIND * fall, 0.0, -fall)

    bpy.app.handlers.frame_change_pre.append(animate)
    scene.frame_set(1)
    animate(scene)

    render_frames(scene)


def render_frames(scene):
    out_dir = os.path.dirname(OUTPUT_PATH)
    frame_dir = os.path.join(out_dir, "blender_frames")
    os.makedirs(frame_dir, exist_ok=True)
    scene.render.image_settings.file_format = "PNG"
    test = "--test" in sys.argv
    frames = [TEST_FRAME] if test else range(1, N_FRAMES + 1)

    for f in frames:
        name = "test.png" if test else f"f_{f:04d}.png"
        path = os.path.join(frame_dir, name)
        if not test and os.path.exists(path):
            continue
        scene.frame_set(f)
        scene.render.filepath = path + ".tmp.png"
        bpy.ops.render.render(write_still=True)
        os.replace(path + ".tmp.png", path)  # frame setengah jadi tidak dianggap selesai
        print(f"Frame {f}/{N_FRAMES} selesai")

    if test:
        print("Tes tersimpan di", os.path.join(frame_dir, "test.png"))
        return

    bloom = ("format=gbrp,split[a][b];[b]curves=all='0/0 0.6/0.05 1/1',gblur=sigma=14[g];"
             "[a][g]blend=all_mode=screen,noise=alls=3:allf=t,format=yuv420p")
    cmd = ["ffmpeg", "-y", "-framerate", str(FPS), "-i", os.path.join(frame_dir, "f_%04d.png"),
           "-vf", bloom, "-c:v", "libx264", "-crf", "17", OUTPUT_PATH]
    if shutil.which("ffmpeg"):
        subprocess.run(cmd, check=True)
        print("Done!", OUTPUT_PATH)
    else:
        print("ffmpeg tidak ditemukan. Frame ada di", frame_dir)


if __name__ == "__main__":
    build_scene()